//! Notifications on the desktop, through an icon by the clock. Windows shows what the icon says as a banner, and tells
//! when the person clicks it. That needs nothing installed or registered, unlike the newer kind of notification.
//!
//! All of it is on the window's own thread. Slint's loop there hands over the messages for the icon too.
use crate::icon;
use crate::window::open_told;
use std::cell::Cell;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_LARGE_ICON, NIIF_RESPECT_QUIET_TIME, NIIF_USER,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, EnumThreadWindows, GW_OWNER, GetWindow, HWND_MESSAGE,
    IsIconic, IsWindowVisible, RegisterClassW, SM_CXICON, SM_CXSMICON, SW_RESTORE,
    SetForegroundWindow, ShowWindow, WM_APP, WM_LBUTTONUP, WNDCLASSW,
};
use windows_sys::core::BOOL;
use windows_sys::w;

/// What Windows sends when something happens to the icon.
const ICON: u32 = WM_APP + 1;

thread_local! {
    /// The window that hears of the icon. It is never seen, and null until it is needed.
    static EAR: Cell<HWND> = const { Cell::new(null_mut()) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
}

/// Show the icon, or take it away with what it has said.
pub fn turn(on: bool) {
    if on == SHOWN.get() {
        return;
    }
    SHOWN.set(on);
    match on {
        true => add(),
        false => send(NIM_DELETE, &data()),
    };
}

/// Nothing happens while the icon is off. Windows leaves it out when the person wants no notifications.
pub fn say(title: &str, text: &str) {
    if !SHOWN.get() {
        return;
    }
    let mut d = data();
    d.uFlags = NIF_INFO;
    d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME;
    d.hBalloonIcon = icon::load(SM_CXICON);
    fill(&mut d.szInfoTitle, title);
    fill(&mut d.szInfo, text);
    // The icon is gone when Explorer has started again.
    if !send(NIM_MODIFY, &d) && add() {
        send(NIM_MODIFY, &d);
    }
}

/// Bring the window to the front. Windows allows it after a click on the icon or a notification.
pub fn to_front() {
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(bring), 0) };
}

fn add() -> bool {
    let mut d = data();
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = ICON;
    d.hIcon = icon::load(SM_CXSMICON);
    fill(&mut d.szTip, "Session hub");
    send(NIM_ADD, &d)
}

fn send(what: u32, d: &NOTIFYICONDATAW) -> bool {
    unsafe { Shell_NotifyIconW(what, d) != 0 }
}

fn data() -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: ear(),
        uID: 1,
        ..Default::default()
    }
}

fn ear() -> HWND {
    if EAR.get().is_null() {
        let name = w!("session-hub-notify");
        unsafe {
            let program = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(hear),
                hInstance: program,
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassW(&class);
            let parent = HWND_MESSAGE;
            let none = null_mut();
            let ear = CreateWindowExW(
                0,
                name,
                name,
                0,
                0,
                0,
                0,
                0,
                parent,
                none,
                program,
                std::ptr::null(),
            );
            EAR.set(ear);
        }
    }
    EAR.get()
}

unsafe extern "system" fn hear(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message != ICON {
        return unsafe { DefWindowProcW(window, message, w, l) };
    }
    match l as u32 {
        NIN_BALLOONUSERCLICK => {
            to_front();
            // It only fails when the window is closing.
            let _ = slint::invoke_from_event_loop(open_told);
        }
        WM_LBUTTONUP => to_front(),
        _ => {}
    }
    0
}

unsafe extern "system" fn bring(window: HWND, _: LPARAM) -> BOOL {
    unsafe {
        // Menus and tooltips belong to the window, and Slint has hidden ones of its own.
        if IsWindowVisible(window) == 0 || !GetWindow(window, GW_OWNER).is_null() {
            return 1;
        }
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
    0
}

/// As much of the text as there is room for, with a zero after it.
fn fill(room: &mut [u16], text: &str) {
    let most = room.len() - 1;
    let whole: Vec<u16> = text.encode_utf16().collect();
    let cut = whole.len() > most;
    let mut end = if cut { most - 1 } else { whole.len() };
    if cut && (0xD800..0xDC00).contains(&whole[end - 1]) {
        // Not half of a character.
        end -= 1;
    }
    room[..end].copy_from_slice(&whole[..end]);
    if cut {
        room[end] = '…' as u16;
        end += 1;
    }
    room[end..].fill(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_to_its_room() {
        let filled = |text: &str| {
            let mut room = [7; 6];
            fill(&mut room, text);
            let end = room.iter().position(|c| *c == 0).unwrap();
            String::from_utf16(&room[..end]).unwrap()
        };
        assert_eq!(filled(""), "");
        assert_eq!(filled("12345"), "12345");
        assert_eq!(filled("123456"), "1234…");
        assert_eq!(filled("123😀45"), "123…");
    }

    #[test]
    fn there_is_a_window_that_hears_of_the_icon() {
        assert!(!ear().is_null());
    }
}
