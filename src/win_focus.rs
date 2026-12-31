/// Platform odak ve pano (clipboard) yardımcıları.
/// Windows'ta Win32 SetFocus ve CF_UNICODETEXT pano API'lerini kullanır.

#[cfg(windows)]
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
#[cfg(windows)]
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
#[cfg(windows)]
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
#[cfg(windows)]
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[cfg(windows)]
const CF_UNICODETEXT: u32 = 13;

#[cfg(windows)]
struct ClipboardGuard;

#[cfg(windows)]
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Pencereyi monitör çalışma alanına (görev çubuğunu kapatmadan) hizalamak için hedef dikdörtgeni hesaplar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapSide {
    Left,
    Right,
}

pub fn compute_snap_rect(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    side: SnapSide,
) -> Option<(i32, i32, u32, u32)> {
    let w = work_right - work_left;
    let h = work_bottom - work_top;
    if w <= 0 || h <= 0 {
        return None;
    }
    let half = w / 2;
    match side {
        SnapSide::Left => Some((work_left, work_top, half.max(1) as u32, h as u32)),
        SnapSide::Right => Some((work_left + half, work_top, (w - half).max(1) as u32, h as u32)),
    }
}

/// Pencereyi bulunduğu monitörün çalışma alanının (`rcWork`, görev çubuğu hariç) sol veya sağ yarısına yaslar.
pub fn snap_window_to_side(window: &winit::window::Window, side: SnapSide) -> bool {
    window.set_fullscreen(None);
    window.set_maximized(false);
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Rect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }
        #[repr(C)]
        struct MonitorInfo {
            cb_size: u32,
            rc_monitor: Rect,
            rc_work: Rect,
            dw_flags: u32,
        }
        #[link(name = "user32")]
        extern "system" {
            fn MonitorFromWindow(hwnd: *mut core::ffi::c_void, dw_flags: u32) -> *mut core::ffi::c_void;
            fn GetMonitorInfoW(hmonitor: *mut core::ffi::c_void, lpmi: *mut MonitorInfo) -> i32;
            fn SetWindowPos(
                hwnd: *mut core::ffi::c_void,
                insert_after: *mut core::ffi::c_void,
                x: i32,
                y: i32,
                cx: i32,
                cy: i32,
                flags: u32,
            ) -> i32;
        }
        const MONITOR_DEFAULTTONEAREST: u32 = 2;
        const SWP_NOZORDER: u32 = 0x0004;
        const SWP_NOACTIVATE: u32 = 0x0010;

        if let Some(raw_hwnd) = raw_hwnd_isize(window) {
            let hwnd = raw_hwnd as *mut core::ffi::c_void;
            let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if !hmon.is_null() {
                let mut info = MonitorInfo {
                    cb_size: core::mem::size_of::<MonitorInfo>() as u32,
                    rc_monitor: Rect { left: 0, top: 0, right: 0, bottom: 0 },
                    rc_work: Rect { left: 0, top: 0, right: 0, bottom: 0 },
                    dw_flags: 0,
                };
                if unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
                    if let Some((x, y, w, h)) = compute_snap_rect(
                        info.rc_work.left,
                        info.rc_work.top,
                        info.rc_work.right,
                        info.rc_work.bottom,
                        side,
                    ) {
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                core::ptr::null_mut(),
                                x,
                                y,
                                w as i32,
                                h as i32,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                        return true;
                    }
                }
            }
        }
    }
    if let Some(monitor) = window.current_monitor() {
        let pos = monitor.position();
        let size = monitor.size();
        if let Some((x, y, w, h)) = compute_snap_rect(
            pos.x,
            pos.y,
            pos.x + size.width as i32,
            pos.y + size.height as i32,
            side,
        ) {
            window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(w, h));
            return true;
        }
    }
    false
}

/// Windows'ta `winit 0.30`'un `PostMessageW(&points)` hatasını aşarak senkron `WM_NCLBUTTONDOWN`
/// + `HTCAPTION` + `MAKELPARAM(x, y)` ile gerçek Aero Snap ve maximized-drag başlatır.
pub fn start_native_window_drag(window: &winit::window::Window) {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Point {
            x: i32,
            y: i32,
        }
        #[link(name = "user32")]
        extern "system" {
            fn GetCursorPos(lp_point: *mut Point) -> i32;
            fn ReleaseCapture() -> i32;
            fn SendMessageW(
                hwnd: *mut core::ffi::c_void,
                msg: u32,
                wparam: usize,
                lparam: isize,
            ) -> isize;
        }
        const WM_NCLBUTTONDOWN: u32 = 0x00A1;
        const HTCAPTION: usize = 2;

        if let Some(raw_hwnd) = raw_hwnd_isize(window) {
            let mut pt = Point { x: 0, y: 0 };
            unsafe {
                let _ = GetCursorPos(&mut pt);
                let _ = ReleaseCapture();
                let lparam = ((pt.x as i16 as u16 as u32) | ((pt.y as i16 as u16 as u32) << 16))
                    as i32 as isize;
                let _ = SendMessageW(
                    raw_hwnd as *mut core::ffi::c_void,
                    WM_NCLBUTTONDOWN,
                    HTCAPTION,
                    lparam,
                );
            }
            return;
        }
    }
    let _ = window.drag_window();
}

/// Windows'ta `winit::window::WindowAttributesExtWindows::with_owner_window` için ham `HWND` değeri.
pub fn raw_hwnd_isize(window: &winit::window::Window) -> Option<isize> {
    #[cfg(windows)]
    {
        let raw = window.window_handle().ok()?;
        if let RawWindowHandle::Win32(handle) = raw.as_raw() {
            return Some(handle.hwnd.get());
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
    None
}

/// Child WebView2 odağı tuttuğunda ana winit penceresine klavye odağını geri verir.
pub fn focus_parent_window(window: &winit::window::Window) {
    #[cfg(windows)]
    {
        if let Ok(raw) = window.window_handle() {
            if let RawWindowHandle::Win32(handle) = raw.as_raw() {
                let hwnd = HWND(handle.hwnd.get() as *mut core::ffi::c_void);
                unsafe {
                    let _ = SetFocus(Some(hwnd));
                }
            }
        }
    }
    window.focus_window();
}

/// Windows 11 çerçevesiz (frameless) pencereye yerel koyu mod, yuvarlatılmış köşe ve ince kenarlık uygular.
/// Not: `DwmExtendFrameIntoClientArea` bilinçli olarak çağrılmaz (softbuffer XRGB alpha=0 glass bleed önlenir).
pub fn apply_win11_frameless_style_themed(window: &winit::window::Window, dark_mode: bool) {
    #[cfg(windows)]
    {
        #[link(name = "dwmapi")]
        extern "system" {
            fn DwmSetWindowAttribute(
                hwnd: *mut core::ffi::c_void,
                dw_attribute: u32,
                pv_attribute: *const core::ffi::c_void,
                cb_attribute: u32,
            ) -> i32;
        }
        const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWCP_ROUND: u32 = 2;
        const DWMWA_BORDER_COLOR: u32 = 34;
        const WIN11_BORDER_COLOR_LIGHT: u32 = 0x00D8D4D0;
        const WIN11_BORDER_COLOR_DARK: u32 = 0x003C4043;

        if let Ok(raw) = window.window_handle() {
            if let RawWindowHandle::Win32(handle) = raw.as_raw() {
                let hwnd = handle.hwnd.get() as *mut core::ffi::c_void;
                unsafe {
                    let immersive_dark: u32 = if dark_mode { 1 } else { 0 };
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_USE_IMMERSIVE_DARK_MODE,
                        (&immersive_dark as *const u32).cast(),
                        core::mem::size_of::<u32>() as u32,
                    );
                    let corner_pref = DWMWCP_ROUND;
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        (&corner_pref as *const u32).cast(),
                        core::mem::size_of::<u32>() as u32,
                    );
                    let border_color = if dark_mode {
                        WIN11_BORDER_COLOR_DARK
                    } else {
                        WIN11_BORDER_COLOR_LIGHT
                    };
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_BORDER_COLOR,
                        (&border_color as *const u32).cast(),
                        core::mem::size_of::<u32>() as u32,
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, dark_mode);
    }
}

/// Windows 11 çerçevesiz (frameless) pencereye açık temalı yerel yuvarlatılmış köşe ve ince kenarlık uygular.
pub fn apply_win11_frameless_style(window: &winit::window::Window) {
    apply_win11_frameless_style_themed(window, false);
}

/// Fiziksel/istemci koordinatlarında basit tamsayı dikdörtgen (`WM_NCHITTEST` geometrisi için).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NcRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl NcRect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        self.w > 0
            && self.h > 0
            && px >= self.x
            && py >= self.y
            && px < self.x.saturating_add(self.w)
            && py < self.y.saturating_add(self.h)
    }
}

