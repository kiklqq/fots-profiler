//! Zero-hook native Unity `ProfilerRecorder` and `System.GC::CollectionCount(0)` telemetry.

use crate::optimizations::resolve_il2cpp_icall;
use crate::rvas;
use crate::stats::EngineTelemetry;
use core::ffi::c_void;
use fots_modloader_il2cpp::MethodInfo;
use fots_modloader_sdk::il2cpp::Il2CppString;
use fots_modloader_sdk::log;
use fots_modloader_sdk::safety::guard_ffi;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

const PROFILER_RECORDER_OPT_DEFAULT_START: i32 = 24 | 1; // Default (WrapAround|SumAllSamplesInFrame) | StartImmediately
const PROFILER_CONTROL_RELEASE: i32 = 4;
const RECORDERS_TOTAL: usize = 8;

// Standard Unity 2021.3 fallback category IDs when dynamic description discovery misses a name.
const CAT_FALLBACK_RENDER: u16 = 0;
const CAT_FALLBACK_MEMORY: u16 = 19;
const CAT_FALLBACK_INTERNAL: u16 = 20;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct ProfilerCategoryDescription {
    id: u16,
    flags: u16,
    color: u32,
    reserved0: i32,
    name_utf8_len: i32,
    name_utf8: *const u8,
}

type FnGetCategoryDescInjected = unsafe extern "C" fn(
    category_id: u16,
    ret: *mut ProfilerCategoryDescription,
    method: *const MethodInfo,
);
type FnGetByNameUnmanagedInjected =
    unsafe extern "C" fn(category: *const u16, name: *const u8, name_len: i32, ret: *mut u64);
type FnGetByNameManagedInjected = unsafe extern "C" fn(
    category: *const u16,
    name: *mut fots_modloader_il2cpp::Il2CppString,
    ret: *mut u64,
);
type FnRecorderCreateInjected = unsafe extern "C" fn(
    stat_handle: *const u64,
    max_sample_count: i32,
    options: i32,
    ret: *mut u64,
    method: *const MethodInfo,
);
type FnRecorderControlInjected =
    unsafe extern "C" fn(handle: *mut u64, options: i32, method: *const MethodInfo);
type FnRecorderGetLastValueInjected =
    unsafe extern "C" fn(handle: *mut u64, method: *const MethodInfo) -> i64;
type FnRecorderGetValidInjected =
    unsafe extern "C" fn(handle: *mut u64, method: *const MethodInfo) -> bool;
type FnGcCollectionCount = unsafe extern "C" fn(generation: i32, method: *const MethodInfo) -> i32;

#[derive(Copy, Clone)]
enum HandleLookupFn {
    Unmanaged(FnGetByNameUnmanagedInjected),
    Managed(FnGetByNameManagedInjected),
}

struct RecorderHandles {
    module_base: usize,
    main_thread: Option<u64>,
    draw_calls: Option<u64>,
    setpass_calls: Option<u64>,
    triangles: Option<u64>,
    batches: Option<u64>,
    shadow_casters: Option<u64>,
    visible_skinned_meshes: Option<u64>,
    gc_used_memory: Option<u64>,
    prev_gc_used_bytes: Option<i64>,
}

