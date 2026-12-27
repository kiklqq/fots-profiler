//! Safe runtime optimizations, 1-click presets, atomic live-toggle configuration, and fast-load helpers.

pub mod detect_operables;
mod hooks;
pub mod persistence;
pub mod presets;
#[cfg(test)]
mod tests;

pub use detect_operables::{DETECT_OPERABLES_DEBOUNCE_MS, OperableDebounceTracker};
pub use hooks::{
    install_hooks, install_hooks_with_manager, maybe_start_asset_prefetch, remove_hooks,
    set_exe_dir, sync_background_loading_priority_on_main_thread,
};
pub use persistence::{
    PersistedGcMode, PersistedSettings, SAVE_DEBOUNCE_SEC, SETTINGS_FILE_NAME,
    apply_settings_to_config, flush_if_dirty, init_settings_path_and_load, load_config_from_path,
    poll_debounced_save, save_config_to_path, settings_from_config,
};
pub use presets::{OptPreset, PRESET_BALANCED, PRESET_PERFORMANCE, PRESET_QUALITY, PresetSpec};

#[cfg(test)]
use hooks::{
    ORIG_INTERNAL_LOG, ORIG_INTERNAL_LOG_EXCEPTION, UNITY_LOG_OPTION_NO_STACKTRACE,
    detour_internal_log, detour_internal_log_exception,
};

use crate::gc_tuner::{
    DEFAULT_GC_TIME_SLICE_MS, GcMode, MAX_GC_TIME_SLICE_MS, MIN_GC_TIME_SLICE_MS,
};
use crate::rendering::{DlssMode, FrameSettingKind, FrameSettingsState, MAX_LIGHT_FADE_DISTANCE_M};
use crate::stats::ActiveFlagsSnapshot;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, Ordering};

/// Atomic runtime configuration shared between the Unity main thread, hooked detours,
/// and the DX11 `egui` render thread.
pub struct OptConfig {
    /// Active 1-click preset (`Quality` | `Balanced` (Default) | `Performance` | `Custom`).
    pub active_preset: AtomicI32,
    /// Master toggle for QPC method probes (zero-cost fast-path when false).
    pub probes_enabled: AtomicBool,
    /// Automatically apply Smart Shadows (`OnEnable` + nearest-N dynamic) after scene load.
    pub smart_shadows_auto: AtomicBool,
    /// Number of nearest shadow-casting ship lights kept in `EveryFrame` (`0..=4`, Balanced default `1`).
    pub smart_shadows_nearest_n: AtomicI32,
    /// Disable `SECTR_CullingCamera.CullShadows (+0x121)` when Smart Shadows is active (default ON).
    pub sectr_cull_shadows_off: AtomicBool,
    /// Non-nearest ship light fade cap in meters stored as `f32::to_bits()` (`0.0` = vanilla, Balanced `35.0`).
    pub light_fade_distance_bits: AtomicU32,
    /// Debounce vanilla `Proto.Character::DetectOperables` `+0xB08` per-frame churn bug (default ON).
    pub fix_detect_operables: AtomicBool,
    /// Toggle `Proto.PlayerManager.optimizeNpcs (+0x53C)` (default OFF; ON in Performance preset).
    pub optimize_npcs: AtomicBool,
    /// Automatically disable offscreen skinning (`SkinnedMeshRenderer.updateWhenOffscreen = false`) after scene load.
    /// Hard invariant: MUST default to `false`.
    pub auto_offscreen_skinning: AtomicBool,
    /// Drop ALL `DebugLogHandler::Internal_Log` calls (default ON; counters still update).
    pub drop_all_unity_logs: AtomicBool,
    /// Drop `DebugLogHandler::Internal_LogException` flushes (default ON; counters still update).
    pub drop_unity_exception_logs: AtomicBool,
    /// Strip managed stack traces (`options = 1`) when `drop_all_unity_logs` is OFF.
    pub disable_log_stacktraces: AtomicBool,
    /// Drop `LogType::Log` info messages when `drop_all_unity_logs` is OFF.
    pub drop_info_logs: AtomicBool,
    /// Return `1` immediately in `Grove.BTBase::Print`.
    pub silence_grove_bt_print: AtomicBool,
    /// Skip missing-directory `WatchFiles` calls that otherwise throw FSW exceptions.
    pub skip_missing_watchfiles: AtomicBool,
    /// Raise `Application.backgroundLoadingPriority` to `ThreadPriority::High` (4).
    pub high_bg_load_priority: AtomicBool,
    /// Rate-limit `Proto.ReflectionProbeUpdater::Refresh` to stop 6-pass cubemap storms (Balanced/Perf ON).
    pub throttle_reflection_probes: AtomicBool,
    /// Sequential 1 MiB background page-cache prefetch of `sharedassets2.assets` (default OFF).
    pub prefetch_actors_asset: AtomicBool,
    /// Master allow-flag for Host-only AI suppression when connected as a non-host MP client.
    pub suppress_client_ai_enabled: AtomicBool,
    /// Boehm GC scheduling mode (`1` = Auto, `2` = Manual; default `Auto`).
    pub gc_mode: AtomicI32,
    /// Boehm incremental GC max time slice stored as `f32::to_bits()` (Balanced default `2.5` ms).
    pub gc_time_slice_ms_bits: AtomicU32,
    /// Desired NVIDIA DLSS mode (`0=Off, 1=Quality, 2=Balanced, 3=Performance`).
    pub dlss_mode: AtomicI32,
    /// Shadow map resolution override (`0` = vanilla default / `None`, `512..=2048` = `Some(px)`).
    pub shadow_resolution_override: AtomicI32,
    /// Packed 11-bit bitmask of HDRP `FrameSettingsField` visual effect toggles.
    pub frame_settings_bits: AtomicU16,
    /// Whether `frame_settings_bits` should be applied to `HDAdditionalCameraData` on scene load
    /// (`false` after `Restore Vanilla` so vanilla camera `FrameSettings` remain untouched).
    pub has_custom_frame_settings: AtomicBool,
    /// Set by UI controls when persisted settings have changed and need debounced disk flush.
    dirty: AtomicBool,
}

