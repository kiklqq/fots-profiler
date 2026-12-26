//! Boehm Incremental GC telemetry and safe runtime tuning via `GameAssembly.dll` PE exports.
//!
//! Resolves the seven verified non-ICF `il2cpp_gc_*` exports dynamically via `GetProcAddress`
//! (`OnceLock`, graceful fallback if any symbol is absent). Defaults remain non-invasive
//! (`Auto`, `3.0 ms` time slice) until the user adjusts controls in `Profiler -> Optimizer`.

use crate::optimizations;
use fots_modloader_il2cpp::Il2CppApi;
use fots_modloader_sdk::log;
use std::ffi::CStr;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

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

/// Supported runtime Boehm GC scheduling modes (`il2cpp_gc_set_mode`).
///
/// Mode `0` (Disabled) is intentionally omitted to prevent unbounded OOM heap growth.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum GcMode {
    /// Unity/Boehm automatic incremental collection (`il2cpp_gc_set_mode(1)`).
    #[default]
    Auto = 1,
    /// Manual incremental slicing driven on slack frames or +32 MiB growth (`il2cpp_gc_set_mode(2)`).
    Manual = 2,
}

impl GcMode {
    pub const ALL: [GcMode; 2] = [GcMode::Auto, GcMode::Manual];

    #[inline]
    pub const fn as_il2cpp_mode(self) -> i32 {
        self as i32
    }

    #[inline]
    pub const fn from_raw(raw: i32) -> Self {
        match raw {
            2 => Self::Manual,
            _ => Self::Auto,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Manual => "Manual",
        }
    }
}

/// Snapshot of live Boehm GC configuration and heap occupancy sampled from `GameAssembly.dll`.
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub struct GcTelemetry {
    pub incremental: bool,
    pub time_slice_ns: i64,
    pub used_bytes: i64,
    pub heap_bytes: i64,
    pub mode: GcMode,
}

impl GcTelemetry {
    /// Live managed heap usage in MiB.
    #[inline]
    pub fn used_mib(&self) -> f64 {
        (self.used_bytes.max(0) as f64) / (1024.0 * 1024.0)
    }

    /// Reserved Boehm GC heap size in MiB.
    #[inline]
    pub fn heap_mib(&self) -> f64 {
        (self.heap_bytes.max(0) as f64) / (1024.0 * 1024.0)
    }

    /// Configured incremental GC time slice in milliseconds.
    #[inline]
    pub fn time_slice_ms(&self) -> f64 {
        (self.time_slice_ns.max(0) as f64) * 1e-6
    }
}

type FnGcIsIncremental = unsafe extern "C" fn() -> u8;
type FnGcGetMaxTimeSliceNs = unsafe extern "C" fn() -> i64;
type FnGcSetMaxTimeSliceNs = unsafe extern "C" fn(ns: i64);
type FnGcSetMode = unsafe extern "C" fn(mode: i32);
type FnGcCollectALittle = unsafe extern "C" fn();
type FnGcGetUsedSize = unsafe extern "C" fn() -> i64;
type FnGcGetHeapSize = unsafe extern "C" fn() -> i64;

struct GcExports {
    is_incremental: Option<FnGcIsIncremental>,
    get_max_time_slice_ns: Option<FnGcGetMaxTimeSliceNs>,
    set_max_time_slice_ns: Option<FnGcSetMaxTimeSliceNs>,
    set_mode: Option<FnGcSetMode>,
    collect_a_little: Option<FnGcCollectALittle>,
    get_used_size: Option<FnGcGetUsedSize>,
    get_heap_size: Option<FnGcGetHeapSize>,
}

impl GcExports {
    fn has_any_telemetry(&self) -> bool {
        self.is_incremental.is_some()
            || self.get_max_time_slice_ns.is_some()
            || self.get_used_size.is_some()
            || self.get_heap_size.is_some()
    }
}

static GC_EXPORTS: OnceLock<GcExports> = OnceLock::new();
static CURRENT_GC_MODE: AtomicI32 = AtomicI32::new(GcMode::Auto as i32);
static APPLIED_GC_MODE: AtomicI32 = AtomicI32::new(GcMode::Auto as i32);
static APPLIED_GC_SLICE_NS: AtomicI64 = AtomicI64::new(DEFAULT_GC_TIME_SLICE_NS);
static LAST_SLICE_USED_BYTES: AtomicI64 = AtomicI64::new(0);
static MANUAL_GC_SLICES_RUN: AtomicU64 = AtomicU64::new(0);

