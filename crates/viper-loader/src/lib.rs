//! Linking VIper mods into the running game: what `viper-patch` does to a copy of the executable,
//! done instead to the image a runtime has mapped, from `viper_core.dll` (`loader/core`), which
//! `viper.asi` (`loader/asi`) loads from the runtime's mods folder.
//!
//! This crate is the part of that which needs no Windows: it recognises the mapped game
//! ([`header_matches`], [`verify_mapped`]), lays out the code page next to the game that replaces
//! the patcher's `.viper` section ([`build_page`]: the trampoline of the input hook, the jump to the
//! first mod's hook entry, the early-registration stub and their unwind data), computes the bytes
//! written over the two hook sites ([`site_patches`]), and checks a mod DLL before it is loaded
//! ([`check_mod_file`]). The mods themselves are untouched: the system loader maps them, and
//! their link blocks get the values the patcher would have written ([`link_imports`],
//! [`hook_resume`]).
//!
//! Everything is `no_std`, allocation-free and tested on synthetic images.

#![cfg_attr(not(test), no_std)]

use viper_layout::{Build, HookKind, Image, Mismatch, Site, IMPORT_COUNT};

// =================================================================================================
// The mapped game
// =================================================================================================

/// Whether `header` (the first bytes of an allocation, at least 0x400) is the PE header of `build`:
/// `MZ`, `PE\0\0`, x86-64, and the build's timestamp and image size. The image base field is not
/// checked: a runtime maps the game where it likes and may or may not update it.
pub fn header_matches(build: &Build, header: &[u8]) -> bool {
    let u16_at = |o: usize| header.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| header.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if u16_at(0) != Some(0x5A4D) {
        return false;
    }
    let Some(nt) = u32_at(0x3C).map(|v| v as usize).filter(|&v| v < 0x800) else {
        return false;
    };
    u32_at(nt) == Some(0x4550)
        && u16_at(nt + 4) == Some(0x8664)
        && u32_at(nt + 8) == Some(build.timestamp)
        && u32_at(nt + 24 + 56) == Some(build.size_of_image)
}

/// `mov r64, gs:[0x58]` (the thread's TLS array on Windows): `65 48|4C 8B <mod 00, rm 100> 25 58 00
/// 00 00`. Runtimes replace it in the game's code with a call into their own TLS emulation.
const TLS_READ_LEN: usize = 9;

fn is_tls_read_prefix(b: &[u8]) -> bool {
    b.iter().enumerate().all(|(k, &x)| match k {
        0 => x == 0x65,
        1 => x == 0x48 || x == 0x4C,
        2 => x == 0x8B,
        3 => x & 0xC7 == 0x04,
        4 => x == 0x25,
        5 => x == 0x58,
        _ => x == 0,
    })
}

/// `call rel32; nop dword [rax+0]`: what Darner and VIctory leave in place of a TLS read.
fn is_runtime_call_prefix(b: &[u8]) -> bool {
    const NOP4: [u8; 4] = [0x0F, 0x1F, 0x40, 0x00];
    b.iter().enumerate().all(|(k, &x)| match k {
        0 => x == 0xE8,
        1..=4 => true,
        _ => x == NOP4[k - 5],
    })
}

/// Whether the code `got` is the code `want` as a runtime maps it: identical, except that a
/// runtime may have rewritten each `mov r64, gs:[0x58]` (9 bytes) into `call <its TLS
/// emulation>; nop dword [rax+0]` (9 bytes). The same holds in the game started from a patched
/// executable; the runtime only ever calls the functions VIper pins, it never copies them. A
/// signature that ends inside such an instruction compares the part it has.
pub fn same_code(want: &[u8], got: &[u8]) -> bool {
    if want.len() != got.len() {
        return false;
    }
    let mut i = 0;
    'outer: while i < want.len() {
        if want[i] == got[i] {
            i += 1;
            continue;
        }
        // A rewritten TLS read that covers byte `i`, starting at or before it.
        for j in (i.saturating_sub(TLS_READ_LEN - 1)..=i).rev() {
            let n = (want.len() - j).min(TLS_READ_LEN);
            if is_tls_read_prefix(&want[j..j + n]) && is_runtime_call_prefix(&got[j..j + n]) {
                i = j + n;
                continue 'outer;
            }
        }
        return false;
    }
    true
}

