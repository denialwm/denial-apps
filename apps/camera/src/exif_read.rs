//! Pure-Rust, zero-dependency JPEG EXIF APP1 reader.
//!
//! Reads at most the first 64 KiB of a JPEG file so inspecting photo metadata
//! in the gallery viewer is instant even for 12+ MP images. Supports both
//! little-endian (`II`) and big-endian (`MM`) TIFF headers, IFD0, ExifIFD
//! (`0x8769`), and GPS IFD (`0x8825`), with strict bounds checking throughout.

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Maximum header prefix read from disk (64 KiB covers APP0 + full APP1 EXIF).
const MAX_HEADER_BYTES: u64 = 65_536;
/// Safety cap on entries per IFD so malformed inputs never spin.
const MAX_IFD_ENTRIES: usize = 512;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExifSummary {
    pub make: Option<String>,
    pub model: Option<String>,
    pub date_time: Option<String>,
    pub exposure_us: Option<f32>,
    pub iso: Option<u32>,
    pub ev_bias: Option<f32>,
    pub wb_auto: Option<bool>,
    pub digital_zoom: Option<f32>,
    pub flash_fired: Option<bool>,
    pub gps: Option<(f64, f64)>,
}

/// Reads up to the first 64 KiB of `path` and parses its JPEG EXIF APP1 block.
pub fn read_jpeg_exif(path: &Path) -> Option<ExifSummary> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::with_capacity(16_384);
    file.take(MAX_HEADER_BYTES).read_to_end(&mut buf).ok()?;
    parse_jpeg_exif(&buf)
}

/// Parses EXIF metadata from a JPEG byte slice (or its header prefix).
pub fn parse_jpeg_exif(bytes: &[u8]) -> Option<ExifSummary> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }

    let mut pos = 2usize;
    while pos < bytes.len() {
        // JPEG markers begin with one or more 0xFF fill bytes.
        if bytes[pos] != 0xFF {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;

        // Start of Scan (0xDA) or End of Image (0xD9): no EXIF after image data.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        // Standalone markers without a length field (RST0..RST7, TEM, SOI).
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }

        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }
        let payload_start = pos + 2;
        let seg_end = pos.checked_add(seg_len)?;
        if seg_end > bytes.len() {
            return None;
        }
        let payload = &bytes[payload_start..seg_end];

        if marker == 0xE1 && payload.starts_with(b"Exif\0\0") {
            return parse_tiff(&payload[6..]);
        }

        pos = seg_end;
    }

    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn u16(self, bytes: &[u8]) -> Option<u16> {
        let arr: [u8; 2] = bytes.get(0..2)?.try_into().ok()?;
        Some(match self {
            Self::Little => u16::from_le_bytes(arr),
            Self::Big => u16::from_be_bytes(arr),
        })
    }

    fn u32(self, bytes: &[u8]) -> Option<u32> {
        let arr: [u8; 4] = bytes.get(0..4)?.try_into().ok()?;
        Some(match self {
            Self::Little => u32::from_le_bytes(arr),
            Self::Big => u32::from_be_bytes(arr),
        })
    }

    fn i32(self, bytes: &[u8]) -> Option<i32> {
        let arr: [u8; 4] = bytes.get(0..4)?.try_into().ok()?;
        Some(match self {
            Self::Little => i32::from_le_bytes(arr),
            Self::Big => i32::from_be_bytes(arr),
        })
    }

    fn rational(self, bytes: &[u8]) -> Option<f64> {
        let num = self.u32(bytes.get(0..4)?)?;
        let den = self.u32(bytes.get(4..8)?)?;
        if den == 0 {
            return None;
        }
        Some(f64::from(num) / f64::from(den))
    }

    fn srational(self, bytes: &[u8]) -> Option<f64> {
        let num = self.i32(bytes.get(0..4)?)?;
        let den = self.i32(bytes.get(4..8)?)?;
        if den == 0 {
            return None;
        }
        Some(f64::from(num) / f64::from(den))
    }
}

