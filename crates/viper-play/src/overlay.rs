//! In-game VIper overlay host (`viper.exe --overlay --pid <game_pid> [--mods <count>]`).
//!
//! Runs silently beside the game process (no desktop launcher window at launch):
//! 1. Supervises background companions (`surface_host` for 3D phone surfaces, `mp-link`).
//! 2. Displays a lightweight, click-through top-right discoverability pill over the game window
//!    (`VIper · N mods · Press F10 or Ctrl+R`) using a native layered DIB (zero WebView2 RAM).
//!    It hides whenever the game is unfocused/minimized and **disappears permanently once the
//!    in-game VIper menu is opened for the first time**.
//! 3. On `F10`, `Ctrl+R`, or `Cmd+R` (received from `viper_core.dll` over `\\.\pipe\VIperCore-<pid>`),
//!    lazily initializes the transparent WebView2 overlay window (with DWM frosted backdrop)
//!    covering the game's client rect, hands it focus, and notifies `viper_core` to suppress game
//!    input and K&M injection until closed.

use std::ffi::OsString;

/// Parsed arguments for `viper.exe --overlay --pid <pid> [--mods <count>]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayArgs {
    pub pid: u32,
    pub mods_count: usize,
}

impl OverlayArgs {
    pub fn from_args(args: &[OsString]) -> Option<Self> {
        if !args.iter().any(|a| a == "--overlay") {
            return None;
        }
        let pid_idx = args.iter().position(|a| a == "--pid")?;
        let pid: u32 = args.get(pid_idx + 1)?.to_str()?.trim().parse().ok()?;
        if pid == 0 {
            return None;
        }
        let mods_count = args
            .iter()
            .position(|a| a == "--mods")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| s.to_str())
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        Some(Self { pid, mods_count })
    }
}

/// Text shown in the top-right discoverability badge before the menu is opened for the first time.
pub fn badge_text(mods_count: usize, overlay_hotkey: &str) -> String {
    let hk = overlay_hotkey.trim();
    let hint = if hk.is_empty()
        || hk.eq_ignore_ascii_case("none")
        || hk.eq_ignore_ascii_case("unbound")
        || hk.eq_ignore_ascii_case("Ctrl+R")
    {
        "Press Ctrl+R".to_string()
    } else {
        format!("Press {hk} or Ctrl+R")
    };
    if mods_count == 0 {
        format!("VIper loaded  \u{00B7}  {hint}")
    } else if mods_count == 1 {
        format!("VIper  \u{00B7}  1 mod  \u{00B7}  {hint}")
    } else {
        format!("VIper  \u{00B7}  {mods_count} mods  \u{00B7}  {hint}")
    }
}

