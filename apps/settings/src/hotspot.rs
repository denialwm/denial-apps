//! Wi-Fi hotspot management through NetworkManager (`nmcli`), with the
//! chosen network name and passphrase kept in user state.

use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const DEFAULT_SSID: &str = "Denial Hotspot";
const PASSPHRASE_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Band {
    #[default]
    Auto,
    #[serde(rename = "2.4ghz")]
    Ghz24,
    #[serde(rename = "5ghz")]
    Ghz5,
}

impl Band {
    pub const ALL: [Band; 3] = [Band::Auto, Band::Ghz24, Band::Ghz5];

    pub fn label(self) -> &'static str {
        match self {
            Band::Auto => "Automatic",
            Band::Ghz24 => "2.4 GHz",
            Band::Ghz5 => "5 GHz",
        }
    }

    pub fn nmcli_arg(self) -> Option<&'static str> {
        match self {
            Band::Auto => None,
            Band::Ghz24 => Some("bg"),
            Band::Ghz5 => Some("a"),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Band::Auto => 0,
            Band::Ghz24 => 1,
            Band::Ghz5 => 2,
        }
    }

    pub fn from_index(ix: usize) -> Self {
        Self::ALL.get(ix).copied().unwrap_or(Band::Auto)
    }

    fn from_nmcli(raw: &str) -> Option<Self> {
        match raw.trim() {
            "bg" => Some(Band::Ghz24),
            "a" => Some(Band::Ghz5),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareSource {
    #[default]
    #[serde(rename = "mobile")]
    MobileData,
    Wifi,
}

impl ShareSource {
    pub const ALL: [ShareSource; 2] = [ShareSource::MobileData, ShareSource::Wifi];

    pub fn label(self) -> &'static str {
        match self {
            ShareSource::MobileData => "Mobile data",
            ShareSource::Wifi => "Wi-Fi",
        }
    }

    pub fn index(self) -> usize {
        match self {
            ShareSource::MobileData => 0,
            ShareSource::Wifi => 1,
        }
    }

    pub fn from_index(ix: usize) -> Self {
        Self::ALL.get(ix).copied().unwrap_or(ShareSource::MobileData)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotConfig {
    pub ssid: String,
    pub password: String,
    #[serde(default)]
    pub band: Band,
    #[serde(default)]
    pub share: ShareSource,
}

impl Default for HotspotConfig {
    fn default() -> Self {
        Self {
            ssid: DEFAULT_SSID.to_owned(),
            password: generate_password(),
            band: Band::Auto,
            share: ShareSource::MobileData,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotspotState {
    pub active: bool,
    pub connection: Option<String>,
    pub ssid: Option<String>,
    pub band: Option<Band>,
    pub ifname: Option<String>,
    pub ip: Option<String>,
}

pub fn valid_ssid(ssid: &str) -> bool {
    let trimmed = ssid.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 32
        && !trimmed.chars().any(|ch| ch.is_control())
}

pub fn valid_password(password: &str) -> bool {
    (8..=63).contains(&password.len()) && !password.chars().any(|ch| ch.is_control())
}

pub fn generate_password() -> String {
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
        ^ (u64::from(std::process::id()) << 32)
        ^ 0x9e37_79b9_7f4a_7c15;
    let mut out = String::with_capacity(10);
    for _ in 0..10 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let idx = (state as usize) % PASSPHRASE_ALPHABET.len();
        out.push(PASSPHRASE_ALPHABET[idx] as char);
    }
    out
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })?;
    Some(base.join("denial-settings/hotspot.json"))
}

impl HotspotConfig {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(parsed) = serde_json::from_slice::<Self>(&bytes)
            && valid_ssid(&parsed.ssid)
            && valid_password(&parsed.password)
        {
            return parsed;
        }
        let config = Self::default();
        let _ = config.save();
        config
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_path().ok_or_else(|| "cannot locate state directory".to_owned())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
}

fn nmcli(args: &[&str]) -> Result<String, String> {
    let output = Command::new("nmcli")
        .args(args)
        .output()
        .map_err(|e| format!("failed to run nmcli: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            "nmcli exited with an error".to_owned()
        })
    }
}

/// Parses `nmcli -t -f DEVICE,TYPE device status` and selects the Wi-Fi
/// interface for the requested `ShareSource`:
/// - `ShareSource::MobileData`: primary station interface (e.g. `wlan0`) so
///   Wi-Fi client is released and mobile data is shared.
/// - `ShareSource::Wifi`: dedicated virtual AP interface (e.g. `ap0` / `uap0`)
///   so the primary station interface stays connected to Wi-Fi.
fn select_wifi_device(stdout: &str, share: ShareSource) -> Result<String, String> {
    let mut primary = None;
    let mut dedicated_ap = None;
    for line in stdout.lines() {
        let Some((device, kind)) = line.split_once(':') else {
            continue;
        };
        if kind != "wifi" || device.is_empty() {
            continue;
        }
        if device.starts_with("ap") || device.starts_with("uap") {
            if dedicated_ap.is_none() {
                dedicated_ap = Some(device.to_owned());
            }
        } else if primary.is_none() {
            primary = Some(device.to_owned());
        }
    }
    match share {
        ShareSource::MobileData => primary
            .or(dedicated_ap)
            .ok_or_else(|| "No Wi-Fi adapter found".to_owned()),
        ShareSource::Wifi => dedicated_ap.ok_or_else(|| {
            "This device does not support simultaneous Wi-Fi sharing".to_owned()
        }),
    }
}

/// Parses `nmcli -t -f NAME,TYPE,DEVICE connection show --active` and returns
/// `(name, device)` pairs for active wireless connections.
fn parse_active_wifi_connections(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut parts = line.rsplitn(3, ':');
            let device = parts.next()?.to_owned();
            let kind = parts.next()?;
            let name = parts.next()?.replace("\\:", ":");
            (kind == "802-11-wireless" && !name.is_empty()).then_some((name, device))
        })
        .collect()
}

