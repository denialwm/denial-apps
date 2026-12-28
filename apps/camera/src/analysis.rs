//! Off-main-thread live preview analyzer: 64-bin RGB + luminance histogram,
//! highlight clipping percentage, zebra stripes, and Sobel focus peaking.
//!
//! When all three toggles in `AnalysisConfig` are false, `AnalysisTx::submit`
//! performs a single atomic load and returns immediately with zero allocations
//! and zero CPU work.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::Instant;

use gpui::RenderImage;
use image::{Frame, RgbaImage};

const FLAG_HISTOGRAM: u8 = 1 << 0;
const FLAG_ZEBRA: u8 = 1 << 1;
const FLAG_PEAKING: u8 = 1 << 2;

/// Cap analysis rate to ~15 Hz (66 ms between frames).
const MIN_INTERVAL_MS: u64 = 66;
/// Highlight clipping threshold (any channel >= 250).
const CLIP_THRESHOLD: u8 = 250;
/// Maximum width of the compact BGRA zebra / focus-peaking overlay.
const MAX_OVERLAY_WIDTH: u32 = 360;
/// Maximum height of the compact overlay (guards tall narrow frames).
const MAX_OVERLAY_HEIGHT: u32 = 640;
/// Sobel L1 gradient magnitude threshold for focus peaking.
const PEAKING_THRESHOLD: i32 = 160;
/// Gradient span over which peaking alpha ramps from subtle to full.
const PEAKING_RANGE: f32 = 360.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnalysisConfig {
    pub histogram: bool,
    pub zebra: bool,
    pub focus_peaking: bool,
}

impl AnalysisConfig {
    pub fn any(self) -> bool {
        self.histogram || self.zebra || self.focus_peaking
    }

    fn to_bits(self) -> u8 {
        let mut bits = 0u8;
        if self.histogram {
            bits |= FLAG_HISTOGRAM;
        }
        if self.zebra {
            bits |= FLAG_ZEBRA;
        }
        if self.focus_peaking {
            bits |= FLAG_PEAKING;
        }
        bits
    }

    fn from_bits(bits: u8) -> Self {
        Self {
            histogram: (bits & FLAG_HISTOGRAM) != 0,
            zebra: (bits & FLAG_ZEBRA) != 0,
            focus_peaking: (bits & FLAG_PEAKING) != 0,
        }
    }
}

#[derive(Clone)]
pub struct FrameAnalysis {
    pub luma: [f32; 64],
    pub red: [f32; 64],
    pub green: [f32; 64],
    pub blue: [f32; 64],
    pub clipped_pct: f32,
    pub overlay: Option<Arc<RenderImage>>,
}

impl Default for FrameAnalysis {
    fn default() -> Self {
        Self {
            luma: [0.0; 64],
            red: [0.0; 64],
            green: [0.0; 64],
            blue: [0.0; 64],
            clipped_pct: 0.0,
            overlay: None,
        }
    }
}

struct PendingFrame {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

/// Non-blocking handle for feeding live BGRA preview frames to the analyzer
/// thread and toggling features without locks.
#[derive(Clone)]
pub struct AnalysisTx {
    config: Arc<AtomicU8>,
    tx: async_channel::Sender<PendingFrame>,
    recycle_rx: async_channel::Receiver<Vec<u8>>,
    epoch: Instant,
    last_ms: Arc<AtomicU64>,
}

impl AnalysisTx {
    pub fn set_config(&self, config: AnalysisConfig) {
        let prev = self.config.swap(config.to_bits(), Ordering::Relaxed);
        if prev != config.to_bits() && config.any() {
            // Allow the next frame through immediately when a tool is toggled on.
            self.last_ms.store(0, Ordering::Relaxed);
        }
    }

    pub fn config(&self) -> AnalysisConfig {
        AnalysisConfig::from_bits(self.config.load(Ordering::Relaxed))
    }

