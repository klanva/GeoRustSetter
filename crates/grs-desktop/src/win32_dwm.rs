use raw_window_handle::HasWindowHandle;

/// Synchronize the native OS window titlebar and border chrome with the active UI theme.
///
/// On Windows 10/11 this updates `DWMWA_USE_IMMERSIVE_DARK_MODE` (`20`, fallback `19`) and
/// Windows 11 caption/text/border colors (`35`, `36`, `34`) using `COLORREF 0x00BBGGRR`, then
/// triggers a non-client frame refresh. On non-Windows platforms this is a clean no-op.
pub fn apply_native_window_chrome(
    handle: &impl HasWindowHandle,
    dark: bool,
    caption_rgb: [u8; 3],
    text_rgb: [u8; 3],
    border_rgb: [u8; 3],
) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::RawWindowHandle;
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, SendMessageW, SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE,
            SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_NCACTIVATE,
        };

        const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: u32 = 19;
        const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
        const DWMWA_BORDER_COLOR: u32 = 34;
        const DWMWA_CAPTION_COLOR: u32 = 35;
        const DWMWA_TEXT_COLOR: u32 = 36;

        let Ok(win_handle) = handle.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win32) = win_handle.as_raw() else {
            return;
        };

        let hwnd = win32.hwnd.get() as HWND;
        let dark_flag: i32 = if dark { 1 } else { 0 };
        let caption = rgb_to_colorref(caption_rgb);
        let text = rgb_to_colorref(text_rgb);
        let border = rgb_to_colorref(border_rgb);

        unsafe {
            let hr = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_flag as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            if hr != 0 {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1,
                    (&dark_flag as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }

            // Windows 11 22000+ color attributes; silently ignored on Windows 10.
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                (&caption as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                (&text as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );

            let _ = SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );

            if GetForegroundWindow() == hwnd {
                let _ = SendMessageW(hwnd, WM_NCACTIVATE, 0, 0);
                let _ = SendMessageW(hwnd, WM_NCACTIVATE, 1, 0);
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (handle, dark, caption_rgb, text_rgb, border_rgb);
    }
}

#[cfg(target_os = "windows")]
#[inline]
const fn rgb_to_colorref(rgb: [u8; 3]) -> u32 {
    (rgb[0] as u32) | ((rgb[1] as u32) << 8) | ((rgb[2] as u32) << 16)
}
