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

/// Denial can tell the touch controller's double tap from other wake keys:
/// its `/etc/denial/wake-gestures.json` names the input that reports it.
pub fn double_tap_wakes() -> bool {
    static PRESENT: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::fs::read("/etc/denial/wake-gestures.json").is_ok_and(|text| names_double_tap(&text))
    });
    *PRESENT
}

fn names_double_tap(text: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(text)
        .ok()
        .and_then(|gestures| Some(!gestures.get("double_tap")?.as_str()?.trim().is_empty()))
        .unwrap_or(false)
}

/// The fingerprint sensor sits under the display, where the lock screen
/// marks it.
pub fn fingerprint_under_display() -> bool {
    static PRESENT: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| crate::fingerprint::sensor().is_some());
    *PRESENT
}

/// What Phonewave's encryption says of this phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encryption {
    /// The person's home is under an fscrypt key.
    pub home: bool,
    /// The phone has TrustZone, and the driver for it, to keep the key
    /// securely; None when the encryption service does not answer.
    pub trustzone: Option<bool>,
    /// The key is sealed by a TrustZone KeyMint key, which the phone's
    /// hardware keeps; false when the service does not answer.
    pub hardware_key: bool,
}

/// The phone's encryption where Phonewave's `phonewave-encryption` is
/// installed; None without it, or when the home cannot be asked, so
/// Settings speaks of encryption only where a phone has it.
pub fn encryption() -> Option<Encryption> {
    if !std::path::Path::new("/usr/bin/phonewave-encryption").exists() {
        return None;
    }
    let home = encrypted(std::path::Path::new(&std::env::var_os("HOME")?))?;
    let flags = service_flags();
    Some(Encryption {
        home,
        trustzone: flags.map(|flags| flags & TRUSTZONE != 0),
        hardware_key: flags.is_some_and(|flags| flags & KEYMINT != 0),
    })
}

/// The encryption service's socket, which the person's `gatekeeper` group
/// may ask, and its status reply's flags for a key sealed by TrustZone
/// KeyMint and for TrustZone on this boot.
const ENCRYPTION_SOCKET: &str = "/run/phonewave-encryption/unlock.sock";
const KEYMINT: u32 = 32;
const TRUSTZONE: u32 = 64;

/// The encryption service's own word on the key: a status request, a
/// 24-byte header with no secrets, and the flags of its 24-byte reply.
fn service_flags() -> Option<u32> {
    use std::io::{Read, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(ENCRYPTION_SOCKET).ok()?;
    let limit = Some(std::time::Duration::from_secs(2));
    stream.set_read_timeout(limit).ok()?;
    stream.set_write_timeout(limit).ok()?;
    let mut request = [0u8; 24];
    request[..8].copy_from_slice(b"PWEN1\0\0\0");
    request[8..12].copy_from_slice(&1u32.to_le_bytes());
    stream.write_all(&request).ok()?;
    let mut reply = [0u8; 24];
    stream.read_exact(&mut reply).ok()?;
    flags_in(&reply)
}

/// The flags of a status reply: None for a reply that is not one, or not a
/// success.
fn flags_in(reply: &[u8; 24]) -> Option<u32> {
    let word =
        |at: usize| u32::from_le_bytes([reply[at], reply[at + 1], reply[at + 2], reply[at + 3]]);
    (&reply[..8] == b"PWER1\0\0\0" && word(8) == 0).then_some(word(16))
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
    fn a_double_tap_needs_a_named_input() {
        assert!(names_double_tap(br#"{"double_tap": "nvt_ts_gesture"}"#));
        for text in ["", "{}", r#"{"double_tap": ""}"#, r#"{"double_tap": true}"#] {
            assert!(!names_double_tap(text.as_bytes()), "{text}");
        }
    }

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
    fn flags_come_from_a_good_status_reply_only() {
        let reply = |status: i32, flags: u32| {
            let mut bytes = [0u8; 24];
            bytes[..8].copy_from_slice(b"PWER1\0\0\0");
            bytes[8..12].copy_from_slice(&status.to_le_bytes());
            bytes[16..20].copy_from_slice(&flags.to_le_bytes());
            bytes
        };
        assert_eq!(flags_in(&reply(0, 64 | 1)), Some(64 | 1));
        assert_eq!(flags_in(&reply(0, 1 | 32)), Some(1 | 32));
        assert_eq!(flags_in(&reply(-13, 64)), None);
        let mut other = reply(0, 64);
        other[0] = b'X';
        assert_eq!(flags_in(&other), None);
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
