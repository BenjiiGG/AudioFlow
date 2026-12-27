//! Bridges between device threads (device clock, device format) and the engine
//! thread (system clock, 2-channel f32 at the engine rate).
//!
//! ```text
//!  capture device thread                      engine thread
//!  [device frames] -> downmix -> resample -> ring ->  read block
//!  render device thread
//!  [device frames] <- upmix <- resample <- ring  <-  write block
//! ```
//! Each adapter owns an [`AdaptiveResampler`] whose ratio is steered by a
//! [`DriftController`] so the ring stays at its target fill (bounded latency, no
//! unbounded growth, no device acting as master clock).

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use audioflow_dsp::resampler::{AdaptiveResampler, DriftController};
use rtrb::{Consumer, Producer};

use crate::backend::{CaptureSink, RenderSource, StreamInfo};

/// Ring capacity in frames (stereo). ~340 ms at 48 kHz: plenty of headroom for
/// 10 ms Bluetooth/USB periods while bounding worst-case memory and latency.
pub const RING_FRAMES: usize = 16_384;

/// Upper bound for the adaptive jitter buffer (~85 ms at 48 kHz).
pub const MAX_TARGET_FRAMES: u32 = 4096;

/// Grows a stream's target fill after an underrun (adaptive jitter buffer).
/// Devices such as virtual cables deliver packets in irregular bursts; instead of
/// a large fixed margin for everybody, each stream converges to the smallest
/// buffer that its own jitter allows. Returns the new target.
fn grow_target(stats: &IoStats, by: u32) -> u32 {
    let cur = stats.target_frames.load(Ordering::Relaxed);
    let new = (cur + by).min(MAX_TARGET_FRAMES);
    stats.target_frames.store(new, Ordering::Relaxed);
    stats.target_raises.fetch_add(1, Ordering::Relaxed);
    new
}

/// Lock-free per-stream statistics read by the diagnostics UI.
#[derive(Debug, Default)]
pub struct IoStats {
    pub underruns: AtomicU64,
    pub overruns: AtomicU64,
    pub discontinuities: AtomicU64,
    /// Target ring fill in frames, set by the device side on start.
    pub target_frames: AtomicU32,
    /// Last observed ring fill in frames.
    pub fill_frames: AtomicU32,
    /// Drift correction in ppm (signed).
    pub correction_ppm: AtomicI64,
    pub device_rate: AtomicU32,
    pub device_channels: AtomicU32,
    pub period_frames: AtomicU32,
    pub device_latency_frames: AtomicU32,
    /// Peak of the last device packet (f32 bits) — detects "no signal".
    pub last_peak: AtomicU32,
    pub frames_total: AtomicU64,
    pub started: AtomicBool,
    /// Times the adaptive jitter buffer had to grow.
    pub target_raises: AtomicU64,
}

impl IoStats {
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.last_peak.load(Ordering::Relaxed))
    }
}

fn target_for(period: u32, engine_block: usize, margin_blocks: usize) -> usize {
    period as usize + engine_block * margin_blocks.max(1)
}

/// Device-thread side of a capture stream.
pub struct CaptureAdapter {
    prod: Producer<f32>,
    stats: Arc<IoStats>,
    engine_rate: u32,
    engine_block: usize,
    margin: usize,
    channels: usize,
    nominal_step: f64,
    resampler: AdaptiveResampler,
    drift: DriftController,
    stereo: Vec<f32>,
    out: Vec<f32>,
}

impl CaptureAdapter {
    pub fn new(
        prod: Producer<f32>,
        stats: Arc<IoStats>,
        engine_rate: u32,
        engine_block: usize,
        margin: usize,
    ) -> Self {
        Self {
            prod,
            stats,
            engine_rate,
            engine_block,
            margin,
            channels: 2,
            nominal_step: 1.0,
            resampler: AdaptiveResampler::new(16, 1.0),
            drift: DriftController::new(1024.0),
            stereo: Vec::new(),
            out: Vec::new(),
        }
    }

    fn fill_frames(&self) -> usize {
        (self.prod.buffer().capacity() - self.prod.slots()) / 2
    }
}

