//! Main-thread Smart Shadows, ship light fade/volumetric culling, light inspector,
//! shadow resolution, and opt-in offscreen skinning controls.

use super::MainThreadRenderState;
use super::camera::{
    active_camera_world_position, component_world_position, get_hd_camera_data, inspect_camera,
    is_unity_object_alive,
};
use super::sectr::{apply_sectr_cull_shadows, inspect_sectr_cameras};
use super::types::{
    LightCandidate, LightInspectorStats, SHADOW_FADE_RATIO, WorldApplySignature,
    select_nearest_n_lights,
};
use crate::optimizations;
use crate::rvas;
use core::ffi::c_void;
use fots_modloader_il2cpp::{Il2CppObject, MethodInfo};
use fots_modloader_sdk::game::MainThread;
use fots_modloader_sdk::game::proto::GameManager;
use fots_modloader_sdk::il2cpp::{Il2CppArray, read_field, write_value_field};
use fots_modloader_sdk::log;
use std::collections::HashSet;
use std::sync::atomic::Ordering;

#[derive(Copy, Clone)]
pub(super) struct SavedLightState {
    original_shadows: i32,
    original_always_dyn: u8,
    original_fade_distance: f32,
    original_shadow_fade_distance: f32,
    original_volumetric_dimmer: f32,
}

type FnGetLightShadows =
    unsafe extern "C" fn(this: *mut Il2CppObject, method: *const MethodInfo) -> i32;
type FnSetLightShadows =
    unsafe extern "C" fn(this: *mut Il2CppObject, value: i32, method: *const MethodInfo);
type FnSetShadowUpdateMode =
    unsafe extern "C" fn(this: *mut Il2CppObject, value: i32, method: *const MethodInfo);
type FnSetShadowResOverride =
    unsafe extern "C" fn(this: *mut Il2CppObject, use_override: bool, method: *const MethodInfo);
type FnSetShadowResolution =
    unsafe extern "C" fn(this: *mut Il2CppObject, resolution: i32, method: *const MethodInfo);
type FnSetLightFloat =
    unsafe extern "C" fn(this: *mut Il2CppObject, value: f32, method: *const MethodInfo);

#[derive(Copy, Clone)]
struct LightFadeFns {
    set_fade: FnSetLightFloat,
    set_shadow_fade: FnSetLightFloat,
    set_vol_dimmer: FnSetLightFloat,
}

impl LightFadeFns {
    unsafe fn resolve(module_base: usize) -> Self {
        unsafe {
            Self {
                set_fade: core::mem::transmute::<*const c_void, FnSetLightFloat>(
                    (module_base + rvas::HD_LIGHT_DATA_SET_FADE_DISTANCE.method.rva)
                        as *const c_void,
                ),
                set_shadow_fade: core::mem::transmute::<*const c_void, FnSetLightFloat>(
                    (module_base + rvas::HD_LIGHT_DATA_SET_SHADOW_FADE_DISTANCE.method.rva)
                        as *const c_void,
                ),
                set_vol_dimmer: core::mem::transmute::<*const c_void, FnSetLightFloat>(
                    (module_base + rvas::HD_LIGHT_DATA_SET_VOLUMETRIC_DIMMER.method.rva)
                        as *const c_void,
                ),
            }
        }
    }

