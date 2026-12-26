//! Pure-Rust live optimization debugger, safe runtime optimizations, QPC method probes,
//! Release `ProfilerRecorder` + `GC.CollectionCount(0)` telemetry, HDRP rendering/shadow
//! controls, and `HostApi::UiApi` profiler plugin for Flight of the Swallow.

pub mod gc_tuner;
pub mod optimizations;
pub mod plugin;
pub mod probes;
pub mod rendering;
pub mod rvas;
pub mod stats;

use core::ffi::c_void;
use fots_modloader_abi::HookApi;
use fots_modloader_il2cpp::Il2CppApi;
use fots_modloader_sdk::hooks::HookGuard;
use fots_modloader_sdk::log;
use fots_modloader_sdk::safety::guard_ffi;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

/// Unified hook handle supporting either local `fots_modloader_sdk::hooks::HookGuard` (rlib / tests)
/// or `fots-loader`'s central `fots_modloader_abi::HookApi` (standalone `Mods/profiler.dll` plugin).
pub(crate) enum ActiveHook {
    #[allow(dead_code)]
    Local(HookGuard),
    Host {
        api: HookApi,
        handle: u64,
    },
}

impl ActiveHook {
    /// Install and enable a `GameAssembly.dll` RVA hook via host `HookApi` (when present)
    /// or local `HookGuard` (when running outside `fots-loader`).
    ///
    /// # Safety
    /// `detour` must match the target method's exact C/IL2CPP calling convention and signature.
    pub unsafe fn install_rva(
        module_base: usize,
        entry: rvas::VerifiedRva,
        detour: *mut c_void,
        orig_slot: &AtomicUsize,
        host_hooks: Option<HookApi>,
    ) -> Result<Self, String> {
        unsafe {
            if !entry.hook_safe {
                return Err(format!("refusing unsafe hook target {}", entry.name));
            }
            if let Some(api) = host_hooks {
                let mut orig: *mut c_void = core::ptr::null_mut();
                let handle = (api.create_rva)(
                    entry.method.rva,
                    u8::from(entry.method.icf_shared),
                    detour,
                    &mut orig,
                );
                if handle == 0 {
                    return Err(format!("host HookApi::create_rva {} failed", entry.name));
                }
                orig_slot.store(orig as usize, Ordering::Release);
                if (api.enable)(handle) == 0 {
                    let _ = (api.remove)(handle);
                    orig_slot.store(0, Ordering::Release);
                    return Err(format!("host HookApi::enable {} failed", entry.name));
                }
                Ok(Self::Host { api, handle })
            } else {
                let mut guard = HookGuard::create_rva_at_base(module_base, entry.method, detour)
                    .map_err(|e| format!("create hook {} failed: {e}", entry.name))?;
                orig_slot.store(guard.original_ptr() as usize, Ordering::Release);
                guard
                    .enable()
                    .map_err(|e| format!("enable hook {} failed: {e}", entry.name))?;
                Ok(Self::Local(guard))
            }
        }
    }
}

impl Drop for ActiveHook {
    fn drop(&mut self) {
        if let Self::Host { api, handle } = self
            && *handle != 0
        {
            unsafe {
                let _ = (api.remove)(*handle);
            }
            *handle = 0;
        }
    }
}

static INITIALIZED: AtomicBool = AtomicBool::new(false);
static MODULE_BASE: AtomicUsize = AtomicUsize::new(0);
static LAST_TICK_QPC: AtomicI64 = AtomicI64::new(0);

/// Initialize optimization and probe hooks once `GameAssembly.dll` is loaded and SHA256-verified.
///
/// Uses `Il2CppApi::get()` when available, or accepts an explicit `module_base` via
/// [`init_on_game_assembly_base`]. Safe to invoke once from `fots-sdk` lifecycle callbacks.
pub fn init_on_game_assembly() -> Result<(), String> {
    let base = Il2CppApi::get().map(|a| a.module_base).ok_or_else(|| {
        "Il2CppApi::get() returned None; call after Il2CppApi::init_global".to_string()
    })?;
    init_on_game_assembly_base(base)
}

/// Initialize optimization and probe hooks against an explicit `GameAssembly.dll` base address
/// using local `minhook` (`rlib` / standalone mode).
pub fn init_on_game_assembly_base(module_base: usize) -> Result<(), String> {
    init_internal(module_base, None).map(|_| ())
}

