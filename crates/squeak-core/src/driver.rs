//! SteelSeries' Windows mouse driver, `sshid`.
//!
//! The mouse can't do acceleration or angle snapping itself: GG's driver
//! changes the movement on its way to Windows. The driver comes from the user's
//! own copy of GG and is signed by Microsoft. Installing it needs administrator
//! rights; changing its settings doesn't. It forgets them when the mouse is
//! unplugged.

use crate::config::{Dpi, Tracking};
use crate::layout::DeviceProfile;

pub const INF: &str = "sshid.inf";
/// Everything needed to install it. The catalog holds the signature.
pub const FILES: [&str; 3] = [INF, "sshid.cat", "sshid.sys"];

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("acceleration and angle snapping need SteelSeries' mouse driver, which is not installed")]
    Missing,
    #[error("SteelSeries' driver is installed but not active for this mouse; try plugging it in again")]
    NotAttached,
    #[error("the administrator prompt was declined")]
    Declined,
    #[error("Windows refused to change the driver (pnputil code {0})")]
    Refused(u32),
    #[error("there is no SteelSeries mouse driver to remove")]
    NothingToRemove,
    #[error("the driver only exists for Windows")]
    Unsupported,
    #[error("could not talk to Windows about the driver: {0}")]
    Io(#[from] std::io::Error),
}

const SET_SPEEDS: u32 = 0xc0de_0020;
const SET_ACCELERATION: u32 = 0xc0de_0014;
const SET_DECELERATION: u32 = 0xc0de_0018;
const SET_SNAPPING: u32 = 0xc0de_001c;

/// GG's fixed strengths: the most a level of 10 speeds up or slows down, in
/// percent, and the speed where that is reached, in inches per second.
const MAX_SPEEDUP: f32 = 100.0;
const MAX_SLOWDOWN: f32 = 50.0;
const TOP_SPEED: f32 = 12.0;
/// A speed that is never reached, used to switch acceleration off.
const NEVER: u32 = 2_000_000;
const SNAPPING_THRESHOLD: u32 = 3 * 800;

/// The control codes and data that put these settings in the driver.
#[cfg_attr(not(windows), allow(dead_code))]
fn messages(vendor_id: u16, product_id: u16, tracking: &Tracking, dpi: u32) -> Vec<(u32, Vec<u8>)> {
    let message = |code, values: &[u32]| {
        let ids = [u32::from(product_id), u32::from(vendor_id)];
        (code, ids.iter().chain(values).flat_map(|v| v.to_le_bytes()).collect())
    };
    let on = |level: u32| u32::from(level != 0);
    let curve = |level: u32, max: f32, speeds: [u32; 10]| {
        let strength = (max * level as f32 / 10.0) as u32;
        [&[on(level), strength], &speeds[..]].concat()
    };

    let speedup: [u32; 10] = std::array::from_fn(|i| match tracking.acceleration {
        0 => NEVER,
        _ => (TOP_SPEED / 10.0 * (i + 1) as f32 * 1000.0) as u32,
    });
    let slowdown: [u32; 10] = std::array::from_fn(|i| {
        let share = (10 - i) as f32 / 10.0;
        ((1.0 - share.sqrt()) * (TOP_SPEED * tracking.deceleration as f32 * 0.1) * 1000.0) as u32
    });
    vec![
        // Both DPI values are the same, and the first one is active.
        message(SET_SPEEDS, &[dpi, dpi, 1, 0]),
        message(SET_ACCELERATION, &curve(tracking.acceleration, MAX_SPEEDUP, speedup)),
        message(SET_DECELERATION, &curve(tracking.deceleration, MAX_SLOWDOWN, slowdown)),
        message(SET_SNAPPING, &[on(tracking.angle_snapping), tracking.angle_snapping, SNAPPING_THRESHOLD]),
    ]
}

