//! Disk persistence (`Mods/data/profiler/settings.json`) for all `Profiler -> Optimizer` settings.
//!
//! Uses atomic temp-file writes (`settings.json.tmp` -> rename) with a 500 ms main-thread
//! debounce so slider drags never thrash disk, plus an immediate flush on plugin shutdown.

#![forbid(unsafe_code)]

use crate::gc_tuner::GcMode;
use crate::optimizations::{OptConfig, OptPreset, PRESET_BALANCED};
use crate::rendering::{DlssMode, FrameSettingsState};
use fots_modloader_sdk::log;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Settings filename stored inside `<mods_dir>/data/profiler/`.
pub const SETTINGS_FILE_NAME: &str = "settings.json";
/// Current JSON schema version for forward-compatible settings migration.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;
/// Debounce window (seconds) before flushing dirty Optimizer edits to disk on the main thread.
pub const SAVE_DEBOUNCE_SEC: f64 = 0.5;

/// Serializable mirror of [`GcMode`] (`"Auto"` | `"Manual"`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PersistedGcMode {
    #[default]
    Auto,
    Manual,
}

impl From<GcMode> for PersistedGcMode {
    #[inline]
    fn from(mode: GcMode) -> Self {
        match mode {
            GcMode::Auto => Self::Auto,
            GcMode::Manual => Self::Manual,
        }
    }
}

impl From<PersistedGcMode> for GcMode {
    #[inline]
    fn from(mode: PersistedGcMode) -> Self {
        match mode {
            PersistedGcMode::Auto => Self::Auto,
            PersistedGcMode::Manual => Self::Manual,
        }
    }
}

/// Complete JSON schema for `Mods/data/profiler/settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedSettings {
    pub schema_version: u32,
    pub active_preset: OptPreset,
    pub smart_shadows_auto: bool,
    pub smart_shadows_nearest_n: i32,
    pub light_fade_distance: f32,
    pub sectr_cull_shadows_off: bool,
    pub shadow_resolution_override: Option<i32>,
    pub auto_offscreen_skinning: bool,
    pub dlss_mode: DlssMode,
    pub has_custom_frame_settings: bool,
    pub frame_settings: FrameSettingsState,
    pub fix_detect_operables: bool,
    pub optimize_npcs: bool,
    pub drop_all_unity_logs: bool,
    pub drop_unity_exception_logs: bool,
    pub silence_grove_bt_print: bool,
    pub skip_missing_watchfiles: bool,
    pub high_bg_load_priority: bool,
    pub throttle_reflection_probes: bool,
    pub prefetch_actors_asset: bool,
    pub gc_mode: PersistedGcMode,
    pub gc_time_slice_ms: f32,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            active_preset: OptPreset::Balanced,
            smart_shadows_auto: PRESET_BALANCED.smart_shadows_auto,
            smart_shadows_nearest_n: PRESET_BALANCED.smart_shadows_nearest_n,
            light_fade_distance: PRESET_BALANCED.light_fade_distance,
            sectr_cull_shadows_off: PRESET_BALANCED.sectr_cull_shadows_off,
            shadow_resolution_override: PRESET_BALANCED.shadow_resolution_override,
            auto_offscreen_skinning: false,
            dlss_mode: PRESET_BALANCED.dlss_mode,
            has_custom_frame_settings: true,
            frame_settings: PRESET_BALANCED.frame_settings,
            fix_detect_operables: PRESET_BALANCED.fix_detect_operables,
            optimize_npcs: PRESET_BALANCED.optimize_npcs,
            drop_all_unity_logs: true,
            drop_unity_exception_logs: true,
            silence_grove_bt_print: true,
            skip_missing_watchfiles: true,
            high_bg_load_priority: true,
            throttle_reflection_probes: PRESET_BALANCED.throttle_reflection_probes,
            prefetch_actors_asset: false,
            gc_mode: PRESET_BALANCED.gc_mode.into(),
            gc_time_slice_ms: PRESET_BALANCED.gc_time_slice_ms,
        }
    }
}

