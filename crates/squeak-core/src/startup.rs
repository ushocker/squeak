//! Starting along with Windows, and running only once.

/// Given to the app when Windows starts it, to keep its window out of the way.
pub const HIDDEN: &str = "--hidden";

#[cfg(not(windows))]
mod system {
    pub fn enabled() -> Option<bool> {
        None
    }

    pub fn set(_: bool) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::{OsStr, c_void};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, HANDLE,
        WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY, RRF_RT_REG_BINARY, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    const NAME: &str = "squeak";
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where the Task Manager keeps what the user switched off there.
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain([0]).collect()
    }

    /// Whether Windows starts the app. `None` means the system can't.
    pub fn enabled() -> Option<bool> {
        let mut state = [0u8; 12];
        let mut size = state.len() as u32;
        let (run, approved, name) = (wide(RUN), wide(APPROVED), wide(NAME));
        // SAFETY: all texts end in zero, and `size` is that of `state`.
        let (exists, known) = unsafe {
            (
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    run.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_ANY,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                ),
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    approved.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_BINARY,
                    null_mut(),
                    state.as_mut_ptr().cast(),
                    &mut size,
                ),
            )
        };
        let switched_off = known == ERROR_SUCCESS && state[0] & 1 == 1;
        Some(exists == ERROR_SUCCESS && !switched_off)
    }

    /// Has Windows start this program, from where it is now, or not any more.
    pub fn set(on: bool) -> io::Result<()> {
        let check = |code| match code {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        };
        let (run, approved, name) = (wide(RUN), wide(APPROVED), wide(NAME));
        // SAFETY: all texts end in zero, and the size given is that of the command.
        unsafe {
            if !on {
                return check(RegDeleteKeyValueW(HKEY_CURRENT_USER, run.as_ptr(), name.as_ptr()));
            }
            let mut command = std::ffi::OsString::from("\"");
            command.push(std::env::current_exe()?);
            command.push("\" ");
            command.push(super::HIDDEN);
            let command = wide(command);
            let size = size_of_val(command.as_slice()) as u32;
            let data: *const c_void = command.as_ptr().cast();
            let code = RegSetKeyValueW(HKEY_CURRENT_USER, run.as_ptr(), name.as_ptr(), REG_SZ, data, size);
            if code != ERROR_SUCCESS {
                return check(code);
            }
            check(RegDeleteKeyValueW(HKEY_CURRENT_USER, approved.as_ptr(), name.as_ptr()))
        }
    }

    /// Proof of being the only running copy of the app.
    pub struct Only(HANDLE);

    // SAFETY: event handles may be used from any thread.
    unsafe impl Send for Only {}

    impl Only {
        /// `None` if the app is already running. With `show`, that copy then shows its window.
        pub fn claim(show: bool) -> Option<Self> {
            const ANY_PROCESS: u32 = u32::MAX;
            let name = wide(r"Local\squeak-show");
            // SAFETY: the name ends in zero. The handle stays open until the program ends.
            unsafe {
                let event = CreateEventW(null(), 0, 0, name.as_ptr());
                let error = GetLastError();
                if event.is_null() {
                    // Otherwise something is odd, but that shouldn't stop us.
                    return (error != ERROR_ACCESS_DENIED).then_some(Only(event));
                }
                if error != ERROR_ALREADY_EXISTS {
                    return Some(Only(event));
                }
                if show {
                    // Windows only lets the program the user just opened come to the front.
                    AllowSetForegroundWindow(ANY_PROCESS);
                    SetEvent(event);
                }
                None
            }
        }

        /// Calls this whenever the user opens the app again.
        pub fn on_reopened(self, show: impl Fn() + Send + 'static) {
            std::thread::spawn(move || {
                let only = self;
                // SAFETY: waits for our own event, which is never closed.
                while unsafe { WaitForSingleObject(only.0, INFINITE) } == WAIT_OBJECT_0 {
                    show();
                }
            });
        }
    }
}

pub use system::*;
