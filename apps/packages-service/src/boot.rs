//! The phone's boot images, for Packages' device section, through
//! Phonewave's `phonewave-boot` (its README): which kernel and init_boot
//! the phone holds, the releases of Denial's signed list, writing one and
//! going back. Without phonewave-boot, as on a desktop, the status is
//! empty and Packages shows no device section.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};

use denial_packages::Boot;
use serde::Deserialize;

const HELPER: &str = "/usr/bin/phonewave-boot";

/// The partitions it writes.
pub fn part_name(part: &str) -> Option<&'static str> {
    match part {
        "boot" => Some("boot"),
        "init_boot" => Some("init_boot"),
        _ => None,
    }
}

/// `status` or `check`, as phonewave-boot reports it.
pub fn query(command: &str) -> Result<Boot, String> {
    if !Path::new(HELPER).exists() {
        return Ok(Boot::default());
    }
    let output = Command::new(HELPER)
        .args([command, "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("phonewave-boot: {error}"))?;
    if !output.status.success() {
        return Err(last_line(&output.stderr));
    }
    let line = output
        .stdout
        .split(|&b| b == b'\n')
        .rfind(|line| !line.is_empty())
        .unwrap_or_default();
    serde_json::from_slice(line).map_err(|error| format!("phonewave-boot said: {error}"))
}

#[derive(Deserialize)]
struct Step {
    stage: String,
    percent: u32,
}

/// Runs a flash or a restore, passing on each step it reports: its stage
/// (download, verify, save, write, check) and percent.
pub fn change(args: &[&str], report: &dyn Fn(&str, u32)) -> Result<(), String> {
    if !Path::new(HELPER).exists() {
        return Err("phonewave-boot is not installed".into());
    }
    let mut child = Command::new(HELPER)
        .args(args)
        .arg("--json")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("phonewave-boot: {error}"))?;
    let stderr = child.stderr.take();
    // Read beside stdout, so a long error never blocks the program.
    let said = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut stderr) = stderr {
            let _ = stderr.read_to_end(&mut text);
        }
        text
    });
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(step) = serde_json::from_str::<Step>(&line) {
                report(&step.stage, step.percent);
            }
        }
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    let said = said.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(last_line(&said))
    }
}

fn last_line(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    text.lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or("phonewave-boot failed")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_error_is_the_last_line() {
        assert_eq!(
            last_line(b"warning\nno list yet: check first\n\n"),
            "no list yet: check first"
        );
        assert_eq!(last_line(b""), "phonewave-boot failed");
    }

    #[test]
    fn only_boot_partitions() {
        assert_eq!(part_name("init_boot"), Some("init_boot"));
        assert_eq!(part_name("userdata"), None);
    }
}
