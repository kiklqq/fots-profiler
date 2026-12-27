//! Boehm Incremental GC telemetry and safe runtime tuning backed by [`fots_modloader_sdk::game::perf::BoehmGc`].
//!
//! Defaults remain non-invasive (`Auto`, `3.0 ms` time slice) until the user adjusts controls
//! in `Profiler -> Optimizer`.

#![forbid(unsafe_code)]

use crate::optimizations;
use fots_modloader_sdk::game::MainThread;
use fots_modloader_sdk::game::perf::BoehmGc;
use fots_modloader_sdk::log;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};

pub use fots_modloader_sdk::game::perf::{GcMode, GcTelemetry};

/// All supported Boehm GC scheduling modes shown in the Optimizer UI.
pub const GC_MODES: [GcMode; 2] = [GcMode::Auto, GcMode::Manual];

/// Default Boehm incremental GC time slice (matches Unity game default).
pub const DEFAULT_GC_TIME_SLICE_MS: f32 = 3.0;
/// Default time slice in nanoseconds (`3.0 ms`).
pub const DEFAULT_GC_TIME_SLICE_NS: i64 = 3_000_000;
/// Minimum allowed time slice (`1.0 ms`); below this risks tripping `GC_max_retries = 1` STW fallback.
pub const MIN_GC_TIME_SLICE_MS: f32 = 1.0;
/// Maximum allowed time slice accepted by [`set_gc_time_slice_ms`].
pub const MAX_GC_TIME_SLICE_MS: f32 = 10.0;
/// Upper bound shown on the Optimizer UI slider (`1.0..=8.0 ms`).
pub const UI_MAX_GC_TIME_SLICE_MS: f32 = 8.0;
/// Frame-time ceiling below which `Manual` mode runs an incremental GC slice on slack frames.
pub const MANUAL_GC_SLACK_FRAME_MS: f32 = 12.0;
/// Heap growth cap (`32 MiB`) forcing a `Manual` GC slice even on busy frames so memory cannot balloon.
pub const MANUAL_GC_HEAP_GROWTH_BYTES: i64 = 32 * 1024 * 1024;

static CURRENT_GC_MODE: AtomicI32 = AtomicI32::new(GcMode::Auto as i32);
static APPLIED_GC_MODE: AtomicI32 = AtomicI32::new(GcMode::Auto as i32);
static APPLIED_GC_SLICE_NS: AtomicI64 = AtomicI64::new(DEFAULT_GC_TIME_SLICE_NS);
static LAST_SLICE_USED_BYTES: AtomicI64 = AtomicI64::new(0);
static MANUAL_GC_SLICES_RUN: AtomicU64 = AtomicU64::new(0);

/// Convert a requested time slice in milliseconds to nanoseconds, clamping to `1.0..=10.0 ms`.
#[inline]
pub fn ms_to_clamped_time_slice_ns(ms: f32) -> i64 {
    BoehmGc::clamp_time_slice_ns(ms)
}

/// Decide whether `Manual` mode should invoke `il2cpp_gc_collect_a_little()` on the current frame.
///
/// Triggers on slack frames (`0 < frame_ms < 12.0 ms`) OR whenever managed usage has grown by
/// more than `32 MiB` since the last incremental slice so the heap cannot grow unbounded.
#[inline]
pub fn should_run_manual_gc_slice(
    mode: GcMode,
    frame_ms: f32,
    used_bytes: i64,
    last_slice_used_bytes: i64,
) -> bool {
    if mode != GcMode::Manual {
        return false;
    }
    let slack_frame = frame_ms.is_finite() && frame_ms > 0.0 && frame_ms < MANUAL_GC_SLACK_FRAME_MS;
    let growth = used_bytes.saturating_sub(last_slice_used_bytes.max(0));
    let heap_growth_cap = used_bytes > 0 && growth > MANUAL_GC_HEAP_GROWTH_BYTES;
    slack_frame || heap_growth_cap
}

/// Sample live Boehm GC telemetry from `GameAssembly.dll`, returning `None` if unavailable.
pub fn sample_gc_telemetry(game: &MainThread) -> Option<GcTelemetry> {
    BoehmGc::sample(game)
}

/// Update Boehm incremental GC max time slice (clamped to `1.0..=10.0 ms`).
///
/// Logs a warning if `ms < 1.0`, since sub-millisecond slices risk tripping Boehm's
/// `GC_max_retries = 1` stop-the-world fallback.
pub fn set_gc_time_slice_ms(game: &MainThread, ms: f32) {
    if !ms.is_finite() || ms < MIN_GC_TIME_SLICE_MS {
        log::log_warn(
            "profiler-gc",
            format!(
                "GC time slice {ms:.2} ms is below {MIN_GC_TIME_SLICE_MS:.1} ms (risks Boehm GC_max_retries=1 STW fallback); clamping to {MIN_GC_TIME_SLICE_MS:.1} ms"
            ),
        );
    }
    let ns = ms_to_clamped_time_slice_ns(ms);
    if BoehmGc::set_time_slice_ms(game, ms) {
        APPLIED_GC_SLICE_NS.store(ns, Ordering::Relaxed);
        log::log_info(
            "profiler-gc",
            format!(
                "Boehm GC max time slice set to {:.2} ms ({ns} ns)",
                (ns as f64) * 1e-6
            ),
        );
    }
}