pub fn query() -> HotspotState {
    let mut state = HotspotState::default();
    if let Ok(devs) = nmcli(&["-t", "-f", "DEVICE,TYPE", "device", "status"]) {
        state.ifname = select_wifi_device(&devs, ShareSource::MobileData).ok();
    }
    let Ok(active) = nmcli(&[
        "-t",
        "-f",
        "NAME,TYPE,DEVICE",
        "connection",
        "show",
        "--active",
    ]) else {
        return state;
    };
    for (name, device) in parse_active_wifi_connections(&active) {
        let Ok(details) = nmcli(&[
            "-g",
            "802-11-wireless.mode,802-11-wireless.ssid,802-11-wireless.band,IP4.ADDRESS",
            "connection",
            "show",
            &name,
        ]) else {
            continue;
        };
        let mut lines = details.lines();
        let mode = lines.next().unwrap_or("").trim();
        if mode == "ap" {
            let ssid = lines
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let band = lines.next().and_then(Band::from_nmcli);
            let ip = lines
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            state.active = true;
            state.connection = Some(name);
            state.ssid = ssid;
            state.band = band;
            if !device.is_empty() {
                state.ifname = Some(device);
            }
            state.ip = ip;
            break;
        }
    }
    state
}

pub fn start(config: &HotspotConfig) -> Result<HotspotState, String> {
    if !valid_ssid(&config.ssid) {
        return Err("Network name must be 1 to 32 characters".to_owned());
    }
    if !valid_password(&config.password) {
        return Err("Password must be 8 to 63 characters".to_owned());
    }
    let devs = nmcli(&["-t", "-f", "DEVICE,TYPE", "device", "status"])?;
    let ifname = select_wifi_device(&devs, config.share)?;
    // Remove any previous Hotspot profile so updated SSID, password, or band
    // (including switching back to Automatic) always takes effect cleanly.
    let _ = nmcli(&["connection", "delete", "Hotspot"]);
    let ssid = config.ssid.trim();
    let mut args = vec![
        "dev",
        "wifi",
        "hotspot",
        "ifname",
        &ifname,
        "ssid",
        ssid,
        "password",
        &config.password,
    ];
    if let Some(band) = config.band.nmcli_arg() {
        args.push("band");
        args.push(band);
    }
    nmcli(&args)?;
    Ok(query())
}

pub fn stop(connection: Option<&str>) -> Result<HotspotState, String> {
    let target = match connection {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => match query().connection {
            Some(name) => name,
            None => return Ok(HotspotState::default()),
        },
    };
    if let Err(error) = nmcli(&["connection", "down", &target]) {
        if !error.contains("not an active connection") {
            return Err(error);
        }
    }
    Ok(HotspotState::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ssid_and_password_bounds() {
        assert!(valid_ssid("My Hotspot"));
        assert!(!valid_ssid(""));
        assert!(!valid_ssid("   "));
        assert!(!valid_ssid(&"a".repeat(33)));
        assert!(!valid_ssid("bad\nname"));

        assert!(valid_password("12345678"));
        assert!(!valid_password("1234567"));
        assert!(!valid_password(&"a".repeat(64)));
        assert!(!valid_password("bad\tpass"));
    }

    #[test]
    fn generated_password_is_valid() {
        let pass = generate_password();
        assert_eq!(pass.len(), 10);
        assert!(valid_password(&pass));
    }

    #[test]
    fn default_config_uses_denial_hotspot_and_band_roundtrips() {
        let cfg = HotspotConfig::default();
        assert_eq!(cfg.ssid, "Denial Hotspot");
        assert_eq!(cfg.band, Band::Auto);
        assert_eq!(Band::Auto.nmcli_arg(), None);
        assert_eq!(Band::Ghz24.nmcli_arg(), Some("bg"));
        assert_eq!(Band::Ghz5.nmcli_arg(), Some("a"));
        assert_eq!(Band::from_nmcli("bg"), Some(Band::Ghz24));
        assert_eq!(Band::from_nmcli("a"), Some(Band::Ghz5));
    }

    #[test]
    fn parses_nmcli_device_and_active_connection_lists() {
        let devs = "wlan0:wifi\nusb0:ethernet\nlo:loopback\n";
        assert_eq!(
            select_wifi_device(devs, ShareSource::MobileData).as_deref(),
            Ok("wlan0")
        );
        assert!(select_wifi_device(devs, ShareSource::Wifi).is_err());

        let dual = "wlan0:wifi\nap0:wifi\nusb0:ethernet\n";
        assert_eq!(
            select_wifi_device(dual, ShareSource::MobileData).as_deref(),
            Ok("wlan0")
        );
        assert_eq!(
            select_wifi_device(dual, ShareSource::Wifi).as_deref(),
            Ok("ap0")
        );
        assert!(select_wifi_device("usb0:ethernet\n", ShareSource::MobileData).is_err());

        let active = "Hotspot:802-11-wireless:wlan0\nMy\\:Net:802-11-wireless:wlan1\nWired:802-3-ethernet:eth0\n";
        assert_eq!(
            parse_active_wifi_connections(active),
            vec![
                ("Hotspot".to_owned(), "wlan0".to_owned()),
                ("My:Net".to_owned(), "wlan1".to_owned()),
            ]
        );
    }
}
