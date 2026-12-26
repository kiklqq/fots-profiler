//! Toggleable QPC method probes with zero-cost fast-path when disabled, MP client AI
//! suppression detours (`suppress_client_ai`), ReflectionProbe refresh throttling, Release
//! `Unity.Profiling.ProfilerRecorder` telemetry, and `System.GC::CollectionCount(0)` tracking.

mod recorders;

pub use recorders::{
    dispose_recorders, ensure_recorders_on_main_thread, sample_recorders_on_main_thread,
};

use crate::ActiveHook;
use crate::optimizations::{config, should_suppress_client_ai_now};
use crate::rvas;
use crate::stats::{ProbeId, record_probe};
use core::ffi::c_void;
use fots_modloader_abi::HookApi;
use fots_modloader_il2cpp::{Il2CppObject, MethodInfo};
use fots_modloader_sdk::log;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// Minimum interval (ms) between `ReflectionProbeUpdater::Refresh` executions when throttled.
pub const REFLECTION_PROBE_THROTTLE_MS: f64 = 2000.0;

// --- High-Resolution QPC Timing ---

static QPC_FREQ: OnceLock<f64> = OnceLock::new();
static PROBES_MODULE_BASE: AtomicUsize = AtomicUsize::new(0);
static LAST_REFLECTION_REFRESH_QPC: AtomicI64 = AtomicI64::new(0);

#[inline]
fn qpc_freq() -> f64 {
    *QPC_FREQ.get_or_init(|| {
        let mut freq: i64 = 1;
        unsafe {
            QueryPerformanceFrequency(&mut freq);
        }
        (freq.max(1)) as f64
    })
}

/// Current `QueryPerformanceCounter` tick count.
#[inline]
pub fn qpc_now() -> i64 {
    let mut counter: i64 = 0;
    unsafe {
        QueryPerformanceCounter(&mut counter);
    }
    counter
}

/// Current monotonic timestamp in seconds.
#[inline]
pub fn qpc_now_sec() -> f64 {
    (qpc_now() as f64) / qpc_freq()
}

/// Convert a QPC tick delta to nanoseconds.
#[inline]
pub fn qpc_delta_to_ns(delta: i64) -> u64 {
    if delta <= 0 {
        return 0;
    }
    ((delta as f64) * 1_000_000_000.0 / qpc_freq()) as u64
}

/// Convert a QPC tick delta to milliseconds.
#[inline]
pub fn qpc_delta_to_ms(delta: i64) -> f64 {
    if delta <= 0 {
        return 0.0;
    }
    (delta as f64) * 1_000.0 / qpc_freq()
}

/// Reset the ReflectionProbe throttle cooldown so a freshly loaded scene gets its initial bake.
pub fn reset_reflection_probe_throttle() {
    LAST_REFLECTION_REFRESH_QPC.store(0, Ordering::Release);
}

/// Pure helper deciding whether a `ReflectionProbeUpdater::Refresh` call is allowed under throttling.
#[inline]
pub fn should_allow_throttled_refresh(
    throttle_enabled: bool,
    last_refresh_ms: Option<f64>,
    now_ms: f64,
    min_interval_ms: f64,
) -> bool {
    if !throttle_enabled {
        return true;
    }
    match last_refresh_ms {
        None => true,
        Some(prev) => now_ms < prev || (now_ms - prev) >= min_interval_ms,
    }
}

// --- Focused QPC Method Probe & MP Client-AI Suppression Hooks ---

type FnMonoSimple = unsafe extern "C-unwind" fn(this: *mut Il2CppObject, method: *const MethodInfo);
type FnBehaviorTick = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    behavior_tree: *mut Il2CppObject,
    method: *const MethodInfo,
);
type FnHdrpRender = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    render_context: isize,
    cameras: *mut Il2CppObject,
    method: *const MethodInfo,
);
type FnRenderShadows = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    render_graph: *mut Il2CppObject,
    global_cb: *mut c_void,
    hd_camera: *mut Il2CppObject,
    cull_results: *const c_void,
    result: *mut c_void,
    method: *const MethodInfo,
);
type FnReflectionProbeRefresh = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    with_simple_culling: bool,
    force: bool,
    method: *const MethodInfo,
);
type FnUnloadUnusedAssets =
    unsafe extern "C-unwind" fn(method: *const MethodInfo) -> *mut Il2CppObject;
type FnGroveBrainTick = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    master: *mut Il2CppObject,
    mask: i32,
    force: bool,
    method: *const MethodInfo,
);
type FnGenerateDecals = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    splat_type: i32,
    method: *const MethodInfo,
);

