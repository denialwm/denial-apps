//! Fast, dependency-free EXIF and timestamp extraction for JPEG, PNG, WebP
//! and TIFF files, plus Camera's raw notes fallback and human date/size
//! formatting.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use denial_look::words::{fill, tr};

/// Cap header reads so scanning thousands of photos stays fast.
const MAX_HEADER_BYTES: usize = 256 * 1024;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Camera and capture metadata extracted from EXIF or Camera's raw notes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExifInfo {
    /// EXIF Orientation tag (1..=8), 1 when absent.
    pub orientation: u16,
    /// Capture date and time: `[year, month, day, hour, minute]`.
    pub taken: Option<[u32; 5]>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    /// Exposure time as rational `(numerator, denominator)` in seconds.
    pub exposure_time: Option<(u32, u32)>,
    /// Aperture F-number (e.g. 1.8).
    pub f_number: Option<f32>,
    /// ISO sensitivity (e.g. 100).
    pub iso: Option<u32>,
    /// Focal length in millimetres (e.g. 24.0).
    pub focal_length: Option<f32>,
    /// From Denial Camera's `raw/<stem>.txt` notes when present:
    /// `(sensor, exposure_us, analogue_gain, digital_gain)`.
    pub raw_exposure: Option<(String, f32, f32, f32)>,
}

impl ExifInfo {
    /// Reads EXIF headers from `path` (up to `MAX_HEADER_BYTES`) and any
    /// companion Denial Camera raw notes.
    pub fn read(path: &Path) -> Self {
        let mut info = Self {
            orientation: 1,
            ..Self::default()
        };
        if let Ok(mut file) = File::open(path) {
            let mut buf = Vec::with_capacity(64 * 1024);
            let _ = file.by_ref().take(MAX_HEADER_BYTES as u64).read_to_end(&mut buf);
            if let Some(tiff) = find_tiff_block(&buf) {
                parse_tiff(tiff, &mut info);
            }
        }
        info.raw_exposure = read_camera_raw_notes(path);
        info
    }

    /// Reads capture timestamp and EXIF orientation from file headers for
    /// background library scanning; falls back to filename patterns and mtime.
    pub fn fast_timestamp_and_orientation(
        path: &Path,
        mtime: Option<SystemTime>,
    ) -> ([u32; 5], i64, u16) {
        let mut orientation = 1u16;
        let mut exif_taken = None;
        if is_exif_container(path)
            && let Ok(mut file) = File::open(path)
        {
            let mut buf = Vec::with_capacity(32 * 1024);
            let _ = file.by_ref().take(96 * 1024).read_to_end(&mut buf);
            if let Some(tiff) = find_tiff_block(&buf) {
                let mut info = Self {
                    orientation: 1,
                    ..Self::default()
                };
                parse_tiff(tiff, &mut info);
                orientation = info.orientation;
                exif_taken = info.taken;
            }
        }
        if let Some(taken) = filename_timestamp(path) {
            let ts = local_parts_to_unix(taken).unwrap_or_else(|| mtime_unix(mtime));
            return (taken, ts, orientation);
        }
        if let Some(taken) = exif_taken {
            let ts = local_parts_to_unix(taken).unwrap_or_else(|| mtime_unix(mtime));
            return (taken, ts, orientation);
        }
        let ts = mtime_unix(mtime);
        (local_datetime(ts), ts, orientation)
    }

    /// Friendly camera string combining Make and Model without duplicating the
    /// make prefix.
    pub fn camera_name(&self) -> Option<String> {
        match (self.make.as_deref(), self.model.as_deref()) {
            (Some(make), Some(model)) => {
                let make = make.trim();
                let model = model.trim();
                if model.is_empty() {
                    (!make.is_empty()).then(|| make.to_owned())
                } else if make.is_empty()
                    || model
                        .to_ascii_lowercase()
                        .starts_with(&make.to_ascii_lowercase())
                {
                    Some(model.to_owned())
                } else {
                    Some(format!("{make} {model}"))
                }
            }
            (None, Some(model)) => (!model.trim().is_empty()).then(|| model.trim().to_owned()),
            (Some(make), None) => (!make.trim().is_empty()).then(|| make.trim().to_owned()),
            (None, None) => None,
        }
    }