/// Windows 11 Snap Layouts ve çerçevesiz yeniden boyutlandırma için güncel pencere hit-test geometrisi.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NcHitGeometry {
    pub win_w: i32,
    pub win_h: i32,
    pub resize_border: i32,
    pub is_maximized: bool,
    pub is_fullscreen: bool,
    pub menu_open: bool,
    pub max_btn: NcRect,
    pub caption_rects: Vec<NcRect>,
}

/// İstemci koordinatının `WM_NCHITTEST` karşılığı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NcHitResult {
    Client,
    Caption,
    MaxButton,
    ResizeLeft,
    ResizeRight,
    ResizeTop,
    ResizeBottom,
    ResizeTopLeft,
    ResizeTopRight,
    ResizeBottomLeft,
    ResizeBottomRight,
}

/// Platformdan bağımsız, saf `WM_NCHITTEST` sınıflandırma mantığı.
pub fn classify_nc_hit(client_x: i32, client_y: i32, geom: &NcHitGeometry) -> NcHitResult {
    if geom.is_fullscreen || geom.menu_open || geom.win_w <= 0 || geom.win_h <= 0 {
        return NcHitResult::Client;
    }

    if !geom.is_maximized && geom.resize_border > 0 {
        let b = geom.resize_border;
        let in_x = client_x >= 0 && client_x < geom.win_w;
        let in_y = client_y >= 0 && client_y < geom.win_h;
        let on_left = in_x && client_x < b;
        let on_right = in_x && client_x >= geom.win_w.saturating_sub(b);
        let on_top = in_y && client_y < b;
        let on_bottom = in_y && client_y >= geom.win_h.saturating_sub(b);

        if on_top && on_left {
            return NcHitResult::ResizeTopLeft;
        }
        if on_top && on_right {
            return NcHitResult::ResizeTopRight;
        }
        if on_bottom && on_left {
            return NcHitResult::ResizeBottomLeft;
        }
        if on_bottom && on_right {
            return NcHitResult::ResizeBottomRight;
        }
        if on_top && in_x {
            return NcHitResult::ResizeTop;
        }
        if on_bottom && in_x {
            return NcHitResult::ResizeBottom;
        }
        if on_left && in_y {
            return NcHitResult::ResizeLeft;
        }
        if on_right && in_y {
            return NcHitResult::ResizeRight;
        }
    }

    if geom.max_btn.contains(client_x, client_y) {
        return NcHitResult::MaxButton;
    }
    if geom
        .caption_rects
        .iter()
        .any(|rect| rect.contains(client_x, client_y))
    {
        return NcHitResult::Caption;
    }
    NcHitResult::Client
}

