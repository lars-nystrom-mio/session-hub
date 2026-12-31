//! The window's icon. Slint takes one picture and scales it for both the title bar and the taskbar, so this takes
//! the sizes drawn for each from the program's own resources.
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW,
    SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
};
use windows_sys::core::BOOL;

/// The number build.rs gives the icon.
const ICON: usize = 1;

/// Give this thread's windows the icon. Call it once the window is there.
pub fn set() {
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(set_for), 0) };
}

unsafe extern "system" fn set_for(window: HWND, _: LPARAM) -> BOOL {
    for (kind, size) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
        unsafe {
            let size = GetSystemMetrics(size);
            let program = GetModuleHandleW(std::ptr::null());
            let icon = LoadImageW(
                program,
                ICON as *const u16,
                IMAGE_ICON,
                size,
                size,
                LR_SHARED,
            );
            if !icon.is_null() {
                SendMessageW(window, WM_SETICON, kind as usize, icon as LPARAM);
            }
        }
    }
    1
}