    /// One-line exposure summary like `f/1.8 · 1/250 s · ISO 100 · 24 mm`.
    pub fn exposure_line(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(f) = self.f_number
            && f > 0.0
        {
            if (f * 10.0).fract().abs() < 0.05 {
                parts.push(format!("f/{f:.1}"));
            } else {
                parts.push(format!("f/{f:.2}"));
            }
        }
        if let Some((num, den)) = self.exposure_time
            && num > 0
            && den > 0
        {
            if num >= den {
                let secs = num as f32 / den as f32;
                if (secs - secs.round()).abs() < 0.05 {
                    parts.push(format!("{} s", secs.round() as u32));
                } else {
                    parts.push(format!("{secs:.1} s"));
                }
            } else {
                let denom = (den as f32 / num as f32).round().max(1.0) as u32;
                parts.push(format!("1/{denom} s"));
            }
        }
        if let Some(iso) = self.iso
            && iso > 0
        {
            parts.push(format!("ISO {iso}"));
        }
        if let Some(fl) = self.focal_length
            && fl > 0.0
        {
            if (fl - fl.round()).abs() < 0.05 {
                parts.push(format!("{} mm", fl.round() as u32));
            } else {
                parts.push(format!("{fl:.1} mm"));
            }
        }
        if parts.is_empty() {
            if let Some((sensor, micros, gain, digital)) = &self.raw_exposure {
                let mut text = fill(
                    "{sensor} · {speed} · gain {gain}×",
                    &[
                        ("sensor", sensor),
                        ("speed", &shutter_speed(*micros)),
                        ("gain", &format!("{gain:.1}")),
                    ],
                );
                if *digital > 1.0 {
                    text.push_str(&fill(
                        " · digital {digital}×",
                        &[("digital", &format!("{digital:.1}"))],
                    ));
                }
                return Some(text);
            }
            return None;
        }
        Some(parts.join(" · "))
    }
}

/// Full details shown in the viewer's Info panel.
#[derive(Clone, Debug)]
pub struct MediaDetails {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub format: Option<String>,
    pub exif: ExifInfo,
}

impl MediaDetails {
    pub fn read(path: &Path) -> Self {
        let exif = ExifInfo::read(path);
        let (width, height) = image::ImageReader::open(path)
            .ok()
            .and_then(|reader| reader.with_guessed_format().ok())
            .and_then(|reader| reader.into_dimensions().ok())
            .map(|(w, h)| {
                if matches!(exif.orientation, 5..=8) {
                    (Some(h), Some(w))
                } else {
                    (Some(w), Some(h))
                }
            })
            .unwrap_or((None, None));
        let format = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase());
        Self {
            width,
            height,
            format,
            exif,
        }
    }
}

fn is_exif_container(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "tif" | "tiff" | "png" | "webp"
            )
        })
}

fn read_camera_raw_notes(photo: &Path) -> Option<(String, f32, f32, f32)> {
    let notes = photo
        .parent()
        .zip(photo.file_stem())
        .and_then(|(folder, stem)| {
            std::fs::read_to_string(folder.join("raw").join(stem).with_extension("txt")).ok()
        })?;
    let field = |name: &str| {
        notes
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
            .map(str::to_owned)
    };
    let number = |name: &str| field(name)?.parse::<f32>().ok();
    Some((
        field("sensor")?,
        number("exposure_us")?,
        number("gain")?,
        number("digital").unwrap_or(1.0),
    ))
}

