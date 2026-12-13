//! Native semantic `CControl` Keyboard & Mouse input for GTA VI (Scarlett 1.0.2.1).
//!
//! Instead of cramming keyboard and mouse inputs onto 14 Xbox gamepad buttons
//! (where `LMB`/`RMB` collide with `RT`/`LT` and `W`/`S` collide between on-foot
//! movement and vehicle throttle), this module injects semantic `INPUT_*` actions
//! directly into the game's `CControl` action readers (`ACTION_ROW_READ` and
//! `NATIVE_DIGITAL_PRESS`) and drives left-stick / vehicle-trigger writers
//! context-sensitively while leaving real Xbox and DualSense controllers untouched.

use alloc::string::String;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use alloc::{vec, vec::Vec};
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use core::ffi::c_void;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use core::sync::atomic::{AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicUsize};

// Verified Scarlett 1.0.2.1 RVAs.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const ACTION_HASH_TABLE: usize = 0x0619_1240;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const PAD_ONE: usize = 0x0AB7_78D0;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const LOCAL_PLAYER: usize = 0x0AB5_6E38;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const VEHICLE_OF_PED: usize = 0x04DD_7510;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const DRIVER_OF_VEHICLE: usize = 0x04EB_3750;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const GAMEPLAY_PAD_OF_PED: usize = 0x0507_18B0;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const RESOLVE_ACTION: usize = 0x0501_BDD0;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const PED_WEAPONS: usize = 0x04F3_A1D0;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const READ_HAND_WEAPON: usize = 0x00C1_7400;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const WRITE_PAD_CONNECTED: u32 = 0x01BC_F170;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const WRITE_BUTTON: u32 = 0x0439_EEB0;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const WRITE_TRIGGER: u32 = 0x0439_EEF0;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const WRITE_LEFT_STICK: u32 = 0x001F_EC90;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const ACTION_ROW_READ: u32 = 0x04DB_8680;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const NATIVE_DIGITAL_PRESS: u32 = 0x007C_CB90;

// Sniper telescopic sight snapshot state.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const RENDER_SNAPSHOT_INDEX: usize = 0x0A21_0D14;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const RENDER_SNAPSHOTS: usize = 0x0918_8CD0;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const SNAPSHOT_STRIDE: usize = 0x11E50;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const SIGHT_FLAGS: usize = 0x11028;

// Weapon group hashes for armed vs melee/unarmed distinction.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const UNARMED: u32 = 0xA271_9263;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const GROUP_UNARMED: u32 = 0xA00F_C1E4;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const GROUP_MELEE: u32 = 0xD493_21D4;

// Verified baseline action IDs (anchors for table discovery + direct hooks).
const ID_SELECT_NEXT_WEAPON: usize = 0x024;
const ID_SELECT_PREV_WEAPON: usize = 0x025;
const ID_ENTER: usize = 0x032;
const ID_ATTACK: usize = 0x033;
const ID_AIM: usize = 0x034;
const ID_OPEN_WHEEL_MENU: usize = 0x04A;
const ID_QUICK_SWAP_WEAPON: usize = 0x04C;
const ID_PICKUP: usize = 0x04D;
const ID_SNIPER_ZOOM_IN: usize = 0x052;
const ID_SNIPER_ZOOM_OUT: usize = 0x053;
const ID_VEH_EXIT: usize = 0x0A9;
const ID_MELEE_ATTACK: usize = 0x135;
const ID_MAP: usize = 0x16A;
const ID_FRONTEND_DOWN: usize = 0x17C;
const ID_FRONTEND_UP: usize = 0x17D;
const ID_FRONTEND_ACCEPT: usize = 0x18C;
const ID_GAME_MENU_UP: usize = 0x1AD;
const ID_GAME_MENU_DOWN: usize = 0x1AE;
const ID_INTERACT_LOCKON: usize = 0x210;
// Verified via the static action-name hash table (`ACTION_HASH_TABLE[id] == joaat(name)`).
#[allow(dead_code)]
const ID_CELLPHONE_CANCEL: usize = 0x177;
#[allow(dead_code)]
const ID_PICKUP_CARRIABLE: usize = 0x24D;
#[allow(dead_code)]
const ID_PICKUP_CARRIABLE2: usize = 0x24E;
#[allow(dead_code)]
const ID_PICKUP_CARRIABLE_FROM_PARENT: usize = 0x250;
/// Number of entries in the static action-name hash table (`ACTION_HASH_TABLE`).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const ACTION_TABLE_LEN: usize = 0x35C;

/// HUD prompt list (the RAGE UI-prompt display list, bottom-right prompts).
///
/// `*(PROMPT_HUD)` is the prompt HUD singleton (returned by `sub_1406FAEB0`). Its display list
/// (`atArray<Entry>`) sits at `+0x48`: count `u32` at `+0x64`, data pointer at `+0x68`. Each entry
/// is `0x2F8` bytes: label text at `+0x000` (512 bytes), glyph string (`INPUTHC_0x<hash>,...`) at
/// `+0x200` (64 bytes), action list (`u16 index, u8 scheme, u8 pad` x count) at `+0x2C0`, action
/// count `i32` at `+0x2D8`, owner `i32` at `+0x2EC` (`-1` = dead), submitted-this-frame flag at
/// `+0x2F2`, dirty bits at `+0x2F5` (`1` label, `2` glyph, `4` secondary text). The game drops
/// entries whose owner is `-1` or whose flag is clear (`sub_1406FAEC0`, `sub_1422B04C0`).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(crate) mod hud {
    pub const PROMPT_HUD: usize = 0x078A_EEE0;
    pub const LIST_COUNT: usize = 0x64;
    pub const LIST_DATA: usize = 0x68;
    pub const ENTRY_SIZE: usize = 0x2F8;
    pub const ENTRY_LABEL: usize = 0x000;
    pub const ENTRY_LABEL_CAP: usize = 0x200;
    pub const ENTRY_GLYPHS: usize = 0x200;
    pub const ENTRY_ACTIONS: usize = 0x2C0;
    pub const ENTRY_ACTION_COUNT: usize = 0x2D8;
    pub const ENTRY_OWNER: usize = 0x2EC;
    pub const ENTRY_SUBMITTED: usize = 0x2F2;
    pub const ENTRY_DIRTY: usize = 0x2F5;
    pub const MAX_ENTRIES: u32 = 64;
    pub const MAX_ACTIONS: i32 = 6;
}

/// One 48-byte `CControl` action row (`row[1]` = current f32, `row[3]` = previous f32).
type ActionRow = [u32; 12];

/// Semantic actions we route from Keyboard & Mouse into `CControl`.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
enum SemAction {
    // Combat / Mouse
    Attack = 0,
    Aim,
    MeleeAttack,
    MeleeBlock,
    MeleeGrapple,
    InteractLockon,
    AccurateAim,
    SwitchShoulder,
    QuickSwapWeapon,
    SniperZoomIn,
    SniperZoomOut,
    SelectNextWeapon,
    SelectPrevWeapon,
    // On-foot / Swimming / Parachute
    Jump,
    Sprint,
    Duck,
    Dive,
    Cover,
    OpenWheelMenu,
    LookBehind,
    Context,
    Enter,
    Pickup,
    ParachuteDeploy,
    ParachuteDetach,
    ParachuteBrakeLeft,
    ParachuteBrakeRight,
    // Vehicle / Bicycle
    VehAccelerate,
    VehBrake,
    VehHandbrake,
    VehExit,
    VehAim,
    VehAttack,
    VehAttack2,
    VehHorn,
    VehHeadlight,
    VehDuck,
    VehLookBehind,
    VehIndicatorLeft,
    VehIndicatorRight,
    VehPushbikeSprint,
    VehPushbikeFrontBrake,
    // Global / Menus
    Map,
    Phone,
    RadioWheel,
    HudSpecial,
    Detonate,
    PartnerMenu,
    FrontendPause,
    FrontendAccept,
    FrontendCancel,
    FrontendUp,
    FrontendDown,
    FrontendLeft,
    FrontendRight,
    GameMenuUp,
    GameMenuDown,
}

const ACTION_COUNT: usize = 57;
const _: () = assert!(SemAction::GameMenuDown as usize + 1 == ACTION_COUNT);

#[allow(dead_code)]
impl SemAction {
    const fn bit(self) -> u64 {
        1u64 << (self as usize)
    }

    const fn all() -> [SemAction; ACTION_COUNT] {
        use SemAction::*;
        [
            Attack,
            Aim,
            MeleeAttack,
            MeleeBlock,
            MeleeGrapple,
            InteractLockon,
            AccurateAim,
            SwitchShoulder,
            QuickSwapWeapon,
            SniperZoomIn,
            SniperZoomOut,
            SelectNextWeapon,
            SelectPrevWeapon,
            Jump,
            Sprint,
            Duck,
            Dive,
            Cover,
            OpenWheelMenu,
            LookBehind,
            Context,
            Enter,
            Pickup,
            ParachuteDeploy,
            ParachuteDetach,
            ParachuteBrakeLeft,
            ParachuteBrakeRight,
            VehAccelerate,
            VehBrake,
            VehHandbrake,
            VehExit,
            VehAim,
            VehAttack,
            VehAttack2,
            VehHorn,
            VehHeadlight,
            VehDuck,
            VehLookBehind,
            VehIndicatorLeft,
            VehIndicatorRight,
            VehPushbikeSprint,
            VehPushbikeFrontBrake,
            Map,
            Phone,
            RadioWheel,
            HudSpecial,
            Detonate,
            PartnerMenu,
            FrontendPause,
            FrontendAccept,
            FrontendCancel,
            FrontendUp,
            FrontendDown,
            FrontendLeft,
            FrontendRight,
            GameMenuUp,
            GameMenuDown,
        ]
    }

    /// Candidate RAGE `INPUT_*` names to resolve in the title's action hash table.
    const fn names(self) -> &'static [&'static str] {
        use SemAction::*;
        match self {
            Attack => &["INPUT_ATTACK"],
            Aim => &["INPUT_AIM"],
            MeleeAttack => &["INPUT_MELEE_ATTACK", "INPUT_MELEE_ATTACK_LIGHT"],
            MeleeBlock => &["INPUT_MELEE_BLOCK"],
            MeleeGrapple => &["INPUT_MELEE_GRAPPLE", "INPUT_MELEE_ATTACK_ALTERNATE"],
            InteractLockon => &["INPUT_INTERACT_LOCKON"],
            AccurateAim => &["INPUT_ACCURATE_AIM"],
            SwitchShoulder => &["INPUT_AIM_SWITCH_SHOULDER", "INPUT_SWITCH_SHOULDER"],
            QuickSwapWeapon => &["INPUT_QUICK_SWAP_WEAPON"],
            SniperZoomIn => &["INPUT_SNIPER_ZOOM_IN", "INPUT_SNIPER_ZOOM_IN_SECONDARY"],
            SniperZoomOut => &["INPUT_SNIPER_ZOOM_OUT", "INPUT_SNIPER_ZOOM_OUT_SECONDARY"],
            SelectNextWeapon => &["INPUT_SELECT_NEXT_WEAPON", "INPUT_NEXT_WEAPON"],
            SelectPrevWeapon => &["INPUT_SELECT_PREV_WEAPON", "INPUT_PREV_WEAPON"],
            Jump => &["INPUT_JUMP"],
            Sprint => &["INPUT_SPRINT"],
            Duck => &["INPUT_DUCK"],
            Dive => &["INPUT_DIVE"],
            Cover => &["INPUT_COVER"],
            OpenWheelMenu => &["INPUT_OPEN_WHEEL_MENU", "INPUT_SELECT_WEAPON"],
            LookBehind => &["INPUT_LOOK_BEHIND"],
            Context => &["INPUT_CONTEXT"],
            Enter => &["INPUT_ENTER"],
            Pickup => &["INPUT_PICKUP"],
            ParachuteDeploy => &["INPUT_PARACHUTE_DEPLOY"],
            ParachuteDetach => &["INPUT_PARACHUTE_DETACH"],
            ParachuteBrakeLeft => &["INPUT_PARACHUTE_BRAKE_LEFT"],
            ParachuteBrakeRight => &["INPUT_PARACHUTE_BRAKE_RIGHT"],
            VehAccelerate => &["INPUT_VEH_ACCELERATE"],
            VehBrake => &["INPUT_VEH_BRAKE"],
            VehHandbrake => &["INPUT_VEH_HANDBRAKE"],
            VehExit => &["INPUT_VEH_EXIT"],
            VehAim => &["INPUT_VEH_AIM"],
            VehAttack => &["INPUT_VEH_ATTACK"],
            VehAttack2 => &["INPUT_VEH_ATTACK2"],
            VehHorn => &["INPUT_VEH_HORN"],
            VehHeadlight => &["INPUT_VEH_HEADLIGHT"],
            VehDuck => &["INPUT_VEH_DUCK"],
            VehLookBehind => &["INPUT_VEH_LOOK_BEHIND"],
            VehIndicatorLeft => &["INPUT_VEH_INDICATOR_LEFT"],
            VehIndicatorRight => &["INPUT_VEH_INDICATOR_RIGHT"],
            VehPushbikeSprint => &["INPUT_VEH_PUSHBIKE_SPRINT"],
            VehPushbikeFrontBrake => &["INPUT_VEH_PUSHBIKE_FRONT_BRAKE"],
            Map => &["INPUT_MAP"],
            Phone => &["INPUT_PHONE"],
            RadioWheel => &["INPUT_VEH_RADIO_WHEEL"],
            HudSpecial => &["INPUT_HUD_SPECIAL", "INPUT_MULTIPLAYER_INFO"],
            Detonate => &["INPUT_DETONATE"],
            PartnerMenu => &["INPUT_CHARACTER_WHEEL", "INPUT_SELECT_CHARACTER_MICHAEL"],
            FrontendPause => &["INPUT_FRONTEND_PAUSE", "INPUT_FRONTEND_PAUSE_ALTERNATE"],
            FrontendAccept => &["INPUT_FRONTEND_ACCEPT"],
            FrontendCancel => &["INPUT_FRONTEND_CANCEL"],
            FrontendUp => &["INPUT_FRONTEND_UP"],
            FrontendDown => &["INPUT_FRONTEND_DOWN"],
            FrontendLeft => &["INPUT_FRONTEND_LEFT"],
            FrontendRight => &["INPUT_FRONTEND_RIGHT"],
            GameMenuUp => &["INPUT_GAME_MENU_UP"],
            GameMenuDown => &["INPUT_GAME_MENU_DOWN"],
        }
    }

    /// Known verified Scarlett 1.0.2.1 fallback IDs (even before table scan).
    const fn known_id(self) -> Option<usize> {
        use SemAction::*;
        match self {
            Attack => Some(ID_ATTACK),
            Aim => Some(ID_AIM),
            MeleeAttack => Some(ID_MELEE_ATTACK),
            InteractLockon => Some(ID_INTERACT_LOCKON),
            QuickSwapWeapon => Some(ID_QUICK_SWAP_WEAPON),
            SniperZoomIn => Some(ID_SNIPER_ZOOM_IN),
            SniperZoomOut => Some(ID_SNIPER_ZOOM_OUT),
            SelectNextWeapon => Some(ID_SELECT_NEXT_WEAPON),
            SelectPrevWeapon => Some(ID_SELECT_PREV_WEAPON),
            OpenWheelMenu => Some(ID_OPEN_WHEEL_MENU),
            Enter => Some(ID_ENTER),
            Pickup => Some(ID_PICKUP),
            VehExit => Some(ID_VEH_EXIT),
            Map => Some(ID_MAP),
            FrontendAccept => Some(ID_FRONTEND_ACCEPT),
            FrontendUp => Some(ID_FRONTEND_UP),
            FrontendDown => Some(ID_FRONTEND_DOWN),
            GameMenuUp => Some(ID_GAME_MENU_UP),
            GameMenuDown => Some(ID_GAME_MENU_DOWN),
            _ => None,
        }
    }
}

/// Which of the 3 GTA VI Keyboard & Mouse layouts is active.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Layout {
    #[default]
    Default,
    Classic,
    LeftHanded,
}

impl Layout {
    pub fn parse(s: &str) -> Self {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("classic") {
            Self::Classic
        } else if trimmed.eq_ignore_ascii_case("left")
            || trimmed.eq_ignore_ascii_case("left-handed")
            || trimmed.eq_ignore_ascii_case("lefthanded")
            || trimmed.eq_ignore_ascii_case("lh")
        {
            Self::LeftHanded
        } else {
            Self::Default
        }
    }

    fn encode(self) -> u8 {
        match self {
            Self::Default => 1,
            Self::Classic => 2,
            Self::LeftHanded => 3,
        }
    }

    fn decode(v: u8) -> Self {
        match v {
            2 => Self::Classic,
            3 => Self::LeftHanded,
            _ => Self::Default,
        }
    }
}