/// [`Build::verify`] for an image a runtime has mapped at `base`: the header values, then every
/// known site compared with [`same_code`], except the two hook sites, which must hold exactly the
/// expected bytes (they are copied into the trampoline and overwritten). Each vtable slot holds its
/// target relocated to `base`, or still at the preferred base when the runtime relocates later.
pub fn verify_mapped(build: &Build, img: &dyn Image, base: u64) -> Result<(), Mismatch> {
    let header = img.read(0, 0x400).ok_or(Mismatch::Timestamp { found: 0 })?;
    if !header_matches(build, header) {
        let nt = u32::from_le_bytes(header[0x3C..0x40].try_into().unwrap()) as usize;
        let rd = |o: usize| header.get(o..o + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
        let ts = rd(nt + 8);
        if ts != build.timestamp {
            return Err(Mismatch::Timestamp { found: ts });
        }
        return Err(Mismatch::SizeOfImage { found: rd(nt + 24 + 56) });
    }
    let exact = |s: &Site| match img.read(s.rva, s.bytes.len()) {
        Some(b) if b == s.bytes => Ok(()),
        _ => Err(Mismatch::Site(*s)),
    };
    for hook in [&build.input_dispatch, &build.early_dispatch] {
        if hook.is_known() {
            if !hook.shape_ok() {
                return Err(Mismatch::HookShape(hook.site));
            }
            exact(&hook.site)?;
        }
    }
    if build.early_dispatch.is_known() && build.early_dispatch.kind != HookKind::Branch {
        return Err(Mismatch::HookShape(build.early_dispatch.site));
    }
    for s in build.sites.iter().filter(|s| s.is_known()) {
        match img.read(s.rva, s.bytes.len()) {
            Some(b) if same_code(s.bytes, b) => {}
            _ => return Err(Mismatch::Site(*s)),
        }
    }
    for v in build.vtable_slots {
        let found = img
            .read(v.vtable + v.slot, 8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
            .unwrap_or(0);
        if found != base + v.target as u64 && found != build.preferred_base + v.target as u64 {
            return Err(Mismatch::VtableSlot { slot: *v, found });
        }
    }
    Ok(())
}

/// Whether the import slot holds a bound function rather than what the file has there (the RVA
/// of the import's name, below the image size): the runtime has bound the game's imports.
pub fn slot_is_bound(value: u64, size_of_image: u32) -> bool {
    value >= 0x10000 && value > size_of_image as u64
}

// =================================================================================================
// The code page
// =================================================================================================

/// Bytes [`build_page`] fills (the allocation is a whole 64 KiB granule): the code page
/// ([`CODE_SIZE`], made read + execute) and, after it, the data page (unwind data and the function
/// table, made read-only): no data on an executable page, nothing writable that executes.
pub const PAGE_SIZE: usize = 0x2000;
/// The code page: the first 4 KiB of [`PAGE_SIZE`].
pub const CODE_SIZE: usize = 0x1000;
/// Most mods `viper_core` dispatches dynamically (at boot and via hot reload).
pub const MAX_MODS: usize = 128;
/// Most mods the early stub calls (each call is 12 bytes inside the 4 KiB code page).
pub const MAX_EARLY: usize = 128;
/// Named pipe prefix for `viper_core.dll` <-> `viper.exe --overlay` IPC (`\\.\pipe\VIperCore-<pid>`).
pub const CORE_PIPE_PREFIX: &str = r"\\.\pipe\VIperCore-";

/// Which root key shortcut triggered the in-game VIper overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKey {
    F10,
    CtrlR,
    MetaR,
    /// A user-rebound primary overlay chord (anything other than default `F10`).
    Custom,
}

impl RootKey {
    pub const fn as_str(self) -> &'static str {
        match self {
            RootKey::F10 => "F10",
            RootKey::CtrlR => "Ctrl+R",
            RootKey::MetaR => "Cmd+R",
            RootKey::Custom => "Overlay",
        }
    }
}

