//! Lock-free atomic accumulators, 256-frame rolling ring buffers, telemetry snapshots,
//! and Markdown benchmark export.

mod export;
mod ring;
#[cfg(test)]
mod tests;

pub use export::{
    default_snapshot_path, format_snapshot_markdown, resolve_snapshot_path, save_snapshot_to_path,
    FALLBACK_SNAPSHOT_PATH, SNAPSHOT_FILENAME,
};
pub use ring::{
    percentile_sorted, DisplayMetrics, DisplaySmoother, FpsStats, RingBuffer, WindowStats,
    DISPLAY_HOLD_SEC, RING_CAPACITY,
};

use crate::gc_tuner::{GcMode, GcTelemetry};
use crate::optimizations::OptPreset;
use crate::rendering::RenderingSnapshot;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

/// Identifier for each focused, meaningful subsystem QPC probe.
#[repr(usize)]
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ProbeId {
    HdRenderPipelineRender = 0,
    SectrCullingCameraOnPreCull = 1,
    HdShadowManagerRenderShadows = 2,
    ReflectionProbeUpdaterRefresh = 3,
    ResourcesUnloadUnusedAssets = 4,
    GameManagerRefreshScenes = 5,
    GroveBrainTick = 6,
    CharacterModelGenerateDecals = 7,
    FpsCustomLightUpdate = 8,
    PlayerManagerAutosave = 9,
    CharacterLateUpdate = 10,
    GameManagerUpdate = 11,
}

impl ProbeId {
    pub const COUNT: usize = 12;

    pub const ALL: [ProbeId; Self::COUNT] = [
        Self::HdRenderPipelineRender,
        Self::SectrCullingCameraOnPreCull,
        Self::HdShadowManagerRenderShadows,
        Self::ReflectionProbeUpdaterRefresh,
        Self::ResourcesUnloadUnusedAssets,
        Self::GameManagerRefreshScenes,
        Self::GroveBrainTick,
        Self::CharacterModelGenerateDecals,
        Self::FpsCustomLightUpdate,
        Self::PlayerManagerAutosave,
        Self::CharacterLateUpdate,
        Self::GameManagerUpdate,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::HdRenderPipelineRender => "HDRenderPipeline::Render",
            Self::SectrCullingCameraOnPreCull => "SECTR_CullingCamera::OnPreCull",
            Self::HdShadowManagerRenderShadows => "HDShadowManager::RenderShadows",
            Self::ReflectionProbeUpdaterRefresh => "ReflectionProbeUpdater::Refresh",
            Self::ResourcesUnloadUnusedAssets => "Resources::UnloadUnusedAssets",
            Self::GameManagerRefreshScenes => "GameManager::RefreshScenes",
            Self::GroveBrainTick => "Grove.Brain::Tick",
            Self::CharacterModelGenerateDecals => "CharacterModel::GenerateDecals",
            Self::FpsCustomLightUpdate => "FPS_CustomLight::Update",
            Self::PlayerManagerAutosave => "PlayerManager::Autosave",
            Self::CharacterLateUpdate => "Character::LateUpdate",
            Self::GameManagerUpdate => "GameManager::Update",
        }
    }
}

/// Atomic per-frame probe accumulator (safe to hit from any thread without locking).
struct AtomicProbeAccum {
    total_ns: AtomicU64,
    calls: AtomicU32,
}

impl AtomicProbeAccum {
    const fn new() -> Self {
        Self {
            total_ns: AtomicU64::new(0),
            calls: AtomicU32::new(0),
        }
    }