/// A bindable keyboard key, mouse button, mouse wheel direction, or `None` (unbound).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Bind {
    #[default]
    None = 0,
    // Letters A-Z
    A, B, C, D, E, F, G, H, I, J, K, L, M,
    N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    // Top-row digits 0-9
    Digit0, Digit1, Digit2, Digit3, Digit4,
    Digit5, Digit6, Digit7, Digit8, Digit9,
    // Function keys F1-F12
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    // Numpad 0-9
    Numpad0, Numpad1, Numpad2, Numpad3, Numpad4,
    Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    // Modifiers & special keys
    Space,
    Shift,
    LShift,
    RShift,
    Ctrl,
    LCtrl,
    RCtrl,
    Alt,
    LAlt,
    RAlt,
    Tab,
    Enter,
    Esc,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    CapsLock,
    // Punctuation
    Comma,
    Period,
    Slash,
    Semicolon,
    Quote,
    LBracket,
    RBracket,
    Minus,
    Equal,
    Grave,
    Backslash,
    // Mouse
    Lmb,
    Rmb,
    Mmb,
    XButton1,
    XButton2,
    WheelUp,
    WheelDown,
}

impl Bind {
    /// Parses a binding name (case-insensitive) into a [`Bind`].
    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.is_empty() {
            return None;
        }
        // Single ASCII character fast path.
        if t.len() == 1 {
            let b = t.as_bytes()[0].to_ascii_uppercase();
            return match b {
                b'A' => Some(Self::A),
                b'B' => Some(Self::B),
                b'C' => Some(Self::C),
                b'D' => Some(Self::D),
                b'E' => Some(Self::E),
                b'F' => Some(Self::F),
                b'G' => Some(Self::G),
                b'H' => Some(Self::H),
                b'I' => Some(Self::I),
                b'J' => Some(Self::J),
                b'K' => Some(Self::K),
                b'L' => Some(Self::L),
                b'M' => Some(Self::M),
                b'N' => Some(Self::N),
                b'O' => Some(Self::O),
                b'P' => Some(Self::P),
                b'Q' => Some(Self::Q),
                b'R' => Some(Self::R),
                b'S' => Some(Self::S),
                b'T' => Some(Self::T),
                b'U' => Some(Self::U),
                b'V' => Some(Self::V),
                b'W' => Some(Self::W),
                b'X' => Some(Self::X),
                b'Y' => Some(Self::Y),
                b'Z' => Some(Self::Z),
                b'0' => Some(Self::Digit0),
                b'1' => Some(Self::Digit1),
                b'2' => Some(Self::Digit2),
                b'3' => Some(Self::Digit3),
                b'4' => Some(Self::Digit4),
                b'5' => Some(Self::Digit5),
                b'6' => Some(Self::Digit6),
                b'7' => Some(Self::Digit7),
                b'8' => Some(Self::Digit8),
                b'9' => Some(Self::Digit9),
                b',' => Some(Self::Comma),
                b'.' => Some(Self::Period),
                b'/' => Some(Self::Slash),
                b';' => Some(Self::Semicolon),
                b'\'' => Some(Self::Quote),
                b'[' => Some(Self::LBracket),
                b']' => Some(Self::RBracket),
                b'-' => Some(Self::Minus),
                b'=' => Some(Self::Equal),
                b'`' => Some(Self::Grave),
                b'\\' => Some(Self::Backslash),
                _ => None,
            };
        }

        // Normalize into a small stack buffer (lowercase, no spaces/underscores/hyphens).
        let mut buf = [0u8; 24];
        let mut n = 0usize;
        for &b in t.as_bytes() {
            if matches!(b, b' ' | b'_' | b'-') {
                continue;
            }
            if n >= buf.len() {
                return None;
            }
            buf[n] = b.to_ascii_lowercase();
            n += 1;
        }
        let norm = core::str::from_utf8(&buf[..n]).ok()?;

        match norm {
            "none" | "unbound" | "disabled" => Some(Self::None),
            // Function keys
            "f1" => Some(Self::F1),
            "f2" => Some(Self::F2),
            "f3" => Some(Self::F3),
            "f4" => Some(Self::F4),
            "f5" => Some(Self::F5),
            "f6" => Some(Self::F6),
            "f7" => Some(Self::F7),
            "f8" => Some(Self::F8),
            "f9" => Some(Self::F9),
            "f10" => Some(Self::F10),
            "f11" => Some(Self::F11),
            "f12" => Some(Self::F12),
            // Numpad
            "num0" | "numpad0" => Some(Self::Numpad0),
            "num1" | "numpad1" => Some(Self::Numpad1),
            "num2" | "numpad2" => Some(Self::Numpad2),
            "num3" | "numpad3" => Some(Self::Numpad3),
            "num4" | "numpad4" => Some(Self::Numpad4),
            "num5" | "numpad5" => Some(Self::Numpad5),
            "num6" | "numpad6" => Some(Self::Numpad6),
            "num7" | "numpad7" => Some(Self::Numpad7),
            "num8" | "numpad8" => Some(Self::Numpad8),
            "num9" | "numpad9" => Some(Self::Numpad9),
            // Digits
            "digit0" => Some(Self::Digit0),
            "digit1" => Some(Self::Digit1),
            "digit2" => Some(Self::Digit2),
            "digit3" => Some(Self::Digit3),
            "digit4" => Some(Self::Digit4),
            "digit5" => Some(Self::Digit5),
            "digit6" => Some(Self::Digit6),
            "digit7" => Some(Self::Digit7),
            "digit8" => Some(Self::Digit8),
            "digit9" => Some(Self::Digit9),
            // Modifiers & special
            "space" | "spacebar" => Some(Self::Space),
            "shift" => Some(Self::Shift),
            "lshift" | "leftshift" | "shiftleft" => Some(Self::LShift),
            "rshift" | "rightshift" | "shiftright" => Some(Self::RShift),
            "ctrl" | "control" => Some(Self::Ctrl),
            "lctrl" | "leftctrl" | "controlleft" | "leftcontrol" => Some(Self::LCtrl),
            "rctrl" | "rightctrl" | "controlright" | "rightcontrol" => Some(Self::RCtrl),
            "alt" => Some(Self::Alt),
            "lalt" | "leftalt" | "altleft" => Some(Self::LAlt),
            "ralt" | "rightalt" | "altright" => Some(Self::RAlt),
            "tab" => Some(Self::Tab),
            "enter" | "return" => Some(Self::Enter),
            "esc" | "escape" => Some(Self::Esc),
            "backspace" | "bksp" => Some(Self::Backspace),
            "up" | "arrowup" => Some(Self::Up),
            "down" | "arrowdown" => Some(Self::Down),
            "left" | "arrowleft" => Some(Self::Left),
            "right" | "arrowright" => Some(Self::Right),
            "insert" | "ins" => Some(Self::Insert),
            "delete" | "del" => Some(Self::Delete),
            "home" => Some(Self::Home),
            "end" => Some(Self::End),
            "pageup" | "pgup" => Some(Self::PageUp),
            "pagedown" | "pgdn" => Some(Self::PageDown),
            "capslock" | "caps" => Some(Self::CapsLock),
            // Punctuation names
            "comma" => Some(Self::Comma),
            "period" | "dot" => Some(Self::Period),
            "slash" => Some(Self::Slash),
            "semicolon" => Some(Self::Semicolon),
            "quote" | "apostrophe" => Some(Self::Quote),
            "lbracket" | "bracketleft" => Some(Self::LBracket),
            "rbracket" | "bracketright" => Some(Self::RBracket),
            "minus" => Some(Self::Minus),
            "equal" | "equals" => Some(Self::Equal),
            "grave" | "backquote" | "tilde" => Some(Self::Grave),
            "backslash" => Some(Self::Backslash),
            // Mouse
            "lmb" | "mouse1" | "mouseleft" | "leftmouse" | "mb1" => Some(Self::Lmb),
            "rmb" | "mouse2" | "mouseright" | "rightmouse" | "mb2" => Some(Self::Rmb),
            "mmb" | "mouse3" | "mousemiddle" | "middlemouse" | "mb3" => Some(Self::Mmb),
            "xbutton1" | "mouse4" | "x1" | "mb4" => Some(Self::XButton1),
            "xbutton2" | "mouse5" | "x2" | "mb5" => Some(Self::XButton2),
            "wheelup" | "scrollup" | "mwheelup" => Some(Self::WheelUp),
            "wheeldown" | "scrolldown" | "mwheeldown" => Some(Self::WheelDown),
            _ => None,
        }
    }

    /// Short human-readable label for on-screen prompts (e.g. `"LMB"`, `"Space"`, `"Shift"`).
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::F => "F",
            Self::G => "G",
            Self::H => "H",
            Self::I => "I",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::N => "N",
            Self::O => "O",
            Self::P => "P",
            Self::Q => "Q",
            Self::R => "R",
            Self::S => "S",
            Self::T => "T",
            Self::U => "U",
            Self::V => "V",
            Self::W => "W",
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Digit0 => "0",
            Self::Digit1 => "1",
            Self::Digit2 => "2",
            Self::Digit3 => "3",
            Self::Digit4 => "4",
            Self::Digit5 => "5",
            Self::Digit6 => "6",
            Self::Digit7 => "7",
            Self::Digit8 => "8",
            Self::Digit9 => "9",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::Numpad0 => "Num0",
            Self::Numpad1 => "Num1",
            Self::Numpad2 => "Num2",
            Self::Numpad3 => "Num3",
            Self::Numpad4 => "Num4",
            Self::Numpad5 => "Num5",
            Self::Numpad6 => "Num6",
            Self::Numpad7 => "Num7",
            Self::Numpad8 => "Num8",
            Self::Numpad9 => "Num9",
            Self::Space => "Space",
            Self::Shift => "Shift",
            Self::LShift => "LShift",
            Self::RShift => "RShift",
            Self::Ctrl => "Ctrl",
            Self::LCtrl => "LCtrl",
            Self::RCtrl => "RCtrl",
            Self::Alt => "Alt",
            Self::LAlt => "LAlt",
            Self::RAlt => "RAlt",
            Self::Tab => "Tab",
            Self::Enter => "Enter",
            Self::Esc => "Esc",
            Self::Backspace => "Backspace",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Insert => "Insert",
            Self::Delete => "Delete",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::CapsLock => "CapsLock",
            Self::Comma => ",",
            Self::Period => ".",
            Self::Slash => "/",
            Self::Semicolon => ";",
            Self::Quote => "'",
            Self::LBracket => "[",
            Self::RBracket => "]",
            Self::Minus => "-",
            Self::Equal => "=",
            Self::Grave => "`",
            Self::Backslash => "\\",
            Self::Lmb => "LMB",
            Self::Rmb => "RMB",
            Self::Mmb => "MMB",
            Self::XButton1 => "Mouse4",
            Self::XButton2 => "Mouse5",
            Self::WheelUp => "Scroll Up",
            Self::WheelDown => "Scroll Down",
        }
    }

    /// Returns `Some(label)` if bound, or `None` if `Bind::None`.
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            _ => Some(self.display_label()),
        }
    }

    /// Win32 virtual-key code(s) associated with this binding (empty for `None` and wheel).
    pub const fn vks(self) -> &'static [u8] {
        match self {
            Self::None | Self::WheelUp | Self::WheelDown => &[],
            Self::A => &[b'A'],
            Self::B => &[b'B'],
            Self::C => &[b'C'],
            Self::D => &[b'D'],
            Self::E => &[b'E'],
            Self::F => &[b'F'],
            Self::G => &[b'G'],
            Self::H => &[b'H'],
            Self::I => &[b'I'],
            Self::J => &[b'J'],
            Self::K => &[b'K'],
            Self::L => &[b'L'],
            Self::M => &[b'M'],
            Self::N => &[b'N'],
            Self::O => &[b'O'],
            Self::P => &[b'P'],
            Self::Q => &[b'Q'],
            Self::R => &[b'R'],
            Self::S => &[b'S'],
            Self::T => &[b'T'],
            Self::U => &[b'U'],
            Self::V => &[b'V'],
            Self::W => &[b'W'],
            Self::X => &[b'X'],
            Self::Y => &[b'Y'],
            Self::Z => &[b'Z'],
            Self::Digit0 => &[b'0'],
            Self::Digit1 => &[b'1'],
            Self::Digit2 => &[b'2'],
            Self::Digit3 => &[b'3'],
            Self::Digit4 => &[b'4'],
            Self::Digit5 => &[b'5'],
            Self::Digit6 => &[b'6'],
            Self::Digit7 => &[b'7'],
            Self::Digit8 => &[b'8'],
            Self::Digit9 => &[b'9'],
            Self::F1 => &[0x70],
            Self::F2 => &[0x71],
            Self::F3 => &[0x72],
            Self::F4 => &[0x73],
            Self::F5 => &[0x74],
            Self::F6 => &[0x75],
            Self::F7 => &[0x76],
            Self::F8 => &[0x77],
            Self::F9 => &[0x78],
            Self::F10 => &[0x79],
            Self::F11 => &[0x7A],
            Self::F12 => &[0x7B],
            Self::Numpad0 => &[0x60],
            Self::Numpad1 => &[0x61],
            Self::Numpad2 => &[0x62],
            Self::Numpad3 => &[0x63],
            Self::Numpad4 => &[0x64],
            Self::Numpad5 => &[0x65],
            Self::Numpad6 => &[0x66],
            Self::Numpad7 => &[0x67],
            Self::Numpad8 => &[0x68],
            Self::Numpad9 => &[0x69],
            Self::Space => &[0x20],
            Self::Shift => &[0xA0, 0xA1],
            Self::LShift => &[0xA0],
            Self::RShift => &[0xA1],
            Self::Ctrl => &[0xA2, 0xA3],
            Self::LCtrl => &[0xA2],
            Self::RCtrl => &[0xA3],
            Self::Alt => &[0xA4, 0xA5],
            Self::LAlt => &[0xA4],
            Self::RAlt => &[0xA5],
            Self::Tab => &[0x09],
            Self::Enter => &[0x0D],
            Self::Esc => &[0x1B],
            Self::Backspace => &[0x08],
            Self::Up => &[0x26],
            Self::Down => &[0x28],
            Self::Left => &[0x25],
            Self::Right => &[0x27],
            Self::Insert => &[0x2D],
            Self::Delete => &[0x2E],
            Self::Home => &[0x24],
            Self::End => &[0x23],
            Self::PageUp => &[0x21],
            Self::PageDown => &[0x22],
            Self::CapsLock => &[0x14],
            Self::Comma => &[0xBC],
            Self::Period => &[0xBE],
            Self::Slash => &[0xBF],
            Self::Semicolon => &[0xBA],
            Self::Quote => &[0xDE],
            Self::LBracket => &[0xDB],
            Self::RBracket => &[0xDD],
            Self::Minus => &[0xBD],
            Self::Equal => &[0xBB],
            Self::Grave => &[0xC0],
            Self::Backslash => &[0xDC],
            Self::Lmb => &[0x01],
            Self::Rmb => &[0x02],
            Self::Mmb => &[0x04],
            Self::XButton1 => &[0x05],
            Self::XButton2 => &[0x06],
        }
    }
}

/// Complete customizable key-binding configuration across all gameplay contexts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyBindings {
    /// Active base layout preset (used for a few layout-specific behaviors like LeftHanded parachute brakes).
    pub layout: Layout,
    // Movement
    pub move_forward: Bind,
    pub move_back: Bind,
    pub move_left: Bind,
    pub move_right: Bind,
    // On-Foot & Combat
    pub shoot: Bind,
    pub aim: Bind,
    pub jump: Bind,
    pub sprint: Bind,
    pub crouch: Bind,
    pub dive: Bind,
    pub reload: Bind,
    pub cover: Bind,
    pub weapon_wheel: Bind,
    pub interact: Bind,
    pub enter_vehicle: Bind,
    pub melee_attack: Bind,
    pub melee_block: Bind,
    pub look_behind: Bind,
    pub special: Bind,
    pub switch_shoulder: Bind,
    pub sniper_zoom_in: Bind,
    pub sniper_zoom_out: Bind,
    // Vehicle
    pub veh_accel: Bind,
    pub veh_brake: Bind,
    pub veh_steer_left: Bind,
    pub veh_steer_right: Bind,
    pub veh_handbrake: Bind,
    pub veh_shoot: Bind,
    pub veh_aim: Bind,
    pub veh_weapon_cycle: Bind,
    pub veh_melee: Bind,
    pub veh_horn: Bind,
    pub veh_headlights: Bind,
    pub veh_look_behind: Bind,
    pub veh_radio_next: Bind,
    pub veh_radio_prev: Bind,
    pub veh_cinematic: Bind,
    pub veh_indicator_left: Bind,
    pub veh_indicator_right: Bind,
    // Global & Phone
    pub pause: Bind,
    pub map: Bind,
    pub camera_switch: Bind,
    pub phone_open: Bind,
    pub phone_up: Bind,
    pub phone_down: Bind,
    pub phone_left: Bind,
    pub phone_right: Bind,
    pub phone_accept: Bind,
    pub phone_back: Bind,
    pub menu_select: Bind,
    pub menu_back: Bind,
    /// Front-end menu Xbox X / Y / LB / RB / L3 / R3 (pause-menu footer, map, tabs, profile).
    pub menu_x: Bind,
    pub menu_y: Bind,
    pub menu_tab_left: Bind,
    pub menu_tab_right: Bind,
    pub menu_lstick: Bind,
    pub menu_rstick: Bind,
    pub character_wheel: Bind,
}