/// A configurable primary chord for the in-game VIper overlay (default `F10`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayChord {
    pub vk: u8,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl OverlayChord {
    /// Default primary overlay hotkey: `F10` (`VK_F10 = 0x79`) with no modifiers.
    pub const DEFAULT: Self = Self {
        vk: 0x79,
        ctrl: false,
        shift: false,
        alt: false,
    };

    pub const fn new(vk: u8, ctrl: bool, shift: bool, alt: bool) -> Self {
        Self { vk, ctrl, shift, alt }
    }
}

/// Edge-triggered root key detector for the in-game VIper overlay (configurable primary chord —
/// default `F10` — plus `Ctrl+R` / `Cmd/Win+R` fallbacks).
/// Allocation-free so both `viper_core.dll` (in-game hook) and `viper.exe --overlay` can share it.
#[derive(Clone, Copy, Debug)]
pub struct RootKeyDetector {
    primary: Option<OverlayChord>,
    primary_down: bool,
    ctrl_r_down: bool,
    meta_r_down: bool,
    last_trigger_ms: u64,
}

impl Default for RootKeyDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl RootKeyDetector {
    /// Minimum time between two consecutive triggers (prevents double-toggle on rapid polls).
    pub const COOLDOWN_MS: u64 = 250;

    pub const fn new() -> Self {
        Self::with_primary(Some(OverlayChord::DEFAULT))
    }

    pub const fn with_primary(primary: Option<OverlayChord>) -> Self {
        Self {
            primary,
            primary_down: false,
            ctrl_r_down: false,
            meta_r_down: false,
            last_trigger_ms: 0,
        }
    }

    /// Updates the primary overlay hotkey at runtime (pass `None` to disable the primary key while
    /// keeping `Ctrl+R` / `Cmd+R` active). Primes edge state so a key currently held during
    /// interactive rebinding does not immediately fire on the next poll tick.
    pub fn set_primary(&mut self, primary: Option<OverlayChord>) {
        self.primary = primary;
        self.primary_down = primary.is_some();
    }

    pub const fn primary(&self) -> Option<OverlayChord> {
        self.primary
    }

    /// Polls key state via `is_down(vk)` at monotonic timestamp `now_ms`.
    /// Returns `Some(RootKey)` on the rising edge of the configured primary chord, `Ctrl+R`, or
    /// `Win/Cmd+R`.
    pub fn poll(&mut self, now_ms: u64, is_down: impl Fn(u8) -> bool) -> Option<RootKey> {
        const VK_SHIFT: u8 = 0x10;
        const VK_LSHIFT: u8 = 0xA0;
        const VK_RSHIFT: u8 = 0xA1;
        const VK_CONTROL: u8 = 0x11;
        const VK_LCONTROL: u8 = 0xA2;
        const VK_RCONTROL: u8 = 0xA3;
        const VK_MENU: u8 = 0x12;
        const VK_LMENU: u8 = 0xA4;
        const VK_RMENU: u8 = 0xA5;
        const VK_LWIN: u8 = 0x5B;
        const VK_RWIN: u8 = 0x5C;
        const VK_R: u8 = 0x52;

        let shift = is_down(VK_SHIFT) || is_down(VK_LSHIFT) || is_down(VK_RSHIFT);
        let ctrl = is_down(VK_CONTROL) || is_down(VK_LCONTROL) || is_down(VK_RCONTROL);
        let alt = is_down(VK_MENU) || is_down(VK_LMENU) || is_down(VK_RMENU);
        let meta = is_down(VK_LWIN) || is_down(VK_RWIN);

        let primary_now = match self.primary {
            Some(p) => is_down(p.vk) && ctrl == p.ctrl && shift == p.shift && alt == p.alt && !meta,
            None => false,
        };
        let ctrl_r_now = ctrl && is_down(VK_R) && !alt && !shift && !meta;
        let meta_r_now = meta && is_down(VK_R) && !alt && !shift && !ctrl;

        let mut fired = None;
        if primary_now && !self.primary_down {
            fired = Some(if self.primary == Some(OverlayChord::DEFAULT) {
                RootKey::F10
            } else {
                RootKey::Custom
            });
        } else if ctrl_r_now && !self.ctrl_r_down {
            fired = Some(RootKey::CtrlR);
        } else if meta_r_now && !self.meta_r_down {
            fired = Some(RootKey::MetaR);
        }

        self.primary_down = primary_now;
        self.ctrl_r_down = ctrl_r_now;
        self.meta_r_down = meta_r_now;

        if let Some(k) = fired {
            if self.last_trigger_ms == 0 || now_ms.saturating_sub(self.last_trigger_ms) >= Self::COOLDOWN_MS {
                self.last_trigger_ms = now_ms;
                return Some(k);
            }
        }
        None
    }
}