/// Locates the embedded TIFF EXIF header inside JPEG, PNG, WebP or raw TIFF bytes.
fn find_tiff_block(data: &[u8]) -> Option<&[u8]> {
    if data.len() < 8 {
        return None;
    }
    // Raw TIFF: II*\0 or MM\0*
    if (&data[0..4] == b"II\x2A\x00") || (&data[0..4] == b"MM\x00\x2A") {
        return Some(data);
    }
    // JPEG SOI (FF D8)
    if data[0] == 0xFF && data[1] == 0xD8 {
        let mut pos = 2;
        while pos + 4 <= data.len() {
            if data[pos] != 0xFF {
                break;
            }
            while pos < data.len() && data[pos] == 0xFF {
                pos += 1;
            }
            if pos >= data.len() {
                break;
            }
            let marker = data[pos];
            pos += 1;
            // SOS or EOI: metadata segments are over.
            if marker == 0xDA || marker == 0xD9 {
                break;
            }
            // Standalone markers without length.
            if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
                continue;
            }
            if pos + 2 > data.len() {
                break;
            }
            let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
            if len < 2 || pos + len > data.len() {
                break;
            }
            let payload = &data[pos + 2..pos + len];
            if marker == 0xE1 && payload.starts_with(b"Exif\0\0") && payload.len() > 14 {
                return Some(&payload[6..]);
            }
            pos += len;
        }
        return None;
    }
    // PNG signature
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut pos = 8;
        while pos + 12 <= data.len() {
            let len = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                as usize;
            let chunk_type = &data[pos + 4..pos + 8];
            let chunk_start = pos + 8;
            let chunk_end = chunk_start.saturating_add(len);
            if chunk_end > data.len() {
                break;
            }
            if chunk_type == b"eXIf" && len >= 8 {
                return Some(&data[chunk_start..chunk_end]);
            }
            if chunk_type == b"IDAT" || chunk_type == b"IEND" {
                break;
            }
            pos = chunk_end.saturating_add(4);
        }
        return None;
    }
    // WebP RIFF container
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        let mut pos = 12;
        while pos + 8 <= data.len() {
            let fourcc = &data[pos..pos + 4];
            let len = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize;
            let start = pos + 8;
            let end = start.saturating_add(len);
            if end > data.len() {
                break;
            }
            if fourcc == b"EXIF" && len >= 8 {
                let slice = &data[start..end];
                if slice.starts_with(b"Exif\0\0") {
                    return Some(&slice[6..]);
                }
                return Some(slice);
            }
            pos = end.saturating_add(len & 1);
        }
    }
    None
}

