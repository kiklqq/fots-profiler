//! `Profiler -> Optimizer` sub-tab rendered through [`fots_modloader_sdk::ui::Ui`].

#![forbid(unsafe_code)]

use crate::gc_tuner::{GC_MODES, MIN_GC_TIME_SLICE_MS, UI_MAX_GC_TIME_SLICE_MS};
use crate::optimizations::{OptConfig, OptPreset};
use crate::rendering::{
    self, DlssMode, FrameSettingKind, MAX_LIGHT_FADE_DISTANCE_M, RenderCommand,
};
use crate::stats::UiSnapshot;
use fots_modloader_sdk::ui::{Color32, Ui};
use std::sync::atomic::Ordering;

pub(super) fn draw_subtab_optimizer(ui: &mut Ui<'_>, snap: &UiSnapshot, cfg: &OptConfig) {
    let r = &snap.rendering;
    let active_preset = cfg.active_preset();

    ui.horizontal(|ui| {
        ui.label("Preset:");
        for preset in OptPreset::SELECTABLE {
            if ui.selectable_tab(preset.label(), active_preset == preset) {
                cfg.apply_preset(preset);
                cfg.mark_dirty();
                rendering::enqueue(RenderCommand::ApplyPreset(preset));
            }
        }
        if ui.button("Restore Vanilla") {
            cfg.restore_vanilla();
            cfg.mark_dirty();
            rendering::enqueue(RenderCommand::RestoreVanilla);
        }
    });
    ui.separator();

    ui.heading("1. Smart Shadows, SECTR & Light Fade");
    if ui.atomic_checkbox(
        "Auto Smart Shadows (OnEnable static lights + nearest-N dynamic)",
        &cfg.smart_shadows_auto,
    ) {
        cfg.set_preset(OptPreset::Custom);
        cfg.mark_dirty();
        if cfg.smart_shadows_auto.load(Ordering::Relaxed) {
            rendering::enqueue(RenderCommand::ApplySmartShadowsNow);
        }
    }

    let mut nearest_n = cfg
        .smart_shadows_nearest_n
        .load(Ordering::Relaxed)
        .clamp(0, 4);
    if ui.slider_i32("Nearest Dynamic Lights", &mut nearest_n, 0..=4) {
        cfg.set_preset(OptPreset::Custom);
        cfg.smart_shadows_nearest_n
            .store(nearest_n.clamp(0, 4), Ordering::Relaxed);
        cfg.mark_dirty();
    }

    let mut light_fade = cfg.light_fade_distance();
    if ui.slider_f32(
        "Light Fade Distance (m)",
        &mut light_fade,
        0.0..=MAX_LIGHT_FADE_DISTANCE_M,
    ) {
        cfg.set_preset(OptPreset::Custom);
        cfg.set_light_fade_distance(light_fade);
        cfg.mark_dirty();
        rendering::enqueue(RenderCommand::SetLightFadeDistance(light_fade));
    }

    if ui.atomic_checkbox(
        "SECTR CullShadows = 0 (skip off-sector shadow un-culling)",
        &cfg.sectr_cull_shadows_off,
    ) {
        cfg.set_preset(OptPreset::Custom);
        cfg.mark_dirty();
        let disable = cfg.sectr_cull_shadows_off.load(Ordering::Relaxed);
        rendering::enqueue(RenderCommand::SetSectrCullShadowsOff(disable));
    }

    ui.label(&format!(
        "Ship Lights: {} | Dynamic: {} | Cached: {} | Disabled: {} | Faded: {} | SECTR: {}/{}",
        r.lights.total_lights,
        r.lights.shadows_every_frame,
        r.lights.shadows_on_enable,
        r.lights.shadows_disabled,
        r.light_fade_applied_count,
        r.sectr_cull_shadows_disabled_count,
        r.sectr_cameras_total
    ));

    ui.horizontal(|ui| {
        if ui.button("Apply Smart Shadows Now") {
            rendering::enqueue(RenderCommand::ApplySmartShadowsNow);
        }
        if ui.button("Restore Vanilla (EveryFrame)") {
            cfg.set_preset(OptPreset::Custom);
            cfg.smart_shadows_auto.store(false, Ordering::Relaxed);
            cfg.sectr_cull_shadows_off.store(false, Ordering::Relaxed);
            cfg.set_light_fade_distance(0.0);
            cfg.mark_dirty();
            rendering::enqueue(RenderCommand::RestoreShadowsEveryFrame);
        }
        if ui.button("Refresh") {
            rendering::enqueue(RenderCommand::RefreshInspector);
        }
    });

    let configured_shadow_res = cfg.shadow_resolution_override();
    ui.horizontal(|ui| {
        ui.label("Shadow Resolution:");
        for (opt, label) in [
            (None, "Default"),
            (Some(512i32), "512"),
            (Some(1024i32), "1024"),
        ] {
            if ui.selectable_tab(label, configured_shadow_res == opt) {
                cfg.set_preset(OptPreset::Custom);
                cfg.set_shadow_resolution_override(opt);
                cfg.mark_dirty();
                rendering::enqueue(RenderCommand::SetShadowResolution(opt));
            }
        }
    });

    ui.separator();

    ui.heading("2. Offscreen Skinning (Opt-In)");
    ui.horizontal(|ui| {
        if ui.atomic_checkbox(
            "Auto Disable Offscreen Skinning (after scene load)",
            &cfg.auto_offscreen_skinning,
        ) {
            cfg.mark_dirty();
            if cfg.auto_offscreen_skinning.load(Ordering::Relaxed) {
                rendering::enqueue(RenderCommand::DisableOffscreenSkinning);
            }
        }
        if ui.button("Apply Now") {
            rendering::enqueue(RenderCommand::DisableOffscreenSkinning);
        }
        if r.offscreen_skinning_disabled_count > 0 {
            ui.label(&format!("({} meshes)", r.offscreen_skinning_disabled_count));
        }
    });

    ui.separator();

    ui.horizontal(|ui| {
        ui.heading("3. NVIDIA DLSS");
        let status = r.dlss_status_label();
        if !r.dlss_detected {
            ui.colored_label(Color32::rgb(240, 160, 80), &status);
        } else if r.dlss_mode != DlssMode::Off && r.dlss_camera_can_render {
            ui.colored_label(Color32::rgb(95, 220, 120), &status);
        } else {
            ui.label(&status);
        }
    });
    let configured_dlss = cfg.dlss_mode();
    ui.horizontal(|ui| {
        for mode in DlssMode::ALL {
            if ui.selectable_tab(mode.label(), configured_dlss == mode) {
                cfg.set_preset(OptPreset::Custom);
                cfg.set_dlss_mode(mode);
                cfg.mark_dirty();
                rendering::enqueue(RenderCommand::SetDlssMode(mode));
            }
        }
    });

    ui.separator();

    ui.heading("4. HDRP Visual Effects");
    let configured_fx = cfg.frame_settings();
    for kind in FrameSettingKind::ALL {
        let mut enabled = configured_fx.get(kind);
        if ui.checkbox(kind.label(), &mut enabled) {
            cfg.set_preset(OptPreset::Custom);
            cfg.set_frame_setting(kind, enabled);
            cfg.mark_dirty();
            rendering::enqueue(RenderCommand::SetFrameSetting {
                field: kind,
                enabled,
            });
        }
    }

    ui.separator();

    ui.heading("5. Engine Cleanup & CPU Fixes");
    if ui.atomic_checkbox(
        "Fix DetectOperables Churn (+0xB08 250ms debounce)",
        &cfg.fix_detect_operables,
    ) {
        cfg.set_preset(OptPreset::Custom);
        cfg.mark_dirty();
    }
    if ui.atomic_checkbox("Optimize NPCs (PlayerManager)", &cfg.optimize_npcs) {
        cfg.set_preset(OptPreset::Custom);
        cfg.mark_dirty();
        let en = cfg.optimize_npcs.load(Ordering::Relaxed);
        rendering::enqueue(RenderCommand::SetOptimizeNpcs(en));
    }
    let mut disable_logs = cfg.drop_all_unity_logs.load(Ordering::Relaxed)
        && cfg.drop_unity_exception_logs.load(Ordering::Relaxed);
    if ui.checkbox("Disable Unity Logs", &mut disable_logs) {
        cfg.drop_all_unity_logs
            .store(disable_logs, Ordering::Relaxed);
        cfg.drop_unity_exception_logs
            .store(disable_logs, Ordering::Relaxed);
        cfg.mark_dirty();
    }
    if ui.atomic_checkbox("Silence Grove.BTBase::Print", &cfg.silence_grove_bt_print) {
        cfg.mark_dirty();
    }
    if ui.atomic_checkbox("Fix WatchFiles", &cfg.skip_missing_watchfiles) {
        cfg.mark_dirty();
    }
    if ui.atomic_checkbox("High Background Load Priority", &cfg.high_bg_load_priority) {
        cfg.mark_dirty();
    }
    if ui.atomic_checkbox("Throttle ReflectionProbes", &cfg.throttle_reflection_probes) {
        cfg.set_preset(OptPreset::Custom);
        cfg.mark_dirty();
    }
    if ui.atomic_checkbox("Prefetch Actors Asset", &cfg.prefetch_actors_asset) {
        cfg.mark_dirty();
    }

    ui.separator();
    ui.heading("6. Garbage Collector (Boehm)");
    let cur_gc_mode = cfg.gc_mode();
    ui.horizontal(|ui| {
        ui.label("GC Mode:");
        for mode in GC_MODES {
            if ui.selectable_tab(mode.label(), cur_gc_mode == mode) {
                cfg.set_preset(OptPreset::Custom);
                cfg.set_gc_mode(mode);
                cfg.mark_dirty();
            }
        }
    });
    let mut gc_slice_ms = cfg
        .gc_time_slice_ms()
        .clamp(MIN_GC_TIME_SLICE_MS, UI_MAX_GC_TIME_SLICE_MS);
    if ui.slider_f32(
        "GC Time Slice (ms)",
        &mut gc_slice_ms,
        MIN_GC_TIME_SLICE_MS..=UI_MAX_GC_TIME_SLICE_MS,
    ) {
        cfg.set_preset(OptPreset::Custom);
        cfg.set_gc_time_slice_ms(gc_slice_ms);
        cfg.mark_dirty();
    }
    if let Some(gc) = snap.gc {
        let inc = if gc.incremental { "ON" } else { "OFF" };
        ui.label(&format!(
            "Live GC: {:.1}/{:.1} MiB | Inc: {} ({:.1} ms) | Mode: {}",
            gc.used_mib(),
            gc.heap_mib(),
            inc,
            gc.time_slice_ms(),
            gc.mode.label()
        ));
    }

    if !r.last_action.is_empty() {
        ui.separator();
        ui.label(&format!("Status: {}", r.last_action));
    }
}
