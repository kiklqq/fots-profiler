//! Main-thread-only Unity/HDRP Smart Shadows, SECTR CullShadows, Ship Light Fade & Volumetric
//! Culling, full DLSS activation + telemetry, extended `FrameSettingsField`, `optimizeNpcs`,
//! and 1-click preset application with a queue bridge from the DX11 render thread.
//!
//! Thread-safety contract:
//! - The DX11 render thread ONLY enqueues [`RenderCommand`] items and reads immutable
//!   [`RenderingSnapshot`] copies.
//! - Every IL2CPP / Unity API call executes strictly inside [`process_on_main_thread`] during
//!   `Proto.GameManager::Update`.

mod camera;
mod lights;
mod sectr;
mod skinning;
#[cfg(test)]
mod tests;
mod types;

pub use types::{
    AUTO_APPLY_DEBOUNCE_SEC, DlssMode, FrameSettingKind, FrameSettingsState, LightCandidate,
    LightInspectorStats, MAX_LIGHT_FADE_DISTANCE_M, NEAREST_EVAL_INTERVAL_SEC, RenderCommand,
    RenderingSnapshot, SHADOW_FADE_RATIO, SceneAutoApplyTracker, WorldApplySignature,
    select_nearest_n_lights, should_reset_caches_on_world_transition,
};

use crate::optimizations::{self, OptPreset};
use crate::probes;
use camera::{
    SavedCameraDlssState, SavedFrameSettingsState, SavedOptimizeNpcsState, SavedPipelineDlssState,
    apply_frame_settings_state, apply_optimize_npcs, refresh_target_frame_rate,
    restore_frame_settings_vanilla, set_dlss_mode, set_frame_setting,
};
use fots_modloader_sdk::game::MainThread;
use fots_modloader_sdk::log;
use fots_modloader_sdk::safety::guard_ffi;
use lights::{
    SavedLightState, apply_light_fade_now, apply_smart_shadows, read_world_signature,
    refresh_inspector, restore_shadows_every_frame, set_shadow_resolution,
    update_nearest_dynamic_lights,
};
use sectr::apply_sectr_cull_shadows;
use skinning::apply_disable_offscreen_skinning;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

/// Refresh light/camera/SECTR inspector every N main-thread ticks when idle.
const INSPECTOR_REFRESH_INTERVAL_TICKS: u32 = 30;

struct MainThreadRenderState {
    tick_counter: u32,
    pub(super) snapshot: RenderingSnapshot,
    pub(super) saved_lights: HashMap<usize, SavedLightState>,
    pub(super) saved_sectr_cull_shadows: HashMap<usize, u8>,
    pub(super) saved_dlss: Option<SavedCameraDlssState>,
    pub(super) saved_pipeline_dlss: Option<SavedPipelineDlssState>,
    pub(super) saved_frame_settings: Option<SavedFrameSettingsState>,
    pub(super) saved_optimize_npcs: Option<SavedOptimizeNpcsState>,
    pub(super) auto_tracker: SceneAutoApplyTracker,
    seen_full_reset_gen: u64,
    last_world_ready: bool,
    needs_target_fps_refresh: bool,
    pub(super) last_nearest_eval_sec: f64,
    pub(super) last_applied_nearest_n: usize,
    pub(super) last_applied_light_fade: f32,
}

impl MainThreadRenderState {
    fn new() -> Self {
        Self {
            tick_counter: 0,
            snapshot: RenderingSnapshot::default(),
            saved_lights: HashMap::new(),
            saved_sectr_cull_shadows: HashMap::new(),
            saved_dlss: None,
            saved_pipeline_dlss: None,
            saved_frame_settings: None,
            saved_optimize_npcs: None,
            auto_tracker: SceneAutoApplyTracker::default(),
            seen_full_reset_gen: 0,
            last_world_ready: false,
            needs_target_fps_refresh: false,
            last_nearest_eval_sec: 0.0,
            last_applied_nearest_n: 1,
            last_applied_light_fade: 0.0,
        }
    }

    fn clear_scene_caches(&mut self) {
        self.saved_lights.clear();
        self.saved_sectr_cull_shadows.clear();
        self.saved_dlss = None;
        self.saved_frame_settings = None;
        self.saved_optimize_npcs = None;
        self.snapshot.smart_shadows_active = false;
        self.snapshot.smart_shadows_dynamic_count = 0;
    }
}