impl OptConfig {
    /// Construct configuration matching the default **`Balanced`** preset (auto-applied 1s post-scene-load).
    pub const fn new_defaults() -> Self {
        let default_shadow_res = match PRESET_BALANCED.shadow_resolution_override {
            Some(px) => px,
            None => 0,
        };
        Self {
            active_preset: AtomicI32::new(OptPreset::Balanced.as_raw()),
            probes_enabled: AtomicBool::new(false),
            smart_shadows_auto: AtomicBool::new(PRESET_BALANCED.smart_shadows_auto),
            smart_shadows_nearest_n: AtomicI32::new(PRESET_BALANCED.smart_shadows_nearest_n),
            sectr_cull_shadows_off: AtomicBool::new(PRESET_BALANCED.sectr_cull_shadows_off),
            light_fade_distance_bits: AtomicU32::new(PRESET_BALANCED.light_fade_distance.to_bits()),
            fix_detect_operables: AtomicBool::new(PRESET_BALANCED.fix_detect_operables),
            optimize_npcs: AtomicBool::new(PRESET_BALANCED.optimize_npcs),
            auto_offscreen_skinning: AtomicBool::new(false),
            drop_all_unity_logs: AtomicBool::new(true),
            drop_unity_exception_logs: AtomicBool::new(true),
            disable_log_stacktraces: AtomicBool::new(true),
            drop_info_logs: AtomicBool::new(false),
            silence_grove_bt_print: AtomicBool::new(true),
            skip_missing_watchfiles: AtomicBool::new(true),
            high_bg_load_priority: AtomicBool::new(true),
            throttle_reflection_probes: AtomicBool::new(PRESET_BALANCED.throttle_reflection_probes),
            prefetch_actors_asset: AtomicBool::new(false),
            suppress_client_ai_enabled: AtomicBool::new(true),
            gc_mode: AtomicI32::new(PRESET_BALANCED.gc_mode.as_il2cpp_mode()),
            gc_time_slice_ms_bits: AtomicU32::new(PRESET_BALANCED.gc_time_slice_ms.to_bits()),
            dlss_mode: AtomicI32::new(PRESET_BALANCED.dlss_mode.as_raw()),
            shadow_resolution_override: AtomicI32::new(default_shadow_res),
            frame_settings_bits: AtomicU16::new(PRESET_BALANCED.frame_settings.to_bitmask()),
            has_custom_frame_settings: AtomicBool::new(true),
            dirty: AtomicBool::new(false),
        }
    }