static PROBE_HOOKS: OnceLock<Mutex<Vec<ActiveHook>>> = OnceLock::new();

macro_rules! define_simple_probe {
    ($orig:ident, $detour:ident, $probe_id:expr) => {
        static $orig: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "C-unwind" fn $detour(this: *mut Il2CppObject, method: *const MethodInfo) {
            let orig_addr = $orig.load(Ordering::Acquire);
            if orig_addr == 0 {
                return;
            }
            let orig: FnMonoSimple = unsafe { core::mem::transmute(orig_addr) };
            if !config().probes_enabled.load(Ordering::Relaxed) {
                unsafe { orig(this, method) };
                return;
            }
            let t0 = qpc_now();
            unsafe { orig(this, method) };
            record_probe($probe_id, qpc_delta_to_ns(qpc_now() - t0));
        }
    };
}

define_simple_probe!(
    ORIG_SECTR_ON_PRE_CULL,
    detour_sectr_on_pre_cull,
    ProbeId::SectrCullingCameraOnPreCull
);
define_simple_probe!(
    ORIG_GM_REFRESH_SCENES,
    detour_gm_refresh_scenes,
    ProbeId::GameManagerRefreshScenes
);
define_simple_probe!(
    ORIG_FPS_CUSTOM_LIGHT_UPDATE,
    detour_fps_custom_light_update,
    ProbeId::FpsCustomLightUpdate
);
define_simple_probe!(
    ORIG_PM_AUTOSAVE,
    detour_pm_autosave,
    ProbeId::PlayerManagerAutosave
);

static ORIG_BEHAVIOR_UPDATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_BEHAVIOR_TICK: AtomicUsize = AtomicUsize::new(0);
static ORIG_HDRP_RENDER: AtomicUsize = AtomicUsize::new(0);
static ORIG_RENDER_SHADOWS: AtomicUsize = AtomicUsize::new(0);
static ORIG_REFLECTION_PROBE_REFRESH: AtomicUsize = AtomicUsize::new(0);
static ORIG_UNLOAD_UNUSED_ASSETS: AtomicUsize = AtomicUsize::new(0);
static ORIG_GROVE_BRAIN_TICK: AtomicUsize = AtomicUsize::new(0);
static ORIG_GENERATE_DECALS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C-unwind" fn detour_behavior_update(
    this: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        if should_suppress_client_ai_now() {
            return;
        }
        let orig_addr = ORIG_BEHAVIOR_UPDATE.load(Ordering::Acquire);
        if orig_addr != 0 {
            let orig: FnMonoSimple = core::mem::transmute(orig_addr);
            orig(this, method);
        }
    }
}

unsafe extern "C-unwind" fn detour_behavior_tick(
    this: *mut Il2CppObject,
    behavior_tree: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        if should_suppress_client_ai_now() {
            return;
        }
        let orig_addr = ORIG_BEHAVIOR_TICK.load(Ordering::Acquire);
        if orig_addr != 0 {
            let orig: FnBehaviorTick = core::mem::transmute(orig_addr);
            orig(this, behavior_tree, method);
        }
    }
}

unsafe extern "C-unwind" fn detour_hdrp_render(
    this: *mut Il2CppObject,
    render_context: isize,
    cameras: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        let orig_addr = ORIG_HDRP_RENDER.load(Ordering::Acquire);
        if orig_addr == 0 {
            return;
        }
        let orig: FnHdrpRender = core::mem::transmute(orig_addr);
        if !config().probes_enabled.load(Ordering::Relaxed) {
            orig(this, render_context, cameras, method);
            return;
        }
        let t0 = qpc_now();
        orig(this, render_context, cameras, method);
        record_probe(
            ProbeId::HdRenderPipelineRender,
            qpc_delta_to_ns(qpc_now() - t0),
        );
    }
}

unsafe extern "C-unwind" fn detour_render_shadows(
    this: *mut Il2CppObject,
    render_graph: *mut Il2CppObject,
    global_cb: *mut c_void,
    hd_camera: *mut Il2CppObject,
    cull_results: *const c_void,
    result: *mut c_void,
    method: *const MethodInfo,
) {
    unsafe {
        let orig_addr = ORIG_RENDER_SHADOWS.load(Ordering::Acquire);
        if orig_addr == 0 {
            return;
        }
        let orig: FnRenderShadows = core::mem::transmute(orig_addr);
        if !config().probes_enabled.load(Ordering::Relaxed) {
            orig(
                this,
                render_graph,
                global_cb,
                hd_camera,
                cull_results,
                result,
                method,
            );
            return;
        }
        let t0 = qpc_now();
        orig(
            this,
            render_graph,
            global_cb,
            hd_camera,
            cull_results,
            result,
            method,
        );
        record_probe(
            ProbeId::HdShadowManagerRenderShadows,
            qpc_delta_to_ns(qpc_now() - t0),
        );
    }
}