static SCENE_CHANGE_GEN: AtomicU64 = AtomicU64::new(0);
static SCENE_FULL_RESET_GEN: AtomicU64 = AtomicU64::new(0);
static CMD_QUEUE: OnceLock<Mutex<VecDeque<RenderCommand>>> = OnceLock::new();
static RENDER_STATE: OnceLock<Mutex<MainThreadRenderState>> = OnceLock::new();
static PUBLISHED_RENDER_SNAP: OnceLock<RwLock<RenderingSnapshot>> = OnceLock::new();

fn cmd_queue() -> &'static Mutex<VecDeque<RenderCommand>> {
    CMD_QUEUE.get_or_init(|| Mutex::new(VecDeque::with_capacity(32)))
}

fn render_state() -> &'static Mutex<MainThreadRenderState> {
    RENDER_STATE.get_or_init(|| Mutex::new(MainThreadRenderState::new()))
}

fn published_snap() -> &'static RwLock<RenderingSnapshot> {
    PUBLISHED_RENDER_SNAP.get_or_init(|| RwLock::new(RenderingSnapshot::default()))
}

/// Signal that a Unity scene loaded or became active so the active preset / Smart Shadows
/// and ReflectionProbe throttle re-apply cleanly after the 1s debounce.
pub fn notify_scene_changed(full_reset: bool) {
    SCENE_CHANGE_GEN.fetch_add(1, Ordering::AcqRel);
    if full_reset {
        SCENE_FULL_RESET_GEN.fetch_add(1, Ordering::AcqRel);
    }
    probes::reset_reflection_probe_throttle();
}

/// Queue a rendering/lighting command from any thread (safe to call from DX11 render thread).
pub fn enqueue(cmd: RenderCommand) {
    let mut q = cmd_queue().lock().unwrap_or_else(|e| e.into_inner());
    if q.len() < 128 {
        q.push_back(cmd);
    }
}