    /// Read the active 1-click optimizer preset.
    #[inline]
    pub fn active_preset(&self) -> OptPreset {
        OptPreset::from_raw(self.active_preset.load(Ordering::Relaxed))
    }

    /// Update the active preset tag (use `OptPreset::Custom` when manually tweaking individual controls).
    #[inline]
    pub fn set_preset(&self, preset: OptPreset) {
        self.active_preset.store(preset.as_raw(), Ordering::Relaxed);
    }

    /// Apply all atomic config values belonging to `preset` (`Quality` | `Balanced` | `Performance`).
    pub fn apply_preset(&self, preset: OptPreset) {
        let Some(spec) = preset.spec() else {
            self.set_preset(OptPreset::Custom);
            return;
        };
        self.set_preset(spec.preset);
        self.smart_shadows_auto
            .store(spec.smart_shadows_auto, Ordering::Relaxed);
        self.smart_shadows_nearest_n
            .store(spec.smart_shadows_nearest_n.clamp(0, 4), Ordering::Relaxed);
        self.sectr_cull_shadows_off
            .store(spec.sectr_cull_shadows_off, Ordering::Relaxed);
        self.set_light_fade_distance(spec.light_fade_distance);
        self.fix_detect_operables
            .store(spec.fix_detect_operables, Ordering::Relaxed);
        self.optimize_npcs
            .store(spec.optimize_npcs, Ordering::Relaxed);
        self.auto_offscreen_skinning
            .store(spec.auto_offscreen_skinning, Ordering::Relaxed);
        self.throttle_reflection_probes
            .store(spec.throttle_reflection_probes, Ordering::Relaxed);
        self.set_gc_mode(spec.gc_mode);
        self.set_gc_time_slice_ms(spec.gc_time_slice_ms);
        self.set_dlss_mode(spec.dlss_mode);
        self.set_shadow_resolution_override(spec.shadow_resolution_override);
        self.set_frame_settings(spec.frame_settings);
        self.set_has_custom_frame_settings(true);
    }

    /// Reset optimizer toggles to vanilla-compatible defaults (paired with `RenderCommand::RestoreVanilla`).
    pub fn restore_vanilla(&self) {
        self.set_preset(OptPreset::Custom);
        self.smart_shadows_auto.store(false, Ordering::Relaxed);
        self.sectr_cull_shadows_off.store(false, Ordering::Relaxed);
        self.set_light_fade_distance(0.0);
        self.fix_detect_operables.store(false, Ordering::Relaxed);
        self.optimize_npcs.store(false, Ordering::Relaxed);
        self.auto_offscreen_skinning.store(false, Ordering::Relaxed);
        self.throttle_reflection_probes
            .store(false, Ordering::Relaxed);
        self.set_gc_mode(GcMode::Auto);
        self.set_gc_time_slice_ms(DEFAULT_GC_TIME_SLICE_MS);
        self.set_dlss_mode(DlssMode::Off);
        self.set_shadow_resolution_override(None);
        self.set_frame_settings(FrameSettingsState::all_vanilla_on());
        self.set_has_custom_frame_settings(false);
    }