    unsafe fn apply(
        self,
        hd: *mut Il2CppObject,
        saved: SavedLightState,
        is_nearest: bool,
        fade_cap: f32,
    ) -> bool {
        unsafe {
            if fade_cap > 0.0 && !is_nearest {
                let target_fade = compute_capped_fade(saved.original_fade_distance, fade_cap);
                let target_shadow_fade = compute_capped_fade(
                    saved.original_shadow_fade_distance,
                    fade_cap * SHADOW_FADE_RATIO,
                );
                (self.set_fade)(hd, target_fade, core::ptr::null());
                (self.set_shadow_fade)(hd, target_shadow_fade, core::ptr::null());
                (self.set_vol_dimmer)(hd, 0.0, core::ptr::null());
                true
            } else {
                if saved.original_fade_distance.is_finite() {
                    (self.set_fade)(hd, saved.original_fade_distance, core::ptr::null());
                }
                if saved.original_shadow_fade_distance.is_finite() {
                    (self.set_shadow_fade)(
                        hd,
                        saved.original_shadow_fade_distance,
                        core::ptr::null(),
                    );
                }
                if saved.original_volumetric_dimmer.is_finite() {
                    (self.set_vol_dimmer)(hd, saved.original_volumetric_dimmer, core::ptr::null());
                }
                false
            }
        }
    }
}

/// Cap a positive finite fade distance to `cap_m` without extending lights that already fade closer.
#[inline]
pub(super) fn compute_capped_fade(orig: f32, cap_m: f32) -> f32 {
    if orig.is_finite() && orig > 0.0 {
        orig.min(cap_m)
    } else {
        cap_m
    }
}

pub(super) unsafe fn read_world_signature(
    module_base: usize,
    gm: GameManager<'_>,
) -> Option<WorldApplySignature> {
    unsafe {
        let gm_raw = gm.as_raw();
        let lights_ptr: *mut Il2CppObject = read_field(gm_raw, rvas::GAME_MANAGER_LIGHTS_OFFSET);
        let arr = Il2CppArray::<*mut Il2CppObject>::from_raw(lights_ptr)?;
        let mut alive_lights = 0usize;
        for &entry in arr.as_slice() {
            if entry.is_null() {
                continue;
            }
            let sd: *mut Il2CppObject = read_field(entry, rvas::HD_LIGHT_ENTRY_SD_OFFSET);
            let hd: *mut Il2CppObject = read_field(entry, rvas::HD_LIGHT_ENTRY_HD_OFFSET);
            if is_unity_object_alive(sd) && is_unity_object_alive(hd) {
                alive_lights += 1;
            }
        }
        let camera_ptr = get_hd_camera_data(module_base, gm).map_or(0, |c| c as usize);
        Some(WorldApplySignature {
            gm_ptr: gm_raw as usize,
            lights_ptr: lights_ptr as usize,
            alive_lights,
            camera_ptr,
        })
    }
}