/// Return the latest published [`RenderingSnapshot`] (safe to call from any thread).
pub fn snapshot() -> RenderingSnapshot {
    published_snap()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

unsafe fn apply_preset_bundle(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    preset: OptPreset,
    now_sec: f64,
    is_auto: bool,
) {
    unsafe {
        let Some(spec) = preset.spec() else {
            return;
        };
        optimizations::config().apply_preset(preset);

        apply_smart_shadows(game, module_base, st, now_sec, is_auto);
        set_shadow_resolution(game, module_base, st, spec.shadow_resolution_override, true);
        apply_sectr_cull_shadows(module_base, st, spec.sectr_cull_shadows_off, true);
        set_dlss_mode(game, module_base, st, spec.dlss_mode, true);
        apply_frame_settings_state(game, module_base, st, spec.frame_settings);
        apply_optimize_npcs(game, st, spec.optimize_npcs, true);
        refresh_inspector(game, module_base, st);

        let prefix = if is_auto { "Auto-applied " } else { "Applied " };
        st.snapshot.last_action = format!(
            "{prefix}{} preset ({}, SECTR={}, fade={:.0}m)",
            spec.preset.label(),
            st.snapshot.dlss_status_label(),
            st.snapshot.sectr_cull_shadows_disabled_count,
            spec.light_fade_distance
        );
        log::log_info("profiler-render", &st.snapshot.last_action);
    }
}

/// Re-apply all user-configured `OptPreset::Custom` rendering settings on scene load so custom
/// HDRP Visual Effects, DLSS mode, Shadow Resolution, SECTR, Light Fade, and NPC optimizations
/// never silently drop across scene transitions or restarts.
unsafe fn apply_custom_bundle(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    now_sec: f64,
) {
    unsafe {
        let cfg = optimizations::config();
        let smart_shadows = cfg.smart_shadows_auto.load(Ordering::Relaxed);
        let light_fade = cfg.light_fade_distance();
        let sectr_off = cfg.sectr_cull_shadows_off.load(Ordering::Relaxed);
        let shadow_res = cfg.shadow_resolution_override();
        let dlss_mode = cfg.dlss_mode();
        let custom_fx = cfg.has_custom_frame_settings();
        let optimize_npcs = cfg.optimize_npcs.load(Ordering::Relaxed);

        if smart_shadows {
            apply_smart_shadows(game, module_base, st, now_sec, true);
        } else {
            if light_fade > 0.0 {
                apply_light_fade_now(game, module_base, st, light_fade);
            }
            if sectr_off {
                apply_sectr_cull_shadows(module_base, st, true, true);
            }
        }

        if shadow_res.is_some() {
            set_shadow_resolution(game, module_base, st, shadow_res, true);
        } else {
            st.snapshot.shadow_resolution_override = None;
        }

        if dlss_mode != DlssMode::Off {
            set_dlss_mode(game, module_base, st, dlss_mode, true);
        } else {
            st.snapshot.dlss_mode = DlssMode::Off;
        }

        if custom_fx {
            apply_frame_settings_state(game, module_base, st, cfg.frame_settings());
        }

        if optimize_npcs {
            apply_optimize_npcs(game, st, true, true);
        }

        refresh_inspector(game, module_base, st);
        st.snapshot.last_action = format!(
            "Auto-applied Custom settings ({}, SECTR={}, fade={:.0}m, HDRP FX={})",
            st.snapshot.dlss_status_label(),
            st.snapshot.sectr_cull_shadows_disabled_count,
            light_fade,
            if custom_fx { "Custom" } else { "Vanilla" }
        );
        log::log_info("profiler-render", &st.snapshot.last_action);
    }
}

unsafe fn restore_vanilla_bundle(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
) {
    unsafe {
        optimizations::config().restore_vanilla();
        restore_shadows_every_frame(game, module_base, st, true);
        set_shadow_resolution(game, module_base, st, None, true);
        set_dlss_mode(game, module_base, st, DlssMode::Off, true);
        restore_frame_settings_vanilla(game, module_base, st);
        apply_optimize_npcs(game, st, false, true);
        refresh_inspector(game, module_base, st);

        st.snapshot.last_action =
            "Restored Vanilla (EveryFrame shadows, SECTR, DLSS, HDRP FX, fade, NPCs)".to_string();
        log::log_info("profiler-render", &st.snapshot.last_action);
    }
}

unsafe fn execute_command(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    cmd: RenderCommand,
    now_sec: f64,
) {
    unsafe {
        match cmd {
            RenderCommand::RefreshInspector => {
                refresh_inspector(game, module_base, st);
                st.snapshot.last_action = format!(
                    "Inspected {} lights (camera={}, {})",
                    st.snapshot.lights.total_lights,
                    st.snapshot.camera_found,
                    st.snapshot.dlss_status_label()
                );
            }
            RenderCommand::ApplyPreset(preset) => {
                apply_preset_bundle(game, module_base, st, preset, now_sec, false);
            }
            RenderCommand::RestoreVanilla => {
                restore_vanilla_bundle(game, module_base, st);
            }
            RenderCommand::ApplySmartShadowsNow => {
                apply_smart_shadows(game, module_base, st, now_sec, false);
            }
            RenderCommand::RestoreShadowsEveryFrame => {
                restore_shadows_every_frame(game, module_base, st, false);
            }
            RenderCommand::SetShadowResolution(res_opt) => {
                optimizations::config().set_shadow_resolution_override(res_opt);
                set_shadow_resolution(game, module_base, st, res_opt, false);
            }
            RenderCommand::SetLightFadeDistance(meters) => {
                optimizations::config().set_light_fade_distance(meters);
                apply_light_fade_now(game, module_base, st, meters);
            }
            RenderCommand::SetSectrCullShadowsOff(disable) => {
                optimizations::config()
                    .sectr_cull_shadows_off
                    .store(disable, Ordering::Relaxed);
                apply_sectr_cull_shadows(module_base, st, disable, false);
            }
            RenderCommand::SetFrameSetting { field, enabled } => {
                optimizations::config().set_frame_setting(field, enabled);
                set_frame_setting(game, module_base, st, field, enabled);
            }
            RenderCommand::SetDlssMode(mode) => {
                optimizations::config().set_dlss_mode(mode);
                set_dlss_mode(game, module_base, st, mode, false);
            }
            RenderCommand::SetOptimizeNpcs(enabled) => {
                optimizations::config()
                    .optimize_npcs
                    .store(enabled, Ordering::Relaxed);
                apply_optimize_npcs(game, st, enabled, false);
            }
            RenderCommand::DisableOffscreenSkinning => {
                apply_disable_offscreen_skinning(module_base, st, false);
            }
        }
    }
}

/// Drain queued [`RenderCommand`]s, run debounced 1s post-scene-load preset / Smart Shadows
/// auto-apply, gently refresh nearest-N dynamic shadow lights (0.5s), and update inspector stats.
///
/// # Safety
/// `module_base` must be the loaded base address of verified `GameAssembly.dll`.
pub unsafe fn process_on_main_thread(
    game: &MainThread,
    module_base: usize,
    now_sec: f64,
) -> RenderingSnapshot {
    unsafe {
        guard_ffi("profiler_rendering_tick", snapshot(), || {
            let mut pending = Vec::new();
            if let Ok(mut q) = cmd_queue().lock() {
                while let Some(cmd) = q.pop_front() {
                    pending.push(cmd);
                }
            }

            let mut st = render_state().lock().unwrap_or_else(|e| e.into_inner());
            let had_cmds = !pending.is_empty();
            for cmd in pending {
                execute_command(game, module_base, &mut st, cmd, now_sec);
            }

            let scene_gen = SCENE_CHANGE_GEN.load(Ordering::Acquire);
            let full_reset_gen = SCENE_FULL_RESET_GEN.load(Ordering::Acquire);
            let gm_opt = game.game_manager();
            let (is_playing, is_paused, loading_scenes, loading_game) = gm_opt
                .map(|gm| {
                    (
                        gm.is_playing(),
                        gm.is_paused(),
                        gm.is_loading_scenes(),
                        gm.is_loading_game(),
                    )
                })
                .unwrap_or((false, false, false, false));
            let world_ready = is_playing && !loading_scenes && !loading_game;
            let world_sig = if world_ready {
                gm_opt.and_then(|gm| read_world_signature(module_base, gm))
            } else {
                None
            };

            let transitioned_out_of_world =
                should_reset_caches_on_world_transition(st.last_world_ready, world_ready);
            if full_reset_gen != st.seen_full_reset_gen || transitioned_out_of_world {
                st.seen_full_reset_gen = full_reset_gen;
                st.clear_scene_caches();
                st.needs_target_fps_refresh = true;
            }
            if !world_ready {
                st.needs_target_fps_refresh = true;
            }
            st.last_world_ready = world_ready;

            if world_ready
                && !is_paused
                && st.needs_target_fps_refresh
                && let Some(gm) = gm_opt
                && refresh_target_frame_rate(gm)
            {
                st.needs_target_fps_refresh = false;
            }

            let cfg = optimizations::config();
            if st.auto_tracker.poll_world(
                now_sec,
                scene_gen,
                world_ready,
                world_sig,
                AUTO_APPLY_DEBOUNCE_SEC,
            ) {
                if let Some(gm) = gm_opt
                    && !is_paused
                {
                    let _ = refresh_target_frame_rate(gm);
                }
                let active_preset = cfg.active_preset();
                if active_preset.spec().is_some() {
                    apply_preset_bundle(game, module_base, &mut st, active_preset, now_sec, true);
                } else {
                    apply_custom_bundle(game, module_base, &mut st, now_sec);
                }
                if cfg.auto_offscreen_skinning.load(Ordering::Relaxed) {
                    apply_disable_offscreen_skinning(module_base, &mut st, true);
                }
            }

            if st.snapshot.smart_shadows_active {
                let nearest_n = cfg
                    .smart_shadows_nearest_n
                    .load(Ordering::Relaxed)
                    .clamp(0, 4) as usize;
                let interval_elapsed = now_sec < st.last_nearest_eval_sec
                    || (now_sec - st.last_nearest_eval_sec) >= NEAREST_EVAL_INTERVAL_SEC;
                if nearest_n != st.last_applied_nearest_n || interval_elapsed {
                    update_nearest_dynamic_lights(game, module_base, &mut st, nearest_n, now_sec);
                }
                let desired_fade = cfg.light_fade_distance();
                if (desired_fade - st.last_applied_light_fade).abs() > 0.05 {
                    apply_light_fade_now(game, module_base, &mut st, desired_fade);
                }
            }

            st.tick_counter = st.tick_counter.wrapping_add(1);
            if !had_cmds
                && (st.tick_counter == 1
                    || st
                        .tick_counter
                        .is_multiple_of(INSPECTOR_REFRESH_INTERVAL_TICKS))
            {
                refresh_inspector(game, module_base, &mut st);
            }

            let snap = st.snapshot.clone();
            drop(st);

            if let Ok(mut pub_guard) = published_snap().write() {
                *pub_guard = snap.clone();
            }
            snap
        })
    }
}