/// Win32 `WM_NCHITTEST` `lparam` değerindeki işaretli 16-bit ekran koordinatlarını çözer.
#[cfg(any(windows, test))]
fn decode_lparam_screen_coords(lparam: isize) -> (i32, i32) {
    let raw = lparam as u32;
    let x = (raw & 0xFFFF) as i16 as i32;
    let y = ((raw >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

static NC_GEOM: std::sync::OnceLock<std::sync::Mutex<NcHitGeometry>> = std::sync::OnceLock::new();

fn nc_geom_store() -> &'static std::sync::Mutex<NcHitGeometry> {
    NC_GEOM.get_or_init(|| std::sync::Mutex::new(NcHitGeometry::default()))
}

/// `WM_NCHITTEST` subclass geri çağrısının kullanacağı güncel geometriyi günceller.
pub fn update_win11_nchittest_geometry(geom: NcHitGeometry) {
    let mut guard = nc_geom_store().lock().unwrap_or_else(|e| e.into_inner());
    *guard = geom;
}

// Win32 delivers native caption motion outside winit's CursorMoved stream.
// Consume the latest change on the UI thread, outside the subclass callback.
#[cfg(windows)]
thread_local! {
    static NATIVE_MAX_HOVER: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(windows)]
pub(crate) fn take_native_max_hover() -> Option<bool> {
    NATIVE_MAX_HOVER.take()
}

#[cfg(windows)]
mod win11_subclass {
    use windows::Win32::{
        Foundation::HWND,
        UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT},
        UI::WindowsAndMessaging::{WM_MOUSEMOVE, WM_NCMOUSEMOVE, WM_KILLFOCUS},
    };
    const WM_NCMOUSELEAVE: u32 = 0x02A2;
    use super::{classify_nc_hit, decode_lparam_screen_coords, nc_geom_store, NcHitResult};

    pub const SUBCLASS_ID: usize = 0x0F11_0001;
    const WM_NCDESTROY: u32 = 0x0082;
    const WM_NCHITTEST: u32 = 0x0084;
    const WM_NCLBUTTONDOWN: u32 = 0x00A1;
    const WM_NCLBUTTONUP: u32 = 0x00A2;

    const HTCAPTION: isize = 2;
    const HTMAXBUTTON: isize = 9;
    const HTLEFT: isize = 10;
    const HTRIGHT: isize = 11;
    const HTTOP: isize = 12;
    const HTTOPLEFT: isize = 13;
    const HTTOPRIGHT: isize = 14;
    const HTBOTTOM: isize = 15;
    const HTBOTTOMLEFT: isize = 16;
    const HTBOTTOMRIGHT: isize = 17;

    const SW_MAXIMIZE: i32 = 3;
    const SW_RESTORE: i32 = 9;

    #[repr(C)]
    struct WinPoint {
        x: i32,
        y: i32,
    }

    type SubclassProc = unsafe extern "system" fn(
        hwnd: *mut core::ffi::c_void,
        umsg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        dw_ref_data: usize,
    ) -> isize;

    #[link(name = "comctl32")]
    extern "system" {
        pub fn SetWindowSubclass(
            hwnd: *mut core::ffi::c_void,
            pfn_subclass: SubclassProc,
            uid_subclass: usize,
            dw_ref_data: usize,
        ) -> i32;
        fn RemoveWindowSubclass(
            hwnd: *mut core::ffi::c_void,
            pfn_subclass: SubclassProc,
            uid_subclass: usize,
        ) -> i32;
        fn DefSubclassProc(
            hwnd: *mut core::ffi::c_void,
            umsg: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize;
    }

    #[link(name = "user32")]
    extern "system" {
        fn ScreenToClient(hwnd: *mut core::ffi::c_void, lp_point: *mut WinPoint) -> i32;
        fn ShowWindow(hwnd: *mut core::ffi::c_void, n_cmd_show: i32) -> i32;
        fn IsZoomed(hwnd: *mut core::ffi::c_void) -> i32;
    }

    pub unsafe extern "system" fn nchittest_proc(
        hwnd: *mut core::ffi::c_void,
        umsg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        _dw_ref_data: usize,
    ) -> isize {
        match umsg {
            WM_NCMOUSEMOVE => {
                let max = wparam as isize == HTMAXBUTTON;
                if max {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: HWND(hwnd),
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                }
                super::NATIVE_MAX_HOVER.set(Some(max));
                DefSubclassProc(hwnd, umsg, wparam, lparam)
            }
            WM_NCMOUSELEAVE | WM_MOUSEMOVE | WM_KILLFOCUS => {
                super::NATIVE_MAX_HOVER.set(Some(false));
                DefSubclassProc(hwnd, umsg, wparam, lparam)
            }
            WM_NCHITTEST => {
                // Senkron Windows mesajı içinde deadlock riskini önlemek için try_lock kullanılır.
                let hit = if let Ok(geom) = nc_geom_store().try_lock() {
                    let (screen_x, screen_y) = decode_lparam_screen_coords(lparam);
                    let mut pt = WinPoint {
                        x: screen_x,
                        y: screen_y,
                    };
                    if ScreenToClient(hwnd, &mut pt) != 0 {
                        classify_nc_hit(pt.x, pt.y, &geom)
                    } else {
                        NcHitResult::Client
                    }
                } else {
                    NcHitResult::Client
                };

                match hit {
                    NcHitResult::Client => DefSubclassProc(hwnd, umsg, wparam, lparam),
                    NcHitResult::Caption => HTCAPTION,
                    NcHitResult::MaxButton => HTMAXBUTTON,
                    NcHitResult::ResizeLeft => HTLEFT,
                    NcHitResult::ResizeRight => HTRIGHT,
                    NcHitResult::ResizeTop => HTTOP,
                    NcHitResult::ResizeBottom => HTBOTTOM,
                    NcHitResult::ResizeTopLeft => HTTOPLEFT,
                    NcHitResult::ResizeTopRight => HTTOPRIGHT,
                    NcHitResult::ResizeBottomLeft => HTBOTTOMLEFT,
                    NcHitResult::ResizeBottomRight => HTBOTTOMRIGHT,
                }
            }
            // Varsayılan Win32 buton döngüsünün tıklamayı yutmasını engelle.
            WM_NCLBUTTONDOWN if wparam as isize == HTMAXBUTTON => 0,
            WM_NCLBUTTONUP if wparam as isize == HTMAXBUTTON => {
                let cmd = if IsZoomed(hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                let _ = ShowWindow(hwnd, cmd);
                0
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, nchittest_proc, uid_subclass);
                DefSubclassProc(hwnd, umsg, wparam, lparam)
            }
            _ => DefSubclassProc(hwnd, umsg, wparam, lparam),
        }
    }
}

/// Windows 11 Snap Layouts (`HTMAXBUTTON`) ve yerel yeniden boyutlandırma için idempotent subclass kurar.
pub fn install_win11_nchittest_subclass(window: &winit::window::Window) {
    #[cfg(windows)]
    {
        if let Some(raw_hwnd) = raw_hwnd_isize(window) {
            unsafe {
                let _ = win11_subclass::SetWindowSubclass(
                    raw_hwnd as *mut core::ffi::c_void,
                    win11_subclass::nchittest_proc,
                    win11_subclass::SUBCLASS_ID,
                    0,
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

/// Unix masaüstü sistemlerde güvenli harici komut yardımcıları (shell kullanılmaz).
#[cfg(all(unix, not(target_os = "ios"), not(target_os = "android")))]
const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;
#[cfg(all(unix, not(target_os = "ios"), not(target_os = "android")))]
const MAX_PICKER_OUTPUT_BYTES: usize = 64 * 1024;
#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
const UNIX_CLIPBOARD_ATTEMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);
#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
const UNIX_CLIPBOARD_TOTAL_BUDGET: std::time::Duration = std::time::Duration::from_millis(1000);
#[cfg(any(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")), test))]
const UNIX_DBUS_SHOW_ITEMS_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(750);
#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
const UNIX_IO_POLL_INITIAL: std::time::Duration = std::time::Duration::from_millis(2);
#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
const UNIX_IO_POLL_MAX: std::time::Duration = std::time::Duration::from_millis(10);
#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
const UNIX_IO_POLL_BACKOFF_AFTER: std::time::Duration = std::time::Duration::from_millis(20);
#[cfg(any(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")), test))]
const FOLDER_PICKER_PROMPT_TR: &str = "İndirme klasörünü seçin";

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn remaining_attempt_timeout(
    total_budget: std::time::Duration,
    elapsed: std::time::Duration,
    per_attempt_cap: std::time::Duration,
) -> Option<std::time::Duration> {
    let remaining = total_budget.checked_sub(elapsed)?;
    let capped = remaining.min(per_attempt_cap);
    (!capped.is_zero()).then_some(capped)
}

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn unix_io_poll_interval(
    elapsed: std::time::Duration,
    remaining: std::time::Duration,
) -> std::time::Duration {
    let base = if elapsed < UNIX_IO_POLL_BACKOFF_AFTER {
        UNIX_IO_POLL_INITIAL
    } else {
        UNIX_IO_POLL_MAX
    };
    base.min(remaining)
}

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn clipboard_read_candidates(
    is_macos: bool,
    has_wayland: bool,
    has_x11: bool,
) -> Vec<(&'static str, &'static [&'static str])> {
    if is_macos {
        return vec![("/usr/bin/pbpaste", &[])];
    }
    let mut list = Vec::new();
    if has_wayland {
        list.push(("wl-paste", &["--no-newline"][..]));
    }
    if has_x11 {
        list.push(("xclip", &["-selection", "clipboard", "-o"][..]));
        list.push(("xsel", &["--clipboard", "--output"][..]));
    }
    list
}

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn clipboard_write_candidates(
    is_macos: bool,
    has_wayland: bool,
    has_x11: bool,
) -> Vec<(&'static str, &'static [&'static str])> {
    if is_macos {
        return vec![("/usr/bin/pbcopy", &[])];
    }
    let mut list = Vec::new();
    if has_wayland {
        list.push(("wl-copy", &[][..]));
    }
    if has_x11 {
        list.push(("xclip", &["-selection", "clipboard", "-i"][..]));
        list.push(("xsel", &["--clipboard", "--input"][..]));
    }
    list
}

/// `dbus-send` `array:string:` ayrıştırıcısının virgül bölmesine karşı `,` -> `%2C` kodlar.
#[cfg(any(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")), test))]
fn file_uri_for_dbus_show_items(path: &std::path::Path) -> Option<String> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return None;
    }
    let url = url::Url::from_file_path(path).ok()?;
    let encoded = url.as_str().replace(',', "%2C");
    if encoded.contains('\0') {
        return None;
    }
    Some(encoded)
}

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn parse_picker_folder_output(raw: &str) -> Option<std::path::PathBuf> {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let path = std::path::PathBuf::from(trimmed);
    if !path.is_absolute() {
        return None;
    }
    Some(path)
}

#[cfg(any(target_os = "macos", test))]
fn build_osascript_folder_picker_args(
    initial_dir: Option<&std::path::Path>,
) -> Vec<std::ffi::OsString> {
    const SCRIPT: &str = "on run argv\n\
if (count of argv) > 0 then\n\
set defaultLoc to POSIX file (item 1 of argv)\n\
set chosenFolder to choose folder with prompt \"İndirme klasörünü seçin\" default location defaultLoc\n\
else\n\
set chosenFolder to choose folder with prompt \"İndirme klasörünü seçin\"\n\
end if\n\
return POSIX path of chosenFolder\n\
end run";
    let mut args = vec![std::ffi::OsString::from("-e"), std::ffi::OsString::from(SCRIPT)];
    if let Some(dir) = initial_dir.filter(|p| {
        p.is_absolute() && !p.to_string_lossy().contains('\0')
    }) {
        args.push(std::ffi::OsString::from("--"));
        args.push(dir.as_os_str().to_os_string());
    }
    args
}

#[cfg(any(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")), test))]
fn build_zenity_folder_picker_args(
    initial_dir: Option<&std::path::Path>,
) -> Vec<std::ffi::OsString> {
    let mut args = vec![
        std::ffi::OsString::from("--file-selection"),
        std::ffi::OsString::from("--directory"),
        std::ffi::OsString::from(format!("--title={FOLDER_PICKER_PROMPT_TR}")),
    ];
    if let Some(dir) = initial_dir.filter(|p| {
        p.is_absolute() && !p.to_string_lossy().contains('\0')
    }) {
        let mut s = dir.to_string_lossy().into_owned();
        if !s.ends_with('/') {
            s.push('/');
        }
        args.push(std::ffi::OsString::from(format!("--filename={s}")));
    }
    args
}

#[cfg(any(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")), test))]
fn build_kdialog_folder_picker_args(
    initial_dir: Option<&std::path::Path>,
) -> Vec<std::ffi::OsString> {
    let start = initial_dir
        .filter(|p| p.is_absolute() && !p.to_string_lossy().contains('\0'))
        .map(|p| p.as_os_str().to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("."));
    vec![
        std::ffi::OsString::from("--getexistingdirectory"),
        start,
        std::ffi::OsString::from("--title"),
        std::ffi::OsString::from(FOLDER_PICKER_PROMPT_TR),
    ]
}

#[cfg(all(unix, not(target_os = "ios"), not(target_os = "android")))]
mod unix_cmd {
    use std::io::{ErrorKind, Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    pub enum PickerRun {
        Selected(String),
        CanceledOrFailed,
        NotFound,
    }

    // Only the parent endpoint is nonblocking. No detached I/O thread can
    // outlive the deadline when a clipboard helper forks and inherits a pipe.
    fn command_io(
        program: &str,
        args: &[&str],
        timeout: Duration,
        input: Option<&[u8]>,
        max_bytes: usize,
    ) -> Option<Vec<u8>> {
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;

        if timeout.is_zero() {
            return None;
        }
        let start = Instant::now();
        let (mut local, remote) = UnixStream::pair().ok()?;
        local.set_nonblocking(true).ok()?;
        let io = Stdio::from(OwnedFd::from(remote));
        let (stdin, stdout) = if input.is_some() {
            (io, Stdio::null())
        } else {
            (Stdio::null(), io)
        };
        let mut child = Command::new(program)
            .args(args)
            .stdin(stdin)
            .stdout(stdout)
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut output = Vec::new();
        let mut pending = input;
        let mut buf = [0u8; 8192];
        let mut finished = false;
        let mut exited = false;
        let result = loop {
            let elapsed = start.elapsed();
            if elapsed >= timeout {
                break None;
            }
            if !finished {
                let progress = if let Some(bytes) = pending {
                    if bytes.is_empty() {
                        if local.shutdown(std::net::Shutdown::Write).is_err() {
                            break None;
                        }
                        finished = true;
                        Ok(0)
                    } else {
                        local.write(bytes).map(|n| {
                            pending = Some(&bytes[n..]);
                            n
                        })
                    }
                } else {
                    local.read(&mut buf).map(|n| {
                        finished = n == 0;
                        output.extend_from_slice(&buf[..n]);
                        n
                    })
                };
                if output.len() > max_bytes {
                    break None;
                }
                match progress {
                    Ok(0) if !finished => break None,
                    Ok(0) => {}
                    Ok(_) => continue,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(_) => break None,
                }
            }
            if !exited {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exited = true;
                        if !status.success() {
                            break None;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => break None,
                }
            }
            if finished && exited {
                break Some(output);
            }
            std::thread::sleep(super::unix_io_poll_interval(elapsed, timeout - elapsed));
        };
        if !exited {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }

    pub fn read_stdout_bounded(
        program: &str,
        args: &[&str],
        timeout: Duration,
        max_bytes: usize,
    ) -> Option<String> {
        String::from_utf8(command_io(program, args, timeout, None, max_bytes)?).ok()
    }

    pub fn write_stdin_with_timeout(
        program: &str,
        args: &[&str],
        input: &[u8],
        timeout: Duration,
    ) -> bool {
        command_io(program, args, timeout, Some(input), 0).is_some()
    }

    #[cfg(test)]
    #[test]
    fn clipboard_helpers_bound_io_and_wait_for_success() {
        let budget = Duration::from_secs(2);
        assert_eq!(read_stdout_bounded("printf", &["hello"], budget, 5).as_deref(), Some("hello"));
        assert_eq!(read_stdout_bounded("printf", &["hello"], budget, 4), None);
        assert_eq!(read_stdout_bounded("false", &[], budget, 5), None);
        assert!(write_stdin_with_timeout("cat", &[], &vec![1; 256 * 1024], budget));
        assert!(!write_stdin_with_timeout("false", &[], b"input", budget));
        let start = Instant::now();
        assert_eq!(read_stdout_bounded("sh", &["-c", "sleep 2 &"], Duration::from_millis(80), 100), None);
        assert!(!write_stdin_with_timeout("sleep", &["2"], &vec![1; 1024 * 1024], Duration::from_millis(80)));
        assert!(start.elapsed() < Duration::from_millis(1700));
    }

    pub fn run_picker(
        program: &str,
        args: &[std::ffi::OsString],
        max_bytes: usize,
    ) -> PickerRun {
        let mut child = match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(err) if err.kind() == ErrorKind::NotFound => return PickerRun::NotFound,
            Err(_) => return PickerRun::CanceledOrFailed,
        };
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return PickerRun::CanceledOrFailed;
        };
        let mut buf = Vec::new();
        let limit = max_bytes.saturating_add(1) as u64;
        let read = stdout.by_ref().take(limit).read_to_end(&mut buf);
        drop(stdout);
        if read.is_err() || buf.len() > max_bytes {
            let _ = child.kill();
            let _ = child.wait();
            return PickerRun::CanceledOrFailed;
        }
        match child.wait() {
            Ok(status) if status.success() && buf.len() <= max_bytes => {
                match String::from_utf8(buf) {
                    Ok(text) => PickerRun::Selected(text),
                    Err(_) => PickerRun::CanceledOrFailed,
                }
            }
            _ => PickerRun::CanceledOrFailed,
        }
    }
}

/// Sistem panosundan metin okur (Windows: CF_UNICODETEXT, macOS: pbpaste, Linux: wl-paste/xclip/xsel).
/// Desteklenmeyen platformlarda (örn. iOS) `None` döner.
pub fn clipboard_get_text() -> Option<String> {
    #[cfg(windows)]
    {
        unsafe {
            if OpenClipboard(None).is_err() {
                return None;
            }
            let _guard = ClipboardGuard;

            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = HGLOBAL(handle.0);
            if hglobal.is_invalid() {
                return None;
            }

            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }

            let max_u16 = GlobalSize(hglobal) / core::mem::size_of::<u16>();
            if max_u16 == 0 {
                let _ = GlobalUnlock(hglobal);
                return None;
            }
            let slice = core::slice::from_raw_parts(ptr, max_u16);
            let text = decode_bounded_utf16(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        }
    }
    #[cfg(all(unix, not(target_os = "ios"), not(target_os = "android")))]
    {
        let is_macos = cfg!(target_os = "macos");
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        let started = std::time::Instant::now();
        for (prog, args) in clipboard_read_candidates(is_macos, has_wayland, has_x11) {
            let Some(timeout) = remaining_attempt_timeout(
                UNIX_CLIPBOARD_TOTAL_BUDGET,
                started.elapsed(),
                UNIX_CLIPBOARD_ATTEMPT_TIMEOUT,
            ) else {
                break;
            };
            if let Some(text) = unix_cmd::read_stdout_bounded(prog, args, timeout, MAX_CLIPBOARD_BYTES) {
                return Some(text);
            }
        }
        None
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "ios"), not(target_os = "android")))))]
    {
        None
    }
}

/// Sistem panosuna metin yazar (Windows: CF_UNICODETEXT, macOS: pbcopy, Linux: wl-copy/xclip/xsel).
/// Pano içeriği komut argümanı olarak değil, yalnızca stdin üzerinden aktarılır.
/// Desteklenmeyen platformlarda (örn. iOS) `false` döner.
pub fn clipboard_set_text(text: &str) -> bool {
    #[cfg(windows)]
    {
        let utf16: Vec<u16> = text.encode_utf16().chain(core::iter::once(0)).collect();
        let byte_len = utf16.len() * core::mem::size_of::<u16>();

        unsafe {
            if OpenClipboard(None).is_err() {
                return false;
            }
            let _guard = ClipboardGuard;

            if EmptyClipboard().is_err() {
                return false;
            }

            let Ok(hglobal) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                return false;
            };
            if hglobal.is_invalid() {
                return false;
            }

            let dst = GlobalLock(hglobal) as *mut u16;
            if dst.is_null() {
                let _ = GlobalFree(Some(hglobal));
                return false;
            }

            core::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
            let _ = GlobalUnlock(hglobal);

            // Başarılıysa HGLOBAL sahipliği işletim sistemine geçer; serbest bırakma.
            if SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hglobal.0))).is_err() {
                let _ = GlobalFree(Some(hglobal));
                return false;
            }
            true
        }
    }
    #[cfg(all(unix, not(target_os = "ios"), not(target_os = "android")))]
    {
        if text.len() > MAX_CLIPBOARD_BYTES {
            return false;
        }
        let is_macos = cfg!(target_os = "macos");
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        let started = std::time::Instant::now();
        for (prog, args) in clipboard_write_candidates(is_macos, has_wayland, has_x11) {
            let Some(timeout) = remaining_attempt_timeout(
                UNIX_CLIPBOARD_TOTAL_BUDGET,
                started.elapsed(),
                UNIX_CLIPBOARD_ATTEMPT_TIMEOUT,
            ) else {
                break;
            };
            if unix_cmd::write_stdin_with_timeout(prog, args, text.as_bytes(), timeout) {
                return true;
            }
        }
        false
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "ios"), not(target_os = "android")))))]
    {
        let _ = text;
        false
    }
}

