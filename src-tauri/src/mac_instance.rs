//! One blocker per macOS account, on top of the single-instance plugin.
//!
//! The plugin keeps one socket for the whole Mac (`/tmp/com_reddblock_si.sock`)
//! and has two gaps that matter once launchd supervises the package install:
//!
//! - A copy started from a DMG or Downloads can hold the socket. The installed
//!   app then exits, and launchd starts it again every ten seconds while the
//!   other, possibly older, copy does the blocking.
//! - Another account can own the socket. Connecting is refused, the plugin
//!   launches normally, and nothing stops a second copy in this account.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant};

const BUNDLE_ID: &str = "com.reddblock";

/// Stop copies of the app running from elsewhere in this login session, so the
/// supervised install takes over. Call before the single-instance plugin runs.
///
/// Browser-spawned native hosts never register with AppKit, so they are not
/// listed here and keep running.
pub fn replace_other_copies() {
    let Ok(own) = std::env::current_exe() else {
        return;
    };
    for app in crate::running_apps::instances(&[BUNDLE_ID]) {
        let Some(executable) = app.executable else {
            continue;
        };
        if app.pid == std::process::id() as i32 || !is_other_copy(&own, &executable) {
            continue;
        }
        stop(app.pid, Duration::from_secs(3));
    }
}

/// Another path to a bundled app. A bare `target/debug/redd-block` is a
/// developer's build and is left alone.
fn is_other_copy(own: &Path, other: &Path) -> bool {
    other != own
        && other
            .to_str()
            .is_some_and(|path| path.contains(".app/Contents/MacOS/"))
}

fn stop(pid: i32, grace: Duration) {
    // SAFETY: plain signals to a process this user owns.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let deadline = Instant::now() + grace;
    while unsafe { libc::kill(pid, 0) } == 0 {
        if Instant::now() >= deadline {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            std::thread::sleep(Duration::from_millis(100));
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Take this account's lock for the life of the process. Returns `false` only
/// when another process holds it.
///
/// Call after the plugin has run. A process holding the lock is then already
/// past the plugin, so two racing launches can never both exit.
pub fn claim_account(data_dir: &Path) -> bool {
    match try_lock(data_dir) {
        Ok(Some(lock)) => {
            // Released by the kernel when the process ends.
            std::mem::forget(lock);
            true
        }
        Ok(None) => false,
        // Fail towards blocking: a possible second copy is better than none.
        Err(e) => {
            eprintln!("could not take the instance lock, launching anyway: {e}");
            true
        }
    }
}

fn try_lock(data_dir: &Path) -> std::io::Result<Option<File>> {
    std::fs::create_dir_all(data_dir)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join("instance.lock"))?;
    // SAFETY: `file` is open for the duration of the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_instance_per_account_holds_the_lock() {
        let dir = std::env::temp_dir().join(format!("dh-instance-{}", std::process::id()));
        let first = try_lock(&dir).unwrap();
        assert!(first.is_some());
        assert!(try_lock(&dir).unwrap().is_none());
        assert!(!claim_account(&dir));
        drop(first);
        // A process spawned by a parallel test can share the descriptor until
        // it execs, which keeps the lock held for a moment.
        let deadline = Instant::now() + Duration::from_secs(5);
        while try_lock(&dir).unwrap().is_none() {
            assert!(Instant::now() < deadline, "the lock was never released");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn takes_over_from_other_bundles_but_not_itself_or_dev_builds() {
        let own = Path::new("/Applications/Digital Habits Blocker.app/Contents/MacOS/redd-block");
        for other in [
            "/Volumes/Blocker/Digital Habits Blocker.app/Contents/MacOS/redd-block",
            "/Users/a/Downloads/ReDD Blocker.app/Contents/MacOS/redd-block",
        ] {
            assert!(is_other_copy(own, Path::new(other)));
        }
        assert!(!is_other_copy(own, own));
        assert!(!is_other_copy(
            own,
            Path::new("/src/target/debug/redd-block")
        ));
    }

    #[test]
    fn stops_a_process_that_ignores_sigterm() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "trap '' TERM; while :; do sleep 0.1; done"])
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        stop(child.id() as i32, Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_some());
    }
}