/// Switch Boehm GC scheduling mode between `Auto` (1) and `Manual` (2).
pub fn set_gc_mode(game: &MainThread, mode: GcMode) {
    CURRENT_GC_MODE.store(mode.as_il2cpp_mode(), Ordering::Relaxed);
    if BoehmGc::set_mode(game, mode) {
        APPLIED_GC_MODE.store(mode.as_il2cpp_mode(), Ordering::Relaxed);
        if mode == GcMode::Manual {
            let used = BoehmGc::sample(game).map_or(0, |t| t.used_bytes);
            LAST_SLICE_USED_BYTES.store(used.max(0), Ordering::Relaxed);
        }
        log::log_info(
            "profiler-gc",
            format!("Boehm GC mode set to {}", mode.label()),
        );
    }
}

/// Execute an incremental `il2cpp_gc_collect_a_little()` step when in `Manual` mode and either
/// the frame has slack (`frame_ms < 12.0 ms`) or managed usage grew by > `32 MiB` since the last slice.
///
/// Returns `true` if a manual GC slice was invoked.
pub fn tick_manual_gc(game: &MainThread, frame_ms: f32) -> bool {
    let mode = GcMode::from_raw(CURRENT_GC_MODE.load(Ordering::Relaxed));
    if mode != GcMode::Manual {
        return false;
    }

    let used_bytes = BoehmGc::sample(game).map_or(0, |t| t.used_bytes);
    let mut last_used = LAST_SLICE_USED_BYTES.load(Ordering::Relaxed);
    if last_used == 0 && used_bytes > 0 {
        LAST_SLICE_USED_BYTES.store(used_bytes, Ordering::Relaxed);
        last_used = used_bytes;
    }

    if !should_run_manual_gc_slice(mode, frame_ms, used_bytes, last_used) {
        return false;
    }

    if !BoehmGc::collect_a_little(game) {
        return false;
    }
    let after_used = BoehmGc::sample(game).map_or(used_bytes, |t| t.used_bytes);
    LAST_SLICE_USED_BYTES.store(after_used.max(0), Ordering::Relaxed);
    MANUAL_GC_SLICES_RUN.fetch_add(1, Ordering::Relaxed);
    true
}

/// Synchronize user-selected GC settings from [`optimizations::OptConfig`] on the Unity main thread,
/// run manual slack-frame GC when enabled, and sample live [`GcTelemetry`].
///
/// Remains completely non-invasive until the user changes GC mode or time slice from defaults.
pub fn sync_from_config_on_main_thread(game: &MainThread, frame_ms: f32) -> Option<GcTelemetry> {
    let cfg = optimizations::config();
    let desired_mode = cfg.gc_mode();
    if APPLIED_GC_MODE.load(Ordering::Relaxed) != desired_mode.as_il2cpp_mode() {
        set_gc_mode(game, desired_mode);
    }

    let desired_slice_ms = cfg.gc_time_slice_ms();
    let desired_slice_ns = ms_to_clamped_time_slice_ns(desired_slice_ms);
    if APPLIED_GC_SLICE_NS.load(Ordering::Relaxed) != desired_slice_ns {
        set_gc_time_slice_ms(game, desired_slice_ms);
    }

    let _ = tick_manual_gc(game, frame_ms);
    sample_gc_telemetry(game)
}

/// Format the compact 1-line Overview GC Heap readout shared by plugin and standalone UIs.
pub fn format_overview_line(
    gc: Option<GcTelemetry>,
    fallback_used_mb: f64,
    gen0_total: u64,
) -> String {
    match gc {
        Some(gc) => format!(
            "GC Heap: {:.1} / {:.1} MiB | Incremental: {} ({:.1} ms, {}) | Gen0: {}",
            gc.used_mib(),
            gc.heap_mib(),
            if gc.incremental { "ON" } else { "OFF" },
            gc.time_slice_ms(),
            gc.mode.label(),
            gen0_total
        ),
        None => format!(
            "GC Heap: {:.1} MiB / n/a | Incremental: n/a | Gen0: {}",
            fallback_used_mb, gen0_total
        ),
    }
}