/// Null-terminator veya dilim sonuna kadar sınırlı UTF-16 kod birimlerini güvenli şekilde çözer.
pub fn decode_bounded_utf16(buf: &[u16]) -> String {
    let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Kayıtlı bir indirme yolunu kanonikleştirir ve diskte gerçek bir dosya olduğunu doğrular.
/// Geçersiz, var olmayan veya dizin olan yollar için `None` döner.
pub fn validate_existing_file_path(path: &std::path::Path) -> Option<std::path::PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let canon = std::fs::canonicalize(path).ok()?;
    if !canon.is_file() {
        return None;
    }
    #[cfg(windows)]
    {
        let s = canon.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            if !stripped.starts_with("UNC\\") {
                return Some(std::path::PathBuf::from(stripped));
            }
        }
    }
    Some(canon)
}

#[cfg(all(unix, not(target_os = "ios"), not(target_os = "android")))]
fn launch_file_manager(command: &mut std::process::Command) -> bool {
    use std::process::Stdio;
    let Ok(mut child) = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
        return false;
    };
    std::thread::spawn(move || { let _ = child.wait(); });
    true
}

/// İndirilen dosyayı çalıştırmadan yalnızca dosya yöneticisinde seçili olarak gösterir.
/// Windows: `explorer.exe /select,<yol>`, macOS: `/usr/bin/open -R <yol>`,
/// Linux: `org.freedesktop.FileManager1.ShowItems` (yoksa üst klasör `xdg-open`).
/// Desteklenmeyen platformlarda `false` döner.
pub fn show_in_folder(path: &std::path::Path) -> bool {
    let Some(valid_path) = validate_existing_file_path(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", valid_path.display()))
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        if !valid_path.is_absolute() {
            return false;
        }
        launch_file_manager(std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(&valid_path))
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
    {
        if let Some(uri) = file_uri_for_dbus_show_items(&valid_path) {
            let item_arg = format!("array:string:{uri}");
            let args = [
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.FileManager1",
                "--type=method_call",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
                item_arg.as_str(),
                "string:",
            ];
            if unix_cmd::read_stdout_bounded(
                "dbus-send",
                &args,
                UNIX_DBUS_SHOW_ITEMS_TIMEOUT,
                MAX_PICKER_OUTPUT_BYTES,
            )
            .is_some()
            {
                return true;
            }
        }
        // Yalnızca üst dizini açar; indirilen dosya asla çalıştırılmaz.
        let Some(parent) = valid_path.parent().filter(|p| p.is_dir()) else {
            return false;
        };
        launch_file_manager(std::process::Command::new("xdg-open")
            .arg(parent))
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "ios"), not(target_os = "android")))))]
    {
        let _ = valid_path;
        false
    }
}