/// Converts an interleaved packet with `ch` channels to stereo.
#[inline]
fn to_stereo(src: &[f32], ch: usize, dst: &mut [f32]) -> usize {
    let frames = (src.len() / ch.max(1)).min(dst.len() / 2);
    match ch {
        1 => {
            for i in 0..frames {
                dst[i * 2] = src[i];
                dst[i * 2 + 1] = src[i];
            }
        }
        2 => dst[..frames * 2].copy_from_slice(&src[..frames * 2]),
        _ => {
            for i in 0..frames {
                dst[i * 2] = src[i * ch];
                dst[i * 2 + 1] = src[i * ch + 1];
            }
        }
    }
    frames
}

impl CaptureSink for CaptureAdapter {
    fn on_start(&mut self, info: &StreamInfo) {
        self.channels = info.channels.max(1) as usize;
        self.nominal_step = info.sample_rate as f64 / self.engine_rate as f64;
        let period = info.period_frames.max(64);
        let target = target_for(period, self.engine_block, self.margin);
        let chunk = (period as usize * 2).max(1024);
        self.stereo = vec![0.0; chunk * 2];
        self.out = vec![0.0; (chunk as f64 / self.nominal_step) as usize * 2 + 64];
        self.resampler = AdaptiveResampler::new(chunk * 4, self.nominal_step);
        self.drift = DriftController::new(target as f64);
        self.stats
            .target_frames
            .store(target as u32, Ordering::Relaxed);
        self.stats
            .device_rate
            .store(info.sample_rate, Ordering::Relaxed);
        self.stats
            .device_channels
            .store(info.channels as u32, Ordering::Relaxed);
        self.stats
            .period_frames
            .store(info.period_frames, Ordering::Relaxed);
        self.stats
            .device_latency_frames
            .store(info.device_latency_frames, Ordering::Relaxed);
        self.stats.started.store(true, Ordering::Relaxed);
    }