unsafe extern "C-unwind" fn detour_reflection_probe_refresh(
    this: *mut Il2CppObject,
    with_simple_culling: bool,
    force: bool,
    method: *const MethodInfo,
) {
    unsafe {
        let cfg = config();
        if cfg.throttle_reflection_probes.load(Ordering::Relaxed) {
            let now_qpc = qpc_now();
            let last_qpc = LAST_REFLECTION_REFRESH_QPC.load(Ordering::Acquire);
            let now_ms = qpc_delta_to_ms(now_qpc);
            let last_ms = (last_qpc != 0).then(|| qpc_delta_to_ms(last_qpc));
            if !should_allow_throttled_refresh(true, last_ms, now_ms, REFLECTION_PROBE_THROTTLE_MS)
            {
                return;
            }
            LAST_REFLECTION_REFRESH_QPC.store(now_qpc, Ordering::Release);
        }

        let orig_addr = ORIG_REFLECTION_PROBE_REFRESH.load(Ordering::Acquire);
        if orig_addr == 0 {
            return;
        }
        let orig: FnReflectionProbeRefresh = core::mem::transmute(orig_addr);
        if !cfg.probes_enabled.load(Ordering::Relaxed) {
            orig(this, with_simple_culling, force, method);
            return;
        }
        let t0 = qpc_now();
        orig(this, with_simple_culling, force, method);
        record_probe(
            ProbeId::ReflectionProbeUpdaterRefresh,
            qpc_delta_to_ns(qpc_now() - t0),
        );
    }
}

unsafe extern "C-unwind" fn detour_unload_unused_assets(
    method: *const MethodInfo,
) -> *mut Il2CppObject {
    unsafe {
        let orig_addr = ORIG_UNLOAD_UNUSED_ASSETS.load(Ordering::Acquire);
        if orig_addr == 0 {
            return core::ptr::null_mut();
        }
        let orig: FnUnloadUnusedAssets = core::mem::transmute(orig_addr);
        if !config().probes_enabled.load(Ordering::Relaxed) {
            return orig(method);
        }
        let t0 = qpc_now();
        let ret = orig(method);
        record_probe(
            ProbeId::ResourcesUnloadUnusedAssets,
            qpc_delta_to_ns(qpc_now() - t0),
        );
        ret
    }
}

unsafe extern "C-unwind" fn detour_grove_brain_tick(
    this: *mut Il2CppObject,
    master: *mut Il2CppObject,
    mask: i32,
    force: bool,
    method: *const MethodInfo,
) {
    unsafe {
        if should_suppress_client_ai_now() {
            return;
        }
        let orig_addr = ORIG_GROVE_BRAIN_TICK.load(Ordering::Acquire);
        if orig_addr == 0 {
            return;
        }
        let orig: FnGroveBrainTick = core::mem::transmute(orig_addr);
        if !config().probes_enabled.load(Ordering::Relaxed) {
            orig(this, master, mask, force, method);
            return;
        }
        let t0 = qpc_now();
        orig(this, master, mask, force, method);
        record_probe(ProbeId::GroveBrainTick, qpc_delta_to_ns(qpc_now() - t0));
    }
}

unsafe extern "C-unwind" fn detour_generate_decals(
    this: *mut Il2CppObject,
    splat_type: i32,
    method: *const MethodInfo,
) {
    unsafe {
        let orig_addr = ORIG_GENERATE_DECALS.load(Ordering::Acquire);
        if orig_addr == 0 {
            return;
        }
        let orig: FnGenerateDecals = core::mem::transmute(orig_addr);
        if !config().probes_enabled.load(Ordering::Relaxed) {
            orig(this, splat_type, method);
            return;
        }
        let t0 = qpc_now();
        orig(this, splat_type, method);
        record_probe(
            ProbeId::CharacterModelGenerateDecals,
            qpc_delta_to_ns(qpc_now() - t0),
        );
    }
}