/// Initialize optimization and probe hooks through `fots-loader`'s central [`HookApi`].
pub(crate) fn init_with_host_hooks(
    module_base: usize,
    host_hooks: HookApi,
) -> Result<(usize, usize), String> {
    init_internal(module_base, Some(host_hooks))
}

fn init_internal(
    module_base: usize,
    host_hooks: Option<HookApi>,
) -> Result<(usize, usize), String> {
    if module_base == 0 {
        return Err("GameAssembly.dll module_base is zero".to_string());
    }
    if INITIALIZED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Ok((0, 0));
    }
    MODULE_BASE.store(module_base, Ordering::Release);

    let opt_count = match unsafe { optimizations::install_hooks_with_host(module_base, host_hooks) }
    {
        Ok(c) => c,
        Err(e) => {
            INITIALIZED.store(false, Ordering::Release);
            return Err(e);
        }
    };

    let probe_count = match unsafe { probes::install_hooks_with_host(module_base, host_hooks) } {
        Ok(c) => c,
        Err(e) => {
            optimizations::remove_hooks();
            INITIALIZED.store(false, Ordering::Release);
            return Err(e);
        }
    };

    optimizations::maybe_start_asset_prefetch();

    log::log_info(
        "profiler",
        format!(
            "fots-profiler v0.3.0 initialized at base 0x{:X} (opt_hooks={opt_count}, probe_hooks={probe_count}, host_hooks={})",
            module_base,
            host_hooks.is_some()
        ),
    );
    Ok((opt_count, probe_count))
}

/// Per-frame Unity main-thread tick callback (wire directly into `fots-sdk`'s `on_update`
/// callback for `Proto.GameManager::Update` to avoid double-hooking `0x848930`).
///
/// Applies main-thread-only Unity settings (`backgroundLoadingPriority`, Smart Shadows,
/// Auto Offscreen Skinning, DLSS/HDRP commands), samples Release `ProfilerRecorder` telemetry +
/// `GC.CollectionCount(0)`, rolls 256-frame stats buffers, and publishes an immutable
/// [`stats::UiSnapshot`] for the DX11 render thread.
pub fn on_main_thread_tick() {
    guard_ffi("profiler_on_main_thread_tick", (), || {
        let now_qpc = probes::qpc_now();
        let now_sec = probes::qpc_now_sec();
        let prev_qpc = LAST_TICK_QPC.swap(now_qpc, Ordering::AcqRel);
        let frame_dt_ms = if prev_qpc != 0 {
            probes::qpc_delta_to_ms(now_qpc - prev_qpc)
        } else {
            0.0
        };

        let base = MODULE_BASE.load(Ordering::Acquire);
        let (engine, rendering_snap, gc_snap) = if base != 0 {
            unsafe {
                optimizations::sync_background_loading_priority_on_main_thread(base);
                optimizations::maybe_start_asset_prefetch();
                probes::ensure_recorders_on_main_thread(base);
                let eng = probes::sample_recorders_on_main_thread(base);
                let rend = rendering::process_on_main_thread(base, now_sec);
                let gc = gc_tuner::sync_from_config_on_main_thread(base, frame_dt_ms as f32);
                (eng, rend, gc)
            }
        } else {
            (
                stats::EngineTelemetry::default(),
                rendering::RenderingSnapshot::default(),
                None,
            )
        };

        if optimizations::config()
            .probes_enabled
            .load(Ordering::Relaxed)
            && frame_dt_ms > 0.0
        {
            let tick_ns = probes::qpc_delta_to_ns(probes::qpc_now() - now_qpc);
            stats::record_probe(stats::ProbeId::GameManagerUpdate, tick_ns);
        }

        let flags = optimizations::config().snapshot();
        stats::commit_frame(frame_dt_ms, now_sec, engine, flags, rendering_snap, gc_snap);
    });
}

/// Cleanly dispose `ProfilerRecorder` handles and remove optimization/probe hooks.
pub(crate) fn shutdown_runtime() {
    unsafe {
        probes::dispose_recorders();
    }
    probes::remove_hooks();
    optimizations::remove_hooks();
    gc_tuner::reset_runtime_state();
    INITIALIZED.store(false, Ordering::Release);
    MODULE_BASE.store(0, Ordering::Release);
    LAST_TICK_QPC.store(0, Ordering::Release);
}

/// Cleanly dispose `ProfilerRecorder` handles and remove all hooks.
pub fn shutdown() {
    shutdown_runtime();
}