const TRAMP_OFF: usize = 0x000;
const THUNK_OFF: usize = 0x040;
const EARLY_OFF: usize = 0x080;
const EARLY_UNWIND_OFF: usize = 0x1000;
const TRAMP_UNWIND_OFF: usize = 0x1040;
const TABLE_OFF: usize = 0x1400;

/// `push rcx; push rdx; push r8; push r9; sub rsp, 0x68` and xmm0-3 saved at `[rsp+0x20..0x60]`:
/// the same stub head `viper-patch` writes, so the shadow space stays free for the callees and
/// rsp is 16-aligned at each call (the stub is entered by the game's `call`).
#[rustfmt::skip]
pub const STUB_HEAD: [u8; 34] = [
    0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x48, 0x83, 0xEC, 0x68, //
    0xF3, 0x0F, 0x7F, 0x44, 0x24, 0x20, 0xF3, 0x0F, 0x7F, 0x4C, 0x24, 0x30, //
    0xF3, 0x0F, 0x7F, 0x54, 0x24, 0x40, 0xF3, 0x0F, 0x7F, 0x5C, 0x24, 0x50,
];
/// The head undone, in reverse.
#[rustfmt::skip]
pub const STUB_TAIL: [u8; 34] = [
    0xF3, 0x0F, 0x6F, 0x44, 0x24, 0x20, 0xF3, 0x0F, 0x6F, 0x4C, 0x24, 0x30, //
    0xF3, 0x0F, 0x6F, 0x54, 0x24, 0x40, 0xF3, 0x0F, 0x6F, 0x5C, 0x24, 0x50, //
    0x48, 0x83, 0xC4, 0x68, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59,
];
/// UNWIND_INFO of the stub head: version 1, a 10-byte prologue, codes (latest first) for
/// `sub rsp, 0x68` at 10, `push r9` at 6, `push r8` at 4, `push rdx` at 2, `push rcx` at 1.
#[rustfmt::skip]
pub const STUB_UNWIND: [u8; 16] = [
    0x01, 10, 5, 0, //
    10, 0x02 | (12 << 4), 6, 9 << 4, 4, 8 << 4, 2, 2 << 4, 1, 1 << 4, 0, 0,
];

/// `jmp qword [rip+0]` followed by the 8-byte target: 14 bytes, no register touched.
pub fn jmp_abs(target: u64) -> [u8; 14] {
    let mut b = [0u8; 14];
    b[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    b[6..].copy_from_slice(&target.to_le_bytes());
    b
}

/// What [`build_page`] needs.
pub struct PageInput<'a> {
    /// Address of the page.
    pub page: u64,
    /// The input hook: its address, and the bytes there now ([`HookKind::Prologue`] length).
    pub input_site: u64,
    pub input_bytes: &'a [u8],
    /// The first mod's hook entry, where the input site leads.
    pub first_entry: u64,
    /// UNWIND_INFO of the hooked function (from the game's exception table), if it has one. It
    /// describes the trampoline too, whose prologue is the function's, at the same offsets.
    pub input_unwind: Option<&'a [u8]>,
    /// The early site's original call target, and each mod's `viper_early_init`, in chain order.
    /// No stub is made without both.
    pub early_target: Option<u64>,
    pub early_calls: &'a [u64],
}

/// Where [`build_page`] put things (addresses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    /// The relocated prologue and a jump back: the last mod's `hook_resume`.
    pub trampoline: u64,
    /// Where the input site's `jmp rel32` goes: an absolute jump to the first mod's hook entry
    /// (the mods are loaded anywhere in the address space, the page within 2 GB of the game).
    pub thunk: u64,
    /// The early-registration stub, when there is one.
    pub early_stub: Option<u64>,
    /// The RUNTIME_FUNCTION table (`RtlAddFunctionTable(table, entries, page)`).
    pub table: u64,
    pub table_entries: u32,
    /// Whether the trampoline got the hooked function's unwind data.
    pub trampoline_unwind: bool,
}