unsafe fn for_each_ship_light<F>(gm: GameManager<'_>, mut f: F)
where
    F: FnMut(*mut Il2CppObject, *mut Il2CppObject),
{
    unsafe {
        let lights_ptr: *mut Il2CppObject =
            read_field(gm.as_raw(), rvas::GAME_MANAGER_LIGHTS_OFFSET);
        let Some(arr) = Il2CppArray::<*mut Il2CppObject>::from_raw(lights_ptr) else {
            return;
        };
        for &entry in arr.as_slice() {
            if entry.is_null() {
                continue;
            }
            let sd: *mut Il2CppObject = read_field(entry, rvas::HD_LIGHT_ENTRY_SD_OFFSET);
            let hd: *mut Il2CppObject = read_field(entry, rvas::HD_LIGHT_ENTRY_HD_OFFSET);
            if is_unity_object_alive(sd) && is_unity_object_alive(hd) {
                f(sd, hd);
            }
        }
    }
}

unsafe fn ensure_light_saved(
    st: &mut MainThreadRenderState,
    hd: *mut Il2CppObject,
    shadows: i32,
) -> SavedLightState {
    unsafe {
        *st.saved_lights
            .entry(hd as usize)
            .or_insert_with(|| SavedLightState {
                original_shadows: shadows,
                original_always_dyn: read_field(
                    hd,
                    rvas::HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET,
                ),
                original_fade_distance: read_field(hd, rvas::HD_LIGHT_DATA_FADE_DISTANCE_OFFSET),
                original_shadow_fade_distance: read_field(
                    hd,
                    rvas::HD_LIGHT_DATA_SHADOW_FADE_DISTANCE_OFFSET,
                ),
                original_volumetric_dimmer: read_field(
                    hd,
                    rvas::HD_LIGHT_DATA_VOLUMETRIC_DIMMER_OFFSET,
                ),
            })
    }
}

pub(super) unsafe fn refresh_inspector(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
) {
    unsafe {
        let Some(gm) = game.game_manager() else {
            st.snapshot.lights = LightInspectorStats::default();
            st.snapshot.camera_found = false;
            return;
        };

        let get_shadows: FnGetLightShadows = core::mem::transmute(
            (module_base + rvas::UNITY_LIGHT_GET_SHADOWS.method.rva) as *const c_void,
        );

        let mut counts = LightInspectorStats::default();
        for_each_ship_light(gm, |sd, hd| {
            counts.total_lights += 1;
            let shadows = get_shadows(sd, core::ptr::null());
            if shadows == 0 {
                counts.shadows_disabled += 1;
            } else {
                let mode: i32 = read_field(hd, rvas::HD_LIGHT_DATA_SHADOW_UPDATE_MODE_OFFSET);
                match mode {
                    0 => counts.shadows_every_frame += 1,
                    1 => counts.shadows_on_enable += 1,
                    2 => counts.shadows_on_demand += 1,
                    _ => counts.shadows_every_frame += 1,
                }
            }
        });
        st.snapshot.lights = counts;

        inspect_camera(module_base, gm, st);
        inspect_sectr_cameras(module_base, st);
    }
}

/// Apply Smart Shadows across all ship lights: keeps original shadow-casting lights ON, caches
/// static lights to `OnEnable (1)` + `m_AlwaysDrawDynamicShadows = 0`, keeps the nearest `N`
/// shadow lights around the active camera in `EveryFrame (0)`, applies ship light fade &
/// volumetric culling on non-nearest lights, and applies `SECTR_CullingCamera.CullShadows = 0`.
pub(super) unsafe fn apply_smart_shadows(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    now_sec: f64,
    is_auto: bool,
) {
    unsafe {
        let Some(gm) = game.game_manager() else {
            if !is_auto {
                st.snapshot.last_action = "GameManager.Instance not available".to_string();
            }
            return;
        };

        let get_shadows: FnGetLightShadows = core::mem::transmute(
            (module_base + rvas::UNITY_LIGHT_GET_SHADOWS.method.rva) as *const c_void,
        );
        let set_shadows: FnSetLightShadows = core::mem::transmute(
            (module_base + rvas::UNITY_LIGHT_SET_SHADOWS.method.rva) as *const c_void,
        );
        let set_mode: FnSetShadowUpdateMode = core::mem::transmute(
            (module_base + rvas::HD_LIGHT_DATA_SET_SHADOW_UPDATE_MODE.method.rva) as *const c_void,
        );
        let fade_fns = LightFadeFns::resolve(module_base);

        let mut all_lights: Vec<(*mut Il2CppObject, *mut Il2CppObject, bool)> = Vec::new();
        for_each_ship_light(gm, |sd, hd| {
            let shadows = get_shadows(sd, core::ptr::null());
            let saved = ensure_light_saved(st, hd, shadows);
            let effective_shadows = if shadows != 0 {
                shadows
            } else if saved.original_shadows != 0 {
                set_shadows(sd, saved.original_shadows, core::ptr::null());
                saved.original_shadows
            } else {
                0
            };
            all_lights.push((sd, hd, effective_shadows != 0));
        });

        if all_lights.is_empty() {
            return;
        }

        let cfg = optimizations::config();
        let nearest_n = cfg
            .smart_shadows_nearest_n
            .load(Ordering::Relaxed)
            .clamp(0, 4) as usize;
        let fade_cap = cfg.light_fade_distance();

        let dynamic_ids: HashSet<usize> = if nearest_n > 0 {
            if let Some(cam_pos) = active_camera_world_position(game, module_base, gm) {
                let mut candidates = Vec::new();
                for &(sd, hd, casts_shadows) in &all_lights {
                    if casts_shadows && let Some(pos) = component_world_position(game, sd) {
                        candidates.push(LightCandidate {
                            id: hd as usize,
                            pos,
                        });
                    }
                }
                select_nearest_n_lights(cam_pos, &candidates, nearest_n)
                    .into_iter()
                    .collect()
            } else {
                HashSet::new()
            }
        } else {
            HashSet::new()
        };

        let mut cached_count = 0u32;
        let mut dynamic_count = 0u32;
        let mut faded_count = 0u32;
        for &(_sd, hd, casts_shadows) in &all_lights {
            let is_nearest = dynamic_ids.contains(&(hd as usize));
            if casts_shadows {
                if is_nearest {
                    if let Some(saved) = st.saved_lights.get(&(hd as usize)).copied() {
                        write_value_field(
                            hd,
                            rvas::HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET,
                            saved.original_always_dyn,
                        );
                    }
                    set_mode(hd, 0 /* EveryFrame */, core::ptr::null());
                    dynamic_count += 1;
                } else {
                    write_value_field(hd, rvas::HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET, 0u8);
                    set_mode(hd, 1 /* OnEnable */, core::ptr::null());
                    cached_count += 1;
                }
            }
            if let Some(saved) = st.saved_lights.get(&(hd as usize)).copied()
                && fade_fns.apply(hd, saved, is_nearest, fade_cap)
            {
                faded_count += 1;
            }
        }

        st.snapshot.smart_shadows_active = true;
        st.snapshot.smart_shadows_dynamic_count = dynamic_count;
        st.snapshot.light_fade_distance = fade_cap;
        st.snapshot.light_fade_applied_count = faded_count;
        st.last_nearest_eval_sec = now_sec;
        st.last_applied_nearest_n = nearest_n;
        st.last_applied_light_fade = fade_cap;
        st.auto_tracker
            .mark_applied(read_world_signature(module_base, gm));

        if cfg.sectr_cull_shadows_off.load(Ordering::Relaxed) {
            apply_sectr_cull_shadows(module_base, st, true, true);
        }

        refresh_inspector(game, module_base, st);

        let prefix = if is_auto { "Auto " } else { "" };
        st.snapshot.last_action = format!(
            "{prefix}Smart Shadows: {cached_count} cached, {dynamic_count} dynamic, {faded_count} faded ({fade_cap:.0}m)"
        );
        log::log_info("profiler-render", &st.snapshot.last_action);
    }
}

/// Apply or restore non-nearest ship light fade & volumetric culling immediately.
pub(super) unsafe fn apply_light_fade_now(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    fade_cap: f32,
) {
    unsafe {
        let Some(gm) = game.game_manager() else {
            return;
        };
        let get_shadows: FnGetLightShadows = core::mem::transmute(
            (module_base + rvas::UNITY_LIGHT_GET_SHADOWS.method.rva) as *const c_void,
        );
        let fade_fns = LightFadeFns::resolve(module_base);

        let mut faded_count = 0u32;
        for_each_ship_light(gm, |sd, hd| {
            let shadows = get_shadows(sd, core::ptr::null());
            let saved = ensure_light_saved(st, hd, shadows);
            let mode: i32 = read_field(hd, rvas::HD_LIGHT_DATA_SHADOW_UPDATE_MODE_OFFSET);
            let is_nearest = st.snapshot.smart_shadows_active && shadows != 0 && mode == 0;
            if fade_fns.apply(hd, saved, is_nearest, fade_cap) {
                faded_count += 1;
            }
        });

        st.snapshot.light_fade_distance = fade_cap;
        st.snapshot.light_fade_applied_count = faded_count;
        st.last_applied_light_fade = fade_cap;
        st.snapshot.last_action = if fade_cap > 0.0 {
            format!("Light Fade set to {fade_cap:.0}m ({faded_count} lights capped)")
        } else {
            "Restored vanilla light fade & volumetric dimmer".to_string()
        };
        log::log_info("profiler-render", &st.snapshot.last_action);
    }
}

/// Gently re-evaluate the nearest `N` shadow-casting lights around the active camera (0.5s cadence).
/// Only updates lights that actually transition between cached and dynamic.
pub(super) unsafe fn update_nearest_dynamic_lights(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    nearest_n: usize,
    now_sec: f64,
) {
    unsafe {
        st.last_nearest_eval_sec = now_sec;
        st.last_applied_nearest_n = nearest_n;

        let Some(gm) = game.game_manager() else {
            return;
        };
        let Some(cam_pos) = active_camera_world_position(game, module_base, gm) else {
            return;
        };

        let get_shadows: FnGetLightShadows = core::mem::transmute(
            (module_base + rvas::UNITY_LIGHT_GET_SHADOWS.method.rva) as *const c_void,
        );
        let set_mode: FnSetShadowUpdateMode = core::mem::transmute(
            (module_base + rvas::HD_LIGHT_DATA_SET_SHADOW_UPDATE_MODE.method.rva) as *const c_void,
        );
        let fade_fns = LightFadeFns::resolve(module_base);

        let mut shadow_lights: Vec<(*mut Il2CppObject, *mut Il2CppObject)> = Vec::new();
        let mut candidates: Vec<LightCandidate> = Vec::new();
        for_each_ship_light(gm, |sd, hd| {
            let shadows = get_shadows(sd, core::ptr::null());
            if shadows != 0 {
                let _ = ensure_light_saved(st, hd, shadows);
                shadow_lights.push((sd, hd));
                if nearest_n > 0
                    && let Some(pos) = component_world_position(game, sd)
                {
                    candidates.push(LightCandidate {
                        id: hd as usize,
                        pos,
                    });
                }
            }
        });

        if shadow_lights.is_empty() {
            return;
        }

        let dynamic_ids: HashSet<usize> = select_nearest_n_lights(cam_pos, &candidates, nearest_n)
            .into_iter()
            .collect();
        let fade_cap = optimizations::config().light_fade_distance();

        let mut transitions = 0u32;
        let mut dynamic_count = 0u32;
        for &(_sd, hd) in &shadow_lights {
            let want_dynamic = dynamic_ids.contains(&(hd as usize));
            let cur_mode: i32 = read_field(hd, rvas::HD_LIGHT_DATA_SHADOW_UPDATE_MODE_OFFSET);
            let saved = st.saved_lights.get(&(hd as usize)).copied();
            if want_dynamic {
                dynamic_count += 1;
                if cur_mode != 0 {
                    if let Some(s) = saved {
                        write_value_field(
                            hd,
                            rvas::HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET,
                            s.original_always_dyn,
                        );
                        if fade_cap > 0.0 {
                            let _ = fade_fns.apply(hd, s, true, fade_cap);
                        }
                    }
                    set_mode(hd, 0 /* EveryFrame */, core::ptr::null());
                    transitions += 1;
                }
            } else {
                let always_dyn: u8 =
                    read_field(hd, rvas::HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET);
                if cur_mode != 1 || always_dyn != 0 {
                    write_value_field(hd, rvas::HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET, 0u8);
                    set_mode(hd, 1 /* OnEnable */, core::ptr::null());
                    if let Some(s) = saved
                        && fade_cap > 0.0
                    {
                        let _ = fade_fns.apply(hd, s, false, fade_cap);
                    }
                    transitions += 1;
                }
            }
        }

        st.snapshot.smart_shadows_dynamic_count = dynamic_count;
        if transitions > 0 {
            refresh_inspector(game, module_base, st);
        }
    }
}

pub(super) unsafe fn restore_shadows_every_frame(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    silent: bool,
) {
    unsafe {
        optimizations::config()
            .smart_shadows_auto
            .store(false, Ordering::Relaxed);
        st.snapshot.smart_shadows_active = false;
        st.snapshot.smart_shadows_dynamic_count = 0;

        let Some(gm) = game.game_manager() else {
            if !silent {
                st.snapshot.last_action = "GameManager.Instance not available".to_string();
            }
            return;
        };
        let set_shadows: FnSetLightShadows = core::mem::transmute(
            (module_base + rvas::UNITY_LIGHT_SET_SHADOWS.method.rva) as *const c_void,
        );
        let set_mode: FnSetShadowUpdateMode = core::mem::transmute(
            (module_base + rvas::HD_LIGHT_DATA_SET_SHADOW_UPDATE_MODE.method.rva) as *const c_void,
        );
        let fade_fns = LightFadeFns::resolve(module_base);

        let mut restored = 0u32;
        for_each_ship_light(gm, |sd, hd| {
            if let Some(saved) = st.saved_lights.get(&(hd as usize)).copied() {
                set_shadows(sd, saved.original_shadows, core::ptr::null());
                write_value_field(
                    hd,
                    rvas::HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET,
                    saved.original_always_dyn,
                );
                let _ = fade_fns.apply(hd, saved, false, 0.0);
            }
            set_mode(hd, 0 /* EveryFrame */, core::ptr::null());
            restored += 1;
        });
        st.snapshot.light_fade_distance = 0.0;
        st.snapshot.light_fade_applied_count = 0;
        st.last_applied_light_fade = 0.0;

        apply_sectr_cull_shadows(module_base, st, false, true);
        refresh_inspector(game, module_base, st);
        if !silent {
            st.snapshot.last_action = format!(
                "Restored {restored} lights, fade/volumetrics & SECTR CullShadows to vanilla"
            );
            log::log_info("profiler-render", &st.snapshot.last_action);
        }
    }
}

pub(super) unsafe fn set_shadow_resolution(
    game: &MainThread,
    module_base: usize,
    st: &mut MainThreadRenderState,
    res_opt: Option<i32>,
    silent: bool,
) {
    unsafe {
        let Some(gm) = game.game_manager() else {
            if !silent {
                st.snapshot.last_action = "GameManager.Instance not available".to_string();
            }
            return;
        };
        let set_ovr: FnSetShadowResOverride = core::mem::transmute(
            (module_base + rvas::HD_LIGHT_DATA_SET_SHADOW_RES_OVERRIDE.method.rva) as *const c_void,
        );
        let set_res: FnSetShadowResolution = core::mem::transmute(
            (module_base + rvas::HD_LIGHT_DATA_SET_SHADOW_RESOLUTION.method.rva) as *const c_void,
        );
        let mut count = 0u32;
        match res_opt {
            None => {
                for_each_ship_light(gm, |_sd, hd| {
                    set_ovr(hd, false, core::ptr::null());
                    count += 1;
                });
                st.snapshot.shadow_resolution_override = None;
                if !silent {
                    st.snapshot.last_action =
                        format!("Restored default shadow resolution on {count} lights");
                }
            }
            Some(res) => {
                // Hard invariant: never allow <512px (256px causes Graphics.CopyTexture mismatch errors).
                let clamped = res.clamp(512, 2048);
                for_each_ship_light(gm, |_sd, hd| {
                    set_ovr(hd, true, core::ptr::null());
                    set_res(hd, clamped, core::ptr::null());
                    count += 1;
                });
                st.snapshot.shadow_resolution_override = Some(clamped);
                if !silent {
                    st.snapshot.last_action =
                        format!("Set shadow resolution override to {clamped}px on {count} lights");
                }
            }
        }
        if !silent {
            log::log_info("profiler-render", &st.snapshot.last_action);
        }
    }
}