unsafe fn resolve_export<T: Copy>(module: HMODULE, name: &CStr) -> Option<T> {
    let proc = GetProcAddress(module, name.as_ptr().cast())?;
    Some(core::mem::transmute_copy(&proc))
}

unsafe fn resolve_exports_from_module(module: HMODULE) -> GcExports {
    GcExports {
        is_incremental: resolve_export(module, c"il2cpp_gc_is_incremental"),
        get_max_time_slice_ns: resolve_export(module, c"il2cpp_gc_get_max_time_slice_ns"),
        set_max_time_slice_ns: resolve_export(module, c"il2cpp_gc_set_max_time_slice_ns"),
        set_mode: resolve_export(module, c"il2cpp_gc_set_mode"),
        collect_a_little: resolve_export(module, c"il2cpp_gc_collect_a_little"),
        get_used_size: resolve_export(module, c"il2cpp_gc_get_used_size"),
        get_heap_size: resolve_export(module, c"il2cpp_gc_get_heap_size"),
    }
}

/// Eagerly bind the `il2cpp_gc_*` export table from an already-known `GameAssembly.dll` base.
pub fn init_from_module_base(module_base: usize) {
    if module_base == 0 {
        return;
    }
    let _ =
        GC_EXPORTS.get_or_init(|| unsafe { resolve_exports_from_module(module_base as HMODULE) });
}

fn exports() -> Option<&'static GcExports> {
    if let Some(exp) = GC_EXPORTS.get() {
        return Some(exp);
    }
    let module = if let Some(api) = Il2CppApi::get() {
        api.module_base as HMODULE
    } else {
        unsafe { GetModuleHandleA(c"GameAssembly.dll".as_ptr().cast()) }
    };
    if module.is_null() {
        return None;
    }
    Some(GC_EXPORTS.get_or_init(|| unsafe { resolve_exports_from_module(module) }))
}

