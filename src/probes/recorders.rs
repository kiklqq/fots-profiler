//! Zero-hook native Unity `ProfilerRecorder` and `System.GC::CollectionCount(0)` telemetry
//! backed by [`fots_modloader_sdk::game::perf`].

#![forbid(unsafe_code)]

use crate::stats::EngineTelemetry;
use fots_modloader_sdk::game::MainThread;
use fots_modloader_sdk::game::perf::{BoehmGc, ProfilerCategory, ProfilerRecorder};
use fots_modloader_sdk::log;
use fots_modloader_sdk::safety::guard_ffi;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

const RECORDERS_TOTAL: usize = 8;

struct RecorderHandles {
    main_thread: Option<ProfilerRecorder>,
    draw_calls: Option<ProfilerRecorder>,
    setpass_calls: Option<ProfilerRecorder>,
    triangles: Option<ProfilerRecorder>,
    batches: Option<ProfilerRecorder>,
    shadow_casters: Option<ProfilerRecorder>,
    visible_skinned_meshes: Option<ProfilerRecorder>,
    gc_used_memory: Option<ProfilerRecorder>,
    prev_gc_used_bytes: Option<i64>,
}

impl RecorderHandles {
    fn active_count(&self) -> usize {
        [
            self.main_thread.is_some(),
            self.draw_calls.is_some(),
            self.setpass_calls.is_some(),
            self.triangles.is_some(),
            self.batches.is_some(),
            self.shadow_casters.is_some(),
            self.visible_skinned_meshes.is_some(),
            self.gc_used_memory.is_some(),
        ]
        .into_iter()
        .filter(|&active| active)
        .count()
    }
}

#[derive(Default)]
struct GcGen0Tracker {
    prev_count: Option<i32>,
    spikes: u64,
}

static RECORDERS: OnceLock<Mutex<Option<RecorderHandles>>> = OnceLock::new();
static GC_GEN0_TRACKER: OnceLock<Mutex<GcGen0Tracker>> = OnceLock::new();
static RECORDERS_INIT_ATTEMPTED: AtomicBool = AtomicBool::new(false);

fn recorders_store() -> &'static Mutex<Option<RecorderHandles>> {
    RECORDERS.get_or_init(|| Mutex::new(None))
}

fn gc_tracker() -> &'static Mutex<GcGen0Tracker> {
    GC_GEN0_TRACKER.get_or_init(|| Mutex::new(GcGen0Tracker::default()))
}

fn read_recorder(game: &MainThread, slot: &mut Option<ProfilerRecorder>) -> i64 {
    let Some(recorder) = slot.as_mut() else {
        return 0;
    };
    if !recorder.is_valid(game) {
        *slot = None;
        return 0;
    }
    recorder.last_value(game)
}

fn sample_gc_gen0_on_main_thread(game: &MainThread) -> (u32, u64, u64) {
    let Some(cur) = BoehmGc::gen0_collection_count(game) else {
        return (0, 0, 0);
    };
    let mut tracker = gc_tracker().lock().unwrap_or_else(|e| e.into_inner());
    let delta = match tracker.prev_count {
        Some(prev) if cur >= prev => (cur - prev) as u32,
        _ => 0,
    };
    tracker.prev_count = Some(cur);
    if delta > 0 {
        tracker.spikes = tracker.spikes.saturating_add(1);
    }
    (delta, cur as u64, tracker.spikes)
}

