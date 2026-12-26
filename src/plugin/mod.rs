//! Standalone `fots-abi` plugin (`Mods/profiler.dll`) loaded by `fots-loader`.
//!
//! Registers ONE clean top-level `"Profiler"` tab with 3 sub-tabs (`Overview`, `Optimizer`,
//! `Hotspots`), wires `on_scene_loaded` / `on_active_scene_changed` for Auto Smart Shadows +
//! Auto Offscreen Skinning, and keeps `suppress_client_ai` shared-flag wiring for `multiplayer.dll`.

mod host_ui;
mod tabs;
#[cfg(test)]
mod tests;

use crate::optimizations;
use crate::rendering;
use crate::stats;
use core::ffi::{c_char, c_void};
use core::mem::size_of;
use fots_modloader_abi::{
    FOTS_ABI_VERSION, HostApi, LOG_ERROR, LOG_INFO, PLUGIN_FLAG_RUNTIME_INIT, PluginCallbacks,
    PluginInfo, UiApi,
};
use fots_modloader_il2cpp::Il2CppApi;
use fots_modloader_sdk::HostLog;
use fots_modloader_sdk::safety::guard_ffi;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::HMODULE;

const PLUGIN_NAME_NUL: &[u8] = b"profiler\0";
const PLUGIN_VERSION_NUL: &[u8] = b"0.3.0\0";
const SUPPRESS_CLIENT_AI_KEY_NUL: &[u8] = b"suppress_client_ai\0";
const TAB_PROFILER_NUL: &[u8] = b"Profiler\0";
static HOST_LOG: HostLog = HostLog::new("profiler");

static PLUGIN_INFO: PluginInfo = PluginInfo {
    abi_version: FOTS_ABI_VERSION,
    flags: PLUGIN_FLAG_RUNTIME_INIT,
    // Load after gameplay mods (multiplayer=10, spawner=20) so gameplay hooks
    // take priority on any shared RVAs (e.g. Proto.Character::LateUpdate).
    load_order: 50,
    name: PLUGIN_NAME_NUL.as_ptr() as *const c_char,
    version: PLUGIN_VERSION_NUL.as_ptr() as *const c_char,
};

struct SyncHostApi(HostApi);
unsafe impl Send for SyncHostApi {}
unsafe impl Sync for SyncHostApi {}

static HOST_API: OnceLock<SyncHostApi> = OnceLock::new();
static PLUGIN_INITIALIZED: AtomicBool = AtomicBool::new(false);
static PLUGIN_CLEANED_UP: AtomicBool = AtomicBool::new(false);
static SUPPRESS_CLIENT_AI_ACTIVE: AtomicBool = AtomicBool::new(false);

static HOST_GPU_MS_FN: AtomicUsize = AtomicUsize::new(0);
static HOST_PRESENT_MS_FN: AtomicUsize = AtomicUsize::new(0);

type FnHostTimingMs = unsafe extern "C" fn() -> f32;

#[inline]
fn host_api() -> Option<&'static HostApi> {
    HOST_API.get().map(|h| &h.0)
}

fn host_log(level: u32, msg: &str) {
    HOST_LOG.log_with_tag(level, "profiler", msg);
}

fn plugin_suppress_client_ai() -> bool {
    SUPPRESS_CLIENT_AI_ACTIVE.load(Ordering::Relaxed)
}

fn sync_shared_client_ai_flag() {
    if let Some(host) = host_api() {
        let raw =
            unsafe { (host.get_shared_flag)(SUPPRESS_CLIENT_AI_KEY_NUL.as_ptr() as *const c_char) };
        SUPPRESS_CLIENT_AI_ACTIVE.store(raw != 0, Ordering::Relaxed);
    }
}

fn sample_cached_host_timings() {
    let gpu_addr = HOST_GPU_MS_FN.load(Ordering::Acquire);
    if gpu_addr != 0 {
        let f: FnHostTimingMs = unsafe { core::mem::transmute(gpu_addr) };
        let ms = unsafe { f() };
        if ms > 0.0 {
            stats::set_gpu_dx11_ms(ms as f64);
        }
    }
    let present_addr = HOST_PRESENT_MS_FN.load(Ordering::Acquire);
    if present_addr != 0 {
        let f: FnHostTimingMs = unsafe { core::mem::transmute(present_addr) };
        let ms = unsafe { f() };
        if ms > 0.0 {
            stats::set_present_frame_ms(ms as f64);
        }
    }
}

pub(super) fn sync_host_frame_timings(api: &UiApi) -> (f32, f32) {
    HOST_GPU_MS_FN.store(api.gpu_frame_ms as usize, Ordering::Release);
    HOST_PRESENT_MS_FN.store(api.present_frame_ms as usize, Ordering::Release);

    let gpu_ms = unsafe { (api.gpu_frame_ms)() };
    if gpu_ms > 0.0 {
        stats::set_gpu_dx11_ms(gpu_ms as f64);
    }
    let present_ms = unsafe { (api.present_frame_ms)() };
    if present_ms > 0.0 {
        stats::set_present_frame_ms(present_ms as f64);
    }
    (gpu_ms, present_ms)
}

fn plugin_cleanup() {
    if !PLUGIN_INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    if PLUGIN_CLEANED_UP
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    host_log(
        LOG_INFO,
        "cleaning up profiler plugin (disposing ProfilerRecorder handles and host hooks)",
    );
    crate::shutdown_runtime();
    HOST_GPU_MS_FN.store(0, Ordering::Release);
    HOST_PRESENT_MS_FN.store(0, Ordering::Release);
    SUPPRESS_CLIENT_AI_ACTIVE.store(false, Ordering::Release);
    PLUGIN_INITIALIZED.store(false, Ordering::Release);
    HOST_LOG.detach();
}

