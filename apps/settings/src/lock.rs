//! How the lock screen opens: the lock PIN, kept by Denial and changed
//! through `deniald --lock-pin`.
//!
//! The PIN helper runs as the session's user and checks the account password,
//! or the current PIN, itself before it writes or removes the PIN. Secrets go
//! one per line on its input, never in its arguments, environment or logs;
//! its last output line is its answer, as JSON.
//!
//! Fingerprints need the PIN: Denial's lock screen leaves the reader off
//! without one, and Settings asks for it before it changes them.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

/// The panel keeps a picture while it is off: Denial's
/// `/etc/denial/ambient-display.json` says how. Read once: the device's files
/// do not change while Settings runs.
pub fn always_on_display() -> bool {
    static PRESENT: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::path::Path::new("/etc/denial/ambient-display.json").is_file()
    });
    *PRESENT
}

/// The fingerprint sensor sits under the display, where the lock screen
/// marks it.
pub fn fingerprint_under_display() -> bool {
    static PRESENT: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| crate::fingerprint::sensor().is_some());
    *PRESENT
}

/// Whether the person's home is encrypted on a phone that encrypts it:
/// Phonewave's `phonewave-encryption` installed and the home under an
/// fscrypt key. None without it, or when the home cannot be asked, so
/// Settings warns only where encryption is there and the home is plain.
pub fn home_encrypted() -> Option<bool> {
    if !std::path::Path::new("/usr/bin/phonewave-encryption").exists() {
        return None;
    }
    encrypted(std::path::Path::new(&std::env::var_os("HOME")?))
}

/// The folder's attributes say it is encrypted; None when statx cannot
/// tell.
fn encrypted(path: &std::path::Path) -> Option<bool> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statx>::zeroed();
    // SAFETY: path ends with a NUL and stat is a statx for the kernel to fill.
    let done = unsafe { libc::statx(libc::AT_FDCWD, path.as_ptr(), 0, 0, stat.as_mut_ptr()) };
    if done != 0 {
        return None;
    }
    // SAFETY: statx succeeded, so it filled stat.
    let stat = unsafe { stat.assume_init() };
    let bit = libc::STATX_ATTR_ENCRYPTED as u64;
    (stat.stx_attributes_mask & bit != 0).then_some(stat.stx_attributes & bit != 0)
}

/// Digits a new lock PIN has; deniald holds the same. A PIN set before with
/// 4 to 12 still opens the lock and proves itself here until it is changed.
pub const PIN_DIGITS: usize = 6;

/// A PIN to set.
pub fn valid_pin(pin: &str) -> bool {
    pin.len() == PIN_DIGITS && pin.bytes().all(|b| b.is_ascii_digit())
}

/// A PIN as one already set may be.
pub fn may_be_pin(pin: &str) -> bool {
    (4..=12).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

/// What the helper made of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Saved,
    Cleared,
    WrongPassword,
    WrongPin,
    InvalidPin,
    /// The helper did not run, or said nothing it should.
    Failed,
}

/// What the lock holds.
pub struct Status {
    /// The PIN's length, 0 when the lock screen asks for the password.
    pub length: u32,
    /// The phone's Gatekeeper keeps the PIN, and its reader adds a finger
    /// only once Denial's root session proves the PIN to it.
    pub gatekeeper: bool,
}

/// What the lock holds; None when the helper does not answer.
pub fn status() -> Option<Status> {
    let answer = run(&["status"])?;
    (answer["event"] == "status").then(|| Status {
        length: answer["length"].as_u64().unwrap_or(0) as u32,
        // A software provider holds the PIN too, but has no reader to tell;
        // deniald before it named only requires_current_pin.
        gatekeeper: answer["fingerprint_authorization"]
            .as_bool()
            .or_else(|| answer["requires_current_pin"].as_bool())
            .unwrap_or(false),
    })
}

/// The PIN's length, 0 when the lock screen asks for the password; None
/// when the helper does not answer.
pub fn pin_length() -> Option<u32> {
    status().map(|status| status.length)
}