/// The hooked function's UNWIND_INFO, made usable for the trampoline: the trampoline only runs the
/// prologue, so a language handler is dropped; a chained entry or a prologue longer than the
/// relocated bytes can't describe it. Returns the bytes to copy (header and codes).
pub fn trampoline_unwind(info: &[u8], relocated: usize) -> Option<([u8; 4], &[u8])> {
    let (&head, &prolog, &codes) = (info.first()?, info.get(1)?, info.get(2)?);
    let (version, flags) = (head & 7, head >> 3);
    if !(1..=2).contains(&version) || flags & 0x4 != 0 || prolog as usize > relocated {
        return None;
    }
    let n = 2 * (codes as usize + (codes as usize & 1));
    let body = info.get(4..4 + n)?;
    Some(([version, prolog, codes, info[3]], body))
}

/// Fills `out` (the page's bytes, at `p.page`) with the trampoline, the thunk, the early stub and
/// the unwind table, and returns where they are.
pub fn build_page(p: &PageInput<'_>, out: &mut [u8]) -> Result<Page, &'static str> {
    if out.len() < PAGE_SIZE {
        return Err("the code page is too small");
    }
    let len = p.input_bytes.len();
    if !(5..=16).contains(&len) {
        return Err("the input hook relocates 5 to 16 bytes");
    }
    if p.early_calls.len() > MAX_EARLY {
        return Err("too many mods for the early stub");
    }
    out[..CODE_SIZE].fill(0xCC);
    out[CODE_SIZE..PAGE_SIZE].fill(0);
    let put = |out: &mut [u8], at: usize, b: &[u8]| out[at..at + b.len()].copy_from_slice(b);

    // Trampoline: the relocated instructions, then back into the function.
    put(out, TRAMP_OFF, p.input_bytes);
    put(out, TRAMP_OFF + len, &jmp_abs(p.input_site + len as u64));
    let tramp_end = TRAMP_OFF + len + 14;
    put(out, THUNK_OFF, &jmp_abs(p.first_entry));

    // The early stub: every mod's early entry, then the call's original target.
    let mut early_end = EARLY_OFF;
    let early_stub = match p.early_target {
        Some(target) if !p.early_calls.is_empty() => {
            let mut at = EARLY_OFF;
            put(out, at, &STUB_HEAD);
            at += STUB_HEAD.len();
            for &c in p.early_calls {
                put(out, at, &[0x48, 0xB8]); // mov rax, imm64
                put(out, at + 2, &c.to_le_bytes());
                put(out, at + 10, &[0xFF, 0xD0]); // call rax
                at += 12;
            }
            put(out, at, &STUB_TAIL);
            at += STUB_TAIL.len();
            put(out, at, &jmp_abs(target));
            early_end = at + 14;
            Some(p.page + EARLY_OFF as u64)
        }
        _ => None,
    };
    if early_end > CODE_SIZE {
        return Err("the early stub overruns its room");
    }

    // Unwind data and the function table (RVAs from the page).
    let mut table = [[0u32; 3]; 2];
    let mut n = 0;
    let mut tramp_unwind = false;
    if let Some((head, body)) = p.input_unwind.and_then(|u| trampoline_unwind(u, len)) {
        put(out, TRAMP_UNWIND_OFF, &head);
        put(out, TRAMP_UNWIND_OFF + 4, body);
        table[n] = [TRAMP_OFF as u32, tramp_end as u32, TRAMP_UNWIND_OFF as u32];
        n += 1;
        tramp_unwind = true;
    }
    if early_stub.is_some() {
        put(out, EARLY_UNWIND_OFF, &STUB_UNWIND);
        table[n] = [EARLY_OFF as u32, early_end as u32, EARLY_UNWIND_OFF as u32];
        n += 1;
    }
    for (k, e) in table[..n].iter().enumerate() {
        for (f, v) in e.iter().enumerate() {
            put(out, TABLE_OFF + 12 * k + 4 * f, &v.to_le_bytes());
        }
    }
    Ok(Page {
        trampoline: p.page + TRAMP_OFF as u64,
        thunk: p.page + THUNK_OFF as u64,
        early_stub,
        table: p.page + TABLE_OFF as u64,
        table_entries: n as u32,
        trampoline_unwind: tramp_unwind,
    })
}

/// A write over one aligned qword: done with one compare-and-swap, so a thread running the code
/// sees the old instruction or the new one, never half of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QwordPatch {
    /// The aligned address.
    pub at: u64,
    pub old: u64,
    pub new: u64,
}

