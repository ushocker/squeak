//! Sees signal keys with a keyboard hook and types with `SendInput`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, MSG, SetWindowsHookExW,
    WH_KEYBOARD_LL,
};

use super::{Event, Output};
use crate::keys::scan_code;
use crate::macros::{Direction, Input, signal_button};

/// Buttons whose signals belong to us, one bit each.
static CLAIMED: AtomicU32 = AtomicU32::new(0);
static EVENTS: Mutex<Option<Sender<Event>>> = Mutex::new(None);

pub fn claim(buttons: u32) {
    CLAIMED.store(buttons, Relaxed);
}

/// Windows calls this for every key on every keyboard, and waits for it.
unsafe extern "system" fn on_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    const VK_F13: u32 = 0x7c;
    const USB_F13: u32 = 0x68;
    if code == HC_ACTION as i32 {
        // SAFETY: for this code, Windows passes a valid key event.
        let key = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        let button =
            key.vkCode.checked_sub(VK_F13).and_then(|n| u8::try_from(n + USB_F13).ok()).and_then(signal_button);
        if let Some(button) = button
            && key.flags & LLKHF_INJECTED == 0
            && CLAIMED.load(Relaxed) & 1 << button != 0
        {
            if let Some(events) = &*EVENTS.lock().unwrap() {
                // Only fails while squeak closes.
                let _ = events.send(Event::Signal { button, pressed: key.flags & LLKHF_UP == 0 });
            }
            // Programs shouldn't see the signal.
            return 1;
        }
    }
    // SAFETY: passes on what Windows gave us; the first parameter is ignored.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) }
}

/// Starts watching for signals. Lasts until the program ends.
pub fn listen(events: Sender<Event>) -> Result<(), String> {
    *EVENTS.lock().unwrap() = Some(events);
    let (done, result) = channel();
    std::thread::spawn(move || {
        // SAFETY: `on_key` has the right signature and lives in this program. The
        // hook needs a message loop on its thread, which follows.
        unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), GetModuleHandleW(std::ptr::null()), 0);
            let error = std::io::Error::last_os_error();
            // The receiver waits for this.
            let _ =
                done.send(if hook.is_null() { Err(format!("macros can't watch the mouse: {error}")) } else { Ok(()) });
            if !hook.is_null() {
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {}
            }
        }
    });
    result.recv().unwrap_or_else(|_| Err("macros can't watch the mouse".into()))
}

pub struct Keyboard;

impl Keyboard {
    pub fn new() -> Result<Self, String> {
        Ok(Keyboard)
    }
}

fn send(kind: u32, data: INPUT_0) {
    let input = INPUT { r#type: kind, Anonymous: data };
    // SAFETY: one valid input of the given size. Windows refuses it while a
    // program running as administrator is in front, which can't be helped.
    unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
}

fn send_mouse(flags: u32, data: i32) {
    let mi = MOUSEINPUT { dx: 0, dy: 0, mouseData: data as _, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    send(INPUT_MOUSE, INPUT_0 { mi });
}

fn send_key(virtual_key: u16, scan: u16, flags: u32, pressed: bool) {
    let flags = flags | if pressed { 0 } else { KEYEVENTF_KEYUP };
    send(
        INPUT_KEYBOARD,
        INPUT_0 { ki: KEYBDINPUT { wVk: virtual_key, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    );
}

impl Output for Keyboard {
    fn set(&mut self, input: Input, pressed: bool) {
        const PAUSE: u8 = 0x48;
        const VK_PAUSE: u16 = 0x13;
        match input {
            Input::Key(PAUSE) => send_key(VK_PAUSE, 0, 0, pressed),
            // Games often only listen to scan codes.
            Input::Key(code) => {
                if let Some((scan, extended)) = scan_code(code) {
                    let prefix = if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
                    send_key(0, scan.into(), KEYEVENTF_SCANCODE | prefix, pressed);
                }
            }
            Input::Media(code) => {
                let key = match code {
                    0xcd => 0xb3,
                    0xb5 => 0xb0,
                    0xb6 => 0xb1,
                    0xb7 => 0xb2,
                    0xe2 => 0xad,
                    0xe9 => 0xaf,
                    0xea => 0xae,
                    _ => return,
                };
                send_key(key, 0, KEYEVENTF_EXTENDEDKEY, pressed);
            }
            Input::Button(n) => {
                let (down, up, data) = match n {
                    1 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                    2 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                    3 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                    4 | 5 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, i32::from(n) - 3),
                    _ => return,
                };
                send_mouse(if pressed { down } else { up }, data);
            }
        }
    }

    fn scroll(&mut self, direction: Direction) {
        const NOTCH: i32 = 120;
        let (flags, data) = match direction {
            Direction::Up => (MOUSEEVENTF_WHEEL, NOTCH),
            Direction::Down => (MOUSEEVENTF_WHEEL, -NOTCH),
            Direction::Left => (MOUSEEVENTF_HWHEEL, -NOTCH),
            Direction::Right => (MOUSEEVENTF_HWHEEL, NOTCH),
        };
        send_mouse(flags, data);
    }
}