impl KeyBindings {
    /// Returns the built-in preset defaults for `layout`.
    pub const fn for_layout(layout: Layout) -> Self {
        match layout {
            Layout::Default => Self {
                layout,
                move_forward: Bind::W,
                move_back: Bind::S,
                move_left: Bind::A,
                move_right: Bind::D,
                shoot: Bind::Lmb,
                aim: Bind::Rmb,
                jump: Bind::Space,
                sprint: Bind::Shift,
                crouch: Bind::C,
                dive: Bind::Ctrl,
                reload: Bind::R,
                cover: Bind::Q,
                weapon_wheel: Bind::Tab,
                interact: Bind::E,
                enter_vehicle: Bind::F,
                melee_attack: Bind::V,
                melee_block: Bind::Rmb,
                look_behind: Bind::Mmb,
                special: Bind::G,
                switch_shoulder: Bind::LAlt,
                sniper_zoom_in: Bind::WheelUp,
                sniper_zoom_out: Bind::WheelDown,
                veh_accel: Bind::W,
                veh_brake: Bind::S,
                veh_steer_left: Bind::A,
                veh_steer_right: Bind::D,
                veh_handbrake: Bind::Space,
                veh_shoot: Bind::Lmb,
                veh_aim: Bind::Rmb,
                veh_weapon_cycle: Bind::Tab,
                veh_melee: Bind::V,
                veh_horn: Bind::E,
                veh_headlights: Bind::H,
                veh_look_behind: Bind::C,
                veh_radio_next: Bind::Z,
                veh_radio_prev: Bind::None,
                veh_cinematic: Bind::None,
                veh_indicator_left: Bind::Comma,
                veh_indicator_right: Bind::Period,
                pause: Bind::Esc,
                map: Bind::M,
                camera_switch: Bind::M,
                phone_open: Bind::T,
                phone_up: Bind::Up,
                phone_down: Bind::Down,
                phone_left: Bind::Left,
                phone_right: Bind::Right,
                phone_accept: Bind::Enter,
                phone_back: Bind::Backspace,
                menu_select: Bind::Enter,
                menu_back: Bind::Backspace,
                menu_x: Bind::R,
                menu_y: Bind::F,
                menu_tab_left: Bind::Q,
                menu_tab_right: Bind::E,
                menu_lstick: Bind::C,
                menu_rstick: Bind::V,
                character_wheel: Bind::N,
            },
            Layout::Classic => Self {
                layout,
                crouch: Bind::Ctrl,
                melee_attack: Bind::R,
                melee_block: Bind::Space,
                veh_melee: Bind::R,
                ..Self::for_layout(Layout::Default)
            },
            Layout::LeftHanded => Self {
                layout,
                move_forward: Bind::Up,
                move_back: Bind::Down,
                move_left: Bind::Left,
                move_right: Bind::Right,
                shoot: Bind::Rmb,
                aim: Bind::Lmb,
                sprint: Bind::RShift,
                crouch: Bind::RCtrl,
                dive: Bind::RCtrl,
                cover: Bind::RAlt,
                weapon_wheel: Bind::Backspace,
                melee_attack: Bind::Enter,
                melee_block: Bind::Lmb,
                veh_accel: Bind::Up,
                veh_brake: Bind::Down,
                veh_steer_left: Bind::Left,
                veh_steer_right: Bind::Right,
                veh_shoot: Bind::Rmb,
                veh_aim: Bind::Lmb,
                veh_weapon_cycle: Bind::Backspace,
                veh_melee: Bind::Enter,
                veh_horn: Bind::RShift,
                veh_headlights: Bind::RAlt,
                veh_look_behind: Bind::Numpad0,
                phone_up: Bind::None,
                phone_down: Bind::None,
                phone_left: Bind::None,
                phone_right: Bind::None,
                phone_accept: Bind::None,
                phone_back: Bind::None,
                ..Self::for_layout(Layout::Default)
            },
        }
    }

    /// Applies any `bind_*` overrides from `[mod]` settings.
    pub fn apply_settings<'a, F>(&mut self, get: F)
    where
        F: Fn(&str) -> Option<&'a str>,
    {
        macro_rules! load {
            ($key:literal, $field:ident) => {
                if let Some(raw) = get($key) {
                    if let Some(b) = Bind::parse(raw) {
                        self.$field = b;
                    }
                }
            };
        }
        // Movement
        load!("bind_move_forward", move_forward);
        load!("bind_move_back", move_back);
        load!("bind_move_left", move_left);
        load!("bind_move_right", move_right);
        // On-Foot & Combat
        load!("bind_shoot", shoot);
        load!("bind_aim", aim);
        load!("bind_jump", jump);
        load!("bind_sprint", sprint);
        load!("bind_crouch", crouch);
        load!("bind_dive", dive);
        load!("bind_reload", reload);
        load!("bind_cover", cover);
        load!("bind_weapon_wheel", weapon_wheel);
        load!("bind_interact", interact);
        load!("bind_enter_vehicle", enter_vehicle);
        load!("bind_melee_attack", melee_attack);
        load!("bind_melee_block", melee_block);
        load!("bind_look_behind", look_behind);
        load!("bind_special", special);
        load!("bind_switch_shoulder", switch_shoulder);
        load!("bind_sniper_zoom_in", sniper_zoom_in);
        load!("bind_sniper_zoom_out", sniper_zoom_out);
        // Vehicle
        load!("bind_veh_accel", veh_accel);
        load!("bind_veh_brake", veh_brake);
        load!("bind_veh_steer_left", veh_steer_left);
        load!("bind_veh_steer_right", veh_steer_right);
        load!("bind_veh_handbrake", veh_handbrake);
        load!("bind_veh_shoot", veh_shoot);
        load!("bind_veh_aim", veh_aim);
        load!("bind_veh_weapon_cycle", veh_weapon_cycle);
        load!("bind_veh_melee", veh_melee);
        load!("bind_veh_horn", veh_horn);
        load!("bind_veh_headlights", veh_headlights);
        load!("bind_veh_look_behind", veh_look_behind);
        load!("bind_veh_radio_next", veh_radio_next);
        load!("bind_veh_radio_prev", veh_radio_prev);
        load!("bind_veh_cinematic", veh_cinematic);
        load!("bind_veh_indicator_left", veh_indicator_left);
        load!("bind_veh_indicator_right", veh_indicator_right);
        // Global & Phone
        load!("bind_pause", pause);
        load!("bind_map", map);
        load!("bind_camera_switch", camera_switch);
        load!("bind_phone_open", phone_open);
        load!("bind_phone_up", phone_up);
        load!("bind_phone_down", phone_down);
        load!("bind_phone_left", phone_left);
        load!("bind_phone_right", phone_right);
        load!("bind_phone_accept", phone_accept);
        load!("bind_phone_back", phone_back);
        load!("bind_menu_select", menu_select);
        load!("bind_menu_back", menu_back);
        load!("bind_menu_x", menu_x);
        load!("bind_menu_y", menu_y);
        load!("bind_menu_tab_left", menu_tab_left);
        load!("bind_menu_tab_right", menu_tab_right);
        load!("bind_menu_lstick", menu_lstick);
        load!("bind_menu_rstick", menu_rstick);
        load!("bind_character_wheel", character_wheel);
    }

