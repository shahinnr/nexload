//! Which browser has started us. Several browsers run the extension for Chrome, and some of
//! them pretend to be Chrome.
#![allow(unsafe_code)]

use std::collections::HashMap;

use nexload_ipc::Browser;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// Some versions put a shell between themselves and us.
const FURTHEST: usize = 4;

pub fn browser() -> Option<Browser> {
    find(&processes(), std::process::id())
}

/// Parent and program of a process.
type Processes = HashMap<u32, (u32, String)>;

fn find(processes: &Processes, us: u32) -> Option<Browser> {
    let mut id = us;
    (0..FURTHEST).find_map(|_| {
        id = processes.get(&id)?.0;
        let (_, program) = processes.get(&id)?;
        let is = |browser: &Browser| program.eq_ignore_ascii_case(browser.program());
        Browser::ALL.into_iter().find(is)
    })
}

fn processes() -> Processes {
    let mut found = Processes::new();
    // SAFETY: a structure of numbers may be zero. The snapshot is valid until it is closed, and
    // `dwSize` tells how much room there is.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let name = &entry.szExeFile;
            let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            let name = String::from_utf16_lossy(&name[..length]);
            found.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsers_are_found_behind_a_shell() {
        let process = |id, parent, name: &str| (id, (parent, name.to_owned()));
        let mut processes = Processes::from([
            process(1, 0, "explorer.exe"),
            process(2, 1, "Brave.exe"),
            process(3, 2, "cmd.exe"),
            process(4, 3, "host.exe"),
            process(5, 1, "host.exe"),
        ]);
        assert_eq!(find(&processes, 4), Some(Browser::Brave));
        assert_eq!(find(&processes, 5), None);
        // The number of a parent that has ended may belong to anyone, even to us.
        processes.insert(6, (6, "host.exe".to_owned()));
        assert_eq!(find(&processes, 6), None);
    }

    #[test]
    fn the_list_has_this_process() {
        let us = std::process::id();
        let processes = processes();
        let (_, name) = &processes[&us];
        assert!(std::env::current_exe().unwrap().ends_with(name));
    }
}