    /// Submits a BGRA preview frame (`width * height * 4` bytes) for off-thread
    /// analysis. Does zero work and zero allocations when all flags are off,
    /// when throttled above ~15 Hz, or while the worker is still busy.
    pub fn submit(&self, width: u32, height: u32, bgra: &[u8]) {
        if self.config.load(Ordering::Relaxed) == 0 || width == 0 || height == 0 {
            return;
        }
        if self.tx.is_full() {
            return;
        }
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if expected == 0 || bgra.len() < expected {
            return;
        }
        let now_ms = self.epoch.elapsed().as_millis() as u64;
        let prev = self.last_ms.load(Ordering::Relaxed);
        if prev != 0 && now_ms.saturating_sub(prev) < MIN_INTERVAL_MS {
            return;
        }
        // Record submission timestamp (monotonic non-zero marker).
        self.last_ms.store(now_ms.max(1), Ordering::Relaxed);

        let mut buf = self.recycle_rx.try_recv().unwrap_or_default();
        buf.clear();
        buf.extend_from_slice(&bgra[..expected]);
        let _ = self.tx.try_send(PendingFrame {
            width,
            height,
            bgra: buf,
        });
    }
}

pub struct Analyzer;

impl Analyzer {
    /// Spawns the dedicated background analysis thread. The thread exits
    /// automatically once all `AnalysisTx` clones or the returned receiver
    /// are dropped.
    pub fn spawn() -> (AnalysisTx, async_channel::Receiver<FrameAnalysis>) {
        let config = Arc::new(AtomicU8::new(0));
        let (frame_tx, frame_rx) = async_channel::bounded::<PendingFrame>(1);
        let (out_tx, out_rx) = async_channel::bounded::<FrameAnalysis>(1);
        let (recycle_tx, recycle_rx) = async_channel::bounded::<Vec<u8>>(2);

        let worker_config = config.clone();
        std::thread::Builder::new()
            .name("camera-analysis".into())
            .spawn(move || worker_loop(worker_config, frame_rx, out_tx, recycle_tx))
            .expect("camera analysis thread");

        let handle = AnalysisTx {
            config,
            tx: frame_tx,
            recycle_rx,
            epoch: Instant::now(),
            last_ms: Arc::new(AtomicU64::new(0)),
        };
        (handle, out_rx)
    }
}

fn worker_loop(
    config_bits: Arc<AtomicU8>,
    frame_rx: async_channel::Receiver<PendingFrame>,
    out_tx: async_channel::Sender<FrameAnalysis>,
    recycle_tx: async_channel::Sender<Vec<u8>>,
) {
    while let Ok(frame) = frame_rx.recv_blocking() {
        let cfg = AnalysisConfig::from_bits(config_bits.load(Ordering::Relaxed));
        if cfg.any() {
            let result = analyze_frame(frame.width, frame.height, &frame.bgra, cfg);
            match out_tx.try_send(result) {
                Ok(()) | Err(async_channel::TrySendError::Full(_)) => {}
                Err(async_channel::TrySendError::Closed(_)) => return,
            }
        }
        let _ = recycle_tx.try_send(frame.bgra);
        if out_tx.is_closed() {
            return;
        }
    }
}

/// Pure single-frame analysis on a BGRA buffer (`[b, g, r, a]` per pixel).
pub fn analyze_frame(width: u32, height: u32, bgra: &[u8], config: AnalysisConfig) -> FrameAnalysis {
    let mut out = FrameAnalysis::default();
    if !config.any() || width == 0 || height == 0 {
        return out;
    }
    let w = width as usize;
    let h = height as usize;
    let expected = match w.checked_mul(h).and_then(|n| n.checked_mul(4)) {
        Some(n) if bgra.len() >= n => n,
        _ => return out,
    };
    let pixels = &bgra[..expected];

    if config.histogram || config.zebra {
        let (luma, red, green, blue, clipped_pct) = compute_histogram(w, h, pixels);
        if config.histogram {
            out.luma = luma;
            out.red = red;
            out.green = green;
            out.blue = blue;
        }
        out.clipped_pct = clipped_pct;
    }

    if config.zebra || config.focus_peaking {
        let (ow, oh, overlay_bgra) =
            build_overlay_bgra(w, h, pixels, config.zebra, config.focus_peaking);
        if let Some(img) = RgbaImage::from_raw(ow, oh, overlay_bgra) {
            out.overlay = Some(Arc::new(RenderImage::new([Frame::new(img)])));
        }
    }

    out
}

fn compute_histogram(
    width: usize,
    height: usize,
    bgra: &[u8],
) -> ([f32; 64], [f32; 64], [f32; 64], [f32; 64], f32) {
    let step = (width.max(height) / 240).max(1);
    let mut luma_counts = [0u32; 64];
    let mut r_counts = [0u32; 64];
    let mut g_counts = [0u32; 64];
    let mut b_counts = [0u32; 64];
    let mut clipped = 0u64;
    let mut total = 0u64;

    let row_stride = width * 4;
    let mut y = 0;
    while y < height {
        let row = &bgra[y * row_stride..(y + 1) * row_stride];
        let mut x = 0;
        while x < width {
            let off = x * 4;
            let b = row[off];
            let g = row[off + 1];
            let r = row[off + 2];
            // BT.709 integer luma approximation (weights sum to 256).
            let luma = ((54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b)) >> 8) as usize;
            luma_counts[luma >> 2] += 1;
            r_counts[usize::from(r) >> 2] += 1;
            g_counts[usize::from(g) >> 2] += 1;
            b_counts[usize::from(b) >> 2] += 1;
            if r.max(g).max(b) >= CLIP_THRESHOLD {
                clipped += 1;
            }
            total += 1;
            x += step;
        }
        y += step;
    }