/// İndirme klasörü yolunu doğrular; mutlak yol olmalı, null bayt içermemeli, mevcut bir dosya olmamalı.
/// Klasör yoksa üst dizinin varlığını kontrol edip oluşturur ve kanonik yol döndürür.
pub fn validate_download_dir(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let raw = path.as_os_str();
    if raw.is_empty() {
        return Err("İndirme klasörü yolu boş olamaz.".to_string());
    }
    if path.to_string_lossy().contains('\0') {
        return Err("İndirme klasörü yolu geçersiz karakter içeriyor.".to_string());
    }
    if !path.is_absolute() {
        return Err("İndirme klasörü mutlak bir yol olmalıdır.".to_string());
    }
    if path.is_file() {
        return Err("Seçilen yol bir klasör değil, dosya.".to_string());
    }
    if !path.exists() {
        let Some(parent) = path.parent() else {
            return Err("Üst dizin bulunamadı.".to_string());
        };
        if !parent.is_dir() {
            return Err("Üst dizin mevcut değil.".to_string());
        }
        std::fs::create_dir_all(path)
            .map_err(|e| format!("İndirme klasörü oluşturulamadı: {e}"))?;
    }
    let canon = std::fs::canonicalize(path)
        .map_err(|e| format!("İndirme klasörü doğrulanamadı: {e}"))?;
    if !canon.is_dir() {
        return Err("Seçilen yol geçerli bir klasör değil.".to_string());
    }
    #[cfg(windows)]
    {
        let s = canon.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            if !stripped.starts_with("UNC\\") {
                return Ok(std::path::PathBuf::from(stripped));
            }
        }
    }
    Ok(canon)
}

/// Yerel klasör seçici diyalog.
/// Windows: `IFileOpenDialog` / `FOS_PICKFOLDERS`, macOS: `osascript` (`choose folder` + `argv`),
/// Linux: `zenity` veya `kdialog`. İptal edilirse veya desteklenmeyen platformda `None` döner.
pub fn pick_folder_dialog(initial_dir: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
            FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
        };

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return None;
            }
            struct ComGuard(bool);
            impl Drop for ComGuard {
                fn drop(&mut self) {
                    if self.0 {
                        unsafe { CoUninitialize() };
                    }
                }
            }
            let _com = ComGuard(should_uninit);

            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut opts = dialog.GetOptions().unwrap_or_default();
            opts |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            dialog.SetOptions(opts).ok()?;
            let title = HSTRING::from("İndirme klasörünü seçin");
            let _ = dialog.SetTitle(&title);

            if let Some(dir) = initial_dir.filter(|p| p.is_dir()) {
                let dir_str = HSTRING::from(dir.as_os_str());
                if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir_str, None) {
                    let _ = dialog.SetFolder(&item);
                }
            }

            if dialog.Show(None).is_err() {
                return None;
            }
            let result = dialog.GetResult().ok()?;
            let pwstr = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let selected = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0.cast()));
            selected.map(std::path::PathBuf::from)
        }
    }
    #[cfg(target_os = "macos")]
    {
        let args = build_osascript_folder_picker_args(initial_dir.filter(|p| p.is_dir()));
        match unix_cmd::run_picker("/usr/bin/osascript", &args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => {
                parse_picker_folder_output(&out).filter(|p| p.is_dir())
            }
            unix_cmd::PickerRun::CanceledOrFailed | unix_cmd::PickerRun::NotFound => None,
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
    {
        let init = initial_dir.filter(|p| p.is_dir());
        let zenity_args = build_zenity_folder_picker_args(init);
        match unix_cmd::run_picker("zenity", &zenity_args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => {
                return parse_picker_folder_output(&out).filter(|p| p.is_dir());
            }
            unix_cmd::PickerRun::CanceledOrFailed => return None,
            unix_cmd::PickerRun::NotFound => {}
        }
        let kdialog_args = build_kdialog_folder_picker_args(init);
        match unix_cmd::run_picker("kdialog", &kdialog_args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => {
                parse_picker_folder_output(&out).filter(|p| p.is_dir())
            }
            unix_cmd::PickerRun::CanceledOrFailed | unix_cmd::PickerRun::NotFound => None,
        }
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "ios"), not(target_os = "android")))))]
    {
        let _ = initial_dir;
        None
    }
}

