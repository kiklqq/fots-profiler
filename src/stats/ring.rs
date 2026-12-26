//! Fixed-capacity rolling ring buffer, percentile math, and 4 Hz EMA display smoother.

use super::EngineTelemetry;

/// Number of frames retained in rolling performance ring buffers.
pub const RING_CAPACITY: usize = 256;

/// Display refresh hold interval (seconds) for smoothed Overview telemetry (4 Hz).
pub const DISPLAY_HOLD_SEC: f64 = 0.25;

/// Exponential moving average smoothing factor applied to UI display metrics.
const DISPLAY_EMA_ALPHA: f64 = 0.18;

/// Summary statistics computed over a rolling window of millisecond samples.
#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub struct WindowStats {
    pub avg_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub min_ms: f64,
    pub sample_count: usize,
}

/// Frame pacing and FPS summary derived from the rolling frame-time ring buffer.
#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub struct FpsStats {
    pub fps: f64,
    pub one_percent_low_fps: f64,
    pub avg_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub sample_count: usize,
}

/// Fixed-capacity rolling ring buffer for per-frame `f64` samples.
#[derive(Debug, Clone)]
pub struct RingBuffer<const N: usize> {
    samples: [f64; N],
    cursor: usize,
    len: usize,
}

impl<const N: usize> Default for RingBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> RingBuffer<N> {
    pub const fn new() -> Self {
        Self {
            samples: [0.0; N],
            cursor: 0,
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.samples = [0.0; N];
        self.cursor = 0;
        self.len = 0;
    }

    #[inline]
    pub fn push(&mut self, value: f64) {
        if N == 0 || !value.is_finite() {
            return;
        }
        self.samples[self.cursor] = value.max(0.0);
        self.cursor = (self.cursor + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Return samples ordered oldest-to-newest for sparkline plotting.
    pub fn history_ordered(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.len);
        if self.len == 0 {
            return out;
        }
        let start = if self.len < N { 0 } else { self.cursor };
        for i in 0..self.len {
            out.push(self.samples[(start + i) % N] as f32);
        }
        out
    }

    fn sorted_and_sum(&self) -> (Vec<f64>, f64) {
        let mut sorted = Vec::with_capacity(self.len);
        let mut sum = 0.0f64;
        for &v in &self.samples[..self.len] {
            sorted.push(v);
            sum += v;
        }
        sorted.sort_by(|a, b| a.total_cmp(b));
        (sorted, sum)
    }

    /// Compute rolling average, P50, P95, P99, min, and max in milliseconds.
    pub fn stats(&self) -> WindowStats {
        if self.len == 0 {
            return WindowStats::default();
        }
        let (sorted, sum) = self.sorted_and_sum();
        WindowStats {
            avg_ms: sum / (self.len as f64),
            p50_ms: percentile_sorted(&sorted, 0.50),
            p95_ms: percentile_sorted(&sorted, 0.95),
            p99_ms: percentile_sorted(&sorted, 0.99),
            max_ms: *sorted.last().unwrap_or(&0.0),
            min_ms: *sorted.first().unwrap_or(&0.0),
            sample_count: self.len,
        }
    }

    /// Compute FPS, 1%-low FPS (mean of slowest 1% frames), and frame-time percentiles.
    pub fn fps_stats(&self) -> FpsStats {
        if self.len == 0 {
            return FpsStats::default();
        }
        let (sorted, sum) = self.sorted_and_sum();
        let avg_ms = sum / (self.len as f64);
        let fps = if avg_ms > 1e-6 { 1000.0 / avg_ms } else { 0.0 };

        // Slowest ceil(1% of samples) frames define 1%-low FPS.
        let tail_count = ((self.len as f64) * 0.01).ceil().max(1.0) as usize;
        let tail_start = self.len.saturating_sub(tail_count);
        let tail_sum: f64 = sorted[tail_start..].iter().sum();
        let worst_1pct_avg_ms = tail_sum / ((self.len - tail_start).max(1) as f64);
        let one_percent_low_fps = if worst_1pct_avg_ms > 1e-6 {
            1000.0 / worst_1pct_avg_ms
        } else {
            0.0
        };

        FpsStats {
            fps,
            one_percent_low_fps,
            avg_ms,
            p50_ms: percentile_sorted(&sorted, 0.50),
            p95_ms: percentile_sorted(&sorted, 0.95),
            max_ms: *sorted.last().unwrap_or(&0.0),
            sample_count: self.len,
        }
    }
}

/// Linearly interpolated percentile on a non-empty ascending slice (`p` in `0.0..=1.0`).
pub fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let clamped = p.clamp(0.0, 1.0);
    let rank = clamped * ((sorted.len() - 1) as f64);
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    let frac = rank - (lo as f64);
    sorted[lo] + (sorted[hi] - sorted[lo]) * frac
}

/// EMA-smoothed, 4 Hz (250 ms) cadence-held metrics for jitter-free UI display.
///
/// Raw rolling averages remain untouched in [`super::UiSnapshot::fps`] and [`super::UiSnapshot::engine`]
/// so `Save Benchmark Snapshot` preserves exact unsmoothed benchmark numbers.
#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub struct DisplayMetrics {
    pub fps: f64,
    pub one_percent_low_fps: f64,
    pub frame_avg_ms: f64,
    pub frame_p95_ms: f64,
    pub frame_max_ms: f64,
    pub main_thread_ms: f64,
    pub gpu_dx11_ms: f64,
    pub present_frame_ms: f64,
}