fn parse_tiff(tiff: &[u8], info: &mut ExifInfo) {
    if tiff.len() < 8 {
        return;
    }
    let le = match &tiff[0..4] {
        b"II\x2A\x00" => true,
        b"MM\x00\x2A" => false,
        _ => return,
    };
    let read_u16 = |offset: usize| -> Option<u16> {
        let bytes = tiff.get(offset..offset + 2)?;
        Some(if le {
            u16::from_le_bytes([bytes[0], bytes[1]])
        } else {
            u16::from_be_bytes([bytes[0], bytes[1]])
        })
    };
    let read_u32 = |offset: usize| -> Option<u32> {
        let bytes = tiff.get(offset..offset + 4)?;
        Some(if le {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        })
    };
    let read_ascii = |offset: usize, count: usize| -> Option<String> {
        let slice = tiff.get(offset..offset.checked_add(count)?)?;
        let trimmed = slice
            .split(|&b| b == 0)
            .next()
            .unwrap_or(slice);
        let text = String::from_utf8_lossy(trimmed).trim().to_owned();
        (!text.is_empty()).then_some(text)
    };
    let read_rational = |offset: usize| -> Option<(u32, u32)> {
        let num = read_u32(offset)?;
        let den = read_u32(offset + 4)?;
        (den != 0).then_some((num, den))
    };

    let mut exif_ifd_offset = None;
    let mut ifd0_datetime = None;

    let parse_ifd = |ifd_offset: usize,
                     is_exif: bool,
                     info: &mut ExifInfo,
                     exif_ifd_offset: &mut Option<usize>,
                     ifd0_datetime: &mut Option<[u32; 5]>| {
        let Some(entries) = read_u16(ifd_offset) else {
            return;
        };
        let entries = (entries as usize).min(256);
        for i in 0..entries {
            let entry = ifd_offset + 2 + i * 12;
            if entry + 12 > tiff.len() {
                break;
            }
            let Some(tag) = read_u16(entry) else { continue };
            let Some(kind) = read_u16(entry + 2) else { continue };
            let Some(count) = read_u32(entry + 4) else { continue };
            let count = count as usize;
            let value_offset = entry + 8;

            let type_size: usize = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            };
            let total = match count.checked_mul(type_size) {
                Some(total) if total <= 4096 => total,
                _ => continue,
            };
            let data_offset = if total <= 4 {
                value_offset
            } else {
                let Some(off) = read_u32(value_offset) else {
                    continue;
                };
                off as usize
            };

            if !is_exif {
                match tag {
                    0x0112 if kind == 3 && count >= 1 => {
                        if let Some(ori) = read_u16(data_offset)
                            && (1..=8).contains(&ori)
                        {
                            info.orientation = ori;
                        }
                    }
                    0x010F if kind == 2 => {
                        info.make = read_ascii(data_offset, count);
                    }
                    0x0110 if kind == 2 => {
                        info.model = read_ascii(data_offset, count);
                    }
                    0x0132 if kind == 2 => {
                        if let Some(s) = read_ascii(data_offset, count) {
                            *ifd0_datetime = parse_exif_datetime(&s);
                        }
                    }
                    0x8769 if (kind == 4 || kind == 3) && count >= 1 => {
                        *exif_ifd_offset = read_u32(value_offset).map(|o| o as usize);
                    }
                    _ => {}
                }
            } else {
                match tag {
                    0x9003 if kind == 2 => {
                        if let Some(s) = read_ascii(data_offset, count)
                            && let Some(dt) = parse_exif_datetime(&s)
                        {
                            info.taken = Some(dt);
                        }
                    }
                    0x9004 if kind == 2 && info.taken.is_none() => {
                        if let Some(s) = read_ascii(data_offset, count)
                            && let Some(dt) = parse_exif_datetime(&s)
                        {
                            info.taken = Some(dt);
                        }
                    }
                    0x829A if kind == 5 && count >= 1 => {
                        info.exposure_time = read_rational(data_offset);
                    }
                    0x829D if kind == 5 && count >= 1 => {
                        if let Some((n, d)) = read_rational(data_offset) {
                            info.f_number = Some(n as f32 / d as f32);
                        }
                    }
                    0x8827 if (kind == 3 || kind == 4) && count >= 1 => {
                        info.iso = if kind == 3 {
                            read_u16(data_offset).map(u32::from)
                        } else {
                            read_u32(data_offset)
                        };
                    }
                    0x920A if kind == 5 && count >= 1 => {
                        if let Some((n, d)) = read_rational(data_offset) {
                            info.focal_length = Some(n as f32 / d as f32);
                        }
                    }
                    0xA434 if kind == 2 => {
                        info.lens = read_ascii(data_offset, count);
                    }
                    _ => {}
                }
            }
        }
    };

    if let Some(ifd0) = read_u32(4).map(|o| o as usize) {
        parse_ifd(ifd0, false, info, &mut exif_ifd_offset, &mut ifd0_datetime);
    }
    if let Some(exif_ifd) = exif_ifd_offset {
        parse_ifd(exif_ifd, true, info, &mut None, &mut None);
    }
    if info.taken.is_none() {
        info.taken = ifd0_datetime;
    }
}

/// Parses EXIF `"YYYY:MM:DD HH:MM:SS"` into `[year, month, day, hour, minute]`.
pub fn parse_exif_datetime(text: &str) -> Option<[u32; 5]> {
    let bytes = text.as_bytes();
    if bytes.len() < 16 {
        return None;
    }
    let num = |range: std::ops::Range<usize>| text.get(range)?.parse::<u32>().ok();
    let year = num(0..4)?;
    let month = num(5..7)?;
    let day = num(8..10)?;
    let hour = num(11..13)?;
    let minute = num(14..16)?;
    valid_datetime([year, month, day, hour, minute])
}