/// Dışa aktarılacak yer imi HTML dosya yolunu doğrular.
pub fn validate_bookmark_export_path(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("Dosya yolu boş olamaz.".to_string());
    }
    if path.to_string_lossy().contains('\0') {
        return Err("Dosya yolu geçersiz karakter içeriyor.".to_string());
    }
    if !path.is_absolute() {
        return Err("Dışa aktarma yolu mutlak olmalıdır.".to_string());
    }
    if path.is_dir() {
        return Err("Seçilen yol bir dosya değil, klasör.".to_string());
    }
    let Some(parent) = path.parent() else {
        return Err("Hedef üst klasör bulunamadı.".to_string());
    };
    if !parent.is_dir() {
        return Err("Hedef klasör mevcut değil.".to_string());
    }
    Ok(path.to_path_buf())
}

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn build_zenity_save_args(
    title: &str,
    default_filename: &str,
) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("--file-selection"),
        std::ffi::OsString::from("--save"),
        std::ffi::OsString::from("--confirm-overwrite"),
        std::ffi::OsString::from(format!("--title={title}")),
        std::ffi::OsString::from(format!("--filename={default_filename}")),
        std::ffi::OsString::from("--file-filter=HTML dosyaları | *.html *.htm"),
    ]
}

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn build_kdialog_save_args(
    title: &str,
    default_filename: &str,
) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("--getsavefilename"),
        std::ffi::OsString::from(default_filename),
        std::ffi::OsString::from("*.html *.htm|HTML dosyaları"),
        std::ffi::OsString::from("--title"),
        std::ffi::OsString::from(title),
    ]
}

#[cfg(any(all(unix, not(target_os = "ios"), not(target_os = "android")), test))]
fn build_kdialog_overwrite_confirm_args(
    title: &str,
    target_path: &std::path::Path,
) -> Vec<std::ffi::OsString> {
    let prompt = format!(
        "{} zaten var. Üzerine yazılsın mı?",
        target_path.display()
    );
    vec![
        std::ffi::OsString::from("--yesno"),
        std::ffi::OsString::from(prompt),
        std::ffi::OsString::from("--title"),
        std::ffi::OsString::from(title),
    ]
}

/// Yerel "Farklı Kaydet" diyalogu (üzerine yazma onaylı).
/// Windows: `IFileSaveDialog` + `FOS_OVERWRITEPROMPT` + sahip pencere (`owner`).
/// Not: `COMDLG_FILTERSPEC`/`SetFileTypes` için `Win32_UI_Shell_Common` özelliği gerekir;
/// bağımlılık eklenmediği için `SetDefaultExtension` ile uzantı ayarlanır.
/// macOS: `osascript` `choose file name`, Linux: `zenity --save --confirm-overwrite` /
/// `kdialog --getsavefilename` (hedef varsa açık `--yesno` üzerine yazma onayı).
pub fn save_file_dialog(
    owner: Option<&winit::window::Window>,
    title: &str,
    default_filename: &str,
    default_ext: &str,
) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
            FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
        };

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return None;
            }
            struct ComGuard(bool);
            impl Drop for ComGuard {
                fn drop(&mut self) {
                    if self.0 {
                        unsafe { CoUninitialize() };
                    }
                }
            }
            let _com = ComGuard(should_uninit);

            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut opts = dialog.GetOptions().unwrap_or_default();
            opts |= FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            dialog.SetOptions(opts).ok()?;
            let title_h = HSTRING::from(title);
            let _ = dialog.SetTitle(&title_h);
            let file_h = HSTRING::from(default_filename);
            let _ = dialog.SetFileName(&file_h);
            if !default_ext.is_empty() {
                let ext_h = HSTRING::from(default_ext.trim_start_matches('.'));
                let _ = dialog.SetDefaultExtension(&ext_h);
            }
            let owner_hwnd = owner
                .and_then(raw_hwnd_isize)
                .map(|raw| HWND(raw as *mut core::ffi::c_void));
            if dialog.Show(owner_hwnd).is_err() {
                return None;
            }
            let result = dialog.GetResult().ok()?;
            let pwstr = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let selected = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0.cast()));
            selected.map(std::path::PathBuf::from)
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (owner, default_ext);
        const SCRIPT: &str = "on run argv\n\
set chosen to choose file name with prompt (item 1 of argv) default name (item 2 of argv)\n\
return POSIX path of chosen\n\
end run";
        let args = vec![
            std::ffi::OsString::from("-e"),
            std::ffi::OsString::from(SCRIPT),
            std::ffi::OsString::from("--"),
            std::ffi::OsString::from(title),
            std::ffi::OsString::from(default_filename),
        ];
        match unix_cmd::run_picker("/usr/bin/osascript", &args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => parse_picker_folder_output(&out),
            unix_cmd::PickerRun::CanceledOrFailed | unix_cmd::PickerRun::NotFound => None,
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
    {
        let _ = (owner, default_ext);
        let zenity_args = build_zenity_save_args(title, default_filename);
        match unix_cmd::run_picker("zenity", &zenity_args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => return parse_picker_folder_output(&out),
            unix_cmd::PickerRun::CanceledOrFailed => return None,
            unix_cmd::PickerRun::NotFound => {}
        }
        let kdialog_args = build_kdialog_save_args(title, default_filename);
        let selected = match unix_cmd::run_picker("kdialog", &kdialog_args, MAX_PICKER_OUTPUT_BYTES)
        {
            unix_cmd::PickerRun::Selected(out) => parse_picker_folder_output(&out)?,
            unix_cmd::PickerRun::CanceledOrFailed | unix_cmd::PickerRun::NotFound => return None,
        };
        if selected.exists() {
            let confirm_args = build_kdialog_overwrite_confirm_args(title, &selected);
            if !matches!(
                unix_cmd::run_picker("kdialog", &confirm_args, MAX_PICKER_OUTPUT_BYTES),
                unix_cmd::PickerRun::Selected(_)
            ) {
                return None;
            }
        }
        Some(selected)
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "ios"), not(target_os = "android")))))]
    {
        let _ = (owner, title, default_filename, default_ext);
        None
    }
}