// --- Plugin Lifecycle Callbacks ---

unsafe extern "C" fn plugin_on_scene_loaded(
    _scene_handle: i32,
    mode: i32,
    _user_data: *mut c_void,
) {
    guard_ffi("profiler_plugin_on_scene_loaded", (), || {
        // LoadSceneMode.Single == 0 (full scene switch), Additive == 1 (SECTR chunk).
        rendering::notify_scene_changed(mode == 0);
    });
}

unsafe extern "C" fn plugin_on_active_scene_changed(
    _prev_scene: i32,
    _next_scene: i32,
    _user_data: *mut c_void,
) {
    guard_ffi("profiler_plugin_on_active_scene_changed", (), || {
        rendering::notify_scene_changed(true);
    });
}

unsafe extern "C" fn plugin_on_update(
    _game_manager: *mut c_void,
    _dt_secs: f32,
    _user_data: *mut c_void,
) {
    guard_ffi("profiler_plugin_on_update", (), || {
        sync_shared_client_ai_flag();
        sample_cached_host_timings();
        crate::on_main_thread_tick();
    });
}

unsafe extern "C" fn plugin_on_application_quit(_user_data: *mut c_void) {
    guard_ffi("profiler_plugin_on_application_quit", (), || {
        plugin_cleanup();
    });
}

// --- Exported fots-abi Entrypoints ---

/// Return static ABI metadata for `fots-loader`.
///
/// # Safety
/// Returns a pointer to a static immutable `PluginInfo` valid for the lifetime of the DLL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fots_plugin_info() -> *const PluginInfo {
    &PLUGIN_INFO as *const PluginInfo
}

/// Initialize the profiler plugin against `fots-loader`'s [`HostApi`].
///
/// # Safety
/// `host` must be null or point to a valid [`HostApi`] matching [`FOTS_ABI_VERSION`]
/// whose function pointers remain valid until [`fots_plugin_shutdown`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fots_plugin_init(host: *const HostApi) -> i32 {
    unsafe {
        guard_ffi("fots_plugin_init", -1, || {
            if host.is_null() {
                return -1;
            }
            let host_val = *host;
            if host_val.abi_version != FOTS_ABI_VERSION {
                return -2;
            }
            if (host_val.struct_size as usize) < size_of::<HostApi>() {
                return -3;
            }

            let _ = HOST_API.set(SyncHostApi(host_val));
            HOST_LOG.attach(host_val.log);

            if PLUGIN_INITIALIZED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return 0;
            }
            PLUGIN_CLEANED_UP.store(false, Ordering::Release);

            let ga_base = (host_val.game_assembly_base)();
            if ga_base == 0 {
                host_log(
                    LOG_ERROR,
                    "GameAssembly.dll base is zero during fots_plugin_init",
                );
                PLUGIN_INITIALIZED.store(false, Ordering::Release);
                return -4;
            }

            if let Err(e) = Il2CppApi::init_global(ga_base as HMODULE) {
                host_log(LOG_ERROR, &format!("Il2CppApi::init_global failed: {e}"));
                PLUGIN_INITIALIZED.store(false, Ordering::Release);
                return -5;
            }

            optimizations::set_client_ai_suppress_hook(plugin_suppress_client_ai);
            sync_shared_client_ai_flag();

            let (opt_count, probe_count) =
                match crate::init_with_host_hooks(ga_base, host_val.hooks) {
                    Ok(counts) => counts,
                    Err(e) => {
                        host_log(LOG_ERROR, &format!("failed to install host hooks: {e}"));
                        PLUGIN_INITIALIZED.store(false, Ordering::Release);
                        return -6;
                    }
                };

            let tab_id = (host_val.register_ui_tab)(
                TAB_PROFILER_NUL.as_ptr() as *const c_char,
                tabs::tab_draw_profiler,
                core::ptr::null_mut(),
            );
            if tab_id == 0 {
                host_log(LOG_ERROR, "register_ui_tab(Profiler) returned 0");
            }

            let callbacks = PluginCallbacks {
                on_scene_loaded: Some(plugin_on_scene_loaded),
                on_active_scene_changed: Some(plugin_on_active_scene_changed),
                on_update: Some(plugin_on_update),
                on_application_quit: Some(plugin_on_application_quit),
                ..PluginCallbacks::default()
            };
            let cb_id = (host_val.register_callbacks)(&callbacks);
            if cb_id == 0 {
                host_log(LOG_ERROR, "register_callbacks returned 0");
                crate::shutdown_runtime();
                PLUGIN_INITIALIZED.store(false, Ordering::Release);
                return -7;
            }

            host_log(
                LOG_INFO,
                &format!(
                    "profiler v0.3.0 initialized via HostApi at GameAssembly 0x{ga_base:X} (opt_hooks={opt_count}, probe_hooks={probe_count}, tabs=1)"
                ),
            );
            0
        })
    }
}

/// Shut down the profiler plugin cleanly.
///
/// # Safety
/// Must be called from a normal thread after [`fots_plugin_init`] has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fots_plugin_shutdown() {
    guard_ffi("fots_plugin_shutdown", (), || {
        plugin_cleanup();
    });
}