/// Stateful EMA + 250 ms cadence smoother for UI display telemetry.
#[derive(Debug, Default, Clone)]
pub struct DisplaySmoother {
    ema_frame_avg_ms: f64,
    ema_one_pct_low_fps: f64,
    ema_main_thread_ms: f64,
    ema_gpu_dx11_ms: f64,
    ema_present_ms: f64,
    has_frame: bool,
    has_one_pct: bool,
    has_main: bool,
    has_gpu: bool,
    has_present: bool,
    has_published: bool,
    last_publish_sec: f64,
    published: DisplayMetrics,
}

impl DisplaySmoother {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    fn ema_step(acc: &mut f64, has_val: &mut bool, raw: f64) {
        if raw.is_finite() && raw > 0.0 && raw < 10_000.0 {
            if !*has_val {
                *acc = raw;
                *has_val = true;
            } else {
                *acc += DISPLAY_EMA_ALPHA * (raw - *acc);
            }
        }
    }

    /// Feed raw per-frame telemetry into EMA accumulators and publish to UI at 4 Hz (`DISPLAY_HOLD_SEC`).
    pub fn update(
        &mut self,
        now_sec: f64,
        fps: &FpsStats,
        engine: &EngineTelemetry,
    ) -> DisplayMetrics {
        Self::ema_step(&mut self.ema_frame_avg_ms, &mut self.has_frame, fps.avg_ms);
        Self::ema_step(
            &mut self.ema_one_pct_low_fps,
            &mut self.has_one_pct,
            fps.one_percent_low_fps,
        );
        Self::ema_step(
            &mut self.ema_main_thread_ms,
            &mut self.has_main,
            engine.main_thread_ms,
        );
        Self::ema_step(
            &mut self.ema_gpu_dx11_ms,
            &mut self.has_gpu,
            engine.gpu_dx11_ms,
        );
        Self::ema_step(
            &mut self.ema_present_ms,
            &mut self.has_present,
            engine.present_frame_ms,
        );

        let any_signal = self.has_frame || self.has_main || self.has_gpu || self.has_present;
        let should_publish = (!self.has_published && any_signal)
            || (self.has_published && now_sec < self.last_publish_sec)
            || (self.has_published && (now_sec - self.last_publish_sec) >= DISPLAY_HOLD_SEC);

        if should_publish {
            let display_fps = if self.ema_frame_avg_ms > 1e-6 {
                1000.0 / self.ema_frame_avg_ms
            } else {
                0.0
            };
            self.published = DisplayMetrics {
                fps: display_fps,
                one_percent_low_fps: self.ema_one_pct_low_fps,
                frame_avg_ms: self.ema_frame_avg_ms,
                frame_p95_ms: fps.p95_ms,
                frame_max_ms: fps.max_ms,
                main_thread_ms: self.ema_main_thread_ms,
                gpu_dx11_ms: self.ema_gpu_dx11_ms,
                present_frame_ms: self.ema_present_ms,
            };
            self.last_publish_sec = now_sec;
            self.has_published = true;
        }

        self.published
    }
}