/// Yerel "Dosya Aç" diyalogu (yalnızca mevcut dosya seçilir).
/// Windows'ta sahip pencere (`owner`) modal bağ olarak iletilir.
pub fn open_file_dialog(
    owner: Option<&winit::window::Window>,
    title: &str,
) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
            FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
        };

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return None;
            }
            struct ComGuard(bool);
            impl Drop for ComGuard {
                fn drop(&mut self) {
                    if self.0 {
                        unsafe { CoUninitialize() };
                    }
                }
            }
            let _com = ComGuard(should_uninit);

            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut opts = dialog.GetOptions().unwrap_or_default();
            opts |= FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            dialog.SetOptions(opts).ok()?;
            let title_h = HSTRING::from(title);
            let _ = dialog.SetTitle(&title_h);
            let owner_hwnd = owner
                .and_then(raw_hwnd_isize)
                .map(|raw| HWND(raw as *mut core::ffi::c_void));
            if dialog.Show(owner_hwnd).is_err() {
                return None;
            }
            let result = dialog.GetResult().ok()?;
            let pwstr = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let selected = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0.cast()));
            selected.map(std::path::PathBuf::from)
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = owner;
        const SCRIPT: &str = "on run argv\n\
set chosen to choose file with prompt (item 1 of argv) of type {\"public.html\"}\n\
return POSIX path of chosen\n\
end run";
        let args = vec![
            std::ffi::OsString::from("-e"),
            std::ffi::OsString::from(SCRIPT),
            std::ffi::OsString::from("--"),
            std::ffi::OsString::from(title),
        ];
        match unix_cmd::run_picker("/usr/bin/osascript", &args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => {
                parse_picker_folder_output(&out).filter(|p| p.is_file())
            }
            unix_cmd::PickerRun::CanceledOrFailed | unix_cmd::PickerRun::NotFound => None,
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
    {
        let _ = owner;
        let zenity_args = vec![
            std::ffi::OsString::from("--file-selection"),
            std::ffi::OsString::from(format!("--title={title}")),
            std::ffi::OsString::from("--file-filter=HTML dosyaları | *.html *.htm"),
        ];
        match unix_cmd::run_picker("zenity", &zenity_args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => {
                return parse_picker_folder_output(&out).filter(|p| p.is_file());
            }
            unix_cmd::PickerRun::CanceledOrFailed => return None,
            unix_cmd::PickerRun::NotFound => {}
        }
        let kdialog_args = vec![
            std::ffi::OsString::from("--getopenfilename"),
            std::ffi::OsString::from("."),
            std::ffi::OsString::from("*.html *.htm|HTML dosyaları"),
            std::ffi::OsString::from("--title"),
            std::ffi::OsString::from(title),
        ];
        match unix_cmd::run_picker("kdialog", &kdialog_args, MAX_PICKER_OUTPUT_BYTES) {
            unix_cmd::PickerRun::Selected(out) => {
                parse_picker_folder_output(&out).filter(|p| p.is_file())
            }
            unix_cmd::PickerRun::CanceledOrFailed | unix_cmd::PickerRun::NotFound => None,
        }
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "ios"), not(target_os = "android")))))]
    {
        let _ = (owner, title);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_bounded_utf16_stops_at_first_null() {
        let data: Vec<u16> = "merhaba\0gizli"
            .encode_utf16()
            .collect();
        assert_eq!(decode_bounded_utf16(&data), "merhaba");
    }

    #[test]
    fn decode_bounded_utf16_handles_missing_null_terminator() {
        let data: Vec<u16> = "oxibrowser".encode_utf16().collect();
        assert_eq!(decode_bounded_utf16(&data), "oxibrowser");
    }

    #[test]
    fn decode_bounded_utf16_handles_empty_buffer() {
        assert_eq!(decode_bounded_utf16(&[]), "");
        assert_eq!(decode_bounded_utf16(&[0]), "");
    }

    #[test]
    fn decode_bounded_utf16_preserves_turkish_characters() {
        let expected = "çğıİöşüÇĞÖŞÜ";
        let data: Vec<u16> = expected
            .encode_utf16()
            .chain(core::iter::once(0))
            .collect();
        assert_eq!(decode_bounded_utf16(&data), expected);
    }

    struct TempFileGuard(std::path::PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn validate_existing_file_path_accepts_file_and_rejects_dir_or_missing() {
        let dir = std::env::temp_dir().join(format!("oxibrowser-winfocus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _guard = TempFileGuard(dir.clone());

        let file = dir.join("sample.txt");
        std::fs::write(&file, b"ok").unwrap();

        assert!(validate_existing_file_path(&file).is_some());
        assert!(validate_existing_file_path(&dir).is_none());
        let missing = dir.join("nonexistent-xyz.bin");
        assert!(validate_existing_file_path(&missing).is_none());
        assert!(!show_in_folder(&missing));
        assert!(validate_existing_file_path(std::path::Path::new("")).is_none());
    }

    #[test]
    fn validate_download_dir_handles_valid_new_relative_file_and_empty() {
        let dir = std::env::temp_dir().join(format!("oxibrowser-dldir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _guard = TempFileGuard(dir.clone());

        assert!(validate_download_dir(&dir).is_ok());

        let nested = dir.join("alt-indirilenler");
        let created = validate_download_dir(&nested).expect("alt klasör oluşturulmalı");
        assert!(created.is_dir());

        let file = dir.join("dosya.txt");
        std::fs::write(&file, b"x").unwrap();
        assert!(validate_download_dir(&file).is_err());

        assert!(validate_download_dir(std::path::Path::new("relative/path")).is_err());
        assert!(validate_download_dir(std::path::Path::new("")).is_err());
        assert!(validate_download_dir(std::path::Path::new("C:\\bad\0dir")).is_err());
    }

    #[test]
    fn compute_snap_rect_splits_work_area_without_covering_taskbar() {
        assert_eq!(
            compute_snap_rect(0, 0, 1920, 1032, SnapSide::Left),
            Some((0, 0, 960, 1032))
        );
        assert_eq!(
            compute_snap_rect(0, 0, 1920, 1032, SnapSide::Right),
            Some((960, 0, 960, 1032))
        );
        assert_eq!(compute_snap_rect(100, 50, 100, 800, SnapSide::Left), None);
    }

    #[test]
    fn classify_nc_hit_handles_states_edges_corners_max_and_caption() {
        let base = NcHitGeometry {
            win_w: 1000,
            win_h: 700,
            resize_border: 6,
            is_maximized: false,
            is_fullscreen: false,
            menu_open: false,
            max_btn: NcRect { x: 908, y: 0, w: 46, h: 40 },
            caption_rects: vec![
                NcRect { x: 400, y: 0, w: 462, h: 40 },
                NcRect { x: 862, y: 0, w: 46, h: 40 },
            ],
        };

        // 4 köşe
        assert_eq!(classify_nc_hit(0, 0, &base), NcHitResult::ResizeTopLeft);
        assert_eq!(classify_nc_hit(999, 0, &base), NcHitResult::ResizeTopRight);
        assert_eq!(classify_nc_hit(0, 699, &base), NcHitResult::ResizeBottomLeft);
        assert_eq!(classify_nc_hit(999, 699, &base), NcHitResult::ResizeBottomRight);

        // 4 kenar
        assert_eq!(classify_nc_hit(500, 0, &base), NcHitResult::ResizeTop);
        assert_eq!(classify_nc_hit(500, 699, &base), NcHitResult::ResizeBottom);
        assert_eq!(classify_nc_hit(0, 350, &base), NcHitResult::ResizeLeft);
        assert_eq!(classify_nc_hit(999, 350, &base), NcHitResult::ResizeRight);

        // MaxButton (resize_border dışında) ve Caption ve Client
        assert_eq!(classify_nc_hit(925, 20, &base), NcHitResult::MaxButton);
        assert_eq!(classify_nc_hit(500, 20, &base), NcHitResult::Caption);
        assert_eq!(classify_nc_hit(100, 20, &base), NcHitResult::Client);
        assert_eq!(classify_nc_hit(500, 200, &base), NcHitResult::Client);

        // Ekran dışı koordinatlar Client döner
        assert_eq!(classify_nc_hit(-5, 20, &base), NcHitResult::Client);
        assert_eq!(classify_nc_hit(1005, 20, &base), NcHitResult::Client);

        // Maximized: resize border kapalı, üst kenar MaxButton / Caption olabilir
        let mut max_geom = base.clone();
        max_geom.is_maximized = true;
        assert_eq!(classify_nc_hit(0, 0, &max_geom), NcHitResult::Client);
        assert_eq!(classify_nc_hit(999, 699, &max_geom), NcHitResult::Client);
        assert_eq!(classify_nc_hit(925, 0, &max_geom), NcHitResult::MaxButton);
        assert_eq!(classify_nc_hit(500, 0, &max_geom), NcHitResult::Caption);

        // Fullscreen / menu_open / sıfır ve negatif boyutlar -> her zaman Client
        let mut fs_geom = base.clone();
        fs_geom.is_fullscreen = true;
        assert_eq!(classify_nc_hit(0, 0, &fs_geom), NcHitResult::Client);
        assert_eq!(classify_nc_hit(925, 20, &fs_geom), NcHitResult::Client);
        assert_eq!(classify_nc_hit(500, 20, &fs_geom), NcHitResult::Client);

        let mut menu_geom = base.clone();
        menu_geom.menu_open = true;
        assert_eq!(classify_nc_hit(0, 0, &menu_geom), NcHitResult::Client);
        assert_eq!(classify_nc_hit(925, 20, &menu_geom), NcHitResult::Client);

        let mut zero_geom = base.clone();
        zero_geom.win_w = 0;
        assert_eq!(classify_nc_hit(0, 0, &zero_geom), NcHitResult::Client);

        let mut neg_geom = base;
        neg_geom.win_h = -10;
        assert_eq!(classify_nc_hit(500, 20, &neg_geom), NcHitResult::Client);
    }

    #[test]
    fn decode_lparam_screen_coords_sign_extends_negative_monitors() {
        let neg_x: i16 = -1920;
        let neg_y: i16 = -120;
        let packed = ((neg_x as u16 as u32) | ((neg_y as u16 as u32) << 16)) as i32 as isize;
        assert_eq!(decode_lparam_screen_coords(packed), (-1920, -120));

        let pos_packed = ((640_i16 as u16 as u32) | ((480_i16 as u16 as u32) << 16)) as i32 as isize;
        assert_eq!(decode_lparam_screen_coords(pos_packed), (640, 480));
    }

    #[test]
    fn unix_clipboard_candidates_prioritize_platform_and_session() {
        let mac_r = clipboard_read_candidates(true, false, false);
        assert_eq!(mac_r, vec![("/usr/bin/pbpaste", &[][..])]);
        let mac_w = clipboard_write_candidates(true, false, false);
        assert_eq!(mac_w, vec![("/usr/bin/pbcopy", &[][..])]);

        let wl_x11_r = clipboard_read_candidates(false, true, true);
        assert_eq!(wl_x11_r[0].0, "wl-paste");
        assert_eq!(wl_x11_r[1].0, "xclip");
        assert_eq!(wl_x11_r[2].0, "xsel");

        let x11_only_w = clipboard_write_candidates(false, false, true);
        assert_eq!(x11_only_w[0].0, "xclip");
        assert_eq!(x11_only_w[1].0, "xsel");
        assert!(clipboard_read_candidates(false, false, false).is_empty());
    }

    #[test]
    fn dbus_file_uri_and_picker_helpers_handle_special_chars_safely() {
        let dir = std::env::temp_dir().join(format!("oxibrowser-uri-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _guard = TempFileGuard(dir.clone());
        let file = dir.join("rapor, 1 ş.txt");
        std::fs::write(&file, b"ok").unwrap();
        let canon = validate_existing_file_path(&file).expect("dosya doğrulanmalı");
        let uri = file_uri_for_dbus_show_items(&canon).expect("URI üretilmeli");
        assert!(uri.starts_with("file:///"));
        assert!(!uri.contains(','), "virgül dbus-send için %2C olarak kodlanmalı: {uri}");
        assert!(file_uri_for_dbus_show_items(std::path::Path::new("relative.txt")).is_none());

        assert!(parse_picker_folder_output("").is_none());
        assert!(parse_picker_folder_output("relative/dir\n").is_none());
        assert!(parse_picker_folder_output("/tmp/bad\0dir\n").is_none());
        assert_eq!(
            parse_picker_folder_output(&format!("{}\r\n", dir.display())),
            Some(dir.clone())
        );

        let osa = build_osascript_folder_picker_args(Some(&dir));
        assert_eq!(osa[0], "-e");
        assert!(osa[1].to_string_lossy().contains("on run argv"));
        assert_eq!(osa[2], "--");
        assert_eq!(osa[3], dir.as_os_str());
        assert!(build_osascript_folder_picker_args(None).len() == 2);

        let zen = build_zenity_folder_picker_args(Some(&dir));
        assert!(zen.iter().any(|a| a.to_string_lossy().starts_with("--filename=")));
        assert!(zen.iter().any(|a| a.to_string_lossy().ends_with('/')));

        let kd = build_kdialog_folder_picker_args(Some(&dir));
        assert_eq!(kd[0], "--getexistingdirectory");
        assert_eq!(kd[1], dir.as_os_str());
    }

    #[test]
    fn unix_timeout_budget_and_poll_interval_stay_bounded() {
        use std::time::Duration;
        assert!(UNIX_CLIPBOARD_ATTEMPT_TIMEOUT <= Duration::from_millis(1000));
        assert!(UNIX_CLIPBOARD_TOTAL_BUDGET <= Duration::from_millis(1500));
        assert!(UNIX_DBUS_SHOW_ITEMS_TIMEOUT <= Duration::from_millis(1000));

        assert_eq!(
            remaining_attempt_timeout(UNIX_CLIPBOARD_TOTAL_BUDGET, Duration::ZERO, UNIX_CLIPBOARD_ATTEMPT_TIMEOUT),
            Some(UNIX_CLIPBOARD_ATTEMPT_TIMEOUT)
        );
        assert_eq!(
            remaining_attempt_timeout(UNIX_CLIPBOARD_TOTAL_BUDGET, Duration::from_millis(850), UNIX_CLIPBOARD_ATTEMPT_TIMEOUT),
            Some(Duration::from_millis(150))
        );
        assert_eq!(
            remaining_attempt_timeout(UNIX_CLIPBOARD_TOTAL_BUDGET, UNIX_CLIPBOARD_TOTAL_BUDGET, UNIX_CLIPBOARD_ATTEMPT_TIMEOUT),
            None
        );
        assert_eq!(
            remaining_attempt_timeout(UNIX_CLIPBOARD_TOTAL_BUDGET, Duration::from_secs(5), UNIX_CLIPBOARD_ATTEMPT_TIMEOUT),
            None
        );

        assert_eq!(
            unix_io_poll_interval(Duration::from_millis(1), Duration::from_millis(50)),
            UNIX_IO_POLL_INITIAL
        );
        assert_eq!(
            unix_io_poll_interval(Duration::from_millis(25), Duration::from_millis(50)),
            UNIX_IO_POLL_MAX
        );
        assert_eq!(
            unix_io_poll_interval(Duration::from_millis(25), Duration::from_millis(3)),
            Duration::from_millis(3)
        );
    }

    #[test]
    fn validate_bookmark_export_path_rejects_unsafe_paths_and_accepts_html() {
        let dir = std::env::temp_dir();
        assert!(validate_bookmark_export_path(std::path::Path::new("")).is_err());
        assert!(validate_bookmark_export_path(std::path::Path::new("relative.html")).is_err());
        assert!(validate_bookmark_export_path(&dir).is_err());
        let ok_path = dir.join("oxibrowser-phase50-export-check.html");
        assert_eq!(validate_bookmark_export_path(&ok_path).unwrap(), ok_path);
        let missing_parent = dir.join("nonexistent-dir-oxi-phase50-987654").join("bm.html");
        assert!(validate_bookmark_export_path(&missing_parent).is_err());

        let z_args = build_zenity_save_args("Dışa Aktar", "bm.html");
        assert!(z_args.iter().any(|a| a == "--confirm-overwrite"));
        assert!(z_args
            .iter()
            .any(|a| a.to_string_lossy().contains("*.html *.htm")));
        let k_args = build_kdialog_save_args("Dışa Aktar", "bm.html");
        assert!(k_args.iter().any(|a| a == "--getsavefilename"));
        assert!(k_args
            .iter()
            .any(|a| a.to_string_lossy().contains("*.html *.htm")));
        let kc_args = build_kdialog_overwrite_confirm_args("Dışa Aktar", &ok_path);
        assert!(kc_args.iter().any(|a| a == "--yesno"));
        assert!(kc_args
            .iter()
            .any(|a| a.to_string_lossy().contains("oxibrowser-phase50-export-check.html")));
    }
}
