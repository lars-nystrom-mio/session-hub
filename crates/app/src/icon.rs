//! The window's icon. Slint takes one picture and scales it for both the title bar and the taskbar, so this takes
//! the sizes drawn for each from the program's own resources.
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED,
    LoadImageW, SM_CXICON, SM_CXSMICON, SYSTEM_METRICS_INDEX, SendMessageW, WM_SETICON,
};
use windows_sys::core::BOOL;

/// The number build.rs gives the icon.
const ICON: usize = 1;

/// For the title bar with `SM_CXSMICON`, and larger with `SM_CXICON`. Null if it is missing.
pub fn load(size: SYSTEM_METRICS_INDEX) -> HICON {
    unsafe {
        let size = GetSystemMetrics(size);
        let program = GetModuleHandleW(std::ptr::null());
        LoadImageW(
            program,
            ICON as *const u16,
            IMAGE_ICON,
            size,
            size,
            LR_SHARED,
        )
    }
}

/// Give this thread's windows the icon. Call it once the window is there.
pub fn set() {
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(set_for), 0) };
}

unsafe extern "system" fn set_for(window: HWND, _: LPARAM) -> BOOL {
    for (kind, size) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
        let icon = load(size);
        if !icon.is_null() {
            unsafe { SendMessageW(window, WM_SETICON, kind as usize, icon as LPARAM) };
        }
    }
    1
}