impl RecorderHandles {
    fn active_count(&self) -> usize {
        [
            self.main_thread,
            self.draw_calls,
            self.setpass_calls,
            self.triangles,
            self.batches,
            self.shadow_casters,
            self.visible_skinned_meshes,
            self.gc_used_memory,
        ]
        .iter()
        .filter(|h| h.is_some())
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

unsafe fn find_category_id(module_base: usize, target_name: &str, fallback: u16) -> u16 {
    unsafe {
        let get_desc: FnGetCategoryDescInjected = core::mem::transmute(
            (module_base + rvas::PROFILER_UNSAFE_GET_CATEGORY_DESC_INJECTED.method.rva)
                as *const c_void,
        );
        for id in 0u16..64u16 {
            let mut desc = ProfilerCategoryDescription::default();
            get_desc(id, &mut desc, core::ptr::null());
            if !desc.name_utf8.is_null() && desc.name_utf8_len > 0 && desc.name_utf8_len < 128 {
                let bytes =
                    core::slice::from_raw_parts(desc.name_utf8, desc.name_utf8_len as usize);
                if let Ok(name) = core::str::from_utf8(bytes)
                    && name.eq_ignore_ascii_case(target_name)
                {
                    return desc.id;
                }
            }
        }
        fallback
    }
}

unsafe fn start_single_recorder(
    module_base: usize,
    lookup: HandleLookupFn,
    category_id: u16,
    stat_name: &str,
) -> Option<u64> {
    unsafe {
        let mut stat_handle: u64 = 0;
        match lookup {
            HandleLookupFn::Unmanaged(f) => {
                f(
                    &category_id,
                    stat_name.as_ptr(),
                    stat_name.len() as i32,
                    &mut stat_handle,
                );
            }
            HandleLookupFn::Managed(f) => {
                let managed_str = Il2CppString::new(stat_name).ok()?;
                f(&category_id, managed_str.as_ptr(), &mut stat_handle);
            }
        }
        if stat_handle == 0 || stat_handle == u64::MAX {
            return None;
        }

        let create: FnRecorderCreateInjected = core::mem::transmute(
            (module_base + rvas::PROFILER_RECORDER_CREATE_INJECTED.method.rva) as *const c_void,
        );
        let get_valid: FnRecorderGetValidInjected = core::mem::transmute(
            (module_base + rvas::PROFILER_RECORDER_GET_VALID_INJECTED.method.rva) as *const c_void,
        );

        let mut recorder_handle: u64 = 0;
        create(
            &stat_handle,
            1,
            PROFILER_RECORDER_OPT_DEFAULT_START,
            &mut recorder_handle,
            core::ptr::null(),
        );
        if recorder_handle == 0 || !get_valid(&mut recorder_handle, core::ptr::null()) {
            return None;
        }
        Some(recorder_handle)
    }
}

unsafe fn read_recorder(module_base: usize, slot: &mut Option<u64>) -> i64 {
    unsafe {
        let Some(mut handle) = *slot else {
            return 0;
        };
        let get_valid: FnRecorderGetValidInjected = core::mem::transmute(
            (module_base + rvas::PROFILER_RECORDER_GET_VALID_INJECTED.method.rva) as *const c_void,
        );
        if !get_valid(&mut handle, core::ptr::null()) {
            *slot = None;
            return 0;
        }
        let get_last: FnRecorderGetLastValueInjected = core::mem::transmute(
            (module_base + rvas::PROFILER_RECORDER_GET_LAST_VALUE_INJECTED.method.rva)
                as *const c_void,
        );
        get_last(&mut handle, core::ptr::null())
    }
}

unsafe fn release_recorder(module_base: usize, slot: &mut Option<u64>) {
    unsafe {
        if let Some(mut handle) = slot.take()
            && handle != 0
        {
            let control: FnRecorderControlInjected = core::mem::transmute(
                (module_base + rvas::PROFILER_RECORDER_CONTROL_INJECTED.method.rva)
                    as *const c_void,
            );
            control(&mut handle, PROFILER_CONTROL_RELEASE, core::ptr::null());
        }
    }
}

unsafe fn sample_gc_gen0_on_main_thread(module_base: usize) -> (u32, u64, u64) {
    unsafe {
        if module_base == 0 {
            return (0, 0, 0);
        }
        let gc_count: FnGcCollectionCount = core::mem::transmute(
            (module_base + rvas::SYSTEM_GC_COLLECTION_COUNT.method.rva) as *const c_void,
        );
        let cur = gc_count(0, core::ptr::null()).max(0);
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
}

/// Lazily initialize verified Release `Unity.Profiling.ProfilerRecorder` handles on the Unity main thread.
///
/// # Safety
/// Must only be called on the Unity main thread after `il2cpp_init`.
pub unsafe fn ensure_recorders_on_main_thread(module_base: usize) {
    unsafe {
        if module_base == 0 {
            return;
        }
        if RECORDERS_INIT_ATTEMPTED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        guard_ffi("profiler_recorders_init", (), || {
            let lookup = if let Some(ptr) = resolve_il2cpp_icall(
            module_base,
            b"Unity.Profiling.LowLevel.Unsafe.ProfilerRecorderHandle::GetByName__Unmanaged_Injected\0",
        ) {
            HandleLookupFn::Unmanaged(core::mem::transmute::<
                *const c_void,
                FnGetByNameUnmanagedInjected,
            >(ptr))
        } else if let Some(ptr) = resolve_il2cpp_icall(
            module_base,
            b"Unity.Profiling.LowLevel.Unsafe.ProfilerRecorderHandle::GetByName_Injected\0",
        ) {
            HandleLookupFn::Managed(core::mem::transmute::<
                *const c_void,
                FnGetByNameManagedInjected,
            >(ptr))
        } else {
            log::log_info(
                "profiler-recorders",
                "ProfilerRecorderHandle::GetByName icall unavailable; continuing without engine counters",
            );
            return;
        };

            let cat_internal = find_category_id(module_base, "Internal", CAT_FALLBACK_INTERNAL);
            let cat_render = find_category_id(module_base, "Render", CAT_FALLBACK_RENDER);
            let cat_memory = find_category_id(module_base, "Memory", CAT_FALLBACK_MEMORY);

            let handles = RecorderHandles {
                module_base,
                main_thread: start_single_recorder(
                    module_base,
                    lookup,
                    cat_internal,
                    "Main Thread",
                ),
                draw_calls: start_single_recorder(
                    module_base,
                    lookup,
                    cat_render,
                    "Draw Calls Count",
                ),
                setpass_calls: start_single_recorder(
                    module_base,
                    lookup,
                    cat_render,
                    "SetPass Calls Count",
                ),
                triangles: start_single_recorder(
                    module_base,
                    lookup,
                    cat_render,
                    "Triangles Count",
                ),
                batches: start_single_recorder(module_base, lookup, cat_render, "Batches Count"),
                shadow_casters: start_single_recorder(
                    module_base,
                    lookup,
                    cat_render,
                    "Shadow Casters Count",
                ),
                visible_skinned_meshes: start_single_recorder(
                    module_base,
                    lookup,
                    cat_render,
                    "Visible Skinned Meshes Count",
                ),
                gc_used_memory: start_single_recorder(
                    module_base,
                    lookup,
                    cat_memory,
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
}

/// Sample all active Release `ProfilerRecorder` handles + `System.GC::CollectionCount(0)` on the Unity main thread.
///
/// # Safety
/// Must only be called on the Unity main thread after `il2cpp_init`.
pub unsafe fn sample_recorders_on_main_thread(module_base: usize) -> EngineTelemetry {
    unsafe {
        guard_ffi(
            "profiler_recorders_sample",
            EngineTelemetry::default(),
            || {
                let (gc_gen0_delta, gc_gen0_total, gc_gen0_spikes) =
                    sample_gc_gen0_on_main_thread(module_base);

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
                let base = handles.module_base;
                let main_ns = read_recorder(base, &mut handles.main_thread);
                let draw_calls = read_recorder(base, &mut handles.draw_calls);
                let setpass_calls = read_recorder(base, &mut handles.setpass_calls);
                let triangles = read_recorder(base, &mut handles.triangles);
                let batches = read_recorder(base, &mut handles.batches);
                let shadow_casters = read_recorder(base, &mut handles.shadow_casters);
                let visible_skinned_meshes =
                    read_recorder(base, &mut handles.visible_skinned_meshes);
                let gc_used = read_recorder(base, &mut handles.gc_used_memory).max(0);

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
}

/// Release all open `ProfilerRecorder` handles.
///
/// # Safety
/// Must only be called while `GameAssembly.dll` is loaded and Unity runtime is alive.
pub unsafe fn dispose_recorders() {
    unsafe {
        guard_ffi("profiler_recorders_dispose", (), || {
            let mut store = recorders_store().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut handles) = store.take() {
                let base = handles.module_base;
                release_recorder(base, &mut handles.main_thread);
                release_recorder(base, &mut handles.draw_calls);
                release_recorder(base, &mut handles.setpass_calls);
                release_recorder(base, &mut handles.triangles);
                release_recorder(base, &mut handles.batches);
                release_recorder(base, &mut handles.shadow_casters);
                release_recorder(base, &mut handles.visible_skinned_meshes);
                release_recorder(base, &mut handles.gc_used_memory);
            }
        });
    }
}