    /// Read configured non-nearest ship light fade cap in meters (`0.0` = vanilla).
    #[inline]
    pub fn light_fade_distance(&self) -> f32 {
        let raw = f32::from_bits(self.light_fade_distance_bits.load(Ordering::Relaxed));
        if raw.is_finite() {
            raw.clamp(0.0, MAX_LIGHT_FADE_DISTANCE_M)
        } else {
            0.0
        }
    }

    /// Store desired non-nearest ship light fade cap in meters (`0.0` = vanilla).
    #[inline]
    pub fn set_light_fade_distance(&self, meters: f32) {
        let clamped = if meters.is_finite() {
            meters.clamp(0.0, MAX_LIGHT_FADE_DISTANCE_M)
        } else {
            0.0
        };
        self.light_fade_distance_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    /// Read configured Boehm GC scheduling mode (`Auto` or `Manual`).
    #[inline]
    pub fn gc_mode(&self) -> GcMode {
        GcMode::from_raw(self.gc_mode.load(Ordering::Relaxed))
    }

    /// Store desired Boehm GC scheduling mode (applied on Unity main thread).
    #[inline]
    pub fn set_gc_mode(&self, mode: GcMode) {
        self.gc_mode.store(mode.as_il2cpp_mode(), Ordering::Relaxed);
    }

    /// Read configured Boehm incremental GC max time slice in milliseconds (`1.0..=10.0`).
    #[inline]
    pub fn gc_time_slice_ms(&self) -> f32 {
        let raw = f32::from_bits(self.gc_time_slice_ms_bits.load(Ordering::Relaxed));
        if raw.is_finite() {
            raw.clamp(MIN_GC_TIME_SLICE_MS, MAX_GC_TIME_SLICE_MS)
        } else {
            DEFAULT_GC_TIME_SLICE_MS
        }
    }

    /// Store desired Boehm incremental GC max time slice in milliseconds (clamped `1.0..=10.0`).
    #[inline]
    pub fn set_gc_time_slice_ms(&self, ms: f32) {
        let clamped = if ms.is_finite() {
            ms.clamp(MIN_GC_TIME_SLICE_MS, MAX_GC_TIME_SLICE_MS)
        } else {
            DEFAULT_GC_TIME_SLICE_MS
        };
        self.gc_time_slice_ms_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    /// Read configured NVIDIA DLSS quality mode.
    #[inline]
    pub fn dlss_mode(&self) -> DlssMode {
        DlssMode::from_raw(self.dlss_mode.load(Ordering::Relaxed))
    }

    /// Store desired NVIDIA DLSS quality mode.
    #[inline]
    pub fn set_dlss_mode(&self, mode: DlssMode) {
        self.dlss_mode.store(mode.as_raw(), Ordering::Relaxed);
    }

    /// Read configured shadow resolution override (`None` = vanilla default, `Some(512..=2048)`).
    #[inline]
    pub fn shadow_resolution_override(&self) -> Option<i32> {
        let raw = self.shadow_resolution_override.load(Ordering::Relaxed);
        if raw > 0 {
            Some(raw.clamp(512, 2048))
        } else {
            None
        }
    }

    /// Store desired shadow resolution override (`None` = vanilla default; enforces `>= 512px`).
    #[inline]
    pub fn set_shadow_resolution_override(&self, res: Option<i32>) {
        let raw = res.map_or(0, |px| px.clamp(512, 2048));
        self.shadow_resolution_override
            .store(raw, Ordering::Relaxed);
    }

    /// Read all 11 configured HDRP visual effect `FrameSettingsField` flags.
    #[inline]
    pub fn frame_settings(&self) -> FrameSettingsState {
        FrameSettingsState::from_bitmask(self.frame_settings_bits.load(Ordering::Relaxed))
    }

    /// Overwrite all 11 configured HDRP visual effect `FrameSettingsField` flags.
    #[inline]
    pub fn set_frame_settings(&self, state: FrameSettingsState) {
        self.frame_settings_bits
            .store(state.to_bitmask(), Ordering::Relaxed);
    }

    /// Toggle a single HDRP visual effect flag and mark custom frame settings active.
    #[inline]
    pub fn set_frame_setting(&self, kind: FrameSettingKind, enabled: bool) {
        let mask = kind.mask_bit();
        if enabled {
            self.frame_settings_bits.fetch_or(mask, Ordering::Relaxed);
        } else {
            self.frame_settings_bits.fetch_and(!mask, Ordering::Relaxed);
        }
        self.has_custom_frame_settings
            .store(true, Ordering::Relaxed);
    }

    /// Whether configured `frame_settings` should be applied on scene load.
    #[inline]
    pub fn has_custom_frame_settings(&self) -> bool {
        self.has_custom_frame_settings.load(Ordering::Relaxed)
    }

    /// Control whether `frame_settings` should be applied on scene load (`false` = vanilla untouched).
    #[inline]
    pub fn set_has_custom_frame_settings(&self, enabled: bool) {
        self.has_custom_frame_settings
            .store(enabled, Ordering::Relaxed);
    }

    /// Mark settings dirty so the Unity main thread persists `settings.json` after debounce.
    #[inline]
    pub fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    /// Check whether settings have unpersisted user edits.
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    /// Atomically clear and return whether settings were marked dirty.
    #[inline]
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// Snapshot all atomic configuration flags for UI display and Markdown exports.
    pub fn snapshot(&self) -> ActiveFlagsSnapshot {
        ActiveFlagsSnapshot {
            active_preset: self.active_preset(),
            probes_enabled: self.probes_enabled.load(Ordering::Relaxed),
            smart_shadows_auto: self.smart_shadows_auto.load(Ordering::Relaxed),
            smart_shadows_nearest_n: self
                .smart_shadows_nearest_n
                .load(Ordering::Relaxed)
                .clamp(0, 4),
            sectr_cull_shadows_off: self.sectr_cull_shadows_off.load(Ordering::Relaxed),
            light_fade_distance: self.light_fade_distance(),
            fix_detect_operables: self.fix_detect_operables.load(Ordering::Relaxed),
            optimize_npcs: self.optimize_npcs.load(Ordering::Relaxed),
            auto_offscreen_skinning: self.auto_offscreen_skinning.load(Ordering::Relaxed),
            drop_all_unity_logs: self.drop_all_unity_logs.load(Ordering::Relaxed),
            drop_unity_exception_logs: self.drop_unity_exception_logs.load(Ordering::Relaxed),
            silence_grove_bt_print: self.silence_grove_bt_print.load(Ordering::Relaxed),
            skip_missing_watchfiles: self.skip_missing_watchfiles.load(Ordering::Relaxed),
            high_bg_load_priority: self.high_bg_load_priority.load(Ordering::Relaxed),
            throttle_reflection_probes: self.throttle_reflection_probes.load(Ordering::Relaxed),
            prefetch_actors_asset: self.prefetch_actors_asset.load(Ordering::Relaxed),
            suppress_client_ai_enabled: self.suppress_client_ai_enabled.load(Ordering::Relaxed),
            gc_mode: self.gc_mode(),
            gc_time_slice_ms: self.gc_time_slice_ms(),
        }
    }
}

static OPT_CONFIG: OptConfig = OptConfig::new_defaults();

/// Access the global atomic optimization configuration.
#[inline]
pub fn config() -> &'static OptConfig {
    &OPT_CONFIG
}

/// Process-wide flag synchronized from `modloader.dll`'s shared `"suppress_client_ai"` flag.
static CLIENT_AI_SUPPRESS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Update whether the host shared flag requests suppressing client-side AI ticks.
#[inline]
pub fn set_client_ai_suppressed(active: bool) {
    CLIENT_AI_SUPPRESS_ACTIVE.store(active, Ordering::Relaxed);
}

/// Returns `true` when client-side AI suppression is enabled AND the shared flag is active.
#[inline]
pub fn should_suppress_client_ai_now() -> bool {
    config().suppress_client_ai_enabled.load(Ordering::Relaxed)
        && CLIENT_AI_SUPPRESS_ACTIVE.load(Ordering::Relaxed)
}
