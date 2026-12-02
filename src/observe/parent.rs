//! `--parent-pid PID`: end the run (cleanly, via `keep_going`) once the launching process has
//! exited. A viewer that started an elevated run can't kill it, so the run watches the viewer.

use std::io;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

use super::{EpochObserver, EpochRecord};

pub struct ParentObserver {
    /// Null when the process could not be opened (it is already gone).
    handle: HANDLE,
}

impl ParentObserver {
    pub fn new(pid: u32) -> Self {
        // SAFETY: plain Win32 call; a null result is handled in `alive`.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            eprintln!("parent process {pid} is not running; stopping after the first epoch");
        }
        ParentObserver { handle }
    }

    pub fn alive(&self) -> bool {
        // SAFETY: the handle is owned by `self` and valid until drop.
        !self.handle.is_null() && unsafe { WaitForSingleObject(self.handle, 0) } == WAIT_TIMEOUT
    }
}

impl Drop for ParentObserver {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: closed exactly once.
            unsafe { CloseHandle(self.handle) };
        }
    }
}

impl EpochObserver for ParentObserver {
    fn on_epoch(&mut self, _: &EpochRecord) -> io::Result<()> {
        Ok(())
    }

    fn keep_going(&self) -> bool {
        let alive = self.alive();
        if !alive {
            eprintln!("parent process exited; ending the run");
        }
        alive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_parent_keeps_going() {
        assert!(ParentObserver::new(std::process::id()).keep_going());
    }

    #[test]
    fn exited_parent_stops_the_run() {
        let mut child = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let obs = ParentObserver::new(child.id()); // opened while it may still run
        child.wait().unwrap();
        assert!(!obs.keep_going());
    }
}