/// What the helper made of a PIN to check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    Confirmed,
    WrongPin,
    /// Too many wrong PINs: the PIN is taken again after these seconds.
    Wait(u32),
    /// The helper did not run, or said nothing it should.
    Failed,
}

/// Whether `pin` is the lock PIN.
pub fn check_pin(pin: &str) -> Checked {
    let answer = run(&["check", pin]);
    match answer.as_ref().and_then(|answer| answer["event"].as_str()) {
        Some("confirmed") => Checked::Confirmed,
        Some("wrong-pin") => Checked::WrongPin,
        Some("rate-limited") => {
            let ms = answer
                .as_ref()
                .and_then(|a| a["retry_ms"].as_u64())
                .unwrap_or(0);
            Checked::Wait(ms.div_ceil(1000).max(1) as u32)
        }
        _ => Checked::Failed,
    }
}

/// Sets the PIN, once `password` is the account's: the first PIN, or one
/// forgotten.
pub fn set_pin(password: &str, pin: &str) -> Outcome {
    if !valid_pin(pin) {
        return Outcome::InvalidPin;
    }
    outcome(run(&["set", password, pin]))
}

/// Changes the PIN, once `current` is it.
pub fn change_pin(current: &str, pin: &str) -> Outcome {
    if !valid_pin(pin) {
        return Outcome::InvalidPin;
    }
    outcome(run(&["change", current, pin]))
}

/// Removes the PIN, so the lock screen asks for the password.
pub fn clear_pin(password: &str) -> Outcome {
    outcome(run(&["clear", password]))
}

fn outcome(answer: Option<serde_json::Value>) -> Outcome {
    match answer.as_ref().and_then(|answer| answer["event"].as_str()) {
        Some("saved") => Outcome::Saved,
        Some("cleared") => Outcome::Cleared,
        Some("authentication-failed") => Outcome::WrongPassword,
        Some("wrong-pin") => Outcome::WrongPin,
        Some("invalid-pin") => Outcome::InvalidPin,
        _ => Outcome::Failed,
    }
}

/// Runs the helper with `lines` on its input. The compositor that started
/// Settings names itself in `DENIAL_COMPOSITOR_BINARY`, so the helper
/// speaks its protocol; else the first `deniald` on PATH.
fn run(lines: &[&str]) -> Option<serde_json::Value> {
    if lines
        .iter()
        .any(|line| line.contains(['\n', '\r', '\0']) || line.is_empty())
    {
        return None;
    }
    let binary = std::env::var_os("DENIAL_COMPOSITOR_BINARY")
        .filter(|binary| !binary.is_empty())
        .unwrap_or_else(|| "deniald".into());
    let mut helper = Command::new(binary)
        .arg("--lock-pin")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| eprintln!("settings: starting the lock PIN helper: {error}"))
        .ok()?;
    let mut input = helper.stdin.take()?;
    for line in lines {
        writeln!(input, "{line}").ok()?;
    }
    drop(input);
    let last = BufReader::new(helper.stdout.take()?)
        .lines()
        .map_while(Result::ok)
        .last();
    let _ = helper.wait();
    serde_json::from_str(&last?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_pins_are_six_digits() {
        assert!(valid_pin("482916"));
        assert!(!valid_pin("1234"));
        assert!(!valid_pin("1234567"));
        assert!(!valid_pin("48a916"));
        assert!(may_be_pin("1234"));
        assert!(may_be_pin("123456789012"));
        assert!(!may_be_pin("123"));
    }

    #[test]
    fn a_folder_that_cannot_be_asked_warns_of_nothing() {
        assert_eq!(encrypted(std::path::Path::new("/nonexistent/home")), None);
        // A plain folder is never taken for an encrypted one.
        assert_ne!(encrypted(&std::env::temp_dir()), Some(true));
    }

    /// Reads the PIN length on a phone: `cargo test -- --ignored
    /// --nocapture reads_the_lock`, as the session's user.
    #[test]
    #[ignore]
    fn reads_the_lock() {
        println!("PIN length {:?}", pin_length());
    }
}