    pub(crate) fn all_binds(&self) -> [Bind; 61] {
        [
            self.move_forward,
            self.move_back,
            self.move_left,
            self.move_right,
            self.shoot,
            self.aim,
            self.jump,
            self.sprint,
            self.crouch,
            self.dive,
            self.reload,
            self.cover,
            self.weapon_wheel,
            self.interact,
            self.enter_vehicle,
            self.melee_attack,
            self.melee_block,
            self.look_behind,
            self.special,
            self.switch_shoulder,
            self.sniper_zoom_in,
            self.sniper_zoom_out,
            self.veh_accel,
            self.veh_brake,
            self.veh_steer_left,
            self.veh_steer_right,
            self.veh_handbrake,
            self.veh_shoot,
            self.veh_aim,
            self.veh_weapon_cycle,
            self.veh_melee,
            self.veh_horn,
            self.veh_headlights,
            self.veh_look_behind,
            self.veh_radio_next,
            self.veh_radio_prev,
            self.veh_cinematic,
            self.veh_indicator_left,
            self.veh_indicator_right,
            self.pause,
            self.map,
            self.camera_switch,
            self.phone_open,
            self.phone_up,
            self.phone_down,
            self.phone_left,
            self.phone_right,
            self.phone_accept,
            self.phone_back,
            self.menu_select,
            self.menu_back,
            self.menu_x,
            self.menu_y,
            self.menu_tab_left,
            self.menu_tab_right,
            self.menu_lstick,
            self.menu_rstick,
            self.character_wheel,
            // Fixed auxiliary keys (bicycle bell & LeftHanded parachute brakes).
            if self.layout == Layout::LeftHanded {
                Bind::RAlt
            } else {
                Bind::B
            },
            if self.layout == Layout::LeftHanded {
                Bind::Numpad4
            } else {
                Bind::None
            },
            if self.layout == Layout::LeftHanded {
                Bind::Numpad6
            } else {
                Bind::None
            },
        ]
    }
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self::for_layout(Layout::Default)
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HandWeapon {
    Unarmed,
    Melee,
    Firearm,
    Unknown,
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn weapon_group(id: u32, group: u32) -> HandWeapon {
    if matches!(id, 0 | UNARMED) || group == GROUP_UNARMED {
        HandWeapon::Unarmed
    } else if group == GROUP_MELEE {
        HandWeapon::Melee
    } else if group != 0 {
        HandWeapon::Firearm
    } else {
        HandWeapon::Unknown
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlayContext {
    Menu,
    OnFoot { armed: bool, scoped: bool },
    Vehicle { is_driver: bool, vehicle_kind: u8 },
}

/// What the game is currently asking for, read from its own HUD prompt list each tick.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PromptState {
    /// The phone is up (its `INPUT_CELLPHONE_CANCEL` "Exit" prompt is on screen).
    pub phone_open: bool,
    /// The phone is up by the game's own state, prompt or not (its passcode screen shows none).
    pub phone_up: bool,
    /// A weapon pickup prompt (`INPUT_PICKUP`, Xbox LB) is on screen.
    pub pickup_weapon: bool,
    /// A body / carriable pickup prompt (`INPUT_PICKUP_CARRIABLE*`, Xbox Y) is on screen.
    pub pickup_body: bool,
}

#[allow(dead_code)]
impl PromptState {
    fn encode(self) -> u8 {
        u8::from(self.phone_open)
            | (u8::from(self.pickup_weapon) << 1)
            | (u8::from(self.pickup_body) << 2)
            | (u8::from(self.phone_up) << 3)
    }

    fn decode(v: u8) -> Self {
        Self {
            phone_open: v & 1 != 0,
            pickup_weapon: v & 2 != 0,
            pickup_body: v & 4 != 0,
            phone_up: v & 8 != 0,
        }
    }

    /// Whether the phone is up by either signal: its exit prompt or the game's phone state.
    pub(crate) fn phone(self) -> bool {
        self.phone_open || self.phone_up
    }

    /// Folds one on-screen prompt action (by action id) into the state.
    pub(crate) fn note_action(&mut self, action_id: usize) {
        match action_id {
            ID_CELLPHONE_CANCEL => self.phone_open = true,
            ID_PICKUP => self.pickup_weapon = true,
            ID_PICKUP_CARRIABLE | ID_PICKUP_CARRIABLE2 | ID_PICKUP_CARRIABLE_FROM_PARENT => {
                self.pickup_body = true
            }
            _ => {}
        }
    }
}

/// Snapshot of physical keyboard + mouse inputs for one tick (supports any Win32 VK + wheel).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default)]
struct InputState {
    vk_bits: [u64; 4],
    wheel: i32,
}

#[allow(dead_code)]
impl InputState {
    #[inline]
    fn set_vk(&mut self, vk: u8) {
        self.vk_bits[(vk >> 6) as usize] |= 1u64 << (vk & 63);
    }

    #[inline]
    fn vk_down(&self, vk: u8) -> bool {
        (self.vk_bits[(vk >> 6) as usize] & (1u64 << (vk & 63))) != 0
    }

    fn press(&mut self, bind: Bind) -> &mut Self {
        match bind {
            Bind::None => {}
            Bind::WheelUp => self.wheel = 1,
            Bind::WheelDown => self.wheel = -1,
            _ => {
                if let Some(&vk) = bind.vks().first() {
                    self.set_vk(vk);
                }
            }
        }
        self
    }

    #[cfg(test)]
    fn from_binds(binds: &[Bind]) -> Self {
        let mut s = Self::default();
        for &b in binds {
            s.press(b);
        }
        s
    }

    #[inline]
    fn is_down(&self, bind: Bind) -> bool {
        match bind {
            Bind::None => false,
            Bind::WheelUp => self.wheel > 0,
            Bind::WheelDown => self.wheel < 0,
            Bind::Shift => self.vk_down(0xA0) || self.vk_down(0xA1),
            Bind::Ctrl => self.vk_down(0xA2) || self.vk_down(0xA3),
            Bind::Alt => self.vk_down(0xA4) || self.vk_down(0xA5),
            _ => match bind.vks() {
                [vk] => self.vk_down(*vk),
                _ => false,
            },
        }
    }

    /// Drops every key in `mask` (keys held for another mod's hotkey chord, see
    /// `viper::input::chord_held_mask`), so holding Ctrl for `Ctrl+F9` doesn't also dive.
    #[inline]
    fn without(mut self, mask: [u64; 4]) -> Self {
        for (w, m) in self.vk_bits.iter_mut().zip(mask) {
            *w &= !m;
        }
        self
    }

    #[inline]
    fn any_pressed(&self) -> bool {
        self.vk_bits != [0; 4] || self.wheel != 0
    }
}

// GameInput gamepad button bits (matching `victory_hle::modules::gameinput`).
const PAD_MENU: u32 = 0x1;
const PAD_VIEW: u32 = 0x2;
const PAD_A: u32 = 0x4;
const PAD_B: u32 = 0x8;
const PAD_X: u32 = 0x10;
const PAD_Y: u32 = 0x20;
const PAD_UP: u32 = 0x40;
const PAD_DOWN: u32 = 0x80;
const PAD_LEFT: u32 = 0x100;
const PAD_RIGHT: u32 = 0x200;
const PAD_LB: u32 = 0x400;
const PAD_RB: u32 = 0x800;
const PAD_LS: u32 = 0x1000;
const PAD_RS: u32 = 0x2000;

/// Output of one tick's K&M evaluation.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default)]
struct TickPlan {
    /// Bitmask of `SemAction`s active this tick.
    actions: u64,
    /// Context-aware GameInput pad button bits.
    pad_buttons: u32,
    /// Left stick X (-1..1) to merge in gameplay (walk strafe or vehicle steer).
    stick_x: f32,
    /// Left stick Y (-1..1, +1 forward) to merge on foot (`None` in vehicle so W/S doesn't pitch).
    stick_y: Option<f32>,
    /// Right trigger (RT) override: `veh_accel` in vehicles, `shoot` when armed on foot.
    right_trigger: bool,
    /// Left trigger (LT) override: `veh_brake` in vehicles, `aim` on foot.
    left_trigger: bool,
}

/// What an Xbox prompt icon stands for on the pad, for [`bind_for_pad`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadSource {
    /// GameInput button bits (`PAD_*`).
    Button(u32),
    LeftTrigger,
    RightTrigger,
}

impl PadSource {
    pub const A: Self = Self::Button(PAD_A);
    pub const B: Self = Self::Button(PAD_B);
    pub const X: Self = Self::Button(PAD_X);
    pub const Y: Self = Self::Button(PAD_Y);
    pub const LB: Self = Self::Button(PAD_LB);
    pub const RB: Self = Self::Button(PAD_RB);
    pub const LS: Self = Self::Button(PAD_LS);
    pub const RS: Self = Self::Button(PAD_RS);
    pub const UP: Self = Self::Button(PAD_UP);
    pub const DOWN: Self = Self::Button(PAD_DOWN);
    pub const LEFT: Self = Self::Button(PAD_LEFT);
    pub const RIGHT: Self = Self::Button(PAD_RIGHT);
}

/// Whether pressing `bind` alone makes the input layer produce `src` in `ctx`: [`evaluate_with`]
/// run backwards, so a prompt can only name a key that really does what the prompt says.
pub fn bind_produces(b: &KeyBindings, ctx: PlayContext, prompts: PromptState, bind: Bind, src: PadSource) -> bool {
    if bind == Bind::None {
        return false;
    }
    let mut raw = InputState::default();
    raw.press(bind);
    let plan = evaluate_with(b, ctx, prompts, raw);
    match src {
        PadSource::Button(bits) => plan.pad_buttons & bits != 0,
        PadSource::LeftTrigger => plan.left_trigger,
        PadSource::RightTrigger => plan.right_trigger,
    }
}

/// Stick deflection (of 32767) past which a physical controller's stick counts as used. Above
/// XInput's own dead zones (7849 left, 8689 right), so a resting or drifting stick never counts.
pub const PAD_STICK_ACTIVE: i16 = 12_000;
/// Trigger pull (of 255) past which a physical controller's trigger counts as used.
pub const PAD_TRIGGER_ACTIVE: u8 = 64;

/// Whether an XInput controller report shows the player using the pad: any button down, a trigger
/// pulled or a stick pushed. This is the physical controller, which keyboard input can't drive, so
/// it may switch prompts to Xbox glyphs on any screen, including the pause menu and Photo Studio,
/// where only buttons and the D-pad are used.
pub fn xinput_shows_pad(pad: &viper::host::XInputGamepad) -> bool {
    let stick = |v: i16| v.unsigned_abs() > PAD_STICK_ACTIVE as u16;
    pad.buttons != 0
        || pad.left_trigger > PAD_TRIGGER_ACTIVE
        || pad.right_trigger > PAD_TRIGGER_ACTIVE
        || stick(pad.thumb_lx)
        || stick(pad.thumb_ly)
        || stick(pad.thumb_rx)
        || stick(pad.thumb_ry)
}

/// Whether the game's left stick input outside gameplay (menus) comes from a controller: pushed
/// past 0.25 while no key that VIctory's keyboard fallback turns into stick input (WASD, arrows) is
/// down.
pub fn menu_stick_shows_pad(x: f32, y: f32, fallback_keys_down: bool) -> bool {
    let push = |v: f32| v > 0.25 || v < -0.25;
    !fallback_keys_down && (push(x) || push(y))
}

/// Whether pressing `bind` alone drives some pad button or trigger in `ctx`, but not `src`: then a
/// prompt for `src` naming that key would be wrong. Keys that act only through semantic actions
/// (unarmed attack, block) don't contradict anything.
pub fn bind_contradicts(b: &KeyBindings, ctx: PlayContext, prompts: PromptState, bind: Bind, src: PadSource) -> bool {
    let mut raw = InputState::default();
    raw.press(bind);
    let plan = evaluate_with(b, ctx, prompts, raw);
    let drives = plan.pad_buttons != 0 || plan.left_trigger || plan.right_trigger;
    drives && !bind_produces(b, ctx, prompts, bind, src)
}

/// A bound key that produces `src` in `ctx` (see [`bind_produces`]). Later bindings in
/// [`KeyBindings::all_binds`] win: they are the dedicated ones (menu, phone) where the earlier
/// ones (movement) also drive the same button.
pub fn bind_for_pad(b: &KeyBindings, ctx: PlayContext, prompts: PromptState, src: PadSource) -> Option<Bind> {
    b.all_binds().into_iter().rev().find(|&bind| bind_produces(b, ctx, prompts, bind, src))
}

#[allow(dead_code)]
fn evaluate(b: &KeyBindings, ctx: PlayContext, raw: InputState) -> TickPlan {
    evaluate_with(b, ctx, PromptState::default(), raw)
}

/// As [`evaluate`], also given what the game's HUD prompts currently ask for:
/// * phone up: the pause key and the aim key close it (Xbox B) instead of pausing / aiming;
/// * weapon pickup prompt: the interact key picks up (Xbox LB) instead of interacting;
/// * body pickup prompt: the phone key picks up (Xbox Y) instead of opening the phone.
fn evaluate_with(b: &KeyBindings, ctx: PlayContext, prompts: PromptState, raw: InputState) -> TickPlan {
    use SemAction::*;
    let mut actions = 0u64;
    let mut set = |a: SemAction| actions |= a.bit();
    let down = |bind: Bind| raw.is_down(bind);

    let mv_fwd = down(b.move_forward);
    let mv_back = down(b.move_back);
    let mv_left = down(b.move_left);
    let mv_right = down(b.move_right);
    let move_x = f32::from(u8::from(mv_right)) - f32::from(u8::from(mv_left));
    let move_y = f32::from(u8::from(mv_fwd)) - f32::from(u8::from(mv_back));

    match ctx {
        PlayContext::Menu => {
            let mut pad_buttons = 0u32;
            if down(b.menu_select) || down(b.jump) {
                set(FrontendAccept);
                pad_buttons |= PAD_A;
            }
            if down(b.menu_back) {
                set(FrontendCancel);
                pad_buttons |= PAD_B;
            }
            if down(b.pause) {
                set(FrontendCancel);
                pad_buttons |= PAD_MENU;
            }
            // Drive directional navigation purely through GameInput D-pad bits (`WRITE_BUTTON`);
            // RAGE9's `CControl` translates `PAD_UP/DOWN/LEFT/RIGHT` into `INPUT_FRONTEND_*` and
            // `INPUT_GAME_MENU_*` natively — also injecting them via `ACTION_ROW_READ` causes
            // double-stepping in pause/settings/phone menus.
            if down(b.phone_up) || mv_fwd {
                pad_buttons |= PAD_UP;
            }
            if down(b.phone_down) || mv_back {
                pad_buttons |= PAD_DOWN;
            }
            if down(b.phone_left) || mv_left {
                pad_buttons |= PAD_LEFT;
            }
            if down(b.phone_right) || mv_right {
                pad_buttons |= PAD_RIGHT;
            }
            if down(b.map) {
                set(Map);
                pad_buttons |= PAD_VIEW;
            }
            // Front-end footer buttons (photo studio, add marker, account picker), tabs, sticks.
            if down(b.menu_x) {
                pad_buttons |= PAD_X;
            }
            if down(b.menu_y) {
                pad_buttons |= PAD_Y;
            }
            if down(b.menu_tab_left) {
                pad_buttons |= PAD_LB;
            }
            if down(b.menu_tab_right) {
                pad_buttons |= PAD_RB;
            }
            if down(b.menu_lstick) {
                pad_buttons |= PAD_LS;
            }
            if down(b.menu_rstick) {
                pad_buttons |= PAD_RS;
            }
            TickPlan {
                actions,
                pad_buttons,
                ..Default::default()
            }
        }
        PlayContext::OnFoot { armed, scoped } => {
            let mut pad_buttons = 0u32;
            let phone_open = prompts.phone();
            // While the phone is up, Esc and the aim key close it (Xbox B).
            let phone_close = phone_open && (down(b.pause) || down(b.aim));
            if phone_close {
                pad_buttons |= PAD_B;
            } else if down(b.pause) {
                pad_buttons |= PAD_MENU;
            }
            if down(b.map) || down(b.camera_switch) {
                pad_buttons |= PAD_VIEW;
            }
            // Body pickup prompt (Xbox Y): the phone key picks up instead of opening the phone.
            let pickup_body = !phone_open && prompts.pickup_body;
            if down(b.phone_open) {
                if pickup_body {
                    pad_buttons |= PAD_Y;
                    set(Pickup);
                } else {
                    pad_buttons |= PAD_UP;
                }
            }
            if down(b.veh_radio_next) || down(b.veh_radio_prev) {
                set(RadioWheel);
            }
            if down(b.character_wheel) {
                pad_buttons |= PAD_DOWN;
            }
            if down(b.special) {
                pad_buttons |= PAD_LEFT;
            }

            // Phone controls (phone stays in gameplay context).
            if down(b.phone_up) {
                pad_buttons |= PAD_UP;
            }
            if down(b.phone_down) {
                pad_buttons |= PAD_DOWN;
            }
            if down(b.phone_left) {
                pad_buttons |= PAD_LEFT;
            }
            if down(b.phone_right) {
                pad_buttons |= PAD_RIGHT;
            }
            // Phone accept / back (Enter / Backspace by default) only while the phone is up:
            // otherwise Xbox A and B are jump / handbrake and crouch, and Enter would jump.
            if phone_open && down(b.phone_accept) {
                pad_buttons |= PAD_A;
            }
            if phone_open && down(b.phone_back) {
                pad_buttons |= PAD_B;
            }

            // Shoot / Aim / Melee: distinct semantics for armed vs unarmed/melee!
            let mut right_trigger = false;
            let mut left_trigger = false;
            // The aim key only closes the phone while it is up: no aim, break-free or block.
            let aim_down = !phone_open && down(b.aim);
            if aim_down {
                left_trigger = true;
                if !armed {
                    pad_buttons |= PAD_X; // Break free from tackle / grapple (Xbox X)
                }
            }
            if !armed && down(b.melee_block) && !(phone_open && b.melee_block == b.aim) {
                set(MeleeBlock);
            }
            if down(b.shoot) {
                if armed {
                    right_trigger = true;
                } else if b.layout != Layout::Classic {
                    set(MeleeAttack);
                }
            }
            if down(b.look_behind) {
                pad_buttons |= PAD_RS;
            }
            if down(b.sniper_zoom_in) {
                if scoped {
                    set(SniperZoomIn);
                } else {
                    set(SelectNextWeapon);
                }
            } else if down(b.sniper_zoom_out) {
                if scoped {
                    set(SniperZoomOut);
                } else {
                    set(SelectPrevWeapon);
                }
            }

            // On-foot / Aiming / Melee / Swimming / Parachute keys.
            if down(b.jump) {
                pad_buttons |= PAD_A;
            }
            if down(b.sprint) {
                set(Sprint);
            }
            let crouch_down = down(b.crouch);
            if crouch_down {
                pad_buttons |= PAD_B;
            }
            if down(b.dive) && !crouch_down {
                set(Dive);
            }
            let shared_reload_melee = b.reload != Bind::None && b.reload == b.melee_attack;
            if down(b.reload) && (!shared_reload_melee || armed) {
                pad_buttons |= PAD_X;
            }
            if down(b.melee_attack) && (!shared_reload_melee || !armed) {
                set(MeleeAttack);
            }
            if down(b.cover) {
                pad_buttons |= PAD_RB;
            }
            if down(b.weapon_wheel) {
                pad_buttons |= PAD_LB;
            }
            if down(b.interact) {
                // Weapon pickup prompt (Xbox LB): the interact key picks up instead.
                if !phone_open && prompts.pickup_weapon {
                    pad_buttons |= PAD_LB;
                    set(Pickup);
                } else {
                    pad_buttons |= PAD_RIGHT;
                }
            }
            if down(b.switch_shoulder) && aim_down {
                set(SwitchShoulder);
            }

            // Enter vehicle: Quick weapon swap while aiming; otherwise Enter / Pickup / Grapple / Parachute detach.
            let grapple_down = if b.layout == Layout::LeftHanded {
                down(b.melee_attack)
            } else {
                down(b.enter_vehicle)
            };
            if down(b.enter_vehicle) {
                if aim_down && armed {
                    set(QuickSwapWeapon);
                } else {
                    pad_buttons |= PAD_Y;
                }
            }
            if grapple_down && !armed {
                set(MeleeGrapple);
            }

            // Parachute left/right brakes (only needed in LeftHanded where Num4/Num6 != RB/Right).
            if b.layout == Layout::LeftHanded {
                if down(Bind::Numpad4) {
                    set(ParachuteBrakeLeft);
                }
                if down(Bind::Numpad6) {
                    set(ParachuteBrakeRight);
                }
            }

            TickPlan {
                actions,
                pad_buttons,
                stick_x: move_x,
                stick_y: Some(move_y),
                right_trigger,
                left_trigger,
            }
        }
        PlayContext::Vehicle { is_driver, .. } => {
            let mut pad_buttons = 0u32;
            let phone_open = prompts.phone();
            // While the phone is up, Esc and the aim key close it (Xbox B).
            if phone_open && (down(b.pause) || down(b.veh_aim)) {
                pad_buttons |= PAD_B;
            } else if down(b.pause) {
                pad_buttons |= PAD_MENU;
            }
            if down(b.map) || down(b.camera_switch) {
                pad_buttons |= PAD_VIEW;
            }
            if down(b.phone_open) {
                pad_buttons |= PAD_UP;
            }
            if down(b.veh_radio_next) || down(b.veh_radio_prev) {
                set(RadioWheel);
            }
            if down(b.character_wheel) {
                pad_buttons |= PAD_DOWN;
            }
            if down(b.special) {
                pad_buttons |= PAD_LEFT;
            }

            // Phone controls while in a vehicle too.
            if down(b.phone_up) {
                pad_buttons |= PAD_UP;
            }
            if down(b.phone_down) {
                pad_buttons |= PAD_DOWN;
            }
            if down(b.phone_left) {
                pad_buttons |= PAD_LEFT;
            }
            if down(b.phone_right) {
                pad_buttons |= PAD_RIGHT;
            }
            // Phone accept / back (Enter / Backspace by default) only while the phone is up:
            // otherwise Xbox A and B are jump / handbrake and crouch, and Enter would jump.
            if phone_open && down(b.phone_accept) {
                pad_buttons |= PAD_A;
            }
            if phone_open && down(b.phone_back) {
                pad_buttons |= PAD_B;
            }

            // Vehicle throttle/brake and steering.
            let v_fwd = down(b.veh_accel);
            let v_back = down(b.veh_brake);
            let veh_brake = is_driver && v_back;
            let veh_accel = is_driver && v_fwd && !v_back;
            let steer_x = f32::from(u8::from(down(b.veh_steer_right)))
                - f32::from(u8::from(down(b.veh_steer_left)));

            // Shoot & aim in vehicle: RB fires, LB aims — NEVER drives forward!
            if down(b.veh_shoot) {
                pad_buttons |= PAD_RB;
            }
            if down(b.veh_aim) && !phone_open {
                pad_buttons |= PAD_LB;
                if b.layout == Layout::Classic {
                    set(VehPushbikeFrontBrake);
                }
            }

            if down(b.veh_handbrake) {
                pad_buttons |= PAD_A;
            }
            if down(b.enter_vehicle) {
                pad_buttons |= PAD_Y;
            }
            if down(b.veh_weapon_cycle) {
                pad_buttons |= PAD_X;
            }
            if down(b.veh_melee) || down(b.veh_cinematic) {
                pad_buttons |= PAD_B;
            }
            if down(b.sprint) {
                set(VehPushbikeSprint);
            }

            let bell_down = if b.layout == Layout::LeftHanded {
                down(Bind::RAlt)
            } else {
                down(Bind::B)
            };
            if down(b.veh_horn) || bell_down {
                pad_buttons |= PAD_LS;
            }
            if down(b.veh_look_behind) || down(b.look_behind) {
                pad_buttons |= PAD_RS;
            }
            if down(b.veh_headlights) {
                pad_buttons |= PAD_RIGHT;
            }
            if down(b.veh_indicator_left) {
                set(VehIndicatorLeft);
            }
            if down(b.veh_indicator_right) {
                set(VehIndicatorRight);
            }

            TickPlan {
                actions,
                pad_buttons,
                stick_x: if is_driver { steer_x } else { 0.0 },
                stick_y: None,
                right_trigger: veh_accel,
                left_trigger: veh_brake,
            }
        }
    }
}

#[allow(dead_code)]
fn with_injected_row(mut row: ActionRow, cur: bool, prev: bool) -> ActionRow {
    if cur {
        row[1] = 1.0_f32.to_bits();
    }
    if prev {
        row[3] = 1.0_f32.to_bits();
    }
    row
}

// --- Shared state (also readable by kbm_prompts) ------------------------------------------------

struct SyncBindings(UnsafeCell<KeyBindings>);
unsafe impl Sync for SyncBindings {}

static ACTIVE_BINDINGS: SyncBindings = SyncBindings(UnsafeCell::new(KeyBindings::for_layout(Layout::Default)));
static BINDINGS_LOCK: AtomicBool = AtomicBool::new(false);
static BINDINGS_READY: AtomicBool = AtomicBool::new(false);
static RUNTIME_ENABLED: AtomicBool = AtomicBool::new(true);
static LAYOUT: AtomicU8 = AtomicU8::new(1);
static TRACE: AtomicBool = AtomicBool::new(false);
static KBM_ACTIVE: AtomicBool = AtomicBool::new(false);
static CURRENT_CTX: AtomicU8 = AtomicU8::new(0);
static CURRENT_PROMPTS: AtomicU8 = AtomicU8::new(0);

#[allow(dead_code)]
pub(crate) fn set_active_bindings(bindings: KeyBindings) {
    while BINDINGS_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: guarded by `BINDINGS_LOCK`.
    unsafe {
        *ACTIVE_BINDINGS.0.get() = bindings;
    }
    LAYOUT.store(bindings.layout.encode(), Ordering::Relaxed);
    BINDINGS_READY.store(true, Ordering::Release);
    BINDINGS_LOCK.store(false, Ordering::Release);
}

#[allow(dead_code)]
pub(crate) fn set_runtime_enabled(on: bool) {
    RUNTIME_ENABLED.store(on, Ordering::Release);
}

#[allow(dead_code)]
pub(crate) fn set_trace(on: bool) {
    TRACE.store(on, Ordering::Release);
}

#[allow(dead_code)]
pub(crate) fn active_bindings() -> KeyBindings {
    if BINDINGS_READY.load(Ordering::Acquire) {
        while BINDINGS_LOCK.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: guarded by `BINDINGS_LOCK`.
        let b = unsafe { *ACTIVE_BINDINGS.0.get() };
        BINDINGS_LOCK.store(false, Ordering::Release);
        b
    } else {
        KeyBindings::for_layout(Layout::decode(LAYOUT.load(Ordering::Relaxed)))
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn encode_ctx(ctx: PlayContext) -> u8 {
    match ctx {
        PlayContext::Menu => 0,
        PlayContext::OnFoot { armed: false, .. } => 1,
        PlayContext::OnFoot {
            armed: true,
            scoped: false,
        } => 2,
        PlayContext::OnFoot {
            armed: true,
            scoped: true,
        } => 3,
        PlayContext::Vehicle {
            is_driver: false, ..
        } => 4,
        PlayContext::Vehicle {
            is_driver: true, ..
        } => 5,
    }
}

fn decode_ctx(v: u8) -> PlayContext {
    match v {
        1 => PlayContext::OnFoot {
            armed: false,
            scoped: false,
        },
        2 => PlayContext::OnFoot {
            armed: true,
            scoped: false,
        },
        3 => PlayContext::OnFoot {
            armed: true,
            scoped: true,
        },
        4 => PlayContext::Vehicle {
            is_driver: false,
            vehicle_kind: 0,
        },
        5 => PlayContext::Vehicle {
            is_driver: true,
            vehicle_kind: 0,
        },
        _ => PlayContext::Menu,
    }
}

#[allow(dead_code)]
pub(crate) fn is_kbm_active() -> bool {
    KBM_ACTIVE.load(Ordering::Relaxed)
}

#[allow(dead_code)]
pub(crate) fn active_layout() -> Layout {
    Layout::decode(LAYOUT.load(Ordering::Relaxed))
}

#[allow(dead_code)]
pub(crate) fn current_context() -> PlayContext {
    decode_ctx(CURRENT_CTX.load(Ordering::Relaxed))
}

/// What the game's HUD prompts asked for on the last input tick (phone up, pickup prompts).
#[allow(dead_code)]
pub(crate) fn current_prompts() -> PromptState {
    PromptState::decode(CURRENT_PROMPTS.load(Ordering::Relaxed))
}

#[allow(dead_code)]
pub(crate) fn trace_enabled() -> bool {
    TRACE.load(Ordering::Relaxed)
}

// --- Windows x86_64 runtime hooks ---------------------------------------------------------------

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(crate) mod runtime {
    use super::*;
    use viper::hooks::{CallSite, HookStatus, TailJumpSite, redirect_with_tail_jumps};
    use viper::host::{self, GWLP_WNDPROC, Hwnd, WM_MOUSEWHEEL};

    struct SyncActionIds(UnsafeCell<[Option<usize>; ACTION_COUNT]>);
    unsafe impl Sync for SyncActionIds {}

    static IMAGE_BASE: AtomicUsize = AtomicUsize::new(0);
    static DEVICE_OWNER: AtomicUsize = AtomicUsize::new(0);
    static ACTION_IDS_READY: AtomicBool = AtomicBool::new(false);
    static ACTION_IDS: SyncActionIds = SyncActionIds(UnsafeCell::new([None; ACTION_COUNT]));

    /// Current and previous tick bitmasks of active `SemAction`s.
    static CUR_MASK: AtomicU64 = AtomicU64::new(0);
    static PREV_MASK: AtomicU64 = AtomicU64::new(0);
    /// Cached live `action + 0xD0` state pointers for each `SemAction` (0 when inactive).
    static STATE_PTRS: [AtomicUsize; ACTION_COUNT] = [const { AtomicUsize::new(0) }; ACTION_COUNT];
    /// Compact flags packed for `write_left_trigger` / `write_right_trigger` / `write_left_stick`.
    /// bit 0: veh_accel, bit 1: veh_brake, bit 2: has_stick_y, bit 3: in_gameplay.
    static TICK_FLAGS: AtomicU32 = AtomicU32::new(0);
    static TICK_PAD_BUTTONS: AtomicU32 = AtomicU32::new(0);
    /// Button writes since the last K&M tick. The tick does not run on every screen (e.g. the
    /// title / profile screen), and then the keyboard fallback's buttons must pass through, or
    /// Enter could never press A there.
    static WRITES_SINCE_TICK: AtomicU32 = AtomicU32::new(0);
    const STALE_WRITES: u32 = 16 * 30;
    static TICK_STICK_X: AtomicU32 = AtomicU32::new(0);
    static TICK_STICK_Y: AtomicU32 = AtomicU32::new(0);

    // Chained WndProc to capture WM_MOUSEWHEEL detents.
    static WHEEL_ACCUM: AtomicI32 = AtomicI32::new(0);
    static HOOKED_HWND: AtomicIsize = AtomicIsize::new(0);
    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    // Lock-free ring of ActionRows for `select_row_for_state` (no_std replacement for thread_local!).
    const ROW_RING_SLOTS: usize = 64;
    struct SyncRow(UnsafeCell<ActionRow>);
    unsafe impl Sync for SyncRow {}
    static ROW_RING: [SyncRow; ROW_RING_SLOTS] =
        [const { SyncRow(UnsafeCell::new([0; 12])) }; ROW_RING_SLOTS];
    static ROW_NEXT: AtomicUsize = AtomicUsize::new(0);

    #[inline]
    fn fabs(x: f32) -> f32 {
        f32::from_bits(x.to_bits() & 0x7FFF_FFFF)
    }

    #[inline]
    fn further(a: f32, b: f32) -> f32 {
        if fabs(b) > fabs(a) {
            b
        } else {
            a
        }
    }

    #[inline]
    fn digital_trigger(raw: f32, pressed: bool) -> f32 {
        if pressed {
            1.0
        } else {
            raw
        }
    }

    #[inline]
    /// Switches prompts to controller glyphs; logs why when it changes.
    fn note_pad_active(why: &str) {
        if KBM_ACTIVE.swap(false, Ordering::Relaxed) {
            viper::log!("kbm glyphs -> controller ({why})");
        }
    }

    fn note_kbm_active() {
        if !KBM_ACTIVE.load(Ordering::Relaxed) {
            viper::log!("kbm glyphs -> keyboard");
        }
        KBM_ACTIVE.store(true, Ordering::Relaxed);
    }

    /// XInput slots seen connected (bit per user index), the last packet number of each, and when
    /// the disconnected slots were last probed (`XInputGetState` on an empty slot is slow, so those
    /// are probed every `XINPUT_RESCAN_MS` only).
    static XINPUT_CONNECTED: AtomicU32 = AtomicU32::new(0);
    static XINPUT_PACKETS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    static XINPUT_SCANNED_MS: AtomicU64 = AtomicU64::new(0);
    const XINPUT_RESCAN_MS: u64 = 2000;

    /// Switches prompts to Xbox glyphs when a physical XInput controller reports new input. The
    /// game-side button writes can't tell a pad's A from VIctory's keyboard fallback pressing it, and
    /// the pause menu and Photo Studio are driven by buttons and the D-pad only, so without this the
    /// keycaps stayed there for a controller player.
    fn poll_xinput_activity() {
        let now = viper::__private::rt::sys::now_ms();
        let rescan = now.saturating_sub(XINPUT_SCANNED_MS.load(Ordering::Relaxed)) >= XINPUT_RESCAN_MS;
        if rescan {
            XINPUT_SCANNED_MS.store(now, Ordering::Relaxed);
        }
        let mut connected = XINPUT_CONNECTED.load(Ordering::Relaxed);
        for slot in 0..4u32 {
            let bit = 1u32 << slot;
            if connected & bit == 0 && !rescan {
                continue;
            }
            let Some(st) = host::xinput_get_state(slot) else {
                connected &= !bit;
                continue;
            };
            connected |= bit;
            let last = XINPUT_PACKETS[slot as usize].swap(st.packet_number, Ordering::Relaxed);
            if last != st.packet_number && crate::kbm::xinput_shows_pad(&st.gamepad) {
                note_pad_active("controller input");
            }
        }
        XINPUT_CONNECTED.store(connected, Ordering::Relaxed);
    }

    unsafe fn resolve_action_ids(base: usize) -> [Option<usize>; ACTION_COUNT] {
        let mut resolved = [None; ACTION_COUNT];
        for a in SemAction::all() {
            resolved[a as usize] = a.known_id();
        }

        let table = (base + ACTION_HASH_TABLE) as *const u8;
        let h_enter = viper::hash::joaat("INPUT_ENTER");
        let h_attack = viper::hash::joaat("INPUT_ATTACK");
        let h_aim = viper::hash::joaat("INPUT_AIM");
        let h_melee = viper::hash::joaat("INPUT_MELEE_ATTACK");
        let h_map = viper::hash::joaat("INPUT_MAP");

        let mut found_layout = None;
        'outer: for stride in [4usize, 8, 12, 16, 20, 24, 32, 40, 48] {
            for field_off in (0..stride).step_by(4) {
                let read_at = |id: usize| -> u32 {
                    table
                        .add(id * stride + field_off)
                        .cast::<u32>()
                        .read_unaligned()
                };
                if read_at(ID_ENTER) == h_enter
                    && read_at(ID_ATTACK) == h_attack
                    && read_at(ID_AIM) == h_aim
                    && read_at(ID_MELEE_ATTACK) == h_melee
                    && read_at(ID_MAP) == h_map
                {
                    found_layout = Some((stride, field_off));
                    break 'outer;
                }
            }
        }

        let Some((stride, field_off)) = found_layout else {
            viper::log!(
                "kbm            action hash table layout not matched; using verified baseline IDs only"
            );
            return resolved;
        };

        const MAX_SCAN: usize = 0x300;
        let mut table_hashes = Vec::with_capacity(MAX_SCAN);
        for id in 0..MAX_SCAN {
            let h = table
                .add(id * stride + field_off)
                .cast::<u32>()
                .read_unaligned();
            table_hashes.push(h);
        }

        let mut count = 0usize;
        for a in SemAction::all() {
            if resolved[a as usize].is_none() {
                'names: for name in a.names() {
                    let target = viper::hash::joaat(name);
                    if let Some(id) = table_hashes.iter().position(|&h| h == target) {
                        resolved[a as usize] = Some(id);
                        break 'names;
                    }
                }
            }
            if resolved[a as usize].is_some() {
                count += 1;
            } else if trace_enabled() {
                viper::log!("kbm trace      unresolved action {:?} ({:?})", a, a.names());
            }
        }
        viper::log!(
            "kbm            resolved {count}/{ACTION_COUNT} semantic CControl actions (table stride {stride}, off {field_off})"
        );
        resolved
    }

    unsafe extern "system" fn wheel_wndproc(
        hwnd: Hwnd,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if msg == WM_MOUSEWHEEL {
            let delta = ((wparam >> 16) as u16) as i16;
            if delta > 0 {
                WHEEL_ACCUM.fetch_add(1, Ordering::Relaxed);
                note_kbm_active();
            } else if delta < 0 {
                WHEEL_ACCUM.fetch_sub(1, Ordering::Relaxed);
                note_kbm_active();
            }
        }
        let prev = ORIG_WNDPROC.load(Ordering::Acquire);
        host::call_window_proc(prev, hwnd, msg, wparam, lparam)
    }

    fn ensure_wheel_hook(hwnd: Hwnd) {
        if hwnd.is_null() {
            return;
        }
        let h = hwnd as isize;
        if HOOKED_HWND.load(Ordering::Relaxed) == h {
            return;
        }
        if HOOKED_HWND
            .compare_exchange(0, h, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            // SAFETY: subclassing our own foreground window, chaining to its previous WNDPROC.
            unsafe {
                let prev = host::get_window_long_ptr(hwnd, GWLP_WNDPROC);
                if prev != 0 {
                    ORIG_WNDPROC.store(prev, Ordering::Release);
                    host::set_window_long_ptr(
                        hwnd,
                        GWLP_WNDPROC,
                        wheel_wndproc as *const () as usize as isize,
                    );
                } else {
                    HOOKED_HWND.store(0, Ordering::Release);
                }
            }
        }
    }

    // --- Test-only injected input (`test_input.rs`; off unless VIPER_KBM_TEST_INPUT=1) ---------
    static TEST_ON: AtomicBool = AtomicBool::new(false);
    static TEST_BLOCK: crate::test_input::Block = crate::test_input::Block::new();
    /// The last post taken, the keys it holds and until when (this mod's clock). Only the pad
    /// update thread touches these.
    static TEST_SEQ: AtomicU32 = AtomicU32::new(0);
    static TEST_KEYS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static TEST_UNTIL: AtomicU64 = AtomicU64::new(0);
    static TEST_INJECTED: AtomicBool = AtomicBool::new(false);

    /// Turns the injected-input hook on and publishes its block. Returns whether a driver can find it.
    pub(crate) fn enable_test_input() -> bool {
        TEST_SEQ.store(TEST_BLOCK.seq.load(Ordering::Acquire), Ordering::Relaxed);
        TEST_ON.store(true, Ordering::Release);
        crate::test_input::publish(&TEST_BLOCK)
    }

    /// The injected keys held now, and the wheel detents of a post taken this tick.
    fn test_injected() -> ([u64; 4], i32) {
        let now = viper::__private::rt::sys::now_ms();
        let mut wheel = 0;
        if let Some((seq, keys, hold, w)) = TEST_BLOCK.take(TEST_SEQ.load(Ordering::Relaxed)) {
            TEST_SEQ.store(seq, Ordering::Relaxed);
            for (slot, k) in TEST_KEYS.iter().zip(keys) {
                slot.store(k, Ordering::Relaxed);
            }
            TEST_UNTIL.store(now + u64::from(hold), Ordering::Relaxed);
            wheel = w;
        }
        if now >= TEST_UNTIL.load(Ordering::Relaxed) {
            return ([0; 4], wheel);
        }
        ([0, 1, 2, 3].map(|i| TEST_KEYS[i].load(Ordering::Relaxed)), wheel)
    }

    /// Reports one tick's decision to the test block (only with the hook on).
    fn test_report(ctx: PlayContext, raw: &InputState, plan: &TickPlan, focused: bool) {
        let b = &TEST_BLOCK;
        let kind = match ctx {
            PlayContext::Vehicle { vehicle_kind, .. } => u32::from(vehicle_kind),
            _ => 0,
        };
        b.ctx.store(u32::from(encode_ctx(ctx)) | (kind << 8), Ordering::Relaxed);
        b.actions.store(plan.actions, Ordering::Relaxed);
        b.pad_buttons.store(plan.pad_buttons, Ordering::Relaxed);
        use crate::test_input::*;
        let flags = if plan.right_trigger { F_RIGHT_TRIGGER } else { 0 }
            | if plan.left_trigger { F_LEFT_TRIGGER } else { 0 }
            | if plan.stick_y.is_some() { F_STICK_Y } else { 0 }
            | if ctx != PlayContext::Menu { F_GAMEPLAY } else { 0 }
            | if focused { F_FOCUSED } else { 0 }
            | if TEST_INJECTED.load(Ordering::Relaxed) { F_INJECTED } else { 0 };
        b.flags.store(flags, Ordering::Relaxed);
        b.stick_x.store(plan.stick_x.to_bits(), Ordering::Relaxed);
        b.stick_y.store(plan.stick_y.unwrap_or(0.0).to_bits(), Ordering::Relaxed);
        for (slot, k) in b.seen_keys.iter().zip(raw.vk_bits) {
            slot.store(k, Ordering::Relaxed);
        }
        b.ticks.fetch_add(1, Ordering::Release);
    }

    fn sample_inputs(bindings: &KeyBindings) -> Option<InputState> {
        let test = TEST_ON.load(Ordering::Relaxed);
        let focused = host::focused_window();
        if focused.is_none() && !test {
            return None;
        }
        let mut state = InputState::default();
        if let Some(hwnd) = focused {
            ensure_wheel_hook(hwnd);
            state.wheel = WHEEL_ACCUM.swap(0, Ordering::Relaxed);
            let mut polled = [0u64; 4];
            for bind in bindings.all_binds() {
                for &vk in bind.vks() {
                    let word = (vk >> 6) as usize;
                    let bit = 1u64 << (vk & 63);
                    if (polled[word] & bit) == 0 {
                        polled[word] |= bit;
                        if host::async_key_down(i32::from(vk)) {
                            state.set_vk(vk);
                        }
                    }
                }
            }
        }
        if test {
            // Test hook: the driver's keys go in as if they were down on the keyboard.
            let (keys, wheel) = test_injected();
            for (w, k) in state.vk_bits.iter_mut().zip(keys) {
                *w |= k;
            }
            state.wheel = state.wheel.saturating_add(wheel);
            TEST_INJECTED.store(keys != [0; 4] || wheel != 0, Ordering::Relaxed);
        }
        // Keys a mod's fired hotkey chord still holds are not game input (mods on older SDKs
        // never mark theirs, so the mask is then empty).
        Some(state.without(viper::input::chord_held_mask()))
    }

    unsafe fn active_action_state(base: usize, action_id: usize) -> Option<*const u8> {
        let pad = (base + PAD_ONE) as *const u8;
        let binding_offset = 0x2A50 + 4 * action_id;
        let (actions, scheme, index, binding_scheme) = (
            pad.add(0x308).cast::<*const u8>().read_unaligned(),
            pad.add(0x2A45).read(),
            pad.add(binding_offset).cast::<u16>().read_unaligned(),
            pad.add(binding_offset + 2).read(),
        );
        if actions.is_null() || index == 0 || binding_scheme == 0 {
            return None;
        }
        let resolve: unsafe extern "system" fn(*const u8, u8, u16, u8) -> *const u8 =
            core::mem::transmute(base + RESOLVE_ACTION);
        let action = resolve(actions, scheme, index, binding_scheme);
        (!action.is_null() && action.add(0x158).read() & 2 != 0).then(|| action.wrapping_add(0xD0))
    }

    unsafe fn scope_active(base: usize) -> bool {
        let index = (base + RENDER_SNAPSHOT_INDEX) as *const u32;
        let snapshots = (base + RENDER_SNAPSHOTS) as *const u8;
        let slot = index.read_volatile();
        if slot > 1 {
            return false;
        }
        let offset = slot as usize * SNAPSHOT_STRIDE + SIGHT_FLAGS;
        let flags = snapshots.add(offset).read_volatile();
        flags & 1 != 0 && index.read_volatile() == slot
    }

    unsafe fn ped_is_armed(base: usize, player: *const u8) -> bool {
        let get_weapons: unsafe extern "system" fn(u32) -> *const u8 =
            core::mem::transmute(base + PED_WEAPONS);
        let weapon_in_hand: unsafe extern "system" fn(*const u8, u32) -> *const u8 =
            core::mem::transmute(base + READ_HAND_WEAPON);
        let player_id = player.add(0x9C).cast::<u32>().read_unaligned();
        let weapons = get_weapons(player_id);
        if weapons.is_null() {
            return false;
        }
        let hands = weapons.add(0x1410);
        for slot in [0u32, 1u32] {
            let item = weapon_in_hand(hands, slot);
            if item.is_null() {
                continue;
            }
            let id = item.add(0x20).cast::<u32>().read_unaligned();
            let def = item.add(0x10).cast::<*const u8>().read_unaligned();
            let group = if def.is_null() {
                0
            } else {
                def.add(0x2C).cast::<u32>().read_unaligned()
            };
            if weapon_group(id, group) == HandWeapon::Firearm {
                return true;
            }
        }
        false
    }

    fn plausible_ptr(p: usize) -> bool {
        p >= 0x1_0000 && p < 0x7FFF_FFFF_0000 && p & 7 == 0
    }

    /// `(index, scheme)` the pad's binding table holds for `action_id` (the form HUD prompts store).
    unsafe fn binding_of(base: usize, action_id: usize) -> (u16, u8) {
        let p = (base + PAD_ONE + 0x2A50 + 4 * action_id) as *const u8;
        (p.cast::<u16>().read_unaligned(), p.add(2).read())
    }

    /// The action id whose binding is `(index, scheme)`, if any.
    pub(crate) unsafe fn action_id_for(base: usize, index: u16, scheme: u8) -> Option<usize> {
        if index == 0 || scheme == 0 {
            return None;
        }
        (0..ACTION_TABLE_LEN).find(|&id| binding_of(base, id) == (index, scheme))
    }

    /// `joaat("INPUT_...")` of `action_id`, from the game's static action-name table.
    pub(crate) unsafe fn action_name_hash(base: usize, action_id: usize) -> u32 {
        if action_id >= ACTION_TABLE_LEN {
            return 0;
        }
        ((base + ACTION_HASH_TABLE + 4 * action_id) as *const u32).read_unaligned()
    }

    /// Calls `f(entry)` for every HUD prompt entry the game is showing this frame.
    pub(crate) unsafe fn for_each_live_prompt(base: usize, mut f: impl FnMut(*mut u8)) {
        let hud = ((base + hud::PROMPT_HUD) as *const usize).read_volatile();
        if !plausible_ptr(hud) {
            return;
        }
        let count = ((hud + hud::LIST_COUNT) as *const u32).read_volatile();
        let data = ((hud + hud::LIST_DATA) as *const usize).read_volatile();
        if count == 0 || count > hud::MAX_ENTRIES || !plausible_ptr(data) {
            return;
        }
        for i in 0..count as usize {
            let e = (data + i * hud::ENTRY_SIZE) as *mut u8;
            let owner = e.add(hud::ENTRY_OWNER).cast::<i32>().read_volatile();
            let submitted = e.add(hud::ENTRY_SUBMITTED).read_volatile();
            if owner != -1 && submitted & 1 != 0 {
                f(e);
            }
        }
    }

    /// The `(index, scheme)` actions of one HUD prompt entry.
    pub(crate) unsafe fn prompt_actions(e: *const u8) -> impl Iterator<Item = (u16, u8)> {
        let n = e.add(hud::ENTRY_ACTION_COUNT).cast::<i32>().read_volatile().clamp(0, hud::MAX_ACTIONS);
        let list = e.add(hud::ENTRY_ACTIONS);
        (0..n as usize).map(move |i| {
            let a = list.add(4 * i);
            (a.cast::<u16>().read_unaligned(), a.add(2).read())
        })
    }

    /// Reads which of the actions we care about have a prompt on screen right now.
    unsafe fn read_prompt_state(base: usize) -> PromptState {
        let watched = [
            ID_CELLPHONE_CANCEL,
            ID_PICKUP,
            ID_PICKUP_CARRIABLE,
            ID_PICKUP_CARRIABLE2,
            ID_PICKUP_CARRIABLE_FROM_PARENT,
        ];
        let bindings = watched.map(|id| (id, binding_of(base, id)));
        let mut state = PromptState::default();
        let mut trace_sig = 0u64;
        for_each_live_prompt(base, |e| {
            for (index, scheme) in prompt_actions(e) {
                if index == 0 || scheme == 0 {
                    continue;
                }
                trace_sig = trace_sig.rotate_left(13) ^ (u64::from(index) << 8 | u64::from(scheme));
                for &(id, bound) in &bindings {
                    if bound == (index, scheme) {
                        state.note_action(id);
                    }
                }
            }
        });
        if trace_enabled() {
            static LAST: AtomicU64 = AtomicU64::new(0);
            if LAST.swap(trace_sig, Ordering::Relaxed) != trace_sig {
                let mut ids: Vec<(usize, u32)> = Vec::new();
                for_each_live_prompt(base, |e| {
                    for (index, scheme) in prompt_actions(e) {
                        if let Some(id) = action_id_for(base, index, scheme) {
                            ids.push((id, action_name_hash(base, id)));
                        }
                    }
                });
                viper::log!("kbm trace      hud prompts {state:?} actions(id, name hash)={ids:x?}");
            }
        }
        state
    }

    unsafe fn read_play_context(base: usize) -> PlayContext {
        let player = ((base + LOCAL_PLAYER) as *const *const u8).read();
        if player.is_null() {
            return PlayContext::Menu;
        }
        let gameplay_pad: unsafe extern "system" fn(*const u8, u8) -> *const u8 =
            core::mem::transmute(base + GAMEPLAY_PAD_OF_PED);
        if gameplay_pad(player, 1) as usize != base + PAD_ONE {
            return PlayContext::Menu;
        }
        let vehicle_of: unsafe extern "system" fn(u32) -> *const u8 =
            core::mem::transmute(base + VEHICLE_OF_PED);
        let player_id = player.add(0x9C).cast::<u32>().read_unaligned();
        let vehicle = vehicle_of(player_id);
        if !vehicle.is_null() {
            let driver_of: unsafe extern "system" fn(u32) -> *const u8 =
                core::mem::transmute(base + DRIVER_OF_VEHICLE);
            let veh_id = vehicle.add(0x9C).cast::<u32>().read_unaligned();
            let is_driver = driver_of(veh_id) == player;
            let vehicle_kind = vehicle.add(0xFA).read();
            return PlayContext::Vehicle {
                is_driver,
                vehicle_kind,
            };
        }
        let armed = ped_is_armed(base, player);
        let scoped = scope_active(base);
        PlayContext::OnFoot { armed, scoped }
    }

    unsafe extern "system" fn observe_pad_update(device: *mut u8, connected: u8) {
        let base = IMAGE_BASE.load(Ordering::Acquire);
        let native: unsafe extern "system" fn(*mut u8, u8) =
            core::mem::transmute(base + WRITE_PAD_CONNECTED as usize);
        native(device, connected);

        let id = device as usize;
        if connected == 0 {
            if DEVICE_OWNER
                .compare_exchange(id, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                PREV_MASK.store(0, Ordering::Relaxed);
                CUR_MASK.store(0, Ordering::Release);
                TICK_PAD_BUTTONS.store(0, Ordering::Release);
                TICK_FLAGS.store(0, Ordering::Relaxed);
            }
            return;
        }
        if DEVICE_OWNER
            .compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire)
            .is_err_and(|owner| owner != id)
        {
            return;
        }

        if !RUNTIME_ENABLED.load(Ordering::Acquire) || host::any_overlay_open() {
            PREV_MASK.store(0, Ordering::Relaxed);
            CUR_MASK.store(0, Ordering::Release);
            TICK_PAD_BUTTONS.store(0, Ordering::Release);
            TICK_FLAGS.store(0, Ordering::Relaxed);
            return;
        }

        let bindings = active_bindings();
        let Some(raw) = sample_inputs(&bindings) else {
            PREV_MASK.store(0, Ordering::Relaxed);
            CUR_MASK.store(0, Ordering::Release);
            TICK_PAD_BUTTONS.store(0, Ordering::Release);
            TICK_FLAGS.store(0, Ordering::Relaxed);
            return;
        };

        let ctx = read_play_context(base);
        CURRENT_CTX.store(encode_ctx(ctx), Ordering::Relaxed);
        let prompts = if ctx == PlayContext::Menu {
            PromptState::default()
        } else {
            read_prompt_state(base)
        };
        CURRENT_PROMPTS.store(prompts.encode(), Ordering::Relaxed);
        poll_xinput_activity();
        if raw.any_pressed() {
            note_kbm_active();
        }
        let plan = evaluate_with(&bindings, ctx, prompts, raw);
        if TEST_ON.load(Ordering::Relaxed) {
            test_report(ctx, &raw, &plan, host::focused_window().is_some());
        }

        if trace_enabled() {
            static LAST_SIG: AtomicU64 = AtomicU64::new(u64::MAX);
            let ctx_tag: u64 = match ctx {
                PlayContext::Menu => 1,
                PlayContext::OnFoot { armed, scoped } => {
                    2 | (u64::from(armed) << 2) | (u64::from(scoped) << 3)
                }
                PlayContext::Vehicle {
                    is_driver,
                    vehicle_kind,
                } => 3 | (u64::from(is_driver) << 2) | (u64::from(vehicle_kind) << 4),
            };
            let sig = plan.actions
                ^ (ctx_tag << 48)
                ^ (u64::from(plan.right_trigger) << 60)
                ^ (u64::from(plan.left_trigger) << 61)
                ^ (u64::from(plan.pad_buttons) << 32);
            if LAST_SIG.swap(sig, Ordering::Relaxed) != sig {
                let names: Vec<SemAction> = SemAction::all()
                    .into_iter()
                    .filter(|a| plan.actions & a.bit() != 0)
                    .collect();
                viper::log!(
                    "kbm trace      ctx={ctx:?} rt={} lt={} pad={:#x} stick=({:.1},{:?}) actions={names:?}",
                    plan.right_trigger,
                    plan.left_trigger,
                    plan.pad_buttons,
                    plan.stick_x,
                    plan.stick_y
                );
            }
        }

        let prev = CUR_MASK.load(Ordering::Relaxed);
        let any = plan.actions | prev;
        if ACTION_IDS_READY.load(Ordering::Acquire) {
            let ids = &*ACTION_IDS.0.get();
            for a in SemAction::all() {
                let idx = a as usize;
                if any & a.bit() != 0 {
                    let ptr = ids[idx]
                        .and_then(|aid| active_action_state(base, aid))
                        .map_or(0, |p| p as usize);
                    STATE_PTRS[idx].store(ptr, Ordering::Relaxed);
                } else {
                    STATE_PTRS[idx].store(0, Ordering::Relaxed);
                }
            }
        }
        PREV_MASK.store(prev, Ordering::Relaxed);
        CUR_MASK.store(plan.actions, Ordering::Release);

        let in_gameplay = ctx != PlayContext::Menu;
        let flags = u32::from(plan.right_trigger)
            | (u32::from(plan.left_trigger) << 1)
            | (u32::from(plan.stick_y.is_some()) << 2)
            | (u32::from(in_gameplay) << 3);
        TICK_PAD_BUTTONS.store(plan.pad_buttons, Ordering::Release);
        WRITES_SINCE_TICK.store(0, Ordering::Relaxed);
        TICK_STICK_X.store(plan.stick_x.to_bits(), Ordering::Relaxed);
        TICK_STICK_Y.store(plan.stick_y.unwrap_or(0.0).to_bits(), Ordering::Relaxed);
        TICK_FLAGS.store(flags, Ordering::Release);
    }

    /// Maps the title's `WRITE_BUTTON` index (`0x2..=0xF`) to `(GameInputGamepadButtons bit, VIctory fallback VK)`.
    #[inline]
    fn button_mapping(button_idx: u32) -> Option<(u32, i32)> {
        match button_idx {
            0x2 => Some((PAD_LB, b'Q' as i32)),
            0x3 => Some((PAD_RB, b'E' as i32)),
            0x4 => Some((PAD_Y, b'Y' as i32)),
            0x5 => Some((PAD_B, 0x08)),    // Backspace
            0x6 => Some((PAD_A, 0x0D)),    // Enter
            0x7 => Some((PAD_X, b'X' as i32)),
            0x8 => Some((PAD_VIEW, 0x09)), // Tab
            0x9 => Some((PAD_LS, b'F' as i32)),
            0xA => Some((PAD_RS, b'H' as i32)),
            0xB => Some((PAD_MENU, 0x1B)), // Esc
            0xC => Some((PAD_UP, 0x26)),
            0xD => Some((PAD_RIGHT, 0x27)),
            0xE => Some((PAD_DOWN, 0x28)),
            0xF => Some((PAD_LEFT, 0x25)),
            _ => None,
        }
    }

    unsafe extern "system" fn write_button(device: *mut u8, button_idx: u32, raw_pressed: u32) {
        let base = IMAGE_BASE.load(Ordering::Acquire);
        let stale = WRITES_SINCE_TICK.fetch_add(1, Ordering::Relaxed) >= STALE_WRITES;
        let pressed = if stale {
            raw_pressed
        } else if DEVICE_OWNER.load(Ordering::Relaxed) == device as usize {
            if let Some((pad_mask, fallback_vk)) = button_mapping(button_idx) {
                // A pressed button whose keyboard fallback key isn't down is a real controller's.
                // It passes through, but doesn't flip prompts to Xbox glyphs: VIctory's own keyboard
                // fallback presses these buttons too and hides those keys from `GetAsyncKeyState`,
                // so only analog sticks / triggers (which a keyboard can't drive) flip the glyphs.
                if raw_pressed != 0 && !host::async_key_down(fallback_vk) {
                    raw_pressed
                } else {
                    TICK_PAD_BUTTONS.load(Ordering::Acquire) & pad_mask
                }
            } else {
                raw_pressed
            }
        } else {
            raw_pressed
        };
        let write: unsafe extern "system" fn(*mut u8, u32, u32) =
            core::mem::transmute(base + WRITE_BUTTON as usize);
        write(device, button_idx, pressed);
    }

    unsafe extern "system" fn write_left_trigger(
        device: *mut u8,
        axis: u32,
        raw: f32,
        deadzone: f32,
        limit: f32,
    ) {
        let base = IMAGE_BASE.load(Ordering::Acquire);
        let flags = TICK_FLAGS.load(Ordering::Acquire);
        let brake = DEVICE_OWNER.load(Ordering::Relaxed) == device as usize && (flags & 2) != 0;
        if !brake && raw > 0.25 {
            note_pad_active("left trigger");
        }
        let write: unsafe extern "system" fn(*mut u8, u32, f32, f32, f32) =
            core::mem::transmute(base + WRITE_TRIGGER as usize);
        write(device, axis, digital_trigger(raw, brake), deadzone, limit);
    }

    unsafe extern "system" fn write_right_trigger(
        device: *mut u8,
        axis: u32,
        raw: f32,
        deadzone: f32,
        limit: f32,
    ) {
        let base = IMAGE_BASE.load(Ordering::Acquire);
        let flags = TICK_FLAGS.load(Ordering::Acquire);
        let accel = DEVICE_OWNER.load(Ordering::Relaxed) == device as usize && (flags & 1) != 0;
        if !accel && raw > 0.25 {
            note_pad_active("right trigger");
        }
        let write: unsafe extern "system" fn(*mut u8, u32, f32, f32, f32) =
            core::mem::transmute(base + WRITE_TRIGGER as usize);
        write(device, axis, digital_trigger(raw, accel), deadzone, limit);
    }

    unsafe extern "system" fn write_left_stick(device: *mut u8, x: f32, y: f32) {
        let base = IMAGE_BASE.load(Ordering::Acquire);
        let flags = TICK_FLAGS.load(Ordering::Acquire);
        let (nx, ny) = if DEVICE_OWNER.load(Ordering::Relaxed) == device as usize && (flags & 8) != 0
        {
            let kx = f32::from_bits(TICK_STICK_X.load(Ordering::Relaxed));
            let has_stick_y = (flags & 4) != 0;
            let ky = if has_stick_y {
                // The title inverts stick Y before calling WRITE_LEFT_STICK (forward = -1.0).
                -f32::from_bits(TICK_STICK_Y.load(Ordering::Relaxed))
            } else {
                0.0
            };
            // Suppress VIctory's fallback WASD stick when W/S/A/D is held on the keyboard.
            let wasd_x = host::async_key_down(b'A' as i32) || host::async_key_down(b'D' as i32);
            let wasd_y = host::async_key_down(b'W' as i32) || host::async_key_down(b'S' as i32);
            let pad_x = if wasd_x { 0.0 } else { x };
            let pad_y = if wasd_y { 0.0 } else { y };
            if kx == 0.0 && ky == 0.0 && (fabs(pad_x) > 0.25 || fabs(pad_y) > 0.25) {
                note_pad_active("left stick");
            }
            (further(pad_x, kx), further(pad_y, ky))
        } else {
            // Outside gameplay (pause menu, map, Photo Studio) the stick passes through untouched;
            // a push there with no WASD / arrow key down is a controller's.
            let fallback_keys_down = [b'W', b'A', b'S', b'D', 0x25, 0x26, 0x27, 0x28]
                .iter()
                .any(|&vk| host::async_key_down(i32::from(vk)));
            if crate::kbm::menu_stick_shows_pad(x, y, fallback_keys_down) {
                note_pad_active("left stick");
            }
            (x, y)
        };
        let write: unsafe extern "system" fn(*mut u8, f32, f32) =
            core::mem::transmute(base + WRITE_LEFT_STICK as usize);
        write(device, nx, ny);
    }

    /// Caller holds `action + 0xD0` (`state`) in nonvolatile `RDI`. Forward it in `R9`.
    #[unsafe(naked)]
    unsafe extern "system" fn select_row(_: u32, _: *const ActionRow, _: u32) -> *const ActionRow {
        core::arch::naked_asm!("mov r9, rdi", "jmp {}", sym select_row_for_state);
    }

    unsafe extern "system" fn select_row_for_state(
        count: u32,
        rows: *const ActionRow,
        index: u32,
        state: *const u8,
    ) -> *const ActionRow {
        let base = IMAGE_BASE.load(Ordering::Acquire);
        let native: unsafe extern "system" fn(u32, *const ActionRow, u32) -> *const ActionRow =
            core::mem::transmute(base + ACTION_ROW_READ as usize);
        let original = native(count, rows, index);
        if index != 0 || count == 0 || original.is_null() || state.is_null() {
            return original;
        }

        let cur_mask = CUR_MASK.load(Ordering::Acquire);
        let prev_mask = PREV_MASK.load(Ordering::Relaxed);
        let any = cur_mask | prev_mask;
        if any == 0 {
            return original;
        }

        let target = state as usize;
        let mut cur = false;
        let mut prev = false;
        let mut remaining = any;
        while remaining != 0 {
            let idx = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            if idx < ACTION_COUNT && STATE_PTRS[idx].load(Ordering::Relaxed) == target {
                let bit = 1u64 << idx;
                cur |= (cur_mask & bit) != 0;
                prev |= (prev_mask & bit) != 0;
                if cur && prev {
                    break;
                }
            }
        }

        if !cur && !prev {
            return original;
        }

        let replacement = with_injected_row(original.read_unaligned(), cur, prev);
        let slot = ROW_NEXT.fetch_add(1, Ordering::Relaxed) % ROW_RING_SLOTS;
        let ptr = ROW_RING[slot].0.get();
        ptr.write(replacement);
        ptr.cast_const()
    }

    unsafe fn digital_pressed(action: *const u8, sem: SemAction) -> bool {
        let base = IMAGE_BASE.load(Ordering::Acquire);
        let original: unsafe extern "system" fn(*const u8) -> bool =
            core::mem::transmute(base + NATIVE_DIGITAL_PRESS as usize);
        if original(action) {
            return true;
        }
        if action.is_null() || action.add(0x158).read() & 2 == 0 {
            return false;
        }
        let state = action.add(0xD0);
        let allowed = state.add(0x45).read() == 1 && state.add(0x46).read() & 1 == 0;
        if !allowed {
            return false;
        }
        let cur = CUR_MASK.load(Ordering::Acquire);
        (cur & sem.bit()) != 0 && STATE_PTRS[sem as usize].load(Ordering::Relaxed) == state as usize
    }

    unsafe extern "system" fn read_aim(action: *const u8) -> bool {
        digital_pressed(action, SemAction::Aim)
    }

    unsafe extern "system" fn read_melee(action: *const u8) -> bool {
        digital_pressed(action, SemAction::MeleeAttack)
    }

    pub unsafe fn install(
        image_base: usize,
        image_size: usize,
        bindings: KeyBindings,
        trace: bool,
    ) -> Result<InstallOutcome, String> {
        // Initialize all static state BEFORE patching live code so the very first
        // redirected call sees valid IMAGE_BASE, ACTIVE_BINDINGS, TRACE, and ACTION_IDS.
        IMAGE_BASE.store(image_base, Ordering::Release);
        set_active_bindings(bindings);
        TRACE.store(trace, Ordering::Relaxed);

        let mut calls = vec![
            CallSite {
                call_rva: 0x007A_42EC,
                original_rva: WRITE_PAD_CONNECTED,
                replacement: observe_pad_update as *const c_void,
            },
            CallSite {
                call_rva: 0x007A_4494,
                original_rva: WRITE_TRIGGER,
                replacement: write_left_trigger as *const c_void,
            },
            CallSite {
                call_rva: 0x007A_44DD,
                original_rva: WRITE_TRIGGER,
                replacement: write_right_trigger as *const c_void,
            },
            CallSite {
                call_rva: 0x007A_4671,
                original_rva: WRITE_LEFT_STICK,
                replacement: write_left_stick as *const c_void,
            },
            CallSite {
                call_rva: 0x04DB_8656,
                original_rva: ACTION_ROW_READ,
                replacement: select_row as *const c_void,
            },
            CallSite {
                call_rva: 0x0501_BD26,
                original_rva: ACTION_ROW_READ,
                replacement: select_row as *const c_void,
            },
        ];

        for call_rva in [
            0x007A_4339,
            0x007A_4350,
            0x007A_4364,
            0x007A_4378,
            0x007A_438C,
            0x007A_43A0,
            0x007A_43B4,
            0x007A_43CB,
            0x007A_43E2,
            0x007A_43F6,
            0x007A_440A,
            0x007A_4421,
            0x007A_4438,
            0x007A_444E,
        ] {
            calls.push(CallSite {
                call_rva,
                original_rva: WRITE_BUTTON,
                replacement: write_button as *const c_void,
            });
        }

        for call_rva in [0x00CD_C8C9, 0x0204_0C03] {
            calls.push(CallSite {
                call_rva,
                original_rva: NATIVE_DIGITAL_PRESS,
                replacement: read_aim as *const c_void,
            });
        }
        for call_rva in [
            0x00BC_11A5,
            0x0159_56A5,
            0x02EA_E375,
            0x02FE_0F66,
            0x0305_1B7E,
            0x0305_1ECF,
            0x0430_D6A6,
            0x0475_6414,
        ] {
            calls.push(CallSite {
                call_rva,
                original_rva: NATIVE_DIGITAL_PRESS,
                replacement: read_melee as *const c_void,
            });
        }
        let jumps = [TailJumpSite {
            jump_rva: 0x04AC_D9D5,
            original_rva: NATIVE_DIGITAL_PRESS,
            replacement: read_melee as *const c_void,
        }];

        // Skip if already patched (e.g. by default_emulator.dll or another mod).
        if viper::hooks::is_branch_patched(
            image_base,
            image_size,
            0x007A_42EC,
            WRITE_PAD_CONNECTED,
            false,
        ) {
            return Ok(InstallOutcome::AlreadyOwned);
        }

        let ids = resolve_action_ids(image_base);
        *ACTION_IDS.0.get() = ids;
        for (id, name) in [
            (ID_PICKUP, "INPUT_PICKUP"),
            (ID_CELLPHONE_CANCEL, "INPUT_CELLPHONE_CANCEL"),
            (ID_PICKUP_CARRIABLE, "INPUT_PICKUP_CARRIABLE"),
            (ID_PICKUP_CARRIABLE2, "INPUT_PICKUP_CARRIABLE2"),
            (ID_PICKUP_CARRIABLE_FROM_PARENT, "INPUT_PICKUP_CARRIABLE_FROM_PARENT"),
        ] {
            if action_name_hash(image_base, id) != viper::hash::joaat(name) {
                viper::log!("kbm            action table mismatch for {name} (id {id:#x}); prompt detection may misfire");
            }
        }
        ACTION_IDS_READY.store(true, Ordering::Release);

        match redirect_with_tail_jumps(image_base, image_size, &calls, &jumps)? {
            HookStatus::AlreadyPatched => return Ok(InstallOutcome::AlreadyOwned),
            HookStatus::Installed => {}
        }

        viper::log!("kbm            native CControl K&M active (layout={:?})", bindings.layout);
        Ok(InstallOutcome::Installed)
    }
}

/// Outcome of attempting to install the `CControl` Keyboard & Mouse hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    /// This module installed and owns the K&M input hooks.
    Installed,
    /// Another module already patched `0x007A_42EC` (e.g. `default_emulator.dll` with `VIPER_EMU_KBM=1`).
    AlreadyOwned,
}