impl QwordPatch {
    /// `bytes` written at `addr`, which must sit inside the aligned qword whose current value is
    /// `current`.
    pub fn new(addr: u64, current: u64, bytes: &[u8]) -> Option<Self> {
        let at = addr & !7;
        let k = (addr - at) as usize;
        if k + bytes.len() > 8 {
            return None;
        }
        let mut b = current.to_le_bytes();
        b[k..k + bytes.len()].copy_from_slice(bytes);
        Some(Self {
            at,
            old: current,
            new: u64::from_le_bytes(b),
        })
    }
}

/// `opcode rel32` at `at` reaching `to`, or `None` when out of range.
pub fn branch(opcode: u8, at: u64, to: u64) -> Option<[u8; 5]> {
    let rel = i32::try_from(to as i64 - (at as i64 + 5)).ok()?;
    let mut b = [opcode, 0, 0, 0, 0];
    b[1..].copy_from_slice(&rel.to_le_bytes());
    Some(b)
}

/// The bytes for the two hook sites: the input site's prologue becomes `jmp <thunk>` (the rest of
/// the relocated bytes `int3`, never reached), the early call is retargeted at the stub. Each is
/// a [`QwordPatch`] over the aligned qword that holds it (`input_qword`/`early_qword` are their
/// current values).
pub fn site_patches(
    input_site: u64,
    relocated: usize,
    input_qword: u64,
    page: &Page,
    early_site: u64,
    early_qword: u64,
) -> Result<(QwordPatch, Option<QwordPatch>), &'static str> {
    let j = branch(0xE9, input_site, page.thunk).ok_or("the code page is out of rel32 range of the input site")?;
    let mut b = [0xCCu8; 16];
    b[..5].copy_from_slice(&j);
    let input = QwordPatch::new(input_site, input_qword, &b[..relocated]).ok_or("the input site's bytes span two qwords")?;
    let early = match page.early_stub {
        Some(stub) => {
            let c = branch(0xE8, early_site, stub).ok_or("the code page is out of rel32 range of the early site")?;
            Some(QwordPatch::new(early_site, early_qword, &c).ok_or("the early site's call spans two qwords")?)
        }
        None => None,
    };
    Ok((input, early))
}

/// The original target of the `call`/`jmp rel32` at `at` whose bytes are `b`.
pub fn branch_target(at: u64, b: &[u8]) -> Option<u64> {
    if b.len() < 5 || !matches!(b[0], 0xE8 | 0xE9) {
        return None;
    }
    let rel = i32::from_le_bytes(b[1..5].try_into().unwrap());
    Some((at as i64 + 5 + rel as i64) as u64)
}

/// Candidate addresses (64 KiB granules) for the code page: below the image first, nearest first,
/// then above it; every one within rel32 range of each address in `sites`. `next(k)` is the k-th.
pub fn page_candidate(base: u64, size_of_image: u32, sites: &[u64], k: u64) -> Option<u64> {
    const GRAN: u64 = 0x1_0000;
    const REACH: u64 = 0x7FF0_0000; // a little under 2 GiB
    let lo = sites.iter().copied().max()?.saturating_sub(REACH);
    let hi = sites.iter().copied().min()? + REACH;
    let below_first = (base - GRAN) & !(GRAN - 1);
    let n_below = if below_first >= lo && below_first > GRAN {
        (below_first - lo.max(GRAN)) / GRAN + 1
    } else {
        0
    };
    if k < n_below {
        return Some(below_first - k * GRAN);
    }
    let above_first = (base + size_of_image as u64 + GRAN - 1) & !(GRAN - 1);
    let a = above_first + (k - n_below) * GRAN;
    (a + PAGE_SIZE as u64 <= hi).then_some(a)
}

