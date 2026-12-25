/// Platform odak ve pano (clipboard) yardımcıları.
/// Windows'ta Win32 SetFocus ve CF_UNICODETEXT pano API'lerini kullanır.

#[cfg(windows)]
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
#[cfg(windows)]
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
#[cfg(windows)]
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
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

/// Sistem panosundan UTF-16 metin okur (Windows). Diğer platformlarda `None` döner.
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

            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = core::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Sistem panosuna UTF-16 metin yazar (Windows). Diğer platformlarda `false` döner.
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
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}