struct Entry<'a> {
    tag: u16,
    typ: u16,
    count: u32,
    data: &'a [u8],
}

fn type_size(typ: u16) -> Option<usize> {
    match typ {
        1 | 2 | 6 | 7 => Some(1), // BYTE, ASCII, SBYTE, UNDEFINED
        3 | 8 => Some(2),         // SHORT, SSHORT
        4 | 9 | 11 => Some(4),    // LONG, SLONG, FLOAT
        5 | 10 | 12 => Some(8),   // RATIONAL, SRATIONAL, DOUBLE
        _ => None,
    }
}

fn read_ifd<'a>(tiff: &'a [u8], endian: Endian, offset: usize) -> Vec<Entry<'a>> {
    let Some(count_bytes) = tiff.get(offset..offset.saturating_add(2)) else {
        return Vec::new();
    };
    let Some(raw_count) = endian.u16(count_bytes) else {
        return Vec::new();
    };
    let count = usize::from(raw_count).min(MAX_IFD_ENTRIES);
    let mut entries = Vec::with_capacity(count);
    let table_start = offset + 2;

    for i in 0..count {
        let Some(entry_off) = table_start.checked_add(i * 12) else {
            break;
        };
        let Some(raw) = tiff.get(entry_off..entry_off.saturating_add(12)) else {
            break;
        };
        let (Some(tag), Some(typ), Some(val_count)) = (
            endian.u16(&raw[0..2]),
            endian.u16(&raw[2..4]),
            endian.u32(&raw[4..8]),
        ) else {
            continue;
        };
        let Some(elem_size) = type_size(typ) else {
            continue;
        };
        let Some(total_bytes) = (val_count as usize).checked_mul(elem_size) else {
            continue;
        };
        let data = if total_bytes <= 4 {
            &raw[8..8 + total_bytes]
        } else {
            let Some(val_off) = endian.u32(&raw[8..12]).map(|o| o as usize) else {
                continue;
            };
            let Some(end) = val_off.checked_add(total_bytes) else {
                continue;
            };
            let Some(slice) = tiff.get(val_off..end) else {
                continue;
            };
            slice
        };
        entries.push(Entry {
            tag,
            typ,
            count: val_count,
            data,
        });
    }

    entries
}