/// Install all focused QPC probe and MP client-AI suppression detours on `GameAssembly.dll`
/// using local `minhook`.
///
/// # Safety
/// `module_base` must be the loaded base address of verified `GameAssembly.dll`.
pub unsafe fn install_hooks(module_base: usize) -> Result<usize, String> {
    unsafe { install_hooks_with_host(module_base, None) }
}

/// Install all focused QPC probe and MP client-AI suppression detours on `GameAssembly.dll`,
/// routing through `host_hooks` when running as a `fots-loader` plugin.
///
/// # Safety
/// `module_base` must be the loaded base address of verified `GameAssembly.dll`.
pub unsafe fn install_hooks_with_host(
    module_base: usize,
    host_hooks: Option<HookApi>,
) -> Result<usize, String> {
    unsafe {
        if module_base == 0 {
            return Err("module_base is zero".to_string());
        }
        PROBES_MODULE_BASE.store(module_base, Ordering::Release);
        let store = PROBE_HOOKS.get_or_init(|| Mutex::new(Vec::new()));
        let mut guard = store.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.is_empty() {
            return Ok(guard.len());
        }

        let entries: &[(rvas::VerifiedRva, *mut c_void, &AtomicUsize)] = &[
            (
                rvas::BEHAVIOR_MANAGER_UPDATE,
                detour_behavior_update as *mut c_void,
                &ORIG_BEHAVIOR_UPDATE,
            ),
            (
                rvas::BEHAVIOR_MANAGER_TICK,
                detour_behavior_tick as *mut c_void,
                &ORIG_BEHAVIOR_TICK,
            ),
            // Intentionally do NOT hook `Proto.Character::LateUpdate` (`0x73AF80`): reserved for
            // gameplay mods such as `multiplayer.dll` so MinHook never collides on `0x73AF80`.
            (
                rvas::HD_RENDER_PIPELINE_RENDER,
                detour_hdrp_render as *mut c_void,
                &ORIG_HDRP_RENDER,
            ),
            (
                rvas::HD_SHADOW_MANAGER_RENDER_SHADOWS,
                detour_render_shadows as *mut c_void,
                &ORIG_RENDER_SHADOWS,
            ),
            (
                rvas::REFLECTION_PROBE_UPDATER_REFRESH,
                detour_reflection_probe_refresh as *mut c_void,
                &ORIG_REFLECTION_PROBE_REFRESH,
            ),
            (
                rvas::SECTR_CULLING_CAMERA_ON_PRE_CULL,
                detour_sectr_on_pre_cull as *mut c_void,
                &ORIG_SECTR_ON_PRE_CULL,
            ),
            (
                rvas::RESOURCES_UNLOAD_UNUSED_ASSETS,
                detour_unload_unused_assets as *mut c_void,
                &ORIG_UNLOAD_UNUSED_ASSETS,
            ),
            (
                rvas::GAME_MANAGER_REFRESH_SCENES,
                detour_gm_refresh_scenes as *mut c_void,
                &ORIG_GM_REFRESH_SCENES,
            ),
            (
                rvas::GROVE_BRAIN_TICK,
                detour_grove_brain_tick as *mut c_void,
                &ORIG_GROVE_BRAIN_TICK,
            ),
            (
                rvas::CHARACTER_MODEL_GENERATE_DECALS,
                detour_generate_decals as *mut c_void,
                &ORIG_GENERATE_DECALS,
            ),
            (
                rvas::FPS_CUSTOM_LIGHT_UPDATE,
                detour_fps_custom_light_update as *mut c_void,
                &ORIG_FPS_CUSTOM_LIGHT_UPDATE,
            ),
            (
                rvas::PLAYER_MANAGER_AUTOSAVE,
                detour_pm_autosave as *mut c_void,
                &ORIG_PM_AUTOSAVE,
            ),
        ];

        let mut installed = Vec::with_capacity(entries.len());
        let mut skipped: usize = 0;
        for &(entry, detour, orig_slot) in entries {
            match ActiveHook::install_rva(module_base, entry, detour, orig_slot, host_hooks) {
                Ok(hook) => installed.push(hook),
                Err(err) => {
                    skipped += 1;
                    orig_slot.store(0, Ordering::Release);
                    log::log_warn(
                        "profiler-probes",
                        format!(
                            "skipping probe {} (RVA 0x{:X}, likely claimed by higher-priority mod): {err}",
                            entry.name, entry.method.rva
                        ),
                    );
                }
            }
        }

        let count = installed.len();
        guard.extend(installed);
        if skipped > 0 {
            log::log_info(
                "profiler-probes",
                format!(
                    "installed {count} focused QPC probe / MP-AI hooks (skipped {skipped} unavailable/claimed)"
                ),
            );
        } else {
            log::log_info(
                "profiler-probes",
                format!("installed {count} focused QPC probe / MP-AI hooks"),
            );
        }
        Ok(count)
    }
}