    #[inline]
    fn add(&self, ns: u64) {
        self.total_ns.fetch_add(ns, Ordering::Relaxed);
        self.calls.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    fn take(&self) -> (u64, u32) {
        let ns = self.total_ns.swap(0, Ordering::Relaxed);
        let calls = self.calls.swap(0, Ordering::Relaxed);
        (ns, calls)
    }
}

static PROBE_ACCUMS: [AtomicProbeAccum; ProbeId::COUNT] =
    [const { AtomicProbeAccum::new() }; ProbeId::COUNT];

/// Atomic log and exception counters incremented from detours on any thread.
pub struct AtomicLogCounters {
    pub logs_total: AtomicU64,
    pub logs_dropped: AtomicU64,
    pub stacktraces_stripped: AtomicU64,
    pub level_error: AtomicU64,
    pub level_assert: AtomicU64,
    pub level_warning: AtomicU64,
    pub level_log: AtomicU64,
    pub level_exception: AtomicU64,
    pub level_other: AtomicU64,
    pub exceptions_total: AtomicU64,
    pub exceptions_dropped: AtomicU64,
    pub grove_bt_print_silenced: AtomicU64,
    pub watchfiles_prevented: AtomicU64,
    pub detect_operables_suppressed: AtomicU64,
}

impl AtomicLogCounters {
    const fn new() -> Self {
        Self {
            logs_total: AtomicU64::new(0),
            logs_dropped: AtomicU64::new(0),
            stacktraces_stripped: AtomicU64::new(0),
            level_error: AtomicU64::new(0),
            level_assert: AtomicU64::new(0),
            level_warning: AtomicU64::new(0),
            level_log: AtomicU64::new(0),
            level_exception: AtomicU64::new(0),
            level_other: AtomicU64::new(0),
            exceptions_total: AtomicU64::new(0),
            exceptions_dropped: AtomicU64::new(0),
            grove_bt_print_silenced: AtomicU64::new(0),
            watchfiles_prevented: AtomicU64::new(0),
            detect_operables_suppressed: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn record_log_level(&self, level: i32) {
        self.logs_total.fetch_add(1, Ordering::Relaxed);
        match level {
            0 => self.level_error.fetch_add(1, Ordering::Relaxed),
            1 => self.level_assert.fetch_add(1, Ordering::Relaxed),
            2 => self.level_warning.fetch_add(1, Ordering::Relaxed),
            3 => self.level_log.fetch_add(1, Ordering::Relaxed),
            4 => self.level_exception.fetch_add(1, Ordering::Relaxed),
            _ => self.level_other.fetch_add(1, Ordering::Relaxed),
        };
    }
}

static LOG_COUNTERS: AtomicLogCounters = AtomicLogCounters::new();

/// Access global atomic log counters.
#[inline]
pub fn log_counters() -> &'static AtomicLogCounters {
    &LOG_COUNTERS
}

/// Record a single QPC probe duration in nanoseconds (lock-free, thread-safe).
#[inline]
pub fn record_probe(id: ProbeId, elapsed_ns: u64) {
    PROBE_ACCUMS[id as usize].add(elapsed_ns);
}

/// Latest DX11 GPU frame time stored as `f64::to_bits()` atomically by the render thread.
static GPU_DX11_MS_BITS: AtomicU64 = AtomicU64::new(0);
/// Latest DX11 Present-to-Present frame time stored as `f64::to_bits()` atomically.
static PRESENT_FRAME_MS_BITS: AtomicU64 = AtomicU64::new(0);

/// Store latest non-stalling DX11 GPU timestamp measurement in milliseconds.
#[inline]
pub fn set_gpu_dx11_ms(ms: f64) {
    if (0.0..10_000.0).contains(&ms) {
        GPU_DX11_MS_BITS.store(ms.to_bits(), Ordering::Relaxed);
    }
}

/// Read latest DX11 GPU frame time in milliseconds.
#[inline]
pub fn gpu_dx11_ms() -> f64 {
    f64::from_bits(GPU_DX11_MS_BITS.load(Ordering::Relaxed))
}

/// Store latest DX11 Present-to-Present frame time in milliseconds.
#[inline]
pub fn set_present_frame_ms(ms: f64) {
    if (0.0..10_000.0).contains(&ms) {
        PRESENT_FRAME_MS_BITS.store(ms.to_bits(), Ordering::Relaxed);
    }
}

/// Read latest DX11 Present-to-Present frame time in milliseconds.
#[inline]
pub fn present_frame_ms() -> f64 {
    f64::from_bits(PRESENT_FRAME_MS_BITS.load(Ordering::Relaxed))
}

/// Engine-level telemetry sampled from verified Release `Unity.Profiling.ProfilerRecorder`
/// counters, `System.GC::CollectionCount(0)`, and DX11 GPU timestamp queries.
#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub struct EngineTelemetry {
    pub main_thread_ms: f64,
    pub gpu_dx11_ms: f64,
    pub present_frame_ms: f64,
    pub draw_calls: i64,
    pub setpass_calls: i64,
    pub triangles: i64,
    pub batches: i64,
    pub shadow_casters: i64,
    pub visible_skinned_meshes: i64,
    pub gc_used_memory_bytes: i64,
    pub gc_used_delta_kb: f64,
    pub gc_gen0_delta: u32,
    pub gc_gen0_total: u64,
    pub gc_gen0_spikes: u64,
    pub recorders_active: usize,
    pub recorders_total: usize,
}

impl EngineTelemetry {
    /// GC Used Memory in MiB.
    #[inline]
    pub fn gc_used_mb(&self) -> f64 {
        (self.gc_used_memory_bytes.max(0) as f64) / (1024.0 * 1024.0)
    }
}

/// Snapshotted Unity log and prevented-exception telemetry for UI and Markdown export.
#[derive(Debug, Default, Copy, Clone)]
pub struct LogTelemetry {
    pub logs_per_sec: f64,
    pub logs_total: u64,
    pub logs_dropped: u64,
    pub stacktraces_stripped: u64,
    pub level_error: u64,
    pub level_assert: u64,
    pub level_warning: u64,
    pub level_log: u64,
    pub level_exception: u64,
    pub exceptions_per_sec: f64,
    pub exceptions_total: u64,
    pub exceptions_dropped: u64,
    pub grove_bt_print_silenced: u64,
    pub watchfiles_prevented: u64,
    pub detect_operables_suppressed: u64,
}

/// Per-subsystem row rendered in `[Hotspots]` and Markdown snapshots.
#[derive(Debug, Copy, Clone)]
pub struct ProbeRow {
    pub id: ProbeId,
    pub name: &'static str,
    pub calls_per_frame: f64,
    pub avg_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub pct_frame: f64,
}

impl ProbeRow {
    /// Returns `true` if this probe recorded non-zero activity in the rolling window.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.calls_per_frame > 0.0 || self.max_ms > 0.0
    }
}

