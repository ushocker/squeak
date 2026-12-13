//! Notices SteelSeries GG running. It changes the same mouse, and takes the
//! answers to our commands.

/// What to tell the user about it.
pub const RUNNING: &str = "SteelSeries GG is running, close it first";

/// GG's update service is always there, and leaves the mouse alone.
#[cfg(any(windows, test))]
fn is_gg(program: &str) -> bool {
    ["SteelSeriesGG.exe", "SteelSeriesGGClient.exe", "SteelSeriesEngine.exe"]
        .iter()
        .any(|name| program.eq_ignore_ascii_case(name))
}

#[cfg(not(windows))]
pub fn running() -> bool {
    false
}

#[cfg(windows)]
pub fn running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    // SAFETY: an all-zero entry is valid; its size is set as required. The
    // handle is checked, and closed once.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if list == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(list, &mut entry) != 0;
        let mut found = false;
        while more && !found {
            let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            found = is_gg(&String::from_utf16_lossy(&entry.szExeFile[..end]));
            more = Process32NextW(list, &mut entry) != 0;
        }
        CloseHandle(list);
        found
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn knows_which_programs_get_in_the_way() {
        assert!(super::is_gg("steelseriesengine.exe") && super::is_gg("SteelSeriesGG.exe"));
        assert!(!super::is_gg("SteelSeriesGGUpdateService.exe") && !super::is_gg("squeak-gui.exe"));
    }
}
