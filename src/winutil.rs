//! Small Windows helpers for double-click use: elevation check and relaunch, NTFS drive list,
//! console-to-file redirection.

use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::IntoRawHandle;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::Storage::FileSystem::{GetLogicalDrives, GetVolumeInformationW};
use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Whether this process runs with an elevated (Administrator) token.
pub fn is_elevated() -> bool {
    // SAFETY: plain Win32 calls with properly sized out-parameters; the token is closed.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut e as *mut _ as *mut _,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        ok != 0 && e.TokenIsElevated != 0
    }
}

/// Letters (`"C:"`) of the mounted volumes formatted as NTFS.
pub fn ntfs_drives() -> Vec<String> {
    // SAFETY: GetLogicalDrives has no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:", (b'A' + i) as char))
        .filter(|d| {
            let root = wide(&format!("{d}\\"));
            let mut fs = [0u16; 32];
            // SAFETY: `root` is NUL-terminated; `fs` length is passed.
            let ok = unsafe {
                GetVolumeInformationW(
                    root.as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    fs.as_mut_ptr(),
                    fs.len() as u32,
                )
            };
            let n = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
            ok != 0 && String::from_utf16_lossy(&fs[..n]) == "NTFS"
        })
        .collect()
}

/// Quotes one argument for a Windows command line (the rules `CommandLineToArgvW` and the
/// MSVC runtime use to split it again).
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in a.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Starts this executable again with `args`, elevated (UAC prompt), in a new console window.
/// Returns an error if the user declines the prompt.
pub fn relaunch_elevated(args: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = wide(&exe.to_string_lossy());
    let params = wide(&args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" "));
    let verb = wide("runas");
    // SAFETY: zeroed is a valid SHELLEXECUTEINFOW; every pointer outlives the call.
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut info) == 0 {
            let code = GetLastError();
            return Err(if code == 1223 {
                "administrator rights were declined".into()
            } else {
                format!("could not start elevated (error {code})")
            });
        }
    }
    Ok(())
}

/// Sends this process's stdout and stderr to `path` (for runs started with a hidden window).
pub fn redirect_console(path: &Path) -> std::io::Result<()> {
    let f = File::create(path)?;
    let err = f.try_clone()?;
    // SAFETY: the handles are leaked on purpose, they stay valid for the whole process.
    unsafe {
        SetStdHandle(STD_OUTPUT_HANDLE, f.into_raw_handle() as HANDLE);
        SetStdHandle(STD_ERROR_HANDLE, err.into_raw_handle() as HANDLE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_round_trips_through_the_windows_rules() {
        let cases = ["plain", "with space", "", r"C:\dir\", r#"say "hi""#, r"a\\b", r#"x\"y"#, r"C:\Program Files\x\"];
        let line = cases.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
        assert_eq!(split_like_windows(&format!("prog {line}"))[1..], cases.map(String::from));
    }

    #[test]
    fn system_drive_is_ntfs() {
        assert!(ntfs_drives().contains(&"C:".to_string()));
    }

    /// CommandLineToArgvW, for checking `quote_arg`.
    fn split_like_windows(line: &str) -> Vec<String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
        let w = wide(line);
        let mut n = 0;
        // SAFETY: `w` is NUL-terminated; the result array is freed with LocalFree.
        unsafe {
            let argv = CommandLineToArgvW(w.as_ptr(), &mut n);
            let out = (0..n as usize)
                .map(|i| {
                    let p = *argv.add(i);
                    let len = (0..).take_while(|&k| *p.add(k) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
                })
                .collect();
            LocalFree(argv as _);
            out
        }
    }
}