/// Convert a requested time slice in milliseconds to nanoseconds, clamping to `1.0..=10.0 ms`.
#[inline]
pub fn ms_to_clamped_time_slice_ns(ms: f32) -> i64 {
    let safe_ms = if ms.is_finite() {
        ms.clamp(MIN_GC_TIME_SLICE_MS, MAX_GC_TIME_SLICE_MS)
    } else {
        DEFAULT_GC_TIME_SLICE_MS
    };
    ((safe_ms as f64) * 1_000_000.0).round() as i64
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
pub fn sample_gc_telemetry() -> Option<GcTelemetry> {
    let exp = exports()?;
    if !exp.has_any_telemetry() {
        return None;
    }
    let incremental = exp
        .is_incremental
        .map(|f| unsafe { f() != 0 })
        .unwrap_or(false);
    let time_slice_ns = exp
        .get_max_time_slice_ns
        .map(|f| unsafe { f() })
        .unwrap_or(0);
    let used_bytes = exp.get_used_size.map(|f| unsafe { f() }).unwrap_or(0);
    let heap_bytes = exp.get_heap_size.map(|f| unsafe { f() }).unwrap_or(0);
    let mode = GcMode::from_raw(CURRENT_GC_MODE.load(Ordering::Relaxed));

    Some(GcTelemetry {
        incremental,
        time_slice_ns,
        used_bytes,
        heap_bytes,
        mode,
    })
}

/// Update Boehm incremental GC max time slice (clamped to `1.0..=10.0 ms`).
///
/// Logs a warning if `ms < 1.0`, since sub-millisecond slices risk tripping Boehm's
/// `GC_max_retries = 1` stop-the-world fallback. Must be called on the Unity main thread.
pub fn set_gc_time_slice_ms(ms: f32) {
    if !ms.is_finite() || ms < MIN_GC_TIME_SLICE_MS {
        log::log_warn(
            "profiler-gc",
            format!(
                "GC time slice {ms:.2} ms is below {MIN_GC_TIME_SLICE_MS:.1} ms (risks Boehm GC_max_retries=1 STW fallback); clamping to {MIN_GC_TIME_SLICE_MS:.1} ms"
            ),
        );
    }
    let ns = ms_to_clamped_time_slice_ns(ms);
    if let Some(exp) = exports() {
        if let Some(set_fn) = exp.set_max_time_slice_ns {
            unsafe { set_fn(ns) };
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
}

/// Switch Boehm GC scheduling mode between `Auto` (1) and `Manual` (2).
///
/// Must be called on the Unity main thread.
pub fn set_gc_mode(mode: GcMode) {
    CURRENT_GC_MODE.store(mode.as_il2cpp_mode(), Ordering::Relaxed);
    if let Some(exp) = exports() {
        if let Some(set_fn) = exp.set_mode {
            unsafe { set_fn(mode.as_il2cpp_mode()) };
            APPLIED_GC_MODE.store(mode.as_il2cpp_mode(), Ordering::Relaxed);
            if mode == GcMode::Manual {
                let used = exp.get_used_size.map(|f| unsafe { f() }).unwrap_or(0);
                LAST_SLICE_USED_BYTES.store(used.max(0), Ordering::Relaxed);
            }
            log::log_info(
                "profiler-gc",
                format!("Boehm GC mode set to {}", mode.label()),
            );
        }
    }
}

/// Execute an incremental `il2cpp_gc_collect_a_little()` step when in `Manual` mode and either
/// the frame has slack (`frame_ms < 12.0 ms`) or managed usage grew by > `32 MiB` since the last slice.
///
/// Returns `true` if a manual GC slice was invoked. Must be called on the Unity main thread.
pub fn tick_manual_gc(frame_ms: f32) -> bool {
    let mode = GcMode::from_raw(CURRENT_GC_MODE.load(Ordering::Relaxed));
    if mode != GcMode::Manual {
        return false;
    }
    let Some(exp) = exports() else {
        return false;
    };
    let Some(collect_fn) = exp.collect_a_little else {
        return false;
    };

    let used_bytes = exp.get_used_size.map(|f| unsafe { f() }).unwrap_or(0);
    let mut last_used = LAST_SLICE_USED_BYTES.load(Ordering::Relaxed);
    if last_used == 0 && used_bytes > 0 {
        LAST_SLICE_USED_BYTES.store(used_bytes, Ordering::Relaxed);
        last_used = used_bytes;
    }

    if !should_run_manual_gc_slice(mode, frame_ms, used_bytes, last_used) {
        return false;
    }

    unsafe { collect_fn() };
    let after_used = exp
        .get_used_size
        .map(|f| unsafe { f() })
        .unwrap_or(used_bytes);
    LAST_SLICE_USED_BYTES.store(after_used.max(0), Ordering::Relaxed);
    MANUAL_GC_SLICES_RUN.fetch_add(1, Ordering::Relaxed);
    true
}

/// Synchronize user-selected GC settings from [`optimizations::OptConfig`] on the Unity main thread,
/// run manual slack-frame GC when enabled, and sample live [`GcTelemetry`].
///
/// Remains completely non-invasive until the user changes GC mode or time slice from defaults.
pub fn sync_from_config_on_main_thread(module_base: usize, frame_ms: f32) -> Option<GcTelemetry> {
    init_from_module_base(module_base);

    let cfg = optimizations::config();
    let desired_mode = cfg.gc_mode();
    if APPLIED_GC_MODE.load(Ordering::Relaxed) != desired_mode.as_il2cpp_mode() {
        set_gc_mode(desired_mode);
    }

    let desired_slice_ms = cfg.gc_time_slice_ms();
    let desired_slice_ns = ms_to_clamped_time_slice_ns(desired_slice_ms);
    if APPLIED_GC_SLICE_NS.load(Ordering::Relaxed) != desired_slice_ns {
        set_gc_time_slice_ms(desired_slice_ms);
    }

    let _ = tick_manual_gc(frame_ms);
    sample_gc_telemetry()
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

/// Reset runtime GC tracking state during plugin shutdown (restoring `Auto` if `Manual` was active).
pub fn reset_runtime_state() {
    if GcMode::from_raw(APPLIED_GC_MODE.load(Ordering::Relaxed)) == GcMode::Manual {
        set_gc_mode(GcMode::Auto);
    }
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
    fn absent_game_assembly_returns_none_and_does_not_panic() {
        assert!(sample_gc_telemetry().is_none());
        assert!(!tick_manual_gc(5.0));
        set_gc_time_slice_ms(0.5);
        set_gc_mode(GcMode::Auto);
    }
}