    let clipped_pct = if total > 0 {
        (clipped as f32 * 100.0) / total as f32
    } else {
        0.0
    };
    (
        normalize_bins(&luma_counts),
        normalize_bins(&r_counts),
        normalize_bins(&g_counts),
        normalize_bins(&b_counts),
        clipped_pct,
    )
}

fn normalize_bins(counts: &[u32; 64]) -> [f32; 64] {
    let mut out = [0.0f32; 64];
    // Prefer interior peak (bins 1..63) so clipped black/white spikes clamp
    // gently at 1.0 instead of crushing midtone bars; fall back to full peak
    // when all pixels lie in bins 0 or 63.
    let interior_max = counts[1..63].iter().copied().max().unwrap_or(0);
    let peak = if interior_max > 0 {
        interior_max
    } else {
        counts.iter().copied().max().unwrap_or(0)
    };
    if peak == 0 {
        return out;
    }
    let inv = 1.0 / peak as f32;
    for (dst, &count) in out.iter_mut().zip(counts.iter()) {
        *dst = (count as f32 * inv).min(1.0);
    }
    out
}

fn overlay_dimensions(width: usize, height: usize) -> (u32, u32) {
    let mut ow = width as u32;
    let mut oh = height as u32;
    if ow > MAX_OVERLAY_WIDTH {
        oh = ((oh as u64 * MAX_OVERLAY_WIDTH as u64) / ow as u64).max(1) as u32;
        ow = MAX_OVERLAY_WIDTH;
    }
    if oh > MAX_OVERLAY_HEIGHT {
        ow = ((ow as u64 * MAX_OVERLAY_HEIGHT as u64) / oh as u64).max(1) as u32;
        oh = MAX_OVERLAY_HEIGHT;
    }
    (ow.max(1), oh.max(1))
}