/// Plain snapshot of active optimization flags included in UI and Markdown exports.
#[derive(Debug, Copy, Clone, Default)]
pub struct ActiveFlagsSnapshot {
    pub active_preset: OptPreset,
    pub probes_enabled: bool,
    pub smart_shadows_auto: bool,
    pub smart_shadows_nearest_n: i32,
    pub sectr_cull_shadows_off: bool,
    pub light_fade_distance: f32,
    pub fix_detect_operables: bool,
    pub optimize_npcs: bool,
    pub auto_offscreen_skinning: bool,
    pub drop_all_unity_logs: bool,
    pub drop_unity_exception_logs: bool,
    pub silence_grove_bt_print: bool,
    pub skip_missing_watchfiles: bool,
    pub high_bg_load_priority: bool,
    pub throttle_reflection_probes: bool,
    pub prefetch_actors_asset: bool,
    pub suppress_client_ai_enabled: bool,
    pub gc_mode: GcMode,
    pub gc_time_slice_ms: f32,
}

/// Immutable per-frame snapshot published by the main thread and read by the DX11 render thread.
#[derive(Debug, Clone, Default)]
pub struct UiSnapshot {
    pub frame_index: u64,
    pub fps: FpsStats,
    pub display: DisplayMetrics,
    pub frame_history_ms: Vec<f32>,
    pub engine: EngineTelemetry,
    pub logs: LogTelemetry,
    pub probes: Vec<ProbeRow>,
    pub flags: ActiveFlagsSnapshot,
    pub rendering: RenderingSnapshot,
    pub gc: Option<GcTelemetry>,
}

impl UiSnapshot {
    /// Return smoothed 4 Hz UI display metrics, falling back to raw snapshot fields when unset.
    pub fn display_or_raw(&self) -> DisplayMetrics {
        if self.display.fps > 0.0
            || self.display.frame_avg_ms > 0.0
            || self.display.main_thread_ms > 0.0
            || self.display.gpu_dx11_ms > 0.0
            || self.display.present_frame_ms > 0.0
        {
            self.display
        } else {
            DisplayMetrics {
                fps: self.fps.fps,
                one_percent_low_fps: self.fps.one_percent_low_fps,
                frame_avg_ms: self.fps.avg_ms,
                frame_p95_ms: self.fps.p95_ms,
                frame_max_ms: self.fps.max_ms,
                main_thread_ms: self.engine.main_thread_ms,
                gpu_dx11_ms: self.engine.gpu_dx11_ms,
                present_frame_ms: self.engine.present_frame_ms,
            }
        }
    }
}