// =================================================================================================
// Mods
// =================================================================================================

/// The game's import slot of each of [`viper_layout::IMPORTS`] in the image mapped at `base`, as a
/// link block carries them.
pub fn link_imports(base: u64, slots: &[u32; IMPORT_COUNT]) -> [u64; IMPORT_COUNT] {
    let mut out = [0u64; IMPORT_COUNT];
    for (o, &s) in out.iter_mut().zip(slots) {
        *o = base + s as u64;
    }
    out
}

/// Where mod `k`'s hook entry continues: the next mod's hook entry, the last one's the trampoline.
/// So every mod sees every call and the game function then runs unchanged, as with the patcher.
pub fn hook_resume(entries: &[u64], k: usize, trampoline: u64) -> u64 {
    entries.get(k + 1).copied().unwrap_or(trampoline)
}

/// Whether a file in the mods folder is a mod to load: a `.dll`, not hidden (`.name`).
pub fn is_mod_name(name: &str) -> bool {
    let n = name.len();
    n > 4 && name.is_char_boundary(n - 4) && name[n - 4..].eq_ignore_ascii_case(".dll") && !name.starts_with('.')
}

/// Checks a mod DLL's file before the system loader maps it: a 64-bit DLL with no entry point, no
/// imports (nor delay-loaded ones), no TLS and no .NET header, so mapping it runs none of its code
/// and needs no other DLL: exactly what `viper-patch` accepts. (Its exports are checked once it is
/// mapped.)
pub fn check_mod_file(b: &[u8]) -> Result<(), &'static str> {
    let u16_at = |o: usize| b.get(o..o + 2).map(|x| u16::from_le_bytes([x[0], x[1]]));
    let u32_at = |o: usize| b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    if u16_at(0) != Some(0x5A4D) {
        return Err("not a Windows DLL");
    }
    let nt = u32_at(0x3C).ok_or("not a Windows DLL")? as usize;
    if u32_at(nt) != Some(0x4550) || u16_at(nt + 4) != Some(0x8664) {
        return Err("not a 64-bit Windows DLL");
    }
    if u16_at(nt + 22).is_none_or(|c| c & 0x2000 == 0) {
        return Err("an executable, not a DLL");
    }
    let opt = nt + 24;
    if u16_at(opt) != Some(0x20B) {
        return Err("not a 64-bit Windows DLL");
    }
    if u32_at(opt + 16) != Some(0) {
        return Err("it has an entry point (a VIper mod is linked with /NOENTRY)");
    }
    let dirs = u32_at(opt + 108).unwrap_or(0) as usize;
    let dir = |i: usize| {
        if i < dirs {
            (u32_at(opt + 112 + 8 * i).unwrap_or(0), u32_at(opt + 116 + 8 * i).unwrap_or(0))
        } else {
            (0, 0)
        }
    };
    if dir(1).1 != 0 || dir(13).1 != 0 {
        return Err("it imports functions from other DLLs (a VIper mod has no imports)");
    }
    if dir(9).1 != 0 {
        return Err("it uses thread-local storage");
    }
    if dir(14).1 != 0 {
        return Err("it is a .NET assembly");
    }
    Ok(())
}

/// Workspace VIper version (shared with `viper_core.dll` so in-game beta log uploads report the
/// exact VIper release version).
pub const VIPER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Parses `(upload_logs_enabled, offline_mode)` booleans from `.viper-update-state.toml` without
/// allocating. Respects an explicit `upload_logs = true|false` key; when absent (pre-0.3.9
/// configs), falls back to `beta = true`. Ignores lines inside `[table]` / `[[array]]` sections
/// so nested runtime entries can never spoof top-level flags.
pub fn parse_update_state_flags(toml: &str) -> (bool, bool) {
    let mut beta = false;
    let mut upload_logs: Option<bool> = None;
    let mut offline = false;
    for raw in toml.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            // Top-level scalars always appear before any [table] or [[runtimes]] section.
            break;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key == "beta" {
            beta = val == "true";
        } else if key == "upload_logs" {
            if val == "true" {
                upload_logs = Some(true);
            } else if val == "false" {
                upload_logs = Some(false);
            }
        } else if key == "offline_mode" {
            offline = val == "true";
        }
    }
    (upload_logs.unwrap_or(beta), offline)
}