/// Extracts a capture timestamp from common camera and screenshot filenames:
/// `IMG_20261221_143022.jpg`, `VID_20261221_143022.mp4`,
/// `Screenshot_2026-12-21_14-30-22.png`, `PXL_20261221_143022123.jpg`, etc.
pub fn filename_timestamp(path: &Path) -> Option<[u32; 5]> {
    let stem = path.file_stem()?.to_str()?;
    // Compact form: 8 digits, separator, 4-6 digits (YYYYMMDD_HHMM...)
    let bytes = stem.as_bytes();
    for start in 0..bytes.len() {
        if start + 13 <= bytes.len()
            && bytes[start..start + 8].iter().all(u8::is_ascii_digit)
            && matches!(bytes[start + 8], b'_' | b'-' | b' ' | b'T')
            && bytes[start + 9..start + 13].iter().all(u8::is_ascii_digit)
        {
            let year = stem[start..start + 4].parse().ok()?;
            let month = stem[start + 4..start + 6].parse().ok()?;
            let day = stem[start + 6..start + 8].parse().ok()?;
            let hour = stem[start + 9..start + 11].parse().ok()?;
            let minute = stem[start + 11..start + 13].parse().ok()?;
            if let Some(dt) = valid_datetime([year, month, day, hour, minute]) {
                return Some(dt);
            }
        }
        // Dashed form: YYYY-MM-DD[ _T]HH[-:]MM
        if start + 16 <= bytes.len()
            && bytes[start..start + 4].iter().all(u8::is_ascii_digit)
            && bytes[start + 4] == b'-'
            && bytes[start + 5..start + 7].iter().all(u8::is_ascii_digit)
            && bytes[start + 7] == b'-'
            && bytes[start + 8..start + 10].iter().all(u8::is_ascii_digit)
            && matches!(bytes[start + 10], b'_' | b'-' | b' ' | b'T')
            && bytes[start + 11..start + 13].iter().all(u8::is_ascii_digit)
            && matches!(bytes[start + 13], b'-' | b':')
            && bytes[start + 14..start + 16].iter().all(u8::is_ascii_digit)
        {
            let year = stem[start..start + 4].parse().ok()?;
            let month = stem[start + 5..start + 7].parse().ok()?;
            let day = stem[start + 8..start + 10].parse().ok()?;
            let hour = stem[start + 11..start + 13].parse().ok()?;
            let minute = stem[start + 14..start + 16].parse().ok()?;
            if let Some(dt) = valid_datetime([year, month, day, hour, minute]) {
                return Some(dt);
            }
        }
    }
    None
}

fn valid_datetime([year, month, day, hour, minute]: [u32; 5]) -> Option<[u32; 5]> {
    if (1970..=2200).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour <= 23
        && minute <= 59
    {
        Some([year, month, day, hour, minute])
    } else {
        None
    }
}

fn mtime_unix(mtime: Option<SystemTime>) -> i64 {
    mtime
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn local_datetime(time: i64) -> [u32; 5] {
    let t = time as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r writes into our valid `tm`.
    unsafe { libc::localtime_r(&t, &mut tm) };
    [
        (tm.tm_year + 1900).max(1970) as u32,
        (tm.tm_mon + 1).clamp(1, 12) as u32,
        tm.tm_mday.clamp(1, 31) as u32,
        tm.tm_hour.clamp(0, 23) as u32,
        tm.tm_min.clamp(0, 59) as u32,
    ]
}

fn local_parts_to_unix([year, month, day, hour, minute]: [u32; 5]) -> Option<i64> {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year as i32 - 1900;
    tm.tm_mon = month as i32 - 1;
    tm.tm_mday = day as i32;
    tm.tm_hour = hour as i32;
    tm.tm_min = minute as i32;
    tm.tm_sec = 0;
    tm.tm_isdst = -1;
    // SAFETY: mktime normalises `tm` and returns unix seconds.
    let ts = unsafe { libc::mktime(&mut tm) };
    (ts >= 0).then_some(ts as i64)
}

/// "Today", "Yesterday", "21 December", or with the year when not this year.
pub fn day_label([year, month, date, ..]: [u32; 5]) -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let today = local_date(now);
    if today == [year, month, date] {
        return tr("Today").into();
    }
    if local_date(now - 24 * 60 * 60) == [year, month, date] {
        return tr("Yesterday").into();
    }
    let name = tr(MONTHS[(month as usize).clamp(1, 12) - 1]);
    let this_year = today[0] == year;
    let (date, year) = (date.to_string(), year.to_string());
    let values = [
        ("day", date.as_str()),
        ("month", name),
        ("year", year.as_str()),
    ];
    if this_year {
        fill("{day} {month}", &values)
    } else {
        fill("{day} {month} {year}", &values)
    }
}