    fn on_frames(&mut self, data: &[f32]) {
        if self.stereo.is_empty() {
            return;
        }
        let peak = data.iter().fold(0f32, |m, s| m.max(s.abs()));
        self.stats
            .last_peak
            .store(peak.to_bits(), Ordering::Relaxed);
        let mut offset = 0;
        let ch = self.channels;
        while offset < data.len() {
            let frames = to_stereo(&data[offset..], ch, &mut self.stereo);
            if frames == 0 {
                break;
            }
            offset += frames * ch;
            self.stats
                .frames_total
                .fetch_add(frames as u64, Ordering::Relaxed);
            let accepted = self.resampler.push_input(&self.stereo[..frames * 2]);
            if accepted < frames {
                self.stats.overruns.fetch_add(1, Ordering::Relaxed);
            }
            loop {
                let n = self.resampler.pull_output(&mut self.out);
                if n == 0 {
                    break;
                }
                let (_, rest) = self.prod.push_partial_slice(&self.out[..n * 2]);
                if !rest.is_empty() {
                    self.stats.overruns.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        let fill = self.fill_frames();
        self.stats.fill_frames.store(fill as u32, Ordering::Relaxed);
        let target = self.stats.target_frames.load(Ordering::Relaxed) as f64;
        if target != self.drift.target() {
            self.drift.set_target(target);
        }
        let adj = self.drift.update(fill as f64);
        self.stats
            .correction_ppm
            .store((adj * 1e6) as i64, Ordering::Relaxed);
        self.resampler.set_step(self.nominal_step * (1.0 + adj));
    }

    fn on_discontinuity(&mut self) {
        self.stats.discontinuities.fetch_add(1, Ordering::Relaxed);
    }
}

/// Device-thread side of a render stream.
pub struct RenderAdapter {
    cons: Consumer<f32>,
    stats: Arc<IoStats>,
    engine_rate: u32,
    engine_block: usize,
    margin: usize,
    channels: usize,
    nominal_step: f64,
    resampler: AdaptiveResampler,
    drift: DriftController,
    target: usize,
    primed: bool,
    stereo: Vec<f32>,
    input: Vec<f32>,
}

impl RenderAdapter {
    pub fn new(
        cons: Consumer<f32>,
        stats: Arc<IoStats>,
        engine_rate: u32,
        engine_block: usize,
        margin: usize,
    ) -> Self {
        Self {
            cons,
            stats,
            engine_rate,
            engine_block,
            margin,
            channels: 2,
            nominal_step: 1.0,
            resampler: AdaptiveResampler::new(16, 1.0),
            drift: DriftController::new(1024.0),
            target: 1024,
            primed: false,
            stereo: Vec::new(),
            input: Vec::new(),
        }
    }
}

impl RenderSource for RenderAdapter {
    fn on_start(&mut self, info: &StreamInfo) {
        self.channels = info.channels.max(1) as usize;
        self.nominal_step = self.engine_rate as f64 / info.sample_rate as f64;
        let period = info.period_frames.max(64);
        self.target = target_for(period, self.engine_block, self.margin);
        let chunk = (info.buffer_frames.max(period) as usize * 2).max(2048);
        self.stereo = vec![0.0; chunk * 2];
        self.input = vec![0.0; 512 * 2];
        self.resampler = AdaptiveResampler::new(chunk * 4, self.nominal_step);
        self.drift = DriftController::new(self.target as f64);
        self.stats
            .target_frames
            .store(self.target as u32, Ordering::Relaxed);
        self.stats
            .device_rate
            .store(info.sample_rate, Ordering::Relaxed);
        self.stats
            .device_channels
            .store(info.channels as u32, Ordering::Relaxed);
        self.stats
            .period_frames
            .store(info.period_frames, Ordering::Relaxed);
        self.stats
            .device_latency_frames
            .store(info.device_latency_frames, Ordering::Relaxed);
        self.stats.started.store(true, Ordering::Relaxed);
    }

    fn fill(&mut self, out: &mut [f32]) {
        let ch = self.channels;
        let frames = (out.len() / ch).min(self.stereo.len() / 2);
        let ring_frames = self.cons.slots() / 2;
        self.stats
            .fill_frames
            .store(ring_frames as u32, Ordering::Relaxed);

        if !self.primed {
            if ring_frames >= self.target {
                self.primed = true;
                self.drift.reset();
            } else {
                out.fill(0.0);
                return;
            }
        }

        let mut produced = 0;
        let mut underrun = false;
        while produced < frames {
            produced += self
                .resampler
                .pull_output(&mut self.stereo[produced * 2..frames * 2]);
            if produced >= frames {
                break;
            }
            let (got, _) = self.cons.pop_partial_slice(&mut self.input);
            let got_len = got.len();
            if got_len < 2 {
                underrun = true;
                break;
            }
            let usable = got_len & !1;
            self.resampler.push_input(&self.input[..usable]);
        }
        if underrun {
            self.stereo[produced * 2..frames * 2].fill(0.0);
            self.stats.underruns.fetch_add(1, Ordering::Relaxed);
            self.primed = false;
            self.target = grow_target(&self.stats, self.engine_block as u32) as usize;
            self.drift.set_target(self.target as f64);
        }

        let mut peak = 0f32;
        for i in 0..frames {
            let (l, r) = (self.stereo[i * 2], self.stereo[i * 2 + 1]);
            peak = peak.max(l.abs()).max(r.abs());
            let o = &mut out[i * ch..(i + 1) * ch];
            match ch {
                1 => o[0] = 0.5 * (l + r),
                _ => {
                    o[0] = l;
                    o[1] = r;
                    o[2..].fill(0.0);
                }
            }
        }
        out[frames * ch..].fill(0.0);
        self.stats
            .last_peak
            .store(peak.to_bits(), Ordering::Relaxed);
        self.stats
            .frames_total
            .fetch_add(frames as u64, Ordering::Relaxed);

        let fill = self.cons.slots() as f64 / 2.0 + self.resampler.buffered_frames();
        let adj = self.drift.update(fill);
        self.stats
            .correction_ppm
            .store((adj * 1e6) as i64, Ordering::Relaxed);
        self.resampler.set_step(self.nominal_step * (1.0 + adj));
    }
}

/// Engine-thread side of a capture stream.
pub struct CaptureIo {
    pub cons: Consumer<f32>,
    pub stats: Arc<IoStats>,
    primed: bool,
}

impl CaptureIo {
    pub fn new(cons: Consumer<f32>, stats: Arc<IoStats>) -> Self {
        Self {
            cons,
            stats,
            primed: false,
        }
    }

    /// Reads one engine block (interleaved stereo) into `dst`. Fills silence
    /// while (re)priming so that the ring settles at its target latency.
    pub fn read_block(&mut self, dst: &mut [f32]) {
        let block_frames = (dst.len() / 2) as u32;
        let avail = self.cons.slots() / 2;
        if !self.primed {
            let target = self.stats.target_frames.load(Ordering::Relaxed) as usize;
            let start = target.max(dst.len() / 2);
            if self.stats.started.load(Ordering::Relaxed) && avail >= start {
                self.primed = true;
                // The device was already running when it was attached: skip what
                // piled up meanwhile instead of keeping it as extra latency.
                if let Ok(old) = self.cons.read_chunk((avail - start) * 2) {
                    old.commit_all();
                }
            } else {
                dst.fill(0.0);
                return;
            }
        }
        let (got, rest) = self.cons.pop_partial_slice(dst);
        if !rest.is_empty() {
            rest.fill(0.0);
            self.stats.underruns.fetch_add(1, Ordering::Relaxed);
            self.primed = false;
            grow_target(&self.stats, block_frames);
        }
        let _ = got;
    }
}

/// Engine-thread side of a render stream.
pub struct RenderIo {
    pub prod: Producer<f32>,
    pub stats: Arc<IoStats>,
}

impl RenderIo {
    pub fn new(prod: Producer<f32>, stats: Arc<IoStats>) -> Self {
        Self { prod, stats }
    }

    pub fn write_block(&mut self, src: &[f32]) {
        let (_, rest) = self.prod.push_partial_slice(src);
        if !rest.is_empty() {
            self.stats.overruns.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::RingBuffer;

    fn info(rate: u32, ch: u16, period: u32) -> StreamInfo {
        StreamInfo {
            sample_rate: rate,
            channels: ch,
            period_frames: period,
            buffer_frames: period * 2,
            device_latency_frames: 0,
        }
    }

    #[test]
    fn capture_mono_44k1_reaches_engine_as_stereo_48k() {
        let (prod, cons) = RingBuffer::new(RING_FRAMES * 2);
        let stats = Arc::new(IoStats::default());
        let mut a = CaptureAdapter::new(prod, stats.clone(), 48_000, 128, 2);
        a.on_start(&info(44_100, 1, 441));
        let mut io = CaptureIo::new(cons, stats.clone());
        let packet = vec![0.5f32; 441];
        let mut block = vec![0.0f32; 256];
        let mut got_signal = false;
        for i in 0..1000 {
            a.on_frames(&packet);
            // 441 frames at 44.1k = 10 ms = 480 engine frames = 3.75 blocks of 128.
            let blocks = if i % 4 == 3 { 3 } else { 4 };
            for _ in 0..blocks {
                io.read_block(&mut block);
                if block.iter().all(|s| (s - 0.5).abs() < 1e-3) {
                    got_signal = true;
                }
            }
        }
        assert!(got_signal);
        let fill = stats.fill_frames.load(Ordering::Relaxed) as i64;
        let target = stats.target_frames.load(Ordering::Relaxed) as i64;
        assert!(
            (fill - target).abs() < target,
            "fill {fill} target {target}"
        );
    }

    #[test]
    fn render_upmixes_to_device_channels_and_counts_underruns() {
        let (mut prod, cons) = RingBuffer::new(RING_FRAMES * 2);
        let stats = Arc::new(IoStats::default());
        let mut r = RenderAdapter::new(cons, stats.clone(), 48_000, 128, 2);
        r.on_start(&info(48_000, 6, 480));
        let block: Vec<f32> = (0..256)
            .map(|i| if i % 2 == 0 { 0.25 } else { -0.25 })
            .collect();
        for _ in 0..20 {
            let _ = prod.push_partial_slice(&block);
        }
        let mut out = vec![1.0f32; 480 * 6];
        r.fill(&mut out);
        let f = &out[100 * 6..101 * 6];
        assert!((f[0] - 0.25).abs() < 1e-4 && (f[1] + 0.25).abs() < 1e-4);
        assert!(f[2..].iter().all(|s| *s == 0.0));
        // Starve it: must underrun once, then output silence while re-priming.
        for _ in 0..10 {
            r.fill(&mut out);
        }
        assert!(stats.underruns.load(Ordering::Relaxed) >= 1);
        assert!(out.iter().all(|s| *s == 0.0));
    }
}