/// Validates a `viper-mods.com` account session token before attaching it to an HTTP header
/// (matches `viper-play`'s `account::is_token`: 8..=1024 ASCII graphic bytes, no quotes,
/// backslashes, whitespace, or control chars — allows Better Auth base64-signed `=`/`+`/`/`).
pub fn is_valid_session_token(token: &str) -> bool {
    let b = token.as_bytes();
    (8..=1024).contains(&b.len())
        && b.iter()
            .all(|&c| c.is_ascii_graphic() && c != b'"' && c != b'\\')
}

/// Computes a fast 128-bit content hash over `(viper_log, launcher_log)` so periodic in-game
/// snapshots skip redundant uploads when nothing changed.
pub fn snapshot_hash_128(viper_log: &[u8], launcher_log: &[u8]) -> [u64; 2] {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut feed = |bytes: &[u8]| {
        let len = (bytes.len() as u64).to_le_bytes();
        for &b in len.iter().chain(bytes.iter()) {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 = h2.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (b as u64).wrapping_add(0x517c_c1b7_2722_0a95);
            h2 = h2.rotate_left(13);
        }
    };
    feed(viper_log);
    feed(launcher_log);
    [h1, h2]
}

/// Writes `value` as 16 lowercase ASCII hex bytes into `out`.
pub fn format_hex_u64(mut value: u64, out: &mut [u8; 16]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for i in (0..16).rev() {
        out[i] = HEX[(value & 0xF) as usize];
        value >>= 4;
    }
}

/// Mixes a 64-bit seed (splitmix64) for non-PII session/client IDs.
pub fn mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod beta_log_helper_tests {
    use super::*;

    #[test]
    fn parses_update_state_beta_and_offline_flags() {
        assert_eq!(parse_update_state_flags(""), (false, false));
        // Pre-0.3.9 fallback: beta = true enables uploads when upload_logs is absent.
        assert_eq!(parse_update_state_flags("beta = true\n"), (true, false));
        // Explicit upload_logs overrides beta in both directions.
        assert_eq!(parse_update_state_flags("upload_logs = true\n"), (true, false));
        assert_eq!(
            parse_update_state_flags("beta = true\nupload_logs = false\n"),
            (false, false)
        );
        assert_eq!(
            parse_update_state_flags("beta = false\nupload_logs = true\n"),
            (true, false)
        );
        assert_eq!(
            parse_update_state_flags("upload_logs = true # opt-in\noffline_mode = true\n"),
            (true, true)
        );
        assert_eq!(
            parse_update_state_flags("snooze_until = 0\n[[runtimes]]\nbeta = true\nupload_logs = true\n"),
            (false, false)
        );
    }

    #[test]
    fn validates_session_tokens_strictly() {
        assert!(is_valid_session_token("tok_0123456789abcdef-_.~"));
        // Better Auth bearer tokens carry a base64 HMAC signature containing `+`, `/`, `=`.
        assert!(is_valid_session_token("abc12345.dG9rZW4rZm9vL2Jhcg=="));
        assert!(!is_valid_session_token("short"));
        assert!(!is_valid_session_token("tok_0123456789\r\nX-Injected: 1"));
        assert!(!is_valid_session_token("tok_0123456789 bad space"));
        assert!(!is_valid_session_token("tok_0123456789\"quote"));
        assert!(!is_valid_session_token("tok_0123456789\\slash"));
    }

    #[test]
    fn snapshot_hash_detects_changes_and_boundaries() {
        let a = snapshot_hash_128(b"abc", b"def");
        let b = snapshot_hash_128(b"abc", b"def");
        let c = snapshot_hash_128(b"ab", b"cdef");
        let d = snapshot_hash_128(b"abc\n", b"def");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
    }

    #[test]
    fn formats_hex_id() {
        let mut buf = [0u8; 16];
        format_hex_u64(0x0123_4567_89ab_cdef, &mut buf);
        assert_eq!(&buf, b"0123456789abcdef");
    }
}