/// Capture all persisted Optimizer fields from an [`OptConfig`].
pub fn settings_from_config(cfg: &OptConfig) -> PersistedSettings {
    PersistedSettings {
        schema_version: SETTINGS_SCHEMA_VERSION,
        active_preset: cfg.active_preset(),
        smart_shadows_auto: cfg.smart_shadows_auto.load(Ordering::Relaxed),
        smart_shadows_nearest_n: cfg
            .smart_shadows_nearest_n
            .load(Ordering::Relaxed)
            .clamp(0, 4),
        light_fade_distance: cfg.light_fade_distance(),
        sectr_cull_shadows_off: cfg.sectr_cull_shadows_off.load(Ordering::Relaxed),
        shadow_resolution_override: cfg.shadow_resolution_override(),
        auto_offscreen_skinning: cfg.auto_offscreen_skinning.load(Ordering::Relaxed),
        dlss_mode: cfg.dlss_mode(),
        has_custom_frame_settings: cfg.has_custom_frame_settings(),
        frame_settings: cfg.frame_settings(),
        fix_detect_operables: cfg.fix_detect_operables.load(Ordering::Relaxed),
        optimize_npcs: cfg.optimize_npcs.load(Ordering::Relaxed),
        drop_all_unity_logs: cfg.drop_all_unity_logs.load(Ordering::Relaxed),
        drop_unity_exception_logs: cfg.drop_unity_exception_logs.load(Ordering::Relaxed),
        silence_grove_bt_print: cfg.silence_grove_bt_print.load(Ordering::Relaxed),
        skip_missing_watchfiles: cfg.skip_missing_watchfiles.load(Ordering::Relaxed),
        high_bg_load_priority: cfg.high_bg_load_priority.load(Ordering::Relaxed),
        throttle_reflection_probes: cfg.throttle_reflection_probes.load(Ordering::Relaxed),
        prefetch_actors_asset: cfg.prefetch_actors_asset.load(Ordering::Relaxed),
        gc_mode: cfg.gc_mode().into(),
        gc_time_slice_ms: cfg.gc_time_slice_ms(),
    }
}

/// Apply validated [`PersistedSettings`] to an [`OptConfig`] without marking it dirty.
pub fn apply_settings_to_config(s: &PersistedSettings, cfg: &OptConfig) {
    cfg.set_preset(s.active_preset);
    cfg.smart_shadows_auto
        .store(s.smart_shadows_auto, Ordering::Relaxed);
    cfg.smart_shadows_nearest_n
        .store(s.smart_shadows_nearest_n.clamp(0, 4), Ordering::Relaxed);
    cfg.set_light_fade_distance(s.light_fade_distance);
    cfg.sectr_cull_shadows_off
        .store(s.sectr_cull_shadows_off, Ordering::Relaxed);
    cfg.set_shadow_resolution_override(s.shadow_resolution_override);
    cfg.auto_offscreen_skinning
        .store(s.auto_offscreen_skinning, Ordering::Relaxed);
    cfg.set_dlss_mode(s.dlss_mode);
    cfg.set_frame_settings(s.frame_settings);
    cfg.set_has_custom_frame_settings(s.has_custom_frame_settings);
    cfg.fix_detect_operables
        .store(s.fix_detect_operables, Ordering::Relaxed);
    cfg.optimize_npcs.store(s.optimize_npcs, Ordering::Relaxed);
    cfg.drop_all_unity_logs
        .store(s.drop_all_unity_logs, Ordering::Relaxed);
    cfg.drop_unity_exception_logs
        .store(s.drop_unity_exception_logs, Ordering::Relaxed);
    cfg.silence_grove_bt_print
        .store(s.silence_grove_bt_print, Ordering::Relaxed);
    cfg.skip_missing_watchfiles
        .store(s.skip_missing_watchfiles, Ordering::Relaxed);
    cfg.high_bg_load_priority
        .store(s.high_bg_load_priority, Ordering::Relaxed);
    cfg.throttle_reflection_probes
        .store(s.throttle_reflection_probes, Ordering::Relaxed);
    cfg.prefetch_actors_asset
        .store(s.prefetch_actors_asset, Ordering::Relaxed);
    cfg.set_gc_mode(s.gc_mode.into());
    cfg.set_gc_time_slice_ms(s.gc_time_slice_ms);
    let _ = cfg.take_dirty();
}