/// Installs the semantic `CControl` Keyboard & Mouse hooks on a mapped Scarlett 1.0.2.1 image.
///
/// # Safety
/// `image_base..image_base + image_size` must be the mapped Scarlett 1.0.2.1 game image.
pub unsafe fn install(
    image_base: usize,
    image_size: usize,
    bindings: KeyBindings,
    trace: bool,
) -> Result<InstallOutcome, String> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        runtime::install(image_base, image_size, bindings, trace)
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    {
        let _ = (image_base, image_size, trace);
        set_active_bindings(bindings);
        Ok(InstallOutcome::Installed)
    }
}

/// Turns on the test-only injected input (`test_input.rs`) after [`install`]. Returns whether
/// its block was published (a driver can find it).
pub fn enable_test_input() -> bool {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        runtime::enable_test_input()
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_held_keys_are_dropped() {
        // Ctrl+F9 fired in another mod: Ctrl (both sides) and F9 are masked, W still walks.
        let mut mask = [0u64; 4];
        for vk in [0x11u8, 0xA2, 0xA3, 0x78] {
            mask[(vk >> 6) as usize] |= 1u64 << (vk & 63);
        }
        let raw = InputState::from_binds(&[Bind::Ctrl, Bind::W]);
        assert!(raw.is_down(Bind::Ctrl));
        let s = raw.without(mask);
        assert!(!s.is_down(Bind::Ctrl), "a chord's Ctrl is not a dive");
        assert!(s.is_down(Bind::W));
        assert_eq!(InputState::from_binds(&[Bind::Ctrl]).without([0; 4]).is_down(Bind::Ctrl), true, "empty mask: unchanged");
    }

    #[test]
    fn controller_activity_switches_glyphs_back_in_menus() {
        use viper::host::XInputGamepad;
        // A resting or drifting pad never counts; any button (D-pad, A, B, X...) does, and so do
        // a pulled trigger or a pushed stick.
        let idle = XInputGamepad::default();
        assert!(!xinput_shows_pad(&idle));
        let drift = XInputGamepad { thumb_lx: 9000, thumb_ry: -8000, left_trigger: 20, ..idle };
        assert!(!xinput_shows_pad(&drift));
        for buttons in [0x0001u16, 0x0002, 0x1000, 0x2000, 0x4000, 0x8000, 0x0010] {
            assert!(xinput_shows_pad(&XInputGamepad { buttons, ..idle }), "button {buttons:#x}");
        }
        assert!(xinput_shows_pad(&XInputGamepad { right_trigger: 200, ..idle }));
        assert!(xinput_shows_pad(&XInputGamepad { thumb_ly: -30000, ..idle }));
        assert!(xinput_shows_pad(&XInputGamepad { thumb_rx: 20000, ..idle }));

        // Menu left stick: a push counts unless a WASD / arrow key (VIctory's stick fallback) is down.
        assert!(menu_stick_shows_pad(0.0, -0.9, false));
        assert!(menu_stick_shows_pad(0.6, 0.0, false));
        assert!(!menu_stick_shows_pad(0.0, -1.0, true));
        assert!(!menu_stick_shows_pad(0.1, -0.2, false));
    }

    #[test]
    fn lmb_rmb_and_ws_differ_across_contexts() {
        let def = KeyBindings::for_layout(Layout::Default);

        // On foot armed: LMB = Shoot (RT), RMB = Aim (LT), W = walk forward (stick Y).
        let on_foot = evaluate(
            &def,
            PlayContext::OnFoot {
                armed: true,
                scoped: false,
            },
            InputState::from_binds(&[Bind::Lmb, Bind::Rmb, Bind::W]),
        );
        assert_eq!(on_foot.stick_y, Some(1.0));
        assert!(on_foot.right_trigger);
        assert!(on_foot.left_trigger);

        // On foot unarmed: LMB = MeleeAttack (semantic, NOT PAD_B crouch!), RMB = MeleeBlock + Aim (LT), Space/Q/Tab -> pad_buttons only.
        let melee = evaluate(
            &def,
            PlayContext::OnFoot {
                armed: false,
                scoped: false,
            },
            InputState::from_binds(&[
                Bind::Lmb,
                Bind::Rmb,
                Bind::Space,
                Bind::Q,
                Bind::Tab,
                Bind::C,
            ]),
        );
        assert!(melee.actions & SemAction::MeleeAttack.bit() != 0);
        assert!(melee.actions & SemAction::MeleeBlock.bit() != 0);
        assert_eq!(
            melee.actions
                & (SemAction::Jump.bit()
                    | SemAction::Cover.bit()
                    | SemAction::OpenWheelMenu.bit()),
            0
        );
        assert_eq!(
            melee.pad_buttons & (PAD_A | PAD_B | PAD_RB | PAD_LB),
            PAD_A | PAD_B | PAD_RB | PAD_LB
        );

        // In vehicle: W = Accelerate (RT), S = Brake (LT), LMB = Shoot (RB), RMB = Aim (LB, NOT accel!), Space = Handbrake (A), stick Y = None!
        let driving = evaluate(
            &def,
            PlayContext::Vehicle {
                is_driver: true,
                vehicle_kind: 0,
            },
            InputState::from_binds(&[Bind::Lmb, Bind::Rmb, Bind::W, Bind::D, Bind::Space]),
        );
        assert!(driving.right_trigger);
        assert!(!driving.left_trigger);
        assert_eq!(driving.stick_y, None);
        assert_eq!(driving.stick_x, 1.0);
        assert_eq!(
            driving.pad_buttons & (PAD_RB | PAD_LB | PAD_A),
            PAD_RB | PAD_LB | PAD_A
        );

        // RMB alone in vehicle must NEVER accelerate or brake!
        let rmb_only = evaluate(
            &def,
            PlayContext::Vehicle {
                is_driver: true,
                vehicle_kind: 0,
            },
            InputState::from_binds(&[Bind::Rmb]),
        );
        assert!(!rmb_only.right_trigger);
        assert!(!rmb_only.left_trigger);
        assert!(rmb_only.pad_buttons & PAD_LB != 0);
    }

    #[test]
    fn classic_and_left_handed_layouts_match_charts() {
        // Classic melee: R = punch (MeleeAttack), Space = block, Ctrl = crouch (PAD_B).
        let classic_binds = KeyBindings::for_layout(Layout::Classic);
        let classic = evaluate(
            &classic_binds,
            PlayContext::OnFoot {
                armed: false,
                scoped: false,
            },
            InputState::from_binds(&[Bind::R, Bind::Space, Bind::Ctrl]),
        );
        assert!(classic.actions & SemAction::MeleeAttack.bit() != 0);
        assert!(classic.actions & SemAction::MeleeBlock.bit() != 0);
        assert!(classic.pad_buttons & PAD_B != 0);

        // Left-handed: arrows move, RMB shoots (RT), LMB aims (LT), wheel zooms scope.
        let lh_binds = KeyBindings::for_layout(Layout::LeftHanded);
        let lh = evaluate(
            &lh_binds,
            PlayContext::OnFoot {
                armed: true,
                scoped: true,
            },
            InputState::from_binds(&[Bind::Rmb, Bind::Lmb, Bind::Up, Bind::WheelUp]),
        );
        assert!(lh.right_trigger);
        assert!(lh.left_trigger);
        assert!(lh.actions & SemAction::SniperZoomIn.bit() != 0);
        assert_eq!(lh.stick_y, Some(1.0));
    }

    #[test]
    fn custom_binding_overrides_work_for_any_key() {
        let mut custom = KeyBindings::for_layout(Layout::Default);
        custom.apply_settings(|k| match k {
            "bind_jump" => Some("G"),
            "bind_weapon_wheel" => Some("V"),
            "bind_sprint" => Some("XButton1"),
            "bind_special" => Some("None"),
            _ => None,
        });

        assert_eq!(custom.jump, Bind::G);
        assert_eq!(custom.weapon_wheel, Bind::V);
        assert_eq!(custom.sprint, Bind::XButton1);
        assert_eq!(custom.special, Bind::None);

        let foot = PlayContext::OnFoot {
            armed: true,
            scoped: false,
        };

        // Old Space key no longer jumps; G now triggers Jump (PAD_A) and NOT special (PAD_LEFT).
        let old_space = evaluate(&custom, foot, InputState::from_binds(&[Bind::Space]));
        assert_eq!(old_space.pad_buttons & PAD_A, 0);

        let new_keys = evaluate(
            &custom,
            foot,
            InputState::from_binds(&[Bind::G, Bind::V, Bind::XButton1]),
        );
        assert_eq!(new_keys.pad_buttons & PAD_A, PAD_A);
        assert_eq!(new_keys.pad_buttons & PAD_LEFT, 0);
        assert_eq!(new_keys.pad_buttons & PAD_LB, PAD_LB);
        assert!(new_keys.actions & SemAction::Sprint.bit() != 0);
    }

    #[test]
    fn bind_parse_and_display_roundtrip() {
        assert_eq!(Bind::parse("Space"), Some(Bind::Space));
        assert_eq!(Bind::parse("lmb"), Some(Bind::Lmb));
        assert_eq!(Bind::parse("Mouse4"), Some(Bind::XButton1));
        assert_eq!(Bind::parse("WheelUp"), Some(Bind::WheelUp));
        assert_eq!(Bind::parse("Scroll Down"), Some(Bind::WheelDown));
        assert_eq!(Bind::parse("Num0"), Some(Bind::Numpad0));
        assert_eq!(Bind::parse("F12"), Some(Bind::F12));
        assert_eq!(Bind::parse("None"), Some(Bind::None));
        assert_eq!(Bind::Lmb.display_label(), "LMB");
        assert_eq!(Bind::Space.display_label(), "Space");
        assert_eq!(Bind::WheelUp.display_label(), "Scroll Up");
        assert_eq!(Bind::None.label(), None);
    }

    fn foot(armed: bool) -> PlayContext {
        PlayContext::OnFoot {
            armed,
            scoped: false,
        }
    }

    const PHONE: PromptState = PromptState {
        phone_open: true,
        pickup_weapon: false,
        pickup_body: false,
        phone_up: false,
    };

    /// The phone up with no prompt on screen (its passcode screen).
    const PHONE_NO_PROMPT: PromptState = PromptState {
        phone_open: false,
        pickup_weapon: false,
        pickup_body: false,
        phone_up: true,
    };

    #[test]
    fn esc_and_rmb_close_the_phone_instead_of_pausing_or_aiming() {
        let b = KeyBindings::for_layout(Layout::Default);
        for armed in [false, true] {
            let esc = evaluate_with(&b, foot(armed), PHONE, InputState::from_binds(&[Bind::Esc]));
            assert_eq!(esc.pad_buttons & (PAD_B | PAD_MENU), PAD_B);

            let rmb = evaluate_with(&b, foot(armed), PHONE, InputState::from_binds(&[Bind::Rmb]));
            assert_eq!(rmb.pad_buttons, PAD_B, "no break-free X while closing the phone");
            assert!(!rmb.left_trigger, "RMB must not aim while the phone is up");
            assert_eq!(rmb.actions & SemAction::MeleeBlock.bit(), 0);
        }
        let veh = PlayContext::Vehicle {
            is_driver: true,
            vehicle_kind: 0,
        };
        let esc = evaluate_with(&b, veh, PHONE, InputState::from_binds(&[Bind::Esc]));
        assert_eq!(esc.pad_buttons & (PAD_B | PAD_MENU), PAD_B);
        let rmb = evaluate_with(&b, veh, PHONE, InputState::from_binds(&[Bind::Rmb]));
        assert_eq!(rmb.pad_buttons & (PAD_B | PAD_LB), PAD_B);
    }

    #[test]
    fn esc_and_rmb_close_the_phone_with_no_prompt_on_screen() {
        // The passcode screen shows no prompt: the game's phone state alone must be enough.
        assert!(PHONE_NO_PROMPT.phone() && PHONE.phone() && !PromptState::default().phone());
        let both = PromptState { phone_up: true, ..PHONE };
        for layout in [Layout::Default, Layout::Classic] {
            let b = KeyBindings::for_layout(layout);
            for state in [PHONE_NO_PROMPT, both] {
                for armed in [false, true] {
                    let esc = evaluate_with(&b, foot(armed), state, InputState::from_binds(&[b.pause]));
                    assert_eq!(esc.pad_buttons & (PAD_B | PAD_MENU), PAD_B, "{layout:?} Esc on foot");
                    let rmb = evaluate_with(&b, foot(armed), state, InputState::from_binds(&[b.aim]));
                    assert_ne!(rmb.pad_buttons & PAD_B, 0, "{layout:?} aim key closes the phone");
                    assert_eq!(rmb.pad_buttons & PAD_X, 0, "no break-free X while closing the phone");
                    assert!(!rmb.left_trigger, "{layout:?} aim key must not aim while the phone is up");
                    assert_eq!(rmb.actions & SemAction::MeleeBlock.bit(), 0);
                }
                for is_driver in [false, true] {
                    let veh = PlayContext::Vehicle { is_driver, vehicle_kind: 0 };
                    let esc = evaluate_with(&b, veh, state, InputState::from_binds(&[b.pause]));
                    assert_eq!(esc.pad_buttons & (PAD_B | PAD_MENU), PAD_B, "{layout:?} Esc in a vehicle");
                    let rmb = evaluate_with(&b, veh, state, InputState::from_binds(&[b.veh_aim]));
                    assert_eq!(rmb.pad_buttons & (PAD_B | PAD_LB), PAD_B, "{layout:?} vehicle aim key");
                }
            }
        }
        // The phone's pickup-prompt override also follows the game's phone state.
        let b = KeyBindings::for_layout(Layout::Default);
        let body = PromptState { pickup_body: true, phone_up: true, ..PromptState::default() };
        let t = evaluate_with(&b, foot(false), body, InputState::from_binds(&[b.phone_open]));
        assert_eq!(t.pad_buttons & PAD_Y, 0);
        // Menus are untouched: Esc there is still the pause/back key.
        let menu = evaluate_with(&b, PlayContext::Menu, PHONE_NO_PROMPT, InputState::from_binds(&[b.pause]));
        assert_ne!(menu.pad_buttons & PAD_MENU, 0);
    }

    #[test]
    fn esc_and_rmb_keep_their_meaning_without_the_phone() {
        let b = KeyBindings::for_layout(Layout::Default);
        let none = PromptState::default();
        let esc = evaluate_with(&b, foot(true), none, InputState::from_binds(&[Bind::Esc]));
        assert_eq!(esc.pad_buttons & (PAD_B | PAD_MENU), PAD_MENU);
        let rmb = evaluate_with(&b, foot(true), none, InputState::from_binds(&[Bind::Rmb]));
        assert!(rmb.left_trigger);
        assert_eq!(rmb.pad_buttons & PAD_B, 0);
        // `evaluate` is `evaluate_with` with no prompts.
        let plain = evaluate(&b, foot(true), InputState::from_binds(&[Bind::Esc]));
        assert_eq!(plain.pad_buttons, esc.pad_buttons);
    }

    #[test]
    fn e_picks_up_weapons_and_t_picks_up_bodies_only_with_their_prompts() {
        let b = KeyBindings::for_layout(Layout::Default);
        let e = InputState::from_binds(&[Bind::E]);
        let t = InputState::from_binds(&[Bind::T]);

        let weapon = PromptState {
            pickup_weapon: true,
            ..PromptState::default()
        };
        let p = evaluate_with(&b, foot(false), weapon, e);
        assert_eq!(p.pad_buttons & (PAD_LB | PAD_RIGHT), PAD_LB);
        assert_ne!(p.actions & SemAction::Pickup.bit(), 0);
        // T still opens the phone with only a weapon prompt up.
        assert_eq!(evaluate_with(&b, foot(false), weapon, t).pad_buttons & (PAD_UP | PAD_Y), PAD_UP);

        let body = PromptState {
            pickup_body: true,
            ..PromptState::default()
        };
        let p = evaluate_with(&b, foot(true), body, t);
        assert_eq!(p.pad_buttons & (PAD_Y | PAD_UP), PAD_Y, "no phone while picking up a body");
        assert_ne!(p.actions & SemAction::Pickup.bit(), 0);
        // E still interacts with only a body prompt up.
        assert_eq!(evaluate_with(&b, foot(true), body, e).pad_buttons & (PAD_LB | PAD_RIGHT), PAD_RIGHT);

        // No prompt: E interacts, T opens the phone.
        let none = PromptState::default();
        assert_eq!(evaluate_with(&b, foot(false), none, e).pad_buttons & (PAD_LB | PAD_RIGHT), PAD_RIGHT);
        assert_eq!(evaluate_with(&b, foot(false), none, t).pad_buttons & (PAD_UP | PAD_Y), PAD_UP);
        // The arrow-key phone_up still sends D-pad up even with a body prompt.
        let up = InputState::from_binds(&[Bind::Up]);
        assert_ne!(evaluate_with(&b, foot(false), body, up).pad_buttons & PAD_UP, 0);
    }

    #[test]
    fn prompt_state_tracks_watched_actions_and_roundtrips() {
        let mut s = PromptState::default();
        s.note_action(ID_ENTER);
        assert_eq!(s, PromptState::default());
        s.note_action(ID_CELLPHONE_CANCEL);
        s.note_action(ID_PICKUP);
        s.note_action(ID_PICKUP_CARRIABLE_FROM_PARENT);
        assert_eq!(
            s,
            PromptState {
                phone_open: true,
                pickup_weapon: true,
                pickup_body: true,
                phone_up: false,
            }
        );
        assert_eq!(PromptState::decode(s.encode()), s);
        let up = PromptState { phone_up: true, ..s };
        assert_eq!(PromptState::decode(up.encode()), up);
        assert_eq!(PromptState::decode(PHONE_NO_PROMPT.encode()), PHONE_NO_PROMPT);
        for id in [ID_PICKUP_CARRIABLE, ID_PICKUP_CARRIABLE2] {
            let mut b = PromptState::default();
            b.note_action(id);
            assert!(b.pickup_body);
        }
    }

    #[test]
    fn menu_keys_drive_footer_tab_and_stick_buttons() {
        let b = KeyBindings::for_layout(Layout::Default);
        let press = |binds: &[Bind]| {
            evaluate(&b, PlayContext::Menu, InputState::from_binds(binds)).pad_buttons
        };
        assert_eq!(press(&[Bind::R]), PAD_X);
        assert_eq!(press(&[Bind::F]), PAD_Y);
        assert_eq!(press(&[Bind::Q]), PAD_LB);
        assert_eq!(press(&[Bind::E]), PAD_RB);
        assert_eq!(press(&[Bind::C]), PAD_LS);
        assert_eq!(press(&[Bind::V]), PAD_RS);
        // The existing menu keys are unchanged.
        assert_eq!(press(&[Bind::Enter]), PAD_A);
        assert_eq!(press(&[Bind::Backspace]), PAD_B);
        assert_eq!(press(&[Bind::Esc]), PAD_MENU);
        assert_eq!(press(&[Bind::M]), PAD_VIEW);

        // The menu-only keys stay out of gameplay: on foot E and V are not RB / R3.
        let on_foot = evaluate(&b, foot(true), InputState::from_binds(&[Bind::E, Bind::V]));
        assert_eq!(on_foot.pad_buttons & (PAD_RB | PAD_RS), 0);

        let mut custom = b;
        custom.apply_settings(|k| match k {
            "bind_menu_x" => Some("X"),
            "bind_menu_y" => Some("Tab"),
            "bind_menu_tab_left" => Some("PageUp"),
            "bind_menu_rstick" => Some("None"),
            _ => None,
        });
        assert_eq!(custom.menu_x, Bind::X);
        assert_eq!(custom.menu_y, Bind::Tab);
        assert_eq!(custom.menu_rstick, Bind::None);
        let menu = |binds: &[Bind]| {
            evaluate(&custom, PlayContext::Menu, InputState::from_binds(binds)).pad_buttons
        };
        assert_eq!(menu(&[Bind::X]), PAD_X);
        assert_eq!(menu(&[Bind::Tab]), PAD_Y);
        assert_eq!(menu(&[Bind::R, Bind::F, Bind::V]), 0);
        assert_eq!(custom.menu_tab_left, Bind::PageUp);
        assert_eq!(menu(&[Bind::PageUp]), PAD_LB);
    }

    #[test]
    fn menu_directional_keys_emit_pad_dpad_only_without_duplicate_actions() {
        let b = KeyBindings::for_layout(Layout::Default);
        for (bind, expected_pad) in [
            (Bind::Up, PAD_UP),
            (Bind::Down, PAD_DOWN),
            (Bind::Left, PAD_LEFT),
            (Bind::Right, PAD_RIGHT),
            (Bind::W, PAD_UP),
            (Bind::S, PAD_DOWN),
            (Bind::A, PAD_LEFT),
            (Bind::D, PAD_RIGHT),
        ] {
            let plan = evaluate(&b, PlayContext::Menu, InputState::from_binds(&[bind]));
            assert_eq!(plan.pad_buttons, expected_pad, "bind={bind:?}");
            assert_eq!(
                plan.actions, 0,
                "bind={bind:?} must not duplicate directional SemActions alongside PAD_*"
            );
        }
    }

    #[test]
    fn enter_and_backspace_act_only_on_the_phone() {
        let b = KeyBindings::for_layout(Layout::Default);
        let phone = PromptState { phone_open: true, ..Default::default() };
        let driver = PlayContext::Vehicle { is_driver: true, vehicle_kind: 0 };
        for ctx in [foot(false), foot(true), driver] {
            for key in [Bind::Enter, Bind::Backspace] {
                let raw = InputState::from_binds(&[key]);
                let plan = evaluate_with(&b, ctx, PromptState::default(), raw);
                assert_eq!(plan.pad_buttons & (PAD_A | PAD_B), 0, "{key:?} in {ctx:?} without the phone");
            }
            let enter = evaluate_with(&b, ctx, phone, InputState::from_binds(&[Bind::Enter]));
            assert!(enter.pad_buttons & PAD_A != 0, "Enter accepts on the phone in {ctx:?}");
            let back = evaluate_with(&b, ctx, phone, InputState::from_binds(&[Bind::Backspace]));
            assert!(back.pad_buttons & PAD_B != 0, "Backspace backs out on the phone in {ctx:?}");
        }
        // Space still jumps (A) on foot and is the handbrake (A) in a car.
        assert!(evaluate(&b, foot(false), InputState::from_binds(&[Bind::Space])).pad_buttons & PAD_A != 0);
        assert!(evaluate(&b, driver, InputState::from_binds(&[Bind::Space])).pad_buttons & PAD_A != 0);
    }

    #[test]
    fn test_input_tables_match() {
        for a in SemAction::all() {
            assert_eq!(crate::test_input::ACTION_NAMES[a as usize], alloc::format!("{a:?}"));
        }
        for (i, bit) in [PAD_MENU, PAD_VIEW, PAD_A, PAD_B, PAD_X, PAD_Y, PAD_UP, PAD_DOWN, PAD_LEFT, PAD_RIGHT, PAD_LB, PAD_RB, PAD_LS, PAD_RS]
            .into_iter()
            .enumerate()
        {
            assert_eq!(bit, 1 << i, "{}", crate::test_input::PAD_NAMES[i]);
        }
    }

    #[test]
    fn row_injection_preserves_edges() {
        let base = [0u32; 12];
        let pressed = with_injected_row(base, true, false);
        assert_eq!(f32::from_bits(pressed[1]), 1.0);
        assert_eq!(f32::from_bits(pressed[3]), 0.0);

        let released = with_injected_row(base, false, true);
        assert_eq!(f32::from_bits(released[1]), 0.0);
        assert_eq!(f32::from_bits(released[3]), 1.0);
    }
}