/// Builds a compact straight-alpha BGRA overlay buffer for zebra and/or focus
/// peaking.
fn build_overlay_bgra(
    width: usize,
    height: usize,
    bgra: &[u8],
    zebra: bool,
    focus_peaking: bool,
) -> (u32, u32, Vec<u8>) {
    let (ow_u32, oh_u32) = overlay_dimensions(width, height);
    let ow = ow_u32 as usize;
    let oh = oh_u32 as usize;

    let mut green = if focus_peaking {
        vec![0u8; ow * oh]
    } else {
        Vec::new()
    };
    let mut out = vec![0u8; ow * oh * 4];

    // Precompute source x indices once per row.
    let x_map: Vec<usize> = (0..ow).map(|ox| (ox * width) / ow).collect();

    for oy in 0..oh {
        let sy = (oy * height) / oh;
        let src_row = &bgra[sy * width * 4..(sy + 1) * width * 4];
        let g_row_off = oy * ow;
        let out_row_off = oy * ow * 4;
        for (ox, &sx) in x_map.iter().enumerate() {
            let off = sx * 4;
            let b = src_row[off];
            let g = src_row[off + 1];
            let r = src_row[off + 2];
            if focus_peaking {
                green[g_row_off + ox] = g;
            }
            if zebra && r.max(g).max(b) >= CLIP_THRESHOLD && ((ox + oy) % 8) < 3 {
                // Crisp diagonal red/amber hatch (#ff5a26, alpha 200) in BGRA.
                let dst = out_row_off + ox * 4;
                out[dst] = 0x26;
                out[dst + 1] = 0x5a;
                out[dst + 2] = 0xff;
                out[dst + 3] = 200;
            }
        }
    }

    if focus_peaking && ow >= 3 && oh >= 3 {
        for oy in 1..(oh - 1) {
            let r0 = (oy - 1) * ow;
            let r1 = oy * ow;
            let r2 = (oy + 1) * ow;
            let out_row_off = oy * ow * 4;
            for ox in 1..(ow - 1) {
                let dst = out_row_off + ox * 4;
                // Keep zebra stripes visible on clipped pixels.
                if out[dst + 3] != 0 {
                    continue;
                }
                let tl = i32::from(green[r0 + ox - 1]);
                let tc = i32::from(green[r0 + ox]);
                let tr = i32::from(green[r0 + ox + 1]);
                let ml = i32::from(green[r1 + ox - 1]);
                let mr = i32::from(green[r1 + ox + 1]);
                let bl = i32::from(green[r2 + ox - 1]);
                let bc = i32::from(green[r2 + ox]);
                let br = i32::from(green[r2 + ox + 1]);

                let gx = -tl + tr - 2 * ml + 2 * mr - bl + br;
                let gy = -tl - 2 * tc - tr + bl + 2 * bc + br;
                let mag = gx.abs() + gy.abs();
                if mag >= PEAKING_THRESHOLD {
                    let strength = ((mag - PEAKING_THRESHOLD) as f32 / PEAKING_RANGE).clamp(0.25, 1.0);
                    let alpha = (strength * 230.0) as u8;
                    // Bright cyan (#38e8ff) in straight BGRA.
                    out[dst] = 0xff;
                    out[dst + 1] = 0xe8;
                    out[dst + 2] = 0x38;
                    out[dst + 3] = alpha;
                }
            }
        }
    }

    (ow_u32, oh_u32, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_bgra(w: u32, h: u32, r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            out.extend_from_slice(&[b, g, r, 255]);
        }
        out
    }

    #[test]
    fn histogram_peak_positions_and_clipping() {
        // Pure mid-gray (128, 128, 128) -> bin 32.
        let gray = solid_bgra(64, 64, 128, 128, 128);
        let res = analyze_frame(
            64,
            64,
            &gray,
            AnalysisConfig {
                histogram: true,
                zebra: false,
                focus_peaking: false,
            },
        );
        assert_eq!(res.luma[32], 1.0);
        assert_eq!(res.red[32], 1.0);
        assert_eq!(res.green[32], 1.0);
        assert_eq!(res.blue[32], 1.0);
        assert_eq!(res.luma[0], 0.0);
        assert_eq!(res.clipped_pct, 0.0);
        assert!(res.overlay.is_none());

        // Half mid-gray, half clipped white (255, 255, 255) -> ~50% clipped.
        let mut half = solid_bgra(64, 32, 128, 128, 128);
        half.extend_from_slice(&solid_bgra(64, 32, 255, 255, 255));
        let res = analyze_frame(
            64,
            64,
            &half,
            AnalysisConfig {
                histogram: true,
                zebra: false,
                focus_peaking: false,
            },
        );
        assert!((res.clipped_pct - 50.0).abs() < 0.1, "clipped={}", res.clipped_pct);
        assert_eq!(res.luma[32], 1.0);
        assert_eq!(res.luma[63], 1.0);

        // Pure red channel (200, 0, 0) -> red peak at bin 50, green & blue at bin 0.
        let red = solid_bgra(32, 32, 200, 0, 0);
        let res = analyze_frame(
            32,
            32,
            &red,
            AnalysisConfig {
                histogram: true,
                zebra: false,
                focus_peaking: false,
            },
        );
        assert_eq!(res.red[50], 1.0);
        assert_eq!(res.green[0], 1.0);
        assert_eq!(res.blue[0], 1.0);
    }

    #[test]
    fn focus_peaking_detects_sharp_edges_and_ignores_blur() {
        let w = 64usize;
        let h = 64usize;

        // Sharp vertical black-to-white step at x = 32.
        let mut sharp = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let v = if x < 32 { 20u8 } else { 230u8 };
                let off = (y * w + x) * 4;
                sharp[off] = v;
                sharp[off + 1] = v;
                sharp[off + 2] = v;
                sharp[off + 3] = 255;
            }
        }
        let (_, _, sharp_ov) = build_overlay_bgra(w, h, &sharp, false, true);
        let sharp_lit = sharp_ov.chunks_exact(4).filter(|px| px[3] > 0).count();

        // Smooth gradual ramp across all 64 pixels (~3.3 per px -> Sobel ~13 << 160).
        let mut blurry = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let v = (20 + (x * 210) / (w - 1)) as u8;
                let off = (y * w + x) * 4;
                blurry[off] = v;
                blurry[off + 1] = v;
                blurry[off + 2] = v;
                blurry[off + 3] = 255;
            }
        }
        let (_, _, blurry_ov) = build_overlay_bgra(w, h, &blurry, false, true);
        let blurry_lit = blurry_ov.chunks_exact(4).filter(|px| px[3] > 0).count();

        assert!(sharp_lit >= (h - 2) * 2, "sharp_lit={sharp_lit}");
        assert_eq!(blurry_lit, 0, "blurry_lit={blurry_lit}");
    }

    #[test]
    fn zebra_marks_clipped_highlights_with_diagonal_hatch() {
        let bright = solid_bgra(64, 64, 252, 252, 252);
        let (_, _, ov) = build_overlay_bgra(64, 64, &bright, true, false);
        let lit = ov.chunks_exact(4).filter(|px| px[3] > 0).count();
        // Diagonal hatch lights 3 out of every 8 pixels (~37.5%).
        let expected = (64 * 64 * 3) / 8;
        assert!((lit as i32 - expected).abs() <= 64, "lit={lit}");

        let dark = solid_bgra(64, 64, 120, 120, 120);
        let (_, _, dark_ov) = build_overlay_bgra(64, 64, &dark, true, false);
        assert_eq!(dark_ov.chunks_exact(4).filter(|px| px[3] > 0).count(), 0);
    }

    #[test]
    fn zero_work_when_disabled() {
        let (tx, rx) = Analyzer::spawn();
        let frame = solid_bgra(64, 64, 255, 255, 255);
        // Default config has all 3 flags false: submit must drop immediately.
        tx.submit(64, 64, &frame);
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(rx.try_recv().is_err());

        // Enabling histogram causes the next submit to produce a result.
        tx.set_config(AnalysisConfig {
            histogram: true,
            zebra: false,
            focus_peaking: false,
        });
        tx.submit(64, 64, &frame);
        let result = rx.recv_blocking().expect("analysis result");
        assert_eq!(result.clipped_pct, 100.0);
        assert_eq!(result.luma[63], 1.0);
    }
}