pub fn long_date([year, month, date, hour, minute]: [u32; 5]) -> String {
    let name = tr(MONTHS[(month as usize).clamp(1, 12) - 1]);
    fill(
        "{day} {month} {year}, {time}",
        &[
            ("day", &date.to_string()),
            ("month", name),
            ("year", &year.to_string()),
            ("time", &format!("{hour:02}:{minute:02}")),
        ],
    )
}

fn local_date(time: libc::time_t) -> [u32; 3] {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r writes into our valid `tm`.
    unsafe { libc::localtime_r(&time, &mut tm) };
    [
        (tm.tm_year + 1900) as u32,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
    ]
}

fn shutter_speed(micros: f32) -> String {
    if micros >= 1e6 {
        format!("{:.1} s", micros / 1e6)
    } else {
        format!("1/{} s", (1e6 / micros.max(1.0)).round())
    }
}

pub fn file_size(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.2} GB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KB", bytes.div_ceil(1 << 10))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_camera_and_screenshot_filenames() {
        assert_eq!(
            filename_timestamp(Path::new("/tmp/IMG_20261221_143022.jpg")),
            Some([2026, 12, 21, 14, 30])
        );
        assert_eq!(
            filename_timestamp(Path::new("/tmp/Screenshot_2026-05-09_08-15-40.png")),
            Some([2026, 5, 9, 8, 15])
        );
        assert_eq!(
            filename_timestamp(Path::new("/tmp/PXL_20250102_235900123.jpg")),
            Some([2025, 1, 2, 23, 59])
        );
        assert_eq!(filename_timestamp(Path::new("/tmp/vacation.jpg")), None);
    }

    #[test]
    fn parses_little_endian_jpeg_exif() {
        // Minimal JPEG with APP1 Exif header: Orientation = 6, Make = "Denial",
        // ExifIFD with DateTimeOriginal = "2026:07:15 18:45:00" and ISO = 400.
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II\x2A\x00");
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
        // IFD0: 3 entries (2 + 36 + 4 = 42 bytes -> ends at 50)
        tiff.extend_from_slice(&3u16.to_le_bytes());
        // Entry 1: Make (0x010F), ASCII (2), count 7, offset 50
        tiff.extend_from_slice(&0x010Fu16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&7u32.to_le_bytes());
        tiff.extend_from_slice(&50u32.to_le_bytes());
        // Entry 2: Orientation (0x0112), SHORT (3), count 1, inline 6
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u32.to_le_bytes());
        // Entry 3: ExifIFD (0x8769), LONG (4), count 1, offset 60
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&60u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        assert_eq!(tiff.len(), 50);
        tiff.extend_from_slice(b"Denial\0\0\0\0"); // 10 bytes -> 60
        assert_eq!(tiff.len(), 60);
        // ExifIFD at 60: 2 entries (2 + 24 + 4 = 30 -> ends at 90)
        tiff.extend_from_slice(&2u16.to_le_bytes());
        // ISO (0x8827), SHORT (3), count 1, value 400
        tiff.extend_from_slice(&0x8827u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&400u32.to_le_bytes());
        // DateTimeOriginal (0x9003), ASCII (2), count 20, offset 90
        tiff.extend_from_slice(&0x9003u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&20u32.to_le_bytes());
        tiff.extend_from_slice(&90u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), 90);
        tiff.extend_from_slice(b"2026:07:15 18:45:00\0");

        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        jpeg.extend_from_slice(&seg_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);

        let block = find_tiff_block(&jpeg).expect("tiff block");
        let mut info = ExifInfo {
            orientation: 1,
            ..ExifInfo::default()
        };
        parse_tiff(block, &mut info);
        assert_eq!(info.orientation, 6);
        assert_eq!(info.make.as_deref(), Some("Denial"));
        assert_eq!(info.iso, Some(400));
        assert_eq!(info.taken, Some([2026, 7, 15, 18, 45]));
    }

    #[test]
    fn formats_exposure_summary_cleanly() {
        let info = ExifInfo {
            orientation: 1,
            f_number: Some(1.8),
            exposure_time: Some((1, 250)),
            iso: Some(100),
            focal_length: Some(24.0),
            ..ExifInfo::default()
        };
        assert_eq!(
            info.exposure_line().as_deref(),
            Some("f/1.8 · 1/250 s · ISO 100 · 24 mm")
        );
    }
}
