//! Release builds have no console (`windows_subsystem = "windows"`), so
//! `eprintln!` output and panic messages are lost. When stderr has no
//! handle, point it at `tidemail.log` in the data folder. Started from a
//! terminal, stderr stays the terminal.

use std::fs::OpenOptions;
use std::os::windows::io::IntoRawHandle;
use std::path::Path;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{GetStdHandle, SetStdHandle, STD_ERROR_HANDLE};

/// At start, a log over this size becomes `tidemail.log.old` (one old file kept).
const MAX_BYTES: u64 = 5 * 1024 * 1024;

pub fn redirect_stderr(dir: &Path) {
    // SAFETY: GetStdHandle has no preconditions.
    let current = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    if !current.is_null() && current != INVALID_HANDLE_VALUE {
        return;
    }
    redirect_to(dir);
}

fn redirect_to(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join("tidemail.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, dir.join("tidemail.log.old"));
    }
    let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };
    // The handle lives for the rest of the process on purpose.
    // SAFETY: a valid file handle we own and never close.
    unsafe { SetStdHandle(STD_ERROR_HANDLE, file.into_raw_handle() as _) };
    eprintln!(
        "---- tidemail {} started {}",
        env!("CARGO_PKG_VERSION"),
        chrono::Local::now().to_rfc3339()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn stderr_writes_go_to_the_log_after_redirect() {
        let dir = std::env::temp_dir().join(format!("tidemail-log-test-{}", std::process::id()));
        // SAFETY: test-only swap of this process's stderr handle; restored below.
        let saved = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        redirect_to(&dir);
        // `io::stderr()` writes to the OS handle (`eprintln!` is captured by the test harness).
        std::io::stderr().write_all(b"marker-7f3\n").unwrap();
        unsafe { SetStdHandle(STD_ERROR_HANDLE, saved) };
        let log = std::fs::read_to_string(dir.join("tidemail.log")).unwrap();
        assert!(log.contains("marker-7f3"), "{log}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