/// Serialize `cfg` to pretty JSON and write atomically via `<path>.tmp` + rename.
pub fn save_config_to_path(path: &Path, cfg: &OptConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let payload = settings_from_config(cfg);
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    let tmp_path = temp_path_for(path);
    std::fs::write(&tmp_path, json.as_bytes())?;
    if let Err(rename_err) = std::fs::rename(&tmp_path, path) {
        // Fallback if target is temporarily locked or replacement requires explicit remove.
        let _ = std::fs::remove_file(path);
        if let Err(retry_err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(std::io::Error::new(
                retry_err.kind(),
                format!("rename failed ({rename_err}); retry failed ({retry_err})"),
            ));
        }
    }
    Ok(())
}

/// Load `settings.json` from `path` into `cfg`.
///
/// Returns `Ok(false)` when `path` does not exist (leaving defaults untouched), `Ok(true)` when
/// loaded and applied, or `Err(msg)` when reading/parsing fails (also leaving `cfg` untouched).
pub fn load_config_from_path(path: &Path, cfg: &OptConfig) -> Result<bool, String> {
    if !path.exists() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
    let parsed: PersistedSettings = serde_json::from_str(&text)
        .map_err(|e| format!("failed parsing {}: {e}", path.display()))?;
    apply_settings_to_config(&parsed, cfg);
    Ok(true)
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

#[derive(Default)]
struct PersistenceRuntime {
    path: Option<PathBuf>,
    pending_since_sec: Option<f64>,
}

static RUNTIME: OnceLock<Mutex<PersistenceRuntime>> = OnceLock::new();
static HAS_PENDING_SAVE: AtomicBool = AtomicBool::new(false);

fn runtime() -> &'static Mutex<PersistenceRuntime> {
    RUNTIME.get_or_init(|| Mutex::new(PersistenceRuntime::default()))
}

/// Bind `Mods/data/profiler/settings.json` during plugin init and load any saved configuration.
pub fn init_settings_path_and_load(data_dir: &Path, cfg: &OptConfig) {
    let path = data_dir.join(SETTINGS_FILE_NAME);
    {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.path = Some(path.clone());
        rt.pending_since_sec = None;
    }
    HAS_PENDING_SAVE.store(false, Ordering::Release);

    match load_config_from_path(&path, cfg) {
        Ok(true) => {
            log::log_info(
                "profiler-config",
                format!(
                    "Loaded settings from {} (preset={}, dlss={}, shadow_res={:?})",
                    path.display(),
                    cfg.active_preset().label(),
                    cfg.dlss_mode().label(),
                    cfg.shadow_resolution_override()
                ),
            );
        }
        Ok(false) => {
            log::log_info(
                "profiler-config",
                format!(
                    "No existing settings at {}; using {} defaults",
                    path.display(),
                    cfg.active_preset().label()
                ),
            );
        }
        Err(err) => {
            log::log_warn(
                "profiler-config",
                format!("Ignoring invalid settings file ({err}); using defaults"),
            );
        }
    }
}

/// Poll dirty state on the Unity main thread and flush `settings.json` once the 500 ms debounce expires.
pub fn poll_debounced_save(cfg: &OptConfig, now_sec: f64) {
    if !cfg.is_dirty() && !HAS_PENDING_SAVE.load(Ordering::Acquire) {
        return;
    }

    let path_to_write = {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if cfg.take_dirty() {
            rt.pending_since_sec = Some(now_sec);
            HAS_PENDING_SAVE.store(true, Ordering::Release);
            return;
        }
        let Some(since) = rt.pending_since_sec else {
            HAS_PENDING_SAVE.store(false, Ordering::Release);
            return;
        };
        if now_sec >= since && (now_sec - since) < SAVE_DEBOUNCE_SEC {
            return;
        }
        rt.pending_since_sec = None;
        HAS_PENDING_SAVE.store(false, Ordering::Release);
        rt.path.clone()
    };

    if let Some(path) = path_to_write
        && let Err(e) = save_config_to_path(&path, cfg)
    {
        log::log_warn(
            "profiler-config",
            format!("Failed saving profiler settings to {}: {e}", path.display()),
        );
    }
}