struct ProfilerState {
    frame_index: u64,
    frame_ring: RingBuffer<RING_CAPACITY>,
    gpu_ring: RingBuffer<RING_CAPACITY>,
    present_ring: RingBuffer<RING_CAPACITY>,
    probe_ms_rings: [RingBuffer<RING_CAPACITY>; ProbeId::COUNT],
    probe_call_rings: [RingBuffer<RING_CAPACITY>; ProbeId::COUNT],
    display_smoother: DisplaySmoother,
    last_rate_time_sec: f64,
    last_logs_total: u64,
    last_exceptions_total: u64,
    cached_logs_per_sec: f64,
    cached_exceptions_per_sec: f64,
}

impl ProfilerState {
    fn new() -> Self {
        Self {
            frame_index: 0,
            frame_ring: RingBuffer::new(),
            gpu_ring: RingBuffer::new(),
            present_ring: RingBuffer::new(),
            probe_ms_rings: [const { RingBuffer::new() }; ProbeId::COUNT],
            probe_call_rings: [const { RingBuffer::new() }; ProbeId::COUNT],
            display_smoother: DisplaySmoother::default(),
            last_rate_time_sec: 0.0,
            last_logs_total: 0,
            last_exceptions_total: 0,
            cached_logs_per_sec: 0.0,
            cached_exceptions_per_sec: 0.0,
        }
    }

    fn reset(&mut self) {
        self.frame_ring.clear();
        self.gpu_ring.clear();
        self.present_ring.clear();
        for ring in &mut self.probe_ms_rings {
            ring.clear();
        }
        for ring in &mut self.probe_call_rings {
            ring.clear();
        }
        for acc in &PROBE_ACCUMS {
            let _ = acc.take();
        }
        self.display_smoother.reset();
    }
}

static STATE: OnceLock<Mutex<ProfilerState>> = OnceLock::new();
static PUBLISHED_SNAPSHOT: OnceLock<RwLock<UiSnapshot>> = OnceLock::new();
static BASELINE_SNAPSHOT: OnceLock<Mutex<Option<UiSnapshot>>> = OnceLock::new();

fn state() -> &'static Mutex<ProfilerState> {
    STATE.get_or_init(|| Mutex::new(ProfilerState::new()))
}

fn published() -> &'static RwLock<UiSnapshot> {
    PUBLISHED_SNAPSHOT.get_or_init(|| RwLock::new(UiSnapshot::default()))
}

fn baseline_store() -> &'static Mutex<Option<UiSnapshot>> {
    BASELINE_SNAPSHOT.get_or_init(|| Mutex::new(None))
}

/// Reset all rolling ring buffers (triggered from UI or tests).
pub fn reset_rolling_stats() {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    st.reset();
}

/// Capture the current published snapshot as the in-memory baseline for before/after comparisons.
pub fn set_baseline_from_current() {
    let snap = latest_snapshot();
    let mut b = baseline_store().lock().unwrap_or_else(|e| e.into_inner());
    *b = Some(snap);
}