/// Lazily initialize verified Release `Unity.Profiling.ProfilerRecorder` handles on the Unity main thread.
pub fn ensure_recorders_on_main_thread(game: &MainThread) {
    if RECORDERS_INIT_ATTEMPTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    guard_ffi("profiler_recorders_init", (), || {
        let handles = RecorderHandles {
            main_thread: ProfilerRecorder::start(game, ProfilerCategory::Internal, "Main Thread"),
            draw_calls: ProfilerRecorder::start(game, ProfilerCategory::Render, "Draw Calls Count"),
            setpass_calls: ProfilerRecorder::start(
                game,
                ProfilerCategory::Render,
                "SetPass Calls Count",
            ),
            triangles: ProfilerRecorder::start(game, ProfilerCategory::Render, "Triangles Count"),
            batches: ProfilerRecorder::start(game, ProfilerCategory::Render, "Batches Count"),
            shadow_casters: ProfilerRecorder::start(
                game,
                ProfilerCategory::Render,
                "Shadow Casters Count",
            ),
            visible_skinned_meshes: ProfilerRecorder::start(
                game,
                ProfilerCategory::Render,
                "Visible Skinned Meshes Count",
            ),
            gc_used_memory: ProfilerRecorder::start(
                game,
                ProfilerCategory::Memory,
                "GC Used Memory",
            ),
            prev_gc_used_bytes: None,
        };

        let active = handles.active_count();
        log::log_info(
            "profiler-recorders",
            format!(
                "initialized {active}/{RECORDERS_TOTAL} Release Unity ProfilerRecorder counters"
            ),
        );
        let mut store = recorders_store().lock().unwrap_or_else(|e| e.into_inner());
        *store = Some(handles);
    });
}

/// Sample all active Release `ProfilerRecorder` handles + `System.GC::CollectionCount(0)` on the Unity main thread.
pub fn sample_recorders_on_main_thread(game: &MainThread) -> EngineTelemetry {
    guard_ffi(
        "profiler_recorders_sample",
        EngineTelemetry::default(),
        || {
            let (gc_gen0_delta, gc_gen0_total, gc_gen0_spikes) =
                sample_gc_gen0_on_main_thread(game);

            let mut store = recorders_store().lock().unwrap_or_else(|e| e.into_inner());
            let Some(handles) = store.as_mut() else {
                return EngineTelemetry {
                    gc_gen0_delta,
                    gc_gen0_total,
                    gc_gen0_spikes,
                    recorders_active: 0,
                    recorders_total: RECORDERS_TOTAL,
                    ..EngineTelemetry::default()
                };
            };

            let main_ns = read_recorder(game, &mut handles.main_thread);
            let draw_calls = read_recorder(game, &mut handles.draw_calls);
            let setpass_calls = read_recorder(game, &mut handles.setpass_calls);
            let triangles = read_recorder(game, &mut handles.triangles);
            let batches = read_recorder(game, &mut handles.batches);
            let shadow_casters = read_recorder(game, &mut handles.shadow_casters);
            let visible_skinned_meshes = read_recorder(game, &mut handles.visible_skinned_meshes);
            let gc_used = read_recorder(game, &mut handles.gc_used_memory).max(0);

            let gc_used_delta_kb = match handles.prev_gc_used_bytes {
                Some(prev) => ((gc_used - prev) as f64) / 1024.0,
                None => 0.0,
            };
            handles.prev_gc_used_bytes = Some(gc_used);

            EngineTelemetry {
                main_thread_ms: (main_ns.max(0) as f64) * 1e-6,
                gpu_dx11_ms: 0.0,
                present_frame_ms: 0.0,
                draw_calls: draw_calls.max(0),
                setpass_calls: setpass_calls.max(0),
                triangles: triangles.max(0),
                batches: batches.max(0),
                shadow_casters: shadow_casters.max(0),
                visible_skinned_meshes: visible_skinned_meshes.max(0),
                gc_used_memory_bytes: gc_used,
                gc_used_delta_kb,
                gc_gen0_delta,
                gc_gen0_total,
                gc_gen0_spikes,
                recorders_active: handles.active_count(),
                recorders_total: RECORDERS_TOTAL,
            }
        },
    )
}

/// Release all open `ProfilerRecorder` handles via RAII `Drop`.
pub fn dispose_recorders() {
    guard_ffi("profiler_recorders_dispose", (), || {
        let mut store = recorders_store().lock().unwrap_or_else(|e| e.into_inner());
        drop(store.take());
        RECORDERS_INIT_ATTEMPTED.store(false, Ordering::Release);
    });
}