/// Remove all installed probe hooks cleanly.
pub fn remove_hooks() {
    if let Some(store) = PROBE_HOOKS.get() {
        let mut guard = store.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
    }
    PROBES_MODULE_BASE.store(0, Ordering::Release);
    LAST_REFLECTION_REFRESH_QPC.store(0, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    fn reflection_probe_throttle_allows_initial_and_respects_cooldown() {
        assert!(should_allow_throttled_refresh(
            false,
            Some(1000.0),
            1005.0,
            2000.0
        ));
        assert!(should_allow_throttled_refresh(true, None, 1000.0, 2000.0));
        assert!(!should_allow_throttled_refresh(
            true,
            Some(1000.0),
            1500.0,
            2000.0
        ));
        assert!(!should_allow_throttled_refresh(
            true,
            Some(1000.0),
            2999.9,
            2000.0
        ));
        assert!(should_allow_throttled_refresh(
            true,
            Some(1000.0),
            3000.0,
            2000.0
        ));
    }

    #[test]
    fn already_claimed_probe_rva_is_skipped_without_failing_install() {
        static NEXT_HANDLE: AtomicU64 = AtomicU64::new(0);
        static ENABLED: AtomicU64 = AtomicU64::new(0);
        static REMOVED: AtomicU64 = AtomicU64::new(0);

        unsafe extern "C" fn mock_create_raw(
            _target: *mut c_void,
            _detour: *mut c_void,
            _out_orig: *mut *mut c_void,
        ) -> u64 {
            0
        }
        unsafe extern "C" fn mock_create_rva(
            rva: usize,
            icf_shared: u8,
            _detour: *mut c_void,
            out_orig: *mut *mut c_void,
        ) -> u64 {
            unsafe {
                // `profiler.dll` must never attempt to hook `Proto.Character::LateUpdate` (0x73AF80).
                assert_ne!(
                    rva,
                    rvas::CHARACTER_LATE_UPDATE.method.rva,
                    "profiler must not claim Proto.Character::LateUpdate (0x73AF80)"
                );
                // Simulate another probe RVA already claimed by a higher-priority mod.
                if icf_shared != 0 || rva == 0 || rva == rvas::FPS_CUSTOM_LIGHT_UPDATE.method.rva {
                    return 0;
                }
                if !out_orig.is_null() {
                    *out_orig = (0x2000_0000usize + rva) as *mut c_void;
                }
                NEXT_HANDLE.fetch_add(1, Ordering::Relaxed) + 1
            }
        }
        unsafe extern "C" fn mock_enable(handle: u64) -> i32 {
            if handle != 0 {
                ENABLED.fetch_add(1, Ordering::Relaxed);
                1
            } else {
                0
            }
        }
        unsafe extern "C" fn mock_disable(_handle: u64) -> i32 {
            1
        }
        unsafe extern "C" fn mock_remove(handle: u64) -> i32 {
            if handle != 0 {
                REMOVED.fetch_add(1, Ordering::Relaxed);
                1
            } else {
                0
            }
        }

        let api = HookApi {
            create_raw: mock_create_raw,
            create_rva: mock_create_rva,
            enable: mock_enable,
            disable: mock_disable,
            remove: mock_remove,
        };

        remove_hooks();
        ORIG_FPS_CUSTOM_LIGHT_UPDATE.store(0xDEAD_BEEF, Ordering::Release);

        let installed = unsafe { install_hooks_with_host(0x1_8000_0000, Some(api)) }
            .expect("claimed probe RVA should be skipped instead of failing install");
        assert_eq!(installed, 11);
        assert_eq!(ORIG_FPS_CUSTOM_LIGHT_UPDATE.load(Ordering::Acquire), 0);
        assert_eq!(
            ORIG_BEHAVIOR_UPDATE.load(Ordering::Acquire),
            0x2000_0000 + rvas::BEHAVIOR_MANAGER_UPDATE.method.rva
        );
        assert_eq!(ENABLED.load(Ordering::Relaxed), 11);

        remove_hooks();
        assert_eq!(REMOVED.load(Ordering::Relaxed), 11);
    }
}