/// Immediately flush any dirty or pending-debounce settings to disk (invoked on plugin shutdown).
pub fn flush_if_dirty(cfg: &OptConfig) {
    let was_dirty = cfg.take_dirty();
    let (had_pending, path_opt) = {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        let pending = rt.pending_since_sec.take().is_some();
        HAS_PENDING_SAVE.store(false, Ordering::Release);
        (pending, rt.path.clone())
    };
    if (was_dirty || had_pending)
        && let Some(path) = path_opt
    {
        if let Err(e) = save_config_to_path(&path, cfg) {
            log::log_warn(
                "profiler-config",
                format!(
                    "Failed flushing profiler settings on shutdown to {}: {e}",
                    path.display()
                ),
            );
        } else {
            log::log_info(
                "profiler-config",
                format!("Flushed profiler settings to {}", path.display()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::FrameSettingKind;
    use std::sync::atomic::AtomicU64;

    fn unique_test_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        std::env::temp_dir().join(format!("fots_profiler_persist_{tag}_{pid}_{id}"))
    }

    #[test]
    fn settings_json_roundtrip_preserves_all_11_hdrp_fx_dlss_shadow_res_and_custom_preset() {
        let dir = unique_test_dir("roundtrip");
        let path = dir.join(SETTINGS_FILE_NAME);

        let src = OptConfig::new_defaults();
        src.set_preset(OptPreset::Custom);
        src.smart_shadows_auto.store(false, Ordering::Relaxed);
        src.smart_shadows_nearest_n.store(3, Ordering::Relaxed);
        src.set_light_fade_distance(47.5);
        src.sectr_cull_shadows_off.store(false, Ordering::Relaxed);
        src.set_shadow_resolution_override(Some(1024));
        src.auto_offscreen_skinning.store(true, Ordering::Relaxed);
        src.set_dlss_mode(DlssMode::Balanced);

        // Set a distinct non-preset pattern across ALL 11 HDRP FrameSettings booleans.
        let custom_fx = FrameSettingsState {
            volumetrics: false,
            contact_shadows: true,
            ssr: false,
            ssao: false,
            subsurface_scattering: false,
            low_res_transparent: true,
            depth_prepass_with_deferred: false,
            motion_blur: true,
            depth_of_field: true,
            decals: false,
            distortion: false,
        };
        src.set_frame_settings(custom_fx);
        src.set_has_custom_frame_settings(true);

        src.fix_detect_operables.store(false, Ordering::Relaxed);
        src.optimize_npcs.store(true, Ordering::Relaxed);
        src.drop_all_unity_logs.store(false, Ordering::Relaxed);
        src.drop_unity_exception_logs
            .store(false, Ordering::Relaxed);
        src.silence_grove_bt_print.store(false, Ordering::Relaxed);
        src.skip_missing_watchfiles.store(false, Ordering::Relaxed);
        src.high_bg_load_priority.store(false, Ordering::Relaxed);
        src.throttle_reflection_probes
            .store(false, Ordering::Relaxed);
        src.prefetch_actors_asset.store(true, Ordering::Relaxed);
        src.set_gc_mode(GcMode::Manual);
        src.set_gc_time_slice_ms(4.25);

        save_config_to_path(&path, &src).expect("save_config_to_path should succeed");
        assert!(path.exists(), "settings.json should exist");
        assert!(
            !temp_path_for(&path).exists(),
            "temporary .tmp file should be cleanly renamed away"
        );

        let dst = OptConfig::new_defaults();
        let loaded = load_config_from_path(&path, &dst).expect("load_config_from_path should pass");
        assert!(loaded);
        assert!(!dst.is_dirty(), "loading must not mark config dirty");

        assert_eq!(dst.active_preset(), OptPreset::Custom);
        assert!(!dst.smart_shadows_auto.load(Ordering::Relaxed));
        assert_eq!(dst.smart_shadows_nearest_n.load(Ordering::Relaxed), 3);
        assert!((dst.light_fade_distance() - 47.5).abs() < 1e-5);
        assert!(!dst.sectr_cull_shadows_off.load(Ordering::Relaxed));
        assert_eq!(dst.shadow_resolution_override(), Some(1024));
        assert!(dst.auto_offscreen_skinning.load(Ordering::Relaxed));
        assert_eq!(dst.dlss_mode(), DlssMode::Balanced);
        assert!(dst.has_custom_frame_settings());
        let loaded_fx = dst.frame_settings();
        assert_eq!(loaded_fx, custom_fx);
        for kind in FrameSettingKind::ALL {
            assert_eq!(
                loaded_fx.get(kind),
                custom_fx.get(kind),
                "HDRP FX mismatch for {}",
                kind.label()
            );
        }
        assert!(!dst.fix_detect_operables.load(Ordering::Relaxed));
        assert!(dst.optimize_npcs.load(Ordering::Relaxed));
        assert!(!dst.drop_all_unity_logs.load(Ordering::Relaxed));
        assert!(!dst.drop_unity_exception_logs.load(Ordering::Relaxed));
        assert!(!dst.silence_grove_bt_print.load(Ordering::Relaxed));
        assert!(!dst.skip_missing_watchfiles.load(Ordering::Relaxed));
        assert!(!dst.high_bg_load_priority.load(Ordering::Relaxed));
        assert!(!dst.throttle_reflection_probes.load(Ordering::Relaxed));
        assert!(dst.prefetch_actors_asset.load(Ordering::Relaxed));
        assert_eq!(dst.gc_mode(), GcMode::Manual);
        assert!((dst.gc_time_slice_ms() - 4.25).abs() < 1e-5);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_vanilla_persists_cleanly_and_missing_or_corrupt_files_fall_back_safely() {
        let dir = unique_test_dir("fallback");
        let missing = dir.join("missing.json");
        let cfg = OptConfig::new_defaults();
        assert_eq!(load_config_from_path(&missing, &cfg), Ok(false));
        assert_eq!(cfg.active_preset(), OptPreset::Balanced);

        // Corrupt JSON must return Err and leave defaults untouched.
        std::fs::create_dir_all(&dir).unwrap();
        let corrupt = dir.join("corrupt.json");
        std::fs::write(&corrupt, "{ this is not valid json !!!").unwrap();
        assert!(load_config_from_path(&corrupt, &cfg).is_err());
        assert_eq!(cfg.active_preset(), OptPreset::Balanced);
        assert_eq!(cfg.shadow_resolution_override(), Some(512));

        // Invalid out-of-range values in hand-edited JSON clamp safely (never <512px).
        let clamped_path = dir.join("clamped.json");
        std::fs::write(
            &clamped_path,
            r#"{
                "active_preset": "Custom",
                "smart_shadows_nearest_n": 99,
                "shadow_resolution_override": 256,
                "gc_time_slice_ms": 0.1
            }"#,
        )
        .unwrap();
        assert_eq!(load_config_from_path(&clamped_path, &cfg), Ok(true));
        assert_eq!(cfg.active_preset(), OptPreset::Custom);
        assert_eq!(cfg.smart_shadows_nearest_n.load(Ordering::Relaxed), 4);
        assert_eq!(cfg.shadow_resolution_override(), Some(512));
        assert!((cfg.gc_time_slice_ms() - 1.0).abs() < 1e-5);

        // Restore Vanilla round-trips with has_custom_frame_settings = false, DLSS Off, shadow None.
        let vanilla_path = dir.join("vanilla.json");
        cfg.restore_vanilla();
        save_config_to_path(&vanilla_path, &cfg).unwrap();
        let restored = OptConfig::new_defaults();
        assert_eq!(load_config_from_path(&vanilla_path, &restored), Ok(true));
        assert_eq!(restored.active_preset(), OptPreset::Custom);
        assert_eq!(restored.dlss_mode(), DlssMode::Off);
        assert_eq!(restored.shadow_resolution_override(), None);
        assert!(!restored.has_custom_frame_settings());
        assert_eq!(
            restored.frame_settings(),
            FrameSettingsState::all_vanilla_on()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_settings_bitmask_roundtrips_every_single_effect_independently() {
        for kind in FrameSettingKind::ALL {
            let mut only_one = FrameSettingsState {
                volumetrics: false,
                contact_shadows: false,
                ssr: false,
                ssao: false,
                subsurface_scattering: false,
                low_res_transparent: false,
                depth_prepass_with_deferred: false,
                motion_blur: false,
                depth_of_field: false,
                decals: false,
                distortion: false,
            };
            only_one.set(kind, true);
            let mask = only_one.to_bitmask();
            assert_eq!(mask.count_ones(), 1);
            assert_eq!(FrameSettingsState::from_bitmask(mask), only_one);
        }
    }
}