/// Reset runtime GC tracking state during plugin shutdown.
pub fn reset_runtime_state() {
    CURRENT_GC_MODE.store(GcMode::Auto as i32, Ordering::Relaxed);
    APPLIED_GC_MODE.store(GcMode::Auto as i32, Ordering::Relaxed);
    APPLIED_GC_SLICE_NS.store(DEFAULT_GC_TIME_SLICE_NS, Ordering::Relaxed);
    LAST_SLICE_USED_BYTES.store(0, Ordering::Relaxed);
    MANUAL_GC_SLICES_RUN.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_slice_ms_converts_and_clamps_to_safe_nanoseconds() {
        assert_eq!(ms_to_clamped_time_slice_ns(3.0), 3_000_000);
        assert_eq!(ms_to_clamped_time_slice_ns(1.5), 1_500_000);
        assert_eq!(ms_to_clamped_time_slice_ns(10.0), 10_000_000);
        // Sub-millisecond values clamp up to 1.0 ms to avoid GC_max_retries=1 STW fallback.
        assert_eq!(ms_to_clamped_time_slice_ns(0.0), 1_000_000);
        assert_eq!(ms_to_clamped_time_slice_ns(0.25), 1_000_000);
        assert_eq!(ms_to_clamped_time_slice_ns(-5.0), 1_000_000);
        // Upper bound clamps at 10.0 ms.
        assert_eq!(ms_to_clamped_time_slice_ns(25.0), 10_000_000);
        // Non-finite inputs fall back safely to the 3.0 ms default.
        assert_eq!(ms_to_clamped_time_slice_ns(f32::NAN), 3_000_000);
        assert_eq!(ms_to_clamped_time_slice_ns(f32::INFINITY), 3_000_000);
    }

    #[test]
    fn manual_gc_triggers_only_in_manual_mode_on_slack_frame_or_heap_growth() {
        let base_used = 400 * 1024 * 1024;
        // Auto mode never triggers manual slicing even on slack frames or large growth.
        assert!(!should_run_manual_gc_slice(
            GcMode::Auto,
            6.0,
            base_used + 64 * 1024 * 1024,
            base_used
        ));

        // Manual mode triggers on slack frames (< 12.0 ms).
        assert!(should_run_manual_gc_slice(
            GcMode::Manual,
            11.9,
            base_used,
            base_used
        ));
        assert!(should_run_manual_gc_slice(
            GcMode::Manual,
            8.0,
            base_used,
            base_used
        ));
        // Uninitialized 0.0 ms dt or heavy >= 12.0 ms frame without >32 MiB growth does NOT trigger.
        assert!(!should_run_manual_gc_slice(
            GcMode::Manual,
            0.0,
            base_used,
            base_used
        ));
        assert!(!should_run_manual_gc_slice(
            GcMode::Manual,
            12.0,
            base_used + 32 * 1024 * 1024,
            base_used
        ));
        assert!(!should_run_manual_gc_slice(
            GcMode::Manual,
            16.6,
            base_used + 10 * 1024 * 1024,
            base_used
        ));

        // Heavy frame DOES trigger once managed usage exceeds +32 MiB since last slice.
        assert!(should_run_manual_gc_slice(
            GcMode::Manual,
            18.5,
            base_used + 32 * 1024 * 1024 + 1,
            base_used
        ));
        assert!(should_run_manual_gc_slice(
            GcMode::Manual,
            25.0,
            base_used + 48 * 1024 * 1024,
            base_used
        ));
    }

    #[test]
    fn gc_telemetry_unit_helpers_format_mib_and_ms() {
        let t = GcTelemetry {
            incremental: true,
            time_slice_ns: 3_500_000,
            used_bytes: 256 * 1024 * 1024,
            heap_bytes: 512 * 1024 * 1024,
            mode: GcMode::Auto,
        };
        assert!((t.used_mib() - 256.0).abs() < 1e-6);
        assert!((t.heap_mib() - 512.0).abs() < 1e-6);
        assert!((t.time_slice_ms() - 3.5).abs() < 1e-6);
        assert_eq!(GcMode::from_raw(1), GcMode::Auto);
        assert_eq!(GcMode::from_raw(2), GcMode::Manual);
        assert_eq!(GcMode::from_raw(0), GcMode::Auto);
    }

    #[test]
    fn overview_line_and_runtime_reset_cover_telemetry_and_fallback() {
        let manual = GcTelemetry {
            incremental: false,
            time_slice_ns: 2_000_000,
            used_bytes: 128 * 1024 * 1024,
            heap_bytes: 256 * 1024 * 1024,
            mode: GcMode::Manual,
        };
        let line = format_overview_line(Some(manual), 0.0, 4);
        assert!(line.contains("128.0 / 256.0 MiB"));
        assert!(line.contains("Incremental: OFF (2.0 ms, Manual)"));
        assert!(line.contains("Gen0: 4"));

        let fallback = format_overview_line(None, 99.5, 7);
        assert!(fallback.contains("99.5 MiB / n/a"));
        assert!(fallback.contains("Gen0: 7"));

        CURRENT_GC_MODE.store(GcMode::Manual as i32, Ordering::Relaxed);
        APPLIED_GC_MODE.store(GcMode::Manual as i32, Ordering::Relaxed);
        APPLIED_GC_SLICE_NS.store(5_000_000, Ordering::Relaxed);
        reset_runtime_state();
        assert_eq!(CURRENT_GC_MODE.load(Ordering::Relaxed), GcMode::Auto as i32);
        assert_eq!(APPLIED_GC_MODE.load(Ordering::Relaxed), GcMode::Auto as i32);
        assert_eq!(
            APPLIED_GC_SLICE_NS.load(Ordering::Relaxed),
            DEFAULT_GC_TIME_SLICE_NS
        );
    }
}