/// Puts the settings in the driver. Without a driver, that is only a problem if
/// there is something to switch on. Does nothing on other systems.
pub fn tune(device: &DeviceProfile, tracking: &Tracking, dpi: &Dpi) -> Result<(), DriverError> {
    #[cfg(windows)]
    {
        let active = (dpi.active.max(1) as usize - 1).min(dpi.levels.len().saturating_sub(1));
        // The driver divides by this, so a zero would crash Windows.
        let dpi = dpi.levels.get(active).copied().unwrap_or(800).clamp(100, 18000);
        let sent = windows::send(&messages(device.vendor_id, device.product_id, tracking, dpi));
        match sent {
            Err(DriverError::Missing | DriverError::NotAttached) if *tracking == Tracking::default() => Ok(()),
            sent => sent,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (device, tracking, dpi);
        Ok(())
    }
}

/// Finds the names Windows gave to installed copies of the driver, in the output
/// of `pnputil /enum-drivers`. Its labels are translated, so only the file names
/// count: each driver lists its `oemN.inf` right before its original name.
#[cfg_attr(not(windows), allow(dead_code))]
fn installed_names(listing: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut latest = None;
    for word in listing.split_whitespace() {
        let word = word.to_ascii_lowercase();
        if word.strip_prefix("oem").and_then(|w| w.strip_suffix(".inf")).is_some_and(|n| n.parse::<u32>().is_ok()) {
            latest = Some(word);
        } else if word == INF {
            found.extend(latest.take());
        }
    }
    found
}

#[cfg(windows)]
pub use windows::{install, installed, uninstall};

#[cfg(not(windows))]
mod elsewhere {
    use super::DriverError;
    use std::path::Path;

    pub fn installed() -> bool {
        false
    }

    pub fn install(_: &Path) -> Result<bool, DriverError> {
        Err(DriverError::Unsupported)
    }

    pub fn uninstall() -> Result<bool, DriverError> {
        Err(DriverError::Unsupported)
    }
}
#[cfg(not(windows))]
pub use elsewhere::{install, installed, uninstall};

#[cfg(windows)]
mod windows {
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    use super::{DriverError, INF, installed_names};

    const RESTART_NEEDED: [u32; 2] = [3010, 1641];
    const ALREADY_UP_TO_DATE: u32 = 259;

    fn open() -> Result<File, DriverError> {
        OpenOptions::new().read(true).write(true).open(r"\\.\SSengine").map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => DriverError::Missing,
            _ => e.into(),
        })
    }

    pub(super) fn send(messages: &[(u32, Vec<u8>)]) -> Result<(), DriverError> {
        let driver = open()?;
        for (code, data) in messages {
            let mut returned = 0;
            // SAFETY: the handle is open, and the pointer and length describe
            // `data`, which outlives this synchronous call. Nothing is read back.
            let ok = unsafe {
                DeviceIoControl(
                    driver.as_raw_handle(),
                    *code,
                    data.as_ptr().cast(),
                    data.len() as u32,
                    null_mut(),
                    0,
                    &mut returned,
                    null_mut(),
                )
            };
            if ok == 0 {
                return Err(DriverError::NotAttached);
            }
        }
        Ok(())
    }

    /// Whether Windows has the driver. Can take a second.
    pub fn installed() -> bool {
        // It only runs while a mouse is plugged in, so also look for its files.
        !matches!(open(), Err(DriverError::Missing)) || names().is_ok_and(|names| !names.is_empty())
    }

    fn names() -> Result<Vec<String>, DriverError> {
        let listing = Command::new(pnputil()?).arg("/enum-drivers").creation_flags(CREATE_NO_WINDOW).output()?;
        Ok(installed_names(&String::from_utf8_lossy(&listing.stdout)))
    }

    /// Installs the driver from a folder with its files, after Windows asks for
    /// permission. Windows checks the signature. Returns whether it needs a restart.
    pub fn install(folder: &Path) -> Result<bool, DriverError> {
        let inf = folder.join(INF);
        if !inf.is_file() {
            return Err(io::Error::from(io::ErrorKind::NotFound).into());
        }
        // Windows paths can't contain quotes, so this can't be split up.
        pnputil_as_admin(&format!("/add-driver \"{}\" /install", inf.display()))
    }

    /// Removes the driver from Windows. Returns whether it needs a restart.
    pub fn uninstall() -> Result<bool, DriverError> {
        let names = names()?;
        if names.is_empty() {
            return Err(DriverError::NothingToRemove);
        }
        let mut restart = false;
        for name in names {
            restart |= pnputil_as_admin(&format!("/delete-driver {name} /uninstall"))?;
        }
        Ok(restart)
    }

    /// The full path, so that nothing else with this name can run as administrator.
    fn pnputil() -> Result<PathBuf, DriverError> {
        let mut buffer = [0u16; 260];
        // SAFETY: the length passed is that of the buffer.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if len == 0 || len >= buffer.len() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])).join("pnputil.exe"))
    }

    fn pnputil_as_admin(arguments: &str) -> Result<bool, DriverError> {
        let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
        let (verb, file, arguments) = (wide("runas".as_ref()), wide(pnputil()?.as_os_str()), wide(arguments.as_ref()));
        // SAFETY: all-zero is valid for this plain C struct.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = arguments.as_ptr();
        info.lpDirectory = null();
        info.nShow = SW_HIDE;
        // SAFETY: the strings end in zero and live until after the call.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            let error = io::Error::last_os_error();
            let declined = error.raw_os_error() == Some(ERROR_CANCELLED as i32);
            return Err(if declined { DriverError::Declined } else { error.into() });
        }
        if info.hProcess.is_null() {
            return Err(io::Error::other("pnputil did not start").into());
        }
        let mut code = u32::MAX;
        // SAFETY: the flag above makes us the owner of this process handle.
        let finished = unsafe {
            let finished = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
                && GetExitCodeProcess(info.hProcess, &mut code) != 0;
            CloseHandle(info.hProcess);
            finished
        };
        match code {
            _ if !finished => Err(io::Error::other("lost track of pnputil").into()),
            0 | ALREADY_UP_TO_DATE => Ok(false),
            code if RESTART_NEEDED.contains(&code) => Ok(true),
            code => Err(DriverError::Refused(code)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(data: &[u8]) -> Vec<u32> {
        data.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
    }

    #[test]
    fn messages_match_what_gg_sends() {
        let tracking = Tracking { acceleration: 5, deceleration: 10, angle_snapping: 4 };
        let sent = messages(0x1038, 0x1852, &tracking, 800);
        let ids = [0x1852, 0x1038];
        let expect = |i: usize, code, values: &[u32]| {
            assert_eq!(sent[i].0, code);
            assert_eq!(words(&sent[i].1), [&ids, values].concat());
        };
        expect(0, 0xc0de0020, &[800, 800, 1, 0]);
        expect(1, 0xc0de0014, &[1, 50, 1200, 2400, 3600, 4800, 6000, 7200, 8400, 9600, 10800, 12000]);
        expect(2, 0xc0de0018, &[1, 50, 0, 615, 1266, 1960, 2704, 3514, 4410, 5427, 6633, 8205]);
        expect(3, 0xc0de001c, &[1, 4, 2400]);
        assert_eq!(sent.iter().map(|(_, d)| d.len()).collect::<Vec<_>>(), [24, 56, 56, 20]);
    }

    #[test]
    fn off_means_off() {
        let sent = messages(0x1038, 0x1852, &Tracking::default(), 800);
        assert_eq!(words(&sent[1].1)[2..], [&[0, 0][..], &[2_000_000; 10]].concat());
        assert_eq!(words(&sent[2].1)[2..], [0; 12]);
        assert_eq!(words(&sent[3].1)[2..4], [0, 0]);
    }

    #[test]
    fn finds_the_driver_in_any_language() {
        let listing = "Veröffentlichter Name: oem7.inf\r\nOriginalname: other.inf\r\n\r\n\
                       Veröffentlichter Name: oem12.inf\r\nOriginalname: SSHID.inf\r\nAnbieter: SteelSeries ApS\r\n\
                       Veröffentlichter Name: oem13.inf\r\nOriginalname: ssdevfactory.inf";
        assert_eq!(installed_names(listing), ["oem12.inf"]);
        assert!(installed_names("no drivers").is_empty());
    }
}