#[cfg(windows)]
pub mod win {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        CloseHandle, COLORREF, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT,
        POINT, RECT, SIZE, WAIT_OBJECT_0, WPARAM,
    };
    use windows_sys::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateRectRgn,
        DeleteDC, DeleteObject, DrawTextW, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
        AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Ensures only one overlay host runs per game PID.
    pub fn acquire_overlay_mutex(game_pid: u32) -> Option<HANDLE> {
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> HANDLE;
        }
        let name = wide(&format!("Local\\VIperOverlay-{game_pid}"));
        let h = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if h.is_null() {
            return None;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(h) };
            return None;
        }
        Some(h)
    }

    pub fn open_game_process(pid: u32) -> Option<HANDLE> {
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if h.is_null() {
            None
        } else {
            Some(h)
        }
    }

    pub fn game_alive(handle: Option<HANDLE>) -> bool {
        match handle {
            Some(h) => unsafe { WaitForSingleObject(h, 0) != WAIT_OBJECT_0 },
            None => false,
        }
    }

    pub fn close_handle(h: HANDLE) {
        if !h.is_null() {
            unsafe { CloseHandle(h) };
        }
    }

    /// Finds the largest visible, unowned top-level window belonging to `pid`.
    pub fn find_game_window(pid: u32) -> HWND {
        struct Find {
            pid: u32,
            best: HWND,
            area: i64,
        }
        unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> i32 {
            let f = &mut *(lp as *mut Find);
            let mut p = 0u32;
            GetWindowThreadProcessId(h, &mut p);
            if p == f.pid && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
                let mut r: RECT = std::mem::zeroed();
                GetClientRect(h, &mut r);
                let a = (r.right - r.left) as i64 * (r.bottom - r.top) as i64;
                if a > f.area {
                    f.area = a;
                    f.best = h;
                }
            }
            1
        }
        let mut f = Find {
            pid,
            best: null_mut(),
            area: 0,
        };
        unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
        f.best
    }

    /// Client rectangle of `game_hwnd` in screen coordinates, or `None` if hidden/minimized.
    pub fn game_client_rect(game_hwnd: HWND) -> Option<RECT> {
        if game_hwnd.is_null() {
            return None;
        }
        unsafe {
            if IsWindow(game_hwnd) == 0
                || IsWindowVisible(game_hwnd) == 0
                || IsIconic(game_hwnd) != 0
            {
                return None;
            }
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(game_hwnd, &mut r);
            if r.right <= 0 || r.bottom <= 0 {
                return None;
            }
            let mut tl = POINT { x: 0, y: 0 };
            ClientToScreen(game_hwnd, &mut tl);
            Some(RECT {
                left: tl.x,
                top: tl.y,
                right: tl.x + r.right,
                bottom: tl.y + r.bottom,
            })
        }
    }

    /// Whether `game_hwnd` (or another window of `game_pid`) is the foreground window.
    pub fn game_is_foreground(game_pid: u32) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return false;
            }
            let mut p = 0u32;
            GetWindowThreadProcessId(fg, &mut p);
            p == game_pid
        }
    }

    /// Enables per-pixel transparency on a borderless overlay HWND (identical to `mp-ui`).
    pub fn make_transparent(hwnd: HWND) {
        unsafe {
            let region = CreateRectRgn(0, 0, -1, -1);
            let bb = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
                fEnable: 1,
                hRgnBlur: region,
                fTransitionOnMaximized: 0,
            };
            DwmEnableBlurBehindWindow(hwnd, &bb);
            DeleteObject(region);
        }
    }

    /// Applies Windows 11 hardware-antialiased rounded corners and disables DWM's 1px window border
    /// on the blur-behind backdrop window so no square corner ever pokes past the rounded modal.
    pub fn round_backdrop_corners(hwnd: HWND) {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWA_BORDER_COLOR: u32 = 34;
        const DWMWCP_ROUND: u32 = 2;
        const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &DWMWCP_ROUND as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &DWMWA_COLOR_NONE as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );
        }
    }

    /// Toggles DWM blur-behind via `SetWindowCompositionAttribute` (Windows 10 1803+ / 11).
    pub fn set_blur(hwnd: HWND, on: bool) -> bool {
        #[repr(C)]
        struct AccentPolicy {
            state: u32,
            flags: u32,
            gradient: u32,
            animation: u32,
        }
        #[repr(C)]
        struct Data {
            attrib: u32,
            data: *mut c_void,
            size: usize,
        }
        type Swca = unsafe extern "system" fn(HWND, *mut Data) -> i32;
        const WCA_ACCENT_POLICY: u32 = 19;
        const ACCENT_DISABLED: u32 = 0;
        const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
        unsafe {
            let mut user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
            if user32.is_null() {
                user32 = LoadLibraryW(wide("user32.dll").as_ptr());
            }
            let Some(f) = GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr() as *const u8)
            else {
                return false;
            };
            let f: Swca = std::mem::transmute(f);
            let mut policy = AccentPolicy {
                state: if on {
                    ACCENT_ENABLE_BLURBEHIND
                } else {
                    ACCENT_DISABLED
                },
                flags: 0,
                gradient: 0,
                animation: 0,
            };
            let mut d = Data {
                attrib: WCA_ACCENT_POLICY,
                data: &mut policy as *mut AccentPolicy as *mut c_void,
                size: size_of::<AccentPolicy>(),
            };
            f(hwnd, &mut d) != 0
        }
    }

    /// Lightweight click-through top-right discoverability badge rendered with a premultiplied-alpha
    /// 32-bit DIB (zero WebView2 overhead). Permanently dismissed once the user opens the menu.
    pub struct BadgeWindow {
        hwnd: HWND,
        width: i32,
        height: i32,
        shown: bool,
        dismissed: bool,
        text: String,
    }

    unsafe extern "system" fn badge_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    impl BadgeWindow {
        pub fn new(initial_text: String, dpi: i32) -> Option<Self> {
            unsafe {
                let instance = GetModuleHandleW(null());
                let class = wide("VIperOverlayBadge");
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(badge_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: instance,
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: class.as_ptr(),
                    hIconSm: null_mut(),
                };
                RegisterClassExW(&wc);
                let ex = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE;
                let hwnd = CreateWindowExW(
                    ex,
                    class.as_ptr(),
                    wide("VIper Hint").as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    10,
                    10,
                    null_mut(),
                    null_mut(),
                    instance,
                    null(),
                );
                if hwnd.is_null() {
                    return None;
                }
                let mut b = Self {
                    hwnd,
                    width: 0,
                    height: 0,
                    shown: false,
                    dismissed: false,
                    text: String::new(),
                };
                b.set_text(initial_text, dpi);
                Some(b)
            }
        }

        pub fn set_text(&mut self, text: String, dpi: i32) {
            if self.dismissed || self.text == text {
                return;
            }
            self.text = text;
            self.paint_layered(dpi);
        }

        /// Permanently dismisses and destroys the badge (called on first menu open).
        pub fn dismiss_forever(&mut self) {
            if self.dismissed {
                return;
            }
            self.dismissed = true;
            self.shown = false;
            if !self.hwnd.is_null() {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                    DestroyWindow(self.hwnd);
                }
                self.hwnd = null_mut();
            }
        }

        #[allow(dead_code)]
        pub fn is_dismissed(&self) -> bool {
            self.dismissed
        }

        /// Updates badge position/visibility relative to the game window.
        pub fn sync(&mut self, game_rect: Option<RECT>, game_focused: bool, overlay_open: bool, dpi: i32) {
            if self.dismissed || self.hwnd.is_null() {
                return;
            }
            let should_show = game_focused && !overlay_open && game_rect.is_some();
            if !should_show {
                if self.shown {
                    unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                    self.shown = false;
                }
                return;
            }
            let r = game_rect.unwrap();
            let margin = (18 * dpi.max(96)) / 96;
            let x = (r.right - self.width - margin).max(r.left + 8);
            let y = r.top + margin;
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    self.width,
                    self.height,
                    SWP_NOACTIVATE | SWP_NOSIZE,
                );
                if !self.shown {
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.shown = true;
                }
            }
        }

        /// Renders the rounded dark pill with accent dot and crisp white text into a premultiplied
        /// 32-bit BGRA DIB and uploads it via `UpdateLayeredWindow`.
        fn paint_layered(&mut self, dpi: i32) {
            if self.hwnd.is_null() {
                return;
            }
            let px = |v: i32| (v * dpi.max(96)) / 96;
            unsafe {
                let screen = GetDC(null_mut());
                let dc = CreateCompatibleDC(screen);
                let face = wide("Segoe UI");
                let font = CreateFontW(
                    -px(13),
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    5, // CLEARTYPE_QUALITY / ANTIALIASED
                    0,
                    face.as_ptr(),
                );
                let old_font = SelectObject(dc, font);

                let text_w: Vec<u16> = self.text.encode_utf16().collect();
                let mut tr = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                DrawTextW(
                    dc,
                    text_w.as_ptr(),
                    text_w.len() as i32,
                    &mut tr,
                    DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
                );
                let pad_x = px(14);
                let pad_y = px(8);
                let dot_r = px(4).max(3);
                let dot_gap = px(9);
                let w = (pad_x + dot_r * 2 + dot_gap + (tr.right - tr.left) + pad_x).max(px(160));
                let h = ((tr.bottom - tr.top) + pad_y * 2).max(px(32));

                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
                bi.bmiHeader.biWidth = w;
                bi.bmiHeader.biHeight = -h; // top-down
                bi.bmiHeader.biPlanes = 1;
                bi.bmiHeader.biBitCount = 32;
                bi.bmiHeader.biCompression = BI_RGB;
                let mut bits: *mut c_void = null_mut();
                let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if bmp.is_null() || bits.is_null() {
                    SelectObject(dc, old_font);
                    DeleteObject(font);
                    DeleteDC(dc);
                    ReleaseDC(null_mut(), screen);
                    return;
                }
                let old_bmp = SelectObject(dc, bmp);
                let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
                pixels.fill(0);

                // First draw the text onto an empty buffer using GDI (we'll composite it with full
                // alpha over our smooth anti-aliased rounded pill so alpha stays pristine!).
                let text_left = pad_x + dot_r * 2 + dot_gap;
                let mut draw_r = RECT {
                    left: text_left,
                    top: 0,
                    right: w - pad_x,
                    bottom: h,
                };
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, 0x00FF_FFFF as COLORREF); // pure white mask
                DrawTextW(
                    dc,
                    text_w.as_ptr(),
                    text_w.len() as i32,
                    &mut draw_r,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );

                // Composite rounded pill background, subtle border, emerald accent dot, and text.
                let radius = (h as f32 * 0.5).min(px(10) as f32);
                let dot_cx = (pad_x + dot_r) as f32;
                let dot_cy = h as f32 * 0.5;
                let dot_rf = dot_r as f32;
                let wf = w as f32;
                let hf = h as f32;

                for y in 0..h {
                    let yf = y as f32 + 0.5;
                    for x in 0..w {
                        let xf = x as f32 + 0.5;
                        let idx = ((y * w + x) * 4) as usize;
                        // GDI wrote RGB luminance for text pixels (alpha byte is 0 from GDI).
                        let text_cov = (pixels[idx] as f32
                            + pixels[idx + 1] as f32
                            + pixels[idx + 2] as f32)
                            / (3.0 * 255.0);

                        // Signed distance to rounded rectangle.
                        let qx = (xf - wf * 0.5).abs() - (wf * 0.5 - radius);
                        let qy = (yf - hf * 0.5).abs() - (hf * 0.5 - radius);
                        let sdf = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - radius;
                        let pill_cov = (0.5 - sdf).clamp(0.0, 1.0);
                        if pill_cov <= 0.001 {
                            pixels[idx..idx + 4].fill(0);
                            continue;
                        }

                        // Background (#0C101A @ 86% alpha) + 1px border (#475569 @ 60%).
                        let border = if sdf > -1.3 { 0.35 } else { 0.0 };
                        let mut r_c = 12.0 * (1.0 - border) + 100.0 * border;
                        let mut g_c = 16.0 * (1.0 - border) + 120.0 * border;
                        let mut b_c = 26.0 * (1.0 - border) + 155.0 * border;
                        let mut a_c = (0.86 * pill_cov).clamp(0.0, 1.0);

                        // Emerald accent dot (#34D399) on left.
                        let d_dot = (xf - dot_cx).hypot(yf - dot_cy) - dot_rf;
                        let dot_cov = (0.5 - d_dot).clamp(0.0, 1.0);
                        if dot_cov > 0.0 {
                            r_c = r_c * (1.0 - dot_cov) + 52.0 * dot_cov;
                            g_c = g_c * (1.0 - dot_cov) + 211.0 * dot_cov;
                            b_c = b_c * (1.0 - dot_cov) + 153.0 * dot_cov;
                            a_c = a_c.max(0.98 * dot_cov);
                        }

                        // Blend crisp light text (#F1F5F9) over the pill.
                        if text_cov > 0.01 {
                            let tc = text_cov.clamp(0.0, 1.0);
                            r_c = r_c * (1.0 - tc) + 241.0 * tc;
                            g_c = g_c * (1.0 - tc) + 245.0 * tc;
                            b_c = b_c * (1.0 - tc) + 249.0 * tc;
                            a_c = a_c.max(0.98 * tc);
                        }

                        // Premultiply for UpdateLayeredWindow (BGRA).
                        let a_u8 = (a_c * 255.0).round().clamp(0.0, 255.0) as u8;
                        let af = a_u8 as f32 / 255.0;
                        pixels[idx] = (b_c * af).round().clamp(0.0, 255.0) as u8;
                        pixels[idx + 1] = (g_c * af).round().clamp(0.0, 255.0) as u8;
                        pixels[idx + 2] = (r_c * af).round().clamp(0.0, 255.0) as u8;
                        pixels[idx + 3] = a_u8;
                    }
                }

                let dst_size = SIZE { cx: w, cy: h };
                let src_pt = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                UpdateLayeredWindow(
                    self.hwnd,
                    screen,
                    null(),
                    &dst_size,
                    dc,
                    &src_pt,
                    0,
                    &blend,
                    ULW_ALPHA,
                );

                SelectObject(dc, old_bmp);
                SelectObject(dc, old_font);
                DeleteObject(bmp);
                DeleteObject(font);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
                self.width = w;
                self.height = h;
            }
        }
    }

    impl Drop for BadgeWindow {
        fn drop(&mut self) {
            self.dismiss_forever();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_overlay_cli_args() {
        let a = |xs: &[&str]| xs.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(OverlayArgs::from_args(&a(&[])), None);
        assert_eq!(OverlayArgs::from_args(&a(&["--overlay"])), None);
        assert_eq!(
            OverlayArgs::from_args(&a(&["--overlay", "--pid", "1234", "--mods", "5"])),
            Some(OverlayArgs { pid: 1234, mods_count: 5 })
        );
        assert_eq!(
            OverlayArgs::from_args(&a(&["--overlay", "--pid", "99"])),
            Some(OverlayArgs { pid: 99, mods_count: 0 })
        );
    }

    #[test]
    fn badge_text_formats_counts() {
        assert!(badge_text(0, "F10").contains("F10 or Ctrl+R"));
        assert!(badge_text(1, "F10").contains("1 mod"));
        assert!(badge_text(4, "F10").contains("4 mods"));
        assert!(badge_text(3, "F9").contains("Press F9 or Ctrl+R"));
        assert!(badge_text(3, "none").ends_with("Press Ctrl+R"));
        assert!(badge_text(3, "Ctrl+R").ends_with("Press Ctrl+R"));
    }
}