fn entry_ascii(entry: &Entry<'_>) -> Option<String> {
    if entry.typ != 2 {
        return None;
    }
    let nul_pos = entry
        .data
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(entry.data.len());
    let text = std::str::from_utf8(&entry.data[..nul_pos]).ok()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

fn entry_u32(entry: &Entry<'_>, endian: Endian) -> Option<u32> {
    if entry.count == 0 {
        return None;
    }
    match entry.typ {
        3 => endian.u16(entry.data).map(u32::from),
        4 => endian.u32(entry.data),
        _ => None,
    }
}

fn entry_dms(entry: &Entry<'_>, endian: Endian) -> Option<f64> {
    if entry.typ != 5 || entry.count < 3 || entry.data.len() < 24 {
        return None;
    }
    let deg = endian.rational(&entry.data[0..8])?;
    let min = endian.rational(&entry.data[8..16])?;
    let sec = endian.rational(&entry.data[16..24])?;
    let value = deg + min / 60.0 + sec / 3600.0;
    value.is_finite().then_some(value)
}

fn parse_tiff(tiff: &[u8]) -> Option<ExifSummary> {
    if tiff.len() < 8 {
        return None;
    }
    let endian = match &tiff[0..2] {
        b"II" => Endian::Little,
        b"MM" => Endian::Big,
        _ => return None,
    };
    if endian.u16(&tiff[2..4]) != Some(42) {
        return None;
    }
    let ifd0_off = endian.u32(&tiff[4..8])? as usize;
    if ifd0_off >= tiff.len() {
        return None;
    }

    let mut summary = ExifSummary::default();
    let mut exif_ifd_off: Option<usize> = None;
    let mut gps_ifd_off: Option<usize> = None;

    for entry in read_ifd(tiff, endian, ifd0_off) {
        match entry.tag {
            0x010F => summary.make = entry_ascii(&entry),
            0x0110 => summary.model = entry_ascii(&entry),
            0x0132 if summary.date_time.is_none() => {
                summary.date_time = entry_ascii(&entry);
            }
            0x8769 => exif_ifd_off = entry_u32(&entry, endian).map(|o| o as usize),
            0x8825 => gps_ifd_off = entry_u32(&entry, endian).map(|o| o as usize),
            _ => {}
        }
    }

    if let Some(off) = exif_ifd_off {
        for entry in read_ifd(tiff, endian, off) {
            match entry.tag {
                0x829A => {
                    // ExposureTime (RATIONAL seconds)
                    if entry.typ == 5
                        && let Some(secs) = endian.rational(entry.data)
                        && secs > 0.0
                    {
                        summary.exposure_us = Some((secs * 1_000_000.0) as f32);
                    }
                }
                0x8827 => {
                    // ISOSpeedRatings (SHORT or LONG)
                    if let Some(iso) = entry_u32(&entry, endian)
                        && iso > 0
                    {
                        summary.iso = Some(iso);
                    }
                }
                0x8832 => {
                    // RecommendedExposureIndex fallback
                    if summary.iso.is_none()
                        && let Some(iso) = entry_u32(&entry, endian)
                        && iso > 0
                    {
                        summary.iso = Some(iso);
                    }
                }
                0x9003 => {
                    // DateTimeOriginal overrides IFD0 DateTime
                    if let Some(dt) = entry_ascii(&entry) {
                        summary.date_time = Some(dt);
                    }
                }
                0x9204 => {
                    // ExposureBiasValue (SRATIONAL)
                    if entry.typ == 10
                        && let Some(ev) = endian.srational(entry.data)
                    {
                        summary.ev_bias = Some(ev as f32);
                    }
                }
                0x9209 => {
                    // Flash (SHORT; bit 0 indicates flash fired)
                    if let Some(flash) = entry_u32(&entry, endian) {
                        summary.flash_fired = Some((flash & 1) != 0);
                    }
                }
                0xA403 => {
                    // WhiteBalance (0 = auto, 1 = manual)
                    if let Some(wb) = entry_u32(&entry, endian) {
                        summary.wb_auto = match wb {
                            0 => Some(true),
                            1 => Some(false),
                            _ => None,
                        };
                    }
                }
                0xA404 => {
                    // DigitalZoomRatio (RATIONAL; numerator 0 means unused)
                    if entry.typ == 5
                        && let Some(ratio) = endian.rational(entry.data)
                        && ratio > 0.0
                    {
                        summary.digital_zoom = Some(ratio as f32);
                    }
                }
                _ => {}
            }
        }
    }

    if let Some(off) = gps_ifd_off {
        let mut lat_ref: Option<char> = None;
        let mut lon_ref: Option<char> = None;
        let mut lat_val: Option<f64> = None;
        let mut lon_val: Option<f64> = None;

        for entry in read_ifd(tiff, endian, off) {
            match entry.tag {
                0x0001 => {
                    lat_ref = entry_ascii(&entry)
                        .and_then(|s| s.chars().next())
                        .map(|c| c.to_ascii_uppercase());
                }
                0x0002 => lat_val = entry_dms(&entry, endian),
                0x0003 => {
                    lon_ref = entry_ascii(&entry)
                        .and_then(|s| s.chars().next())
                        .map(|c| c.to_ascii_uppercase());
                }
                0x0004 => lon_val = entry_dms(&entry, endian),
                _ => {}
            }
        }

        if let (Some(lat), Some(lon)) = (lat_val, lon_val) {
            let lat_sign = match lat_ref {
                Some('S') => -1.0,
                Some('N') | None => 1.0,
                _ => 1.0,
            };
            let lon_sign = match lon_ref {
                Some('W') => -1.0,
                Some('E') | None => 1.0,
                _ => 1.0,
            };
            let lat = lat * lat_sign;
            let lon = lon * lon_sign;
            if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
                summary.gps = Some((lat, lon));
            }
        }
    }

    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TiffBuilder {
        endian: Endian,
    }

    impl TiffBuilder {
        fn push_u16(&self, out: &mut Vec<u8>, v: u16) {
            out.extend_from_slice(&match self.endian {
                Endian::Little => v.to_le_bytes(),
                Endian::Big => v.to_be_bytes(),
            });
        }

        fn push_u32(&self, out: &mut Vec<u8>, v: u32) {
            out.extend_from_slice(&match self.endian {
                Endian::Little => v.to_le_bytes(),
                Endian::Big => v.to_be_bytes(),
            });
        }

        fn push_i32(&self, out: &mut Vec<u8>, v: i32) {
            out.extend_from_slice(&match self.endian {
                Endian::Little => v.to_le_bytes(),
                Endian::Big => v.to_be_bytes(),
            });
        }

        fn build_ifd(&self, base_offset: usize, entries: &[(u16, u16, u32, Vec<u8>)]) -> Vec<u8> {
            let header_len = 2 + entries.len() * 12 + 4;
            let mut out = Vec::new();
            let mut extra = Vec::new();
            self.push_u16(&mut out, entries.len() as u16);

            for (tag, typ, count, raw) in entries {
                self.push_u16(&mut out, *tag);
                self.push_u16(&mut out, *typ);
                self.push_u32(&mut out, *count);
                if raw.len() <= 4 {
                    out.extend_from_slice(raw);
                    out.resize(out.len() + (4 - raw.len()), 0);
                } else {
                    let off = (base_offset + header_len + extra.len()) as u32;
                    self.push_u32(&mut out, off);
                    extra.extend_from_slice(raw);
                }
            }
            // Next IFD offset = 0
            self.push_u32(&mut out, 0);
            out.extend_from_slice(&extra);
            out
        }

        fn u16_bytes(&self, v: u16) -> Vec<u8> {
            let mut b = Vec::new();
            self.push_u16(&mut b, v);
            b
        }

        fn u32_bytes(&self, v: u32) -> Vec<u8> {
            let mut b = Vec::new();
            self.push_u32(&mut b, v);
            b
        }

        fn rational_bytes(&self, pairs: &[(u32, u32)]) -> Vec<u8> {
            let mut b = Vec::new();
            for &(n, d) in pairs {
                self.push_u32(&mut b, n);
                self.push_u32(&mut b, d);
            }
            b
        }

        fn srational_bytes(&self, n: i32, d: i32) -> Vec<u8> {
            let mut b = Vec::new();
            self.push_i32(&mut b, n);
            self.push_i32(&mut b, d);
            b
        }

        fn wrap_jpeg(&self, with_app0: bool, exif_entries: Vec<(u16, u16, u32, Vec<u8>)>, gps_entries: Vec<(u16, u16, u32, Vec<u8>)>) -> Vec<u8> {
            let make = b"Denial\0".to_vec();
            let model = b"Edge 70\0".to_vec();
            let dt = b"2026:12:28 12:00:00\0".to_vec();

            // Lay out IFD0 first with placeholder offsets, then append ExifIFD and GPS IFD.
            let ifd0_placeholder = self.build_ifd(
                8,
                &[
                    (0x010F, 2, make.len() as u32, make.clone()),
                    (0x0110, 2, model.len() as u32, model.clone()),
                    (0x0132, 2, dt.len() as u32, dt.clone()),
                    (0x8769, 4, 1, self.u32_bytes(0)),
                    (0x8825, 4, 1, self.u32_bytes(0)),
                ],
            );
            let exif_off = 8 + ifd0_placeholder.len();
            let exif_block = self.build_ifd(exif_off, &exif_entries);
            let gps_off = exif_off + exif_block.len();
            let gps_block = self.build_ifd(gps_off, &gps_entries);

            let ifd0 = self.build_ifd(
                8,
                &[
                    (0x010F, 2, make.len() as u32, make),
                    (0x0110, 2, model.len() as u32, model),
                    (0x0132, 2, dt.len() as u32, dt),
                    (0x8769, 4, 1, self.u32_bytes(exif_off as u32)),
                    (0x8825, 4, 1, self.u32_bytes(gps_off as u32)),
                ],
            );

            let mut tiff = Vec::new();
            tiff.extend_from_slice(match self.endian {
                Endian::Little => b"II",
                Endian::Big => b"MM",
            });
            self.push_u16(&mut tiff, 42);
            self.push_u32(&mut tiff, 8);
            tiff.extend_from_slice(&ifd0);
            tiff.extend_from_slice(&exif_block);
            tiff.extend_from_slice(&gps_block);

            let mut jpeg = vec![0xFF, 0xD8];
            if with_app0 {
                // Minimal JFIF APP0 segment before APP1.
                let app0 = b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0";
                jpeg.extend_from_slice(&[0xFF, 0xE0]);
                jpeg.extend_from_slice(&((app0.len() + 2) as u16).to_be_bytes());
                jpeg.extend_from_slice(app0);
            }
            let app1_payload_len = 6 + tiff.len();
            jpeg.extend_from_slice(&[0xFF, 0xE1]);
            jpeg.extend_from_slice(&((app1_payload_len + 2) as u16).to_be_bytes());
            jpeg.extend_from_slice(b"Exif\0\0");
            jpeg.extend_from_slice(&tiff);
            // SOS + EOI
            jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
            jpeg
        }
    }

    #[test]
    fn parses_little_endian_exif_and_north_east_gps() {
        let b = TiffBuilder {
            endian: Endian::Little,
        };
        let orig = b"2026:12:28 17:45:10\0".to_vec();
        let exif = vec![
            (0x829A, 5, 1, b.rational_bytes(&[(1, 100)])), // 10,000 us
            (0x8827, 3, 1, b.u16_bytes(400)),
            (0x9003, 2, orig.len() as u32, orig),
            (0x9204, 10, 1, b.srational_bytes(3, 2)), // +1.5 EV
            (0x9209, 3, 1, b.u16_bytes(1)),           // flash fired
            (0xA403, 3, 1, b.u16_bytes(0)),           // auto WB
            (0xA404, 5, 1, b.rational_bytes(&[(20, 10)])), // 2.0x zoom
        ];
        // Tokyo: 35 deg 40 min 34.32 sec N, 139 deg 39 min 0.00 sec E
        let gps = vec![
            (0x0001, 2, 2, b"N\0".to_vec()),
            (0x0002, 5, 3, b.rational_bytes(&[(35, 1), (40, 1), (3432, 100)])),
            (0x0003, 2, 2, b"E\0".to_vec()),
            (0x0004, 5, 3, b.rational_bytes(&[(139, 1), (39, 1), (0, 1)])),
        ];
        let jpeg = b.wrap_jpeg(false, exif, gps);
        let parsed = parse_jpeg_exif(&jpeg).expect("parsed LE exif");

        assert_eq!(parsed.make.as_deref(), Some("Denial"));
        assert_eq!(parsed.model.as_deref(), Some("Edge 70"));
        assert_eq!(parsed.date_time.as_deref(), Some("2026:12:28 17:45:10"));
        assert!((parsed.exposure_us.unwrap() - 10_000.0).abs() < 0.5);
        assert_eq!(parsed.iso, Some(400));
        assert!((parsed.ev_bias.unwrap() - 1.5).abs() < 1e-4);
        assert_eq!(parsed.flash_fired, Some(true));
        assert_eq!(parsed.wb_auto, Some(true));
        assert!((parsed.digital_zoom.unwrap() - 2.0).abs() < 1e-4);

        let (lat, lon) = parsed.gps.expect("gps");
        assert!((lat - (35.0 + 40.0 / 60.0 + 34.32 / 3600.0)).abs() < 1e-6);
        assert!((lon - (139.0 + 39.0 / 60.0)).abs() < 1e-6);
    }

    #[test]
    fn parses_big_endian_exif_negative_ev_and_south_west_gps() {
        let b = TiffBuilder {
            endian: Endian::Big,
        };
        let exif = vec![
            (0x829A, 5, 1, b.rational_bytes(&[(1, 500)])), // 2,000 us
            (0x8827, 3, 1, b.u16_bytes(800)),
            (0x9204, 10, 1, b.srational_bytes(-2, 3)), // -0.6667 EV
            (0x9209, 3, 1, b.u16_bytes(0x10)),         // flash off, did not fire (bit 0 = 0)
            (0xA403, 3, 1, b.u16_bytes(1)),            // manual WB
            (0xA404, 5, 1, b.rational_bytes(&[(0, 1)])), // unused zoom -> None
        ];
        // Buenos Aires: 34 deg 36 min 13.4 sec S, 58 deg 22 min 53.6 sec W
        let gps = vec![
            (0x0001, 2, 2, b"S\0".to_vec()),
            (0x0002, 5, 3, b.rational_bytes(&[(34, 1), (36, 1), (134, 10)])),
            (0x0003, 2, 2, b"W\0".to_vec()),
            (0x0004, 5, 3, b.rational_bytes(&[(58, 1), (22, 1), (536, 10)])),
        ];
        let jpeg = b.wrap_jpeg(true, exif, gps);
        let parsed = parse_jpeg_exif(&jpeg).expect("parsed BE exif");

        assert_eq!(parsed.make.as_deref(), Some("Denial"));
        assert_eq!(parsed.model.as_deref(), Some("Edge 70"));
        // Falls back to IFD0 DateTime when DateTimeOriginal is absent.
        assert_eq!(parsed.date_time.as_deref(), Some("2026:12:28 12:00:00"));
        assert!((parsed.exposure_us.unwrap() - 2_000.0).abs() < 0.5);
        assert_eq!(parsed.iso, Some(800));
        assert!((parsed.ev_bias.unwrap() + (2.0 / 3.0)).abs() < 1e-4);
        assert_eq!(parsed.flash_fired, Some(false));
        assert_eq!(parsed.wb_auto, Some(false));
        assert_eq!(parsed.digital_zoom, None);

        let (lat, lon) = parsed.gps.expect("gps");
        assert!((lat + (34.0 + 36.0 / 60.0 + 13.4 / 3600.0)).abs() < 1e-6);
        assert!((lon + (58.0 + 22.0 / 60.0 + 53.6 / 3600.0)).abs() < 1e-6);
    }

    #[test]
    fn reads_exif_from_file_over_64kb() {
        let b = TiffBuilder {
            endian: Endian::Little,
        };
        let mut jpeg = b.wrap_jpeg(
            false,
            vec![(0x8827, 3, 1, b.u16_bytes(100))],
            Vec::new(),
        );
        // Append 100 KiB of dummy image payload to verify 64 KiB prefix read works.
        jpeg.resize(jpeg.len() + 100_000, 0xAB);

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir()
            .join(format!("denial-camera-exif-{}-{nanos}.jpg", std::process::id()));
        std::fs::write(&path, &jpeg).expect("write temp jpeg");
        let parsed = read_jpeg_exif(&path).expect("read jpeg exif");
        assert_eq!(parsed.iso, Some(100));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn never_panics_on_malformed_inputs() {
        assert_eq!(parse_jpeg_exif(&[]), None);
        assert_eq!(parse_jpeg_exif(&[0x00, 0x01, 0x02]), None);
        assert_eq!(parse_jpeg_exif(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01]), None);
        assert_eq!(parse_jpeg_exif(&[0xFF, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF, 0x45]), None);
        // Valid APP1 Exif header with garbage TIFF body and huge out-of-bounds IFD offset.
        let mut bad = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x10];
        bad.extend_from_slice(b"Exif\0\0II");
        bad.extend_from_slice(&42u16.to_le_bytes());
        bad.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert_eq!(parse_jpeg_exif(&bad), None);
    }
}
