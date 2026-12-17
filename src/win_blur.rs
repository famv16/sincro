//! Background blur behind the window on Windows.
//!
//! niri (Linux/Wayland) blurs the wallpaper for Sincro through a compositor
//! window rule. Windows has no such rule: the application has to ask DWM for
//! a backdrop. On Windows 11 (22H2+) we request the Acrylic backdrop and
//! extend the DWM frame into the client area so it shows through our
//! semitransparent surfaces. On older Windows the calls fail silently and the
//! window simply stays without blur.

/// Ask DWM for an Acrylic backdrop behind the Sincro window.
///
/// Returns `true` once the window was found and configured (or on systems
/// that need no configuration). On Windows the window may not exist yet, so
/// callers retry while it returns `false`.
pub fn apply() -> bool {
    #[cfg(windows)]
    {
        imp::apply()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Controls::MARGINS;
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

    fn find_sincro_window() -> Option<HWND> {
        let title: Vec<u16> = "Sincro".encode_utf16().chain(Some(0)).collect();
        let hwnd = unsafe { FindWindowW(core::ptr::null(), title.as_ptr()) };
        (!hwnd.is_null()).then_some(hwnd)
    }

    pub fn apply() -> bool {
        let Some(hwnd) = find_sincro_window() else {
            return false;
        };
        unsafe {
            let dark: i32 = 1;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                &dark as *const i32 as *const c_void,
                core::mem::size_of::<i32>() as u32,
            );
            let backdrop: i32 = DWMSBT_TRANSIENTWINDOW;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE as u32,
                &backdrop as *const i32 as *const c_void,
                core::mem::size_of::<i32>() as u32,
            );
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
        true
    }
}