/// Return a clone of the stored baseline snapshot, if any.
pub fn baseline_snapshot() -> Option<UiSnapshot> {
    baseline_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Read the latest published `UiSnapshot` (blocking read; use from main thread or tests).
pub fn latest_snapshot() -> UiSnapshot {
    published()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Non-blocking snapshot read for the DX11 render thread; returns `None` if write-locked.
pub fn try_snapshot_for_render_thread() -> Option<UiSnapshot> {
    published().try_read().ok().map(|g| g.clone())
}

/// Advance one frame on the Unity main thread, rolling all ring buffers and publishing `UiSnapshot`.
pub fn commit_frame(
    frame_dt_ms: f64,
    now_sec: f64,
    mut engine: EngineTelemetry,
    flags: ActiveFlagsSnapshot,
    rendering: RenderingSnapshot,
    gc: Option<GcTelemetry>,
) {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    st.frame_index = st.frame_index.wrapping_add(1);

    if frame_dt_ms > 0.0 && frame_dt_ms < 5_000.0 {
        st.frame_ring.push(frame_dt_ms);
    }

    let raw_gpu_ms = gpu_dx11_ms();
    if raw_gpu_ms > 0.0 {
        st.gpu_ring.push(raw_gpu_ms);
    }
    let gpu_avg = st.gpu_ring.stats().avg_ms;
    engine.gpu_dx11_ms = if gpu_avg > 0.0 { gpu_avg } else { raw_gpu_ms };

    let raw_present_ms = present_frame_ms();
    if raw_present_ms > 0.0 {
        st.present_ring.push(raw_present_ms);
    }
    let present_avg = st.present_ring.stats().avg_ms;
    engine.present_frame_ms = if present_avg > 0.0 {
        present_avg
    } else {
        raw_present_ms
    };

    let fps = st.frame_ring.fps_stats();
    let denom_ms = if fps.avg_ms > 1e-6 {
        fps.avg_ms
    } else {
        16.6667
    };

    let mut probes = Vec::with_capacity(ProbeId::COUNT);
    for id in ProbeId::ALL {
        let idx = id as usize;
        let (ns, calls) = PROBE_ACCUMS[idx].take();
        let ms = (ns as f64) * 1e-6;
        st.probe_ms_rings[idx].push(ms);
        st.probe_call_rings[idx].push(calls as f64);

        let ms_stats = st.probe_ms_rings[idx].stats();
        let call_stats = st.probe_call_rings[idx].stats();
        let pct_frame = (ms_stats.avg_ms / denom_ms) * 100.0;
        probes.push(ProbeRow {
            id,
            name: id.display_name(),
            calls_per_frame: call_stats.avg_ms,
            avg_ms: ms_stats.avg_ms,
            p95_ms: ms_stats.p95_ms,
            max_ms: ms_stats.max_ms,
            pct_frame,
        });
    }

    let lc = log_counters();
    let logs_total = lc.logs_total.load(Ordering::Relaxed);
    let exceptions_total = lc.exceptions_total.load(Ordering::Relaxed);
    if st.last_rate_time_sec == 0.0 {
        st.last_rate_time_sec = now_sec;
        st.last_logs_total = logs_total;
        st.last_exceptions_total = exceptions_total;
    } else {
        let elapsed = now_sec - st.last_rate_time_sec;
        if elapsed >= 0.5 {
            st.cached_logs_per_sec = logs_total.saturating_sub(st.last_logs_total) as f64 / elapsed;
            st.cached_exceptions_per_sec =
                exceptions_total.saturating_sub(st.last_exceptions_total) as f64 / elapsed;
            st.last_rate_time_sec = now_sec;
            st.last_logs_total = logs_total;
            st.last_exceptions_total = exceptions_total;
        }
    }

    let logs = LogTelemetry {
        logs_per_sec: st.cached_logs_per_sec,
        logs_total,
        logs_dropped: lc.logs_dropped.load(Ordering::Relaxed),
        stacktraces_stripped: lc.stacktraces_stripped.load(Ordering::Relaxed),
        level_error: lc.level_error.load(Ordering::Relaxed),
        level_assert: lc.level_assert.load(Ordering::Relaxed),
        level_warning: lc.level_warning.load(Ordering::Relaxed),
        level_log: lc.level_log.load(Ordering::Relaxed),
        level_exception: lc.level_exception.load(Ordering::Relaxed),
        exceptions_per_sec: st.cached_exceptions_per_sec,
        exceptions_total,
        exceptions_dropped: lc.exceptions_dropped.load(Ordering::Relaxed),
        grove_bt_print_silenced: lc.grove_bt_print_silenced.load(Ordering::Relaxed),
        watchfiles_prevented: lc.watchfiles_prevented.load(Ordering::Relaxed),
        detect_operables_suppressed: lc.detect_operables_suppressed.load(Ordering::Relaxed),
    };

    let display = st.display_smoother.update(now_sec, &fps, &engine);

    let snap = UiSnapshot {
        frame_index: st.frame_index,
        fps,
        display,
        frame_history_ms: st.frame_ring.history_ordered(),
        engine,
        logs,
        probes,
        flags,
        rendering,
        gc,
    };
    drop(st);

    if let Ok(mut guard) = published().write() {
        *guard = snap;
    }
}
