//! Main-thread IL2CPP camera lookup, full HDRP DLSS activation & telemetry, extended
//! `FrameSettingsField` controls, and `PlayerManager.optimizeNpcs` synchronization.

use super::MainThreadRenderState;
use super::types::{DlssMode, FrameSettingKind, FrameSettingsState};
use crate::rvas;
use core::ffi::c_void;
use fots_modloader_il2cpp::{Il2CppObject, MethodInfo, Vector3};
use fots_modloader_sdk::generated::types;
use fots_modloader_sdk::il2cpp::invoke::CachedRvaMethod;
use fots_modloader_sdk::il2cpp::{read_field, write_value_field};
use fots_modloader_sdk::log;

static METHOD_GAME_MANAGER_REFRESH_TARGET_FRAME_RATE: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::GAME_MANAGER,
    b"RefreshTargetFrameRate\0",
    0,
    rvas::GAME_MANAGER_REFRESH_TARGET_FRAME_RATE.method.rva,
    "Proto.GameManager::RefreshTargetFrameRate",
);

type FnGetGameManagerInstance =
    unsafe extern "C" fn(method: *const MethodInfo) -> *mut Il2CppObject;
type FnGetHdCameraData =
    unsafe extern "C" fn(this: *mut Il2CppObject, method: *const MethodInfo) -> *mut Il2CppObject;
type FnGetMainCamera = unsafe extern "C" fn(method: *const MethodInfo) -> *mut Il2CppObject;
type FnGetTransform =
    unsafe extern "C" fn(this: *mut Il2CppObject, method: *const MethodInfo) -> *mut Il2CppObject;
type FnGetPosition =
    unsafe extern "C" fn(this: *mut Il2CppObject, method: *const MethodInfo) -> Vector3;
type FnBitArray128SetItem =
    unsafe extern "C" fn(this: *mut c_void, index: u32, value: bool, method: *const MethodInfo);
type FnFrameSettingsSetEnabled =
    unsafe extern "C" fn(this: *mut c_void, field: i32, value: bool, method: *const MethodInfo);
type FnGetCurrentPipeline = unsafe extern "C" fn(method: *const MethodInfo) -> *mut Il2CppObject;
type FnGetPipelineAsset =
    unsafe extern "C" fn(this: *mut Il2CppObject, method: *const MethodInfo) -> *mut Il2CppObject;
type FnGetDlssDetected = unsafe extern "C" fn(method: *const MethodInfo) -> u8;

#[derive(Copy, Clone)]
pub(super) struct SavedCameraDlssState {
    cam_ptr: usize,
    antialiasing: i32,
    allow_dyn_res: u8,
    allow_dlss: u8,
    use_custom_quality: u8,
    dlss_quality: u32,
    use_custom_attrs: u8,
    use_optimal_settings: u8,
}

#[derive(Copy, Clone)]
pub(super) struct SavedPipelineDlssState {
    asset_ptr: usize,
    dyn_res_enabled: u8,
    enable_dlss: u8,
}

#[derive(Copy, Clone)]
pub(super) struct SavedFrameSettingsState {
    cam_ptr: usize,
    custom_rendering_settings: u8,
    frame_bits: [u64; 2],
    override_mask_bits: [u64; 2],
}

#[derive(Copy, Clone)]
pub(super) struct SavedOptimizeNpcsState {
    player_ptr: usize,
    original_value: u8,
}

#[inline]
pub(super) unsafe fn is_unity_object_alive(obj: *mut Il2CppObject) -> bool {
    unsafe { fots_modloader_sdk::unity::is_unity_object_alive(obj) }
}

#[inline]
pub(super) unsafe fn read_bit_array_128(base_ptr: *const u8, bit_index: u32) -> bool {
    unsafe {
        if bit_index < 64 {
            let data1 = (base_ptr as *const u64).read_unaligned();
            ((data1 >> bit_index) & 1) != 0
        } else if bit_index < 128 {
            let data2 = (base_ptr.add(8) as *const u64).read_unaligned();
            ((data2 >> (bit_index - 64)) & 1) != 0
        } else {
            false
        }
    }
}

pub(super) unsafe fn get_game_manager(module_base: usize) -> Option<*mut Il2CppObject> {
    unsafe {
        let get_inst: FnGetGameManagerInstance = core::mem::transmute(
            (module_base + rvas::GAME_MANAGER_GET_INSTANCE.method.rva) as *const c_void,
        );
        let gm = get_inst(core::ptr::null());
        is_unity_object_alive(gm).then_some(gm)
    }
}

/// Read `(is_playing, is_paused, loading_scenes, loading_game)` from a live `Proto.GameManager`.
pub(super) unsafe fn read_game_manager_world_state(
    gm: *mut Il2CppObject,
) -> (bool, bool, bool, bool) {
    unsafe {
        let is_playing = read_field::<u8>(gm, rvas::GAME_MANAGER_IS_PLAYING_OFFSET) != 0;
        let is_paused = read_field::<u8>(gm, rvas::GAME_MANAGER_IS_PAUSED_OFFSET) != 0;
        let loading_scenes = read_field::<u8>(gm, rvas::GAME_MANAGER_LOADING_SCENES_OFFSET) != 0;
        let loading_game = read_field::<u8>(gm, rvas::GAME_MANAGER_LOADING_GAME_OFFSET) != 0;
        (is_playing, is_paused, loading_scenes, loading_game)
    }
}

/// Invoke `Proto.GameManager::RefreshTargetFrameRate()` (`0x843080`) via `il2cpp_runtime_invoke`
/// so `Application.targetFrameRate` is restored from `Config.targetFrameRate` after returning
/// from Pause Menu -> Main Menu -> Load Save (vanilla `GoToMainMenu` clears `isPaused` directly
/// without calling `RefreshTargetFrameRate`, leaving the game capped at 30 FPS / 33.33 ms).
pub(super) unsafe fn refresh_target_frame_rate(gm: *mut Il2CppObject) -> bool {
    unsafe {
        if !is_unity_object_alive(gm) {
            return false;
        }
        match METHOD_GAME_MANAGER_REFRESH_TARGET_FRAME_RATE.call0(gm) {
            Ok(_) => {
                log::log_info(
                    "profiler-render",
                    "Refreshed GameManager targetFrameRate after scene reload",
                );
                true
            }
            Err(e) => {
                log::log_warn(
                    "profiler-render",
                    format!("GameManager::RefreshTargetFrameRate failed: {e}"),
                );
                false
            }
        }
    }
}

pub(super) unsafe fn get_local_player(gm: *mut Il2CppObject) -> Option<*mut Il2CppObject> {
    unsafe {
        let player: *mut Il2CppObject = read_field(gm, rvas::GAME_MANAGER_PLAYER_OFFSET);
        is_unity_object_alive(player).then_some(player)
    }
}

pub(super) unsafe fn get_hd_camera_data(
    module_base: usize,
    gm: *mut Il2CppObject,
) -> Option<*mut Il2CppObject> {
    unsafe {
        let player = get_local_player(gm)?;
        let cam_ctrl: *mut Il2CppObject =
            read_field(player, rvas::PLAYER_MANAGER_CAMERA_CONTROLLER_OFFSET);
        if !is_unity_object_alive(cam_ctrl) {
            return None;
        }
        let get_hd_cam: FnGetHdCameraData = core::mem::transmute(
            (module_base + rvas::CAMERA_CONTROLLER_GET_HD_CAM_DATA.method.rva) as *const c_void,
        );
        let cam_data = get_hd_cam(cam_ctrl, core::ptr::null());
        is_unity_object_alive(cam_data).then_some(cam_data)
    }
}

pub(super) unsafe fn get_hdrp_asset(module_base: usize) -> Option<*mut Il2CppObject> {
    unsafe {
        let get_pipeline: FnGetCurrentPipeline = core::mem::transmute(
            (module_base + rvas::HD_RENDER_PIPELINE_GET_CURRENT_PIPELINE.method.rva)
                as *const c_void,
        );
        let pipeline = get_pipeline(core::ptr::null());
        if pipeline.is_null() {
            return None;
        }
        let get_asset: FnGetPipelineAsset = core::mem::transmute(
            (module_base + rvas::HD_RENDER_PIPELINE_GET_ASSET.method.rva) as *const c_void,
        );
        let asset = get_asset(pipeline, core::ptr::null());
        is_unity_object_alive(asset).then_some(asset)
    }
}

pub(super) unsafe fn is_dlss_detected(module_base: usize) -> bool {
    unsafe {
        let get_detected: FnGetDlssDetected = core::mem::transmute(
            (module_base + rvas::HD_DYN_RES_CAPS_GET_DLSS_DETECTED.method.rva) as *const c_void,
        );
        get_detected(core::ptr::null()) != 0
    }
}

pub(super) unsafe fn component_world_position(
    module_base: usize,
    component: *mut Il2CppObject,
) -> Option<[f32; 3]> {
    unsafe {
        if !is_unity_object_alive(component) {
            return None;
        }
        let get_tf: FnGetTransform = core::mem::transmute(
            (module_base + rvas::COMPONENT_GET_TRANSFORM.method.rva) as *const c_void,
        );
        let tf = get_tf(component, core::ptr::null());
        if !is_unity_object_alive(tf) {
            return None;
        }
        let get_pos: FnGetPosition = core::mem::transmute(
            (module_base + rvas::TRANSFORM_GET_POSITION.method.rva) as *const c_void,
        );
        let v = get_pos(tf, core::ptr::null());
        (v.x.is_finite() && v.y.is_finite() && v.z.is_finite()).then_some([v.x, v.y, v.z])
    }
}

pub(super) unsafe fn active_camera_world_position(
    module_base: usize,
    gm: *mut Il2CppObject,
) -> Option<[f32; 3]> {
    unsafe {
        if let Some(hd_cam) = get_hd_camera_data(module_base, gm)
            && let Some(pos) = component_world_position(module_base, hd_cam)
        {
            return Some(pos);
        }
        let get_main: FnGetMainCamera =
            core::mem::transmute((module_base + rvas::CAMERA_GET_MAIN.method.rva) as *const c_void);
        let main_cam = get_main(core::ptr::null());
        if is_unity_object_alive(main_cam) {
            return component_world_position(module_base, main_cam);
        }
        None
    }
}

unsafe fn ensure_frame_settings_saved(cam: *mut Il2CppObject, st: &mut MainThreadRenderState) {
    unsafe {
        let cam_addr = cam as usize;
        if st
            .saved_frame_settings
            .is_some_and(|s| s.cam_ptr == cam_addr)
        {
            return;
        }
        let custom_en: u8 = read_field(cam, rvas::HD_CAM_DATA_CUSTOM_RENDERING_SETTINGS_OFFSET);
        let fs_ptr =
            (cam as *const u8).add(rvas::HD_CAM_DATA_CUSTOM_FRAME_SETTINGS_OFFSET) as *const u64;
        let mask_ptr = (cam as *const u8).add(rvas::HD_CAM_DATA_OVERRIDE_MASK_OFFSET) as *const u64;
        st.saved_frame_settings = Some(SavedFrameSettingsState {
            cam_ptr: cam_addr,
            custom_rendering_settings: custom_en,
            frame_bits: [fs_ptr.read_unaligned(), fs_ptr.add(1).read_unaligned()],
            override_mask_bits: [mask_ptr.read_unaligned(), mask_ptr.add(1).read_unaligned()],
        });
    }
}

pub(super) unsafe fn inspect_camera(
    module_base: usize,
    gm: *mut Il2CppObject,
    st: &mut MainThreadRenderState,
) {
    unsafe {
        st.snapshot.dlss_detected = is_dlss_detected(module_base);
        if let Some(asset) = get_hdrp_asset(module_base) {
            let dyn_en: u8 = read_field(asset, rvas::HD_ASSET_DYN_RES_ENABLED_OFFSET);
            let dlss_en: u8 = read_field(asset, rvas::HD_ASSET_DYN_RES_ENABLE_DLSS_OFFSET);
            st.snapshot.dlss_pipeline_enabled = dyn_en != 0 && dlss_en != 0;
        } else {
            st.snapshot.dlss_pipeline_enabled = false;
        }

        if let Some(player) = get_local_player(gm) {
            let opt_npcs: u8 = read_field(player, rvas::PLAYER_MANAGER_OPTIMIZE_NPCS_OFFSET);
            st.snapshot.optimize_npcs_active = opt_npcs != 0;
        } else {
            st.snapshot.optimize_npcs_active = false;
        }

        let Some(cam) = get_hd_camera_data(module_base, gm) else {
            st.snapshot.camera_found = false;
            st.snapshot.dlss_camera_can_render = false;
            return;
        };
        st.snapshot.camera_found = true;
        let custom_en: u8 = read_field(cam, rvas::HD_CAM_DATA_CUSTOM_RENDERING_SETTINGS_OFFSET);
        st.snapshot.custom_rendering_settings = custom_en != 0;

        let fs_bits_ptr = (cam as *const u8).add(rvas::HD_CAM_DATA_CUSTOM_FRAME_SETTINGS_OFFSET);
        let mask_bits_ptr = (cam as *const u8).add(rvas::HD_CAM_DATA_OVERRIDE_MASK_OFFSET);
        for kind in FrameSettingKind::ALL {
            let bit = kind.bit_index();
            if custom_en != 0 && read_bit_array_128(mask_bits_ptr, bit) {
                let enabled = read_bit_array_128(fs_bits_ptr, bit);
                st.snapshot.frame_settings.set(kind, enabled);
            }
        }

        let allow_dlss: u8 = read_field(cam, rvas::HD_CAM_DATA_ALLOW_DLSS_OFFSET);
        let custom_q: u8 = read_field(cam, rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_QUALITY_OFFSET);
        let q_val: u32 = read_field(cam, rvas::HD_CAM_DATA_DLSS_QUALITY_OFFSET);
        let can_render: u8 = read_field(cam, rvas::HD_CAM_DATA_CAN_RENDER_DLSS_OFFSET);
        st.snapshot.dlss_camera_can_render = can_render != 0;
        st.snapshot.dlss_mode = if allow_dlss != 0 && custom_q != 0 {
            match q_val {
                0 => DlssMode::Performance,
                1 => DlssMode::Balanced,
                2 => DlssMode::Quality,
                _ => DlssMode::Off,
            }
        } else {
            DlssMode::Off
        };
    }
}

unsafe fn write_frame_setting_bit(
    module_base: usize,
    cam: *mut Il2CppObject,
    field: FrameSettingKind,
    enabled: bool,
) {
    unsafe {
        let mask_ptr = (cam as *mut u8).add(rvas::HD_CAM_DATA_OVERRIDE_MASK_OFFSET) as *mut c_void;
        let set_mask_bit: FnBitArray128SetItem = core::mem::transmute(
            (module_base + rvas::BIT_ARRAY_128_SET_ITEM.method.rva) as *const c_void,
        );
        set_mask_bit(mask_ptr, field.bit_index(), true, core::ptr::null());

        let fs_ptr =
            (cam as *mut u8).add(rvas::HD_CAM_DATA_CUSTOM_FRAME_SETTINGS_OFFSET) as *mut c_void;
        let set_fs_enabled: FnFrameSettingsSetEnabled = core::mem::transmute(
            (module_base + rvas::FRAME_SETTINGS_SET_ENABLED.method.rva) as *const c_void,
        );
        set_fs_enabled(fs_ptr, field.bit_index() as i32, enabled, core::ptr::null());
    }
}

pub(super) unsafe fn set_frame_setting(
    module_base: usize,
    st: &mut MainThreadRenderState,
    field: FrameSettingKind,
    enabled: bool,
) {
    unsafe {
        let Some(gm) = get_game_manager(module_base) else {
            st.snapshot.last_action = "GameManager.Instance not available".to_string();
            return;
        };
        let Some(cam) = get_hd_camera_data(module_base, gm) else {
            st.snapshot.last_action = "HDAdditionalCameraData not found".to_string();
            return;
        };
        ensure_frame_settings_saved(cam, st);
        write_value_field(cam, rvas::HD_CAM_DATA_CUSTOM_RENDERING_SETTINGS_OFFSET, 1u8);
        write_frame_setting_bit(module_base, cam, field, enabled);

        st.snapshot.custom_rendering_settings = true;
        st.snapshot.frame_settings.set(field, enabled);
        st.snapshot.last_action = format!("HDRP {} = {enabled}", field.label());
        log::log_info("profiler-render", &st.snapshot.last_action);
    }
}

pub(super) unsafe fn apply_frame_settings_state(
    module_base: usize,
    st: &mut MainThreadRenderState,
    desired: FrameSettingsState,
) {
    unsafe {
        let Some(gm) = get_game_manager(module_base) else {
            return;
        };
        let Some(cam) = get_hd_camera_data(module_base, gm) else {
            return;
        };
        ensure_frame_settings_saved(cam, st);
        write_value_field(cam, rvas::HD_CAM_DATA_CUSTOM_RENDERING_SETTINGS_OFFSET, 1u8);
        for kind in FrameSettingKind::ALL {
            write_frame_setting_bit(module_base, cam, kind, desired.get(kind));
        }
        st.snapshot.custom_rendering_settings = true;
        st.snapshot.frame_settings = desired;
    }
}

pub(super) unsafe fn restore_frame_settings_vanilla(
    module_base: usize,
    st: &mut MainThreadRenderState,
) {
    unsafe {
        let Some(gm) = get_game_manager(module_base) else {
            return;
        };
        let Some(cam) = get_hd_camera_data(module_base, gm) else {
            return;
        };
        if let Some(saved) = st.saved_frame_settings
            && saved.cam_ptr == cam as usize
        {
            write_value_field(
                cam,
                rvas::HD_CAM_DATA_CUSTOM_RENDERING_SETTINGS_OFFSET,
                saved.custom_rendering_settings,
            );
            let fs_ptr =
                (cam as *mut u8).add(rvas::HD_CAM_DATA_CUSTOM_FRAME_SETTINGS_OFFSET) as *mut u64;
            fs_ptr.write_unaligned(saved.frame_bits[0]);
            fs_ptr.add(1).write_unaligned(saved.frame_bits[1]);
            let mask_ptr = (cam as *mut u8).add(rvas::HD_CAM_DATA_OVERRIDE_MASK_OFFSET) as *mut u64;
            mask_ptr.write_unaligned(saved.override_mask_bits[0]);
            mask_ptr.add(1).write_unaligned(saved.override_mask_bits[1]);
            st.snapshot.custom_rendering_settings = saved.custom_rendering_settings != 0;
            st.snapshot.frame_settings = FrameSettingsState::all_vanilla_on();
            return;
        }
        apply_frame_settings_state(module_base, st, FrameSettingsState::all_vanilla_on());
    }
}

pub(super) unsafe fn set_dlss_mode(
    module_base: usize,
    st: &mut MainThreadRenderState,
    mode: DlssMode,
    is_auto: bool,
) {
    unsafe {
        let detected = is_dlss_detected(module_base);
        st.snapshot.dlss_detected = detected;
        if mode != DlssMode::Off && !detected {
            st.snapshot.dlss_mode = DlssMode::Off;
            st.snapshot.dlss_camera_can_render = false;
            if !is_auto {
                st.snapshot.last_action =
                    "DLSS Unavailable (not detected on GPU/driver)".to_string();
                log::log_info("profiler-render", &st.snapshot.last_action);
            }
            return;
        }

        let Some(gm) = get_game_manager(module_base) else {
            if !is_auto {
                st.snapshot.last_action = "GameManager.Instance not available".to_string();
            }
            return;
        };
        let Some(cam) = get_hd_camera_data(module_base, gm) else {
            if !is_auto {
                st.snapshot.last_action = "HDAdditionalCameraData not found".to_string();
            }
            return;
        };

        let cam_addr = cam as usize;
        if st.saved_dlss.is_none_or(|s| s.cam_ptr != cam_addr) {
            st.saved_dlss = Some(SavedCameraDlssState {
                cam_ptr: cam_addr,
                antialiasing: read_field(cam, rvas::HD_CAM_DATA_ANTIALIASING_OFFSET),
                allow_dyn_res: read_field(cam, rvas::HD_CAM_DATA_ALLOW_DYN_RES_OFFSET),
                allow_dlss: read_field(cam, rvas::HD_CAM_DATA_ALLOW_DLSS_OFFSET),
                use_custom_quality: read_field(
                    cam,
                    rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_QUALITY_OFFSET,
                ),
                dlss_quality: read_field(cam, rvas::HD_CAM_DATA_DLSS_QUALITY_OFFSET),
                use_custom_attrs: read_field(cam, rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_ATTRS_OFFSET),
                use_optimal_settings: read_field(
                    cam,
                    rvas::HD_CAM_DATA_DLSS_USE_OPTIMAL_SETTINGS_OFFSET,
                ),
            });
        }

        let asset_opt = get_hdrp_asset(module_base);
        if let Some(asset) = asset_opt {
            let asset_addr = asset as usize;
            if st
                .saved_pipeline_dlss
                .is_none_or(|s| s.asset_ptr != asset_addr)
            {
                st.saved_pipeline_dlss = Some(SavedPipelineDlssState {
                    asset_ptr: asset_addr,
                    dyn_res_enabled: read_field(asset, rvas::HD_ASSET_DYN_RES_ENABLED_OFFSET),
                    enable_dlss: read_field(asset, rvas::HD_ASSET_DYN_RES_ENABLE_DLSS_OFFSET),
                });
            }
        }

        if let Some(q) = mode.quality_value() {
            if let Some(asset) = asset_opt {
                write_value_field(asset, rvas::HD_ASSET_DYN_RES_ENABLED_OFFSET, 1u8);
                write_value_field(asset, rvas::HD_ASSET_DYN_RES_ENABLE_DLSS_OFFSET, 1u8);
                st.snapshot.dlss_pipeline_enabled = true;
            }
            write_value_field(cam, rvas::HD_CAM_DATA_ALLOW_DYN_RES_OFFSET, 1u8);
            write_value_field(cam, rvas::HD_CAM_DATA_ALLOW_DLSS_OFFSET, 1u8);
            write_value_field(cam, rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_QUALITY_OFFSET, 1u8);
            write_value_field(cam, rvas::HD_CAM_DATA_DLSS_QUALITY_OFFSET, q);
            write_value_field(cam, rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_ATTRS_OFFSET, 1u8);
            write_value_field(cam, rvas::HD_CAM_DATA_DLSS_USE_OPTIMAL_SETTINGS_OFFSET, 1u8);
            write_value_field(cam, rvas::HD_CAM_DATA_ANTIALIASING_OFFSET, 0i32);
        } else {
            if let (Some(asset), Some(saved_p)) = (asset_opt, st.saved_pipeline_dlss)
                && saved_p.asset_ptr == asset as usize
            {
                write_value_field(
                    asset,
                    rvas::HD_ASSET_DYN_RES_ENABLED_OFFSET,
                    saved_p.dyn_res_enabled,
                );
                write_value_field(
                    asset,
                    rvas::HD_ASSET_DYN_RES_ENABLE_DLSS_OFFSET,
                    saved_p.enable_dlss,
                );
                st.snapshot.dlss_pipeline_enabled =
                    saved_p.dyn_res_enabled != 0 && saved_p.enable_dlss != 0;
            }
            if let Some(saved) = st.saved_dlss {
                write_value_field(
                    cam,
                    rvas::HD_CAM_DATA_ALLOW_DYN_RES_OFFSET,
                    saved.allow_dyn_res,
                );
                write_value_field(cam, rvas::HD_CAM_DATA_ALLOW_DLSS_OFFSET, saved.allow_dlss);
                write_value_field(
                    cam,
                    rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_QUALITY_OFFSET,
                    saved.use_custom_quality,
                );
                write_value_field(
                    cam,
                    rvas::HD_CAM_DATA_DLSS_QUALITY_OFFSET,
                    saved.dlss_quality,
                );
                write_value_field(
                    cam,
                    rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_ATTRS_OFFSET,
                    saved.use_custom_attrs,
                );
                write_value_field(
                    cam,
                    rvas::HD_CAM_DATA_DLSS_USE_OPTIMAL_SETTINGS_OFFSET,
                    saved.use_optimal_settings,
                );
                write_value_field(
                    cam,
                    rvas::HD_CAM_DATA_ANTIALIASING_OFFSET,
                    saved.antialiasing,
                );
            } else {
                write_value_field(cam, rvas::HD_CAM_DATA_ALLOW_DLSS_OFFSET, 0u8);
                write_value_field(cam, rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_QUALITY_OFFSET, 0u8);
                write_value_field(cam, rvas::HD_CAM_DATA_DLSS_USE_CUSTOM_ATTRS_OFFSET, 0u8);
                write_value_field(cam, rvas::HD_CAM_DATA_DLSS_USE_OPTIMAL_SETTINGS_OFFSET, 0u8);
            }
        }

        let can_render: u8 = read_field(cam, rvas::HD_CAM_DATA_CAN_RENDER_DLSS_OFFSET);
        st.snapshot.dlss_camera_can_render = can_render != 0;
        st.snapshot.dlss_mode = mode;
        if !is_auto {
            st.snapshot.last_action = format!(
                "DLSS set to {} ({})",
                mode.label(),
                st.snapshot.dlss_status_label()
            );
            log::log_info("profiler-render", &st.snapshot.last_action);
        }
    }
}

pub(super) unsafe fn apply_optimize_npcs(
    module_base: usize,
    st: &mut MainThreadRenderState,
    enabled: bool,
    silent: bool,
) {
    unsafe {
        let Some(gm) = get_game_manager(module_base) else {
            return;
        };
        let Some(player) = get_local_player(gm) else {
            return;
        };
        let player_addr = player as usize;
        if st
            .saved_optimize_npcs
            .is_none_or(|s| s.player_ptr != player_addr)
        {
            st.saved_optimize_npcs = Some(SavedOptimizeNpcsState {
                player_ptr: player_addr,
                original_value: read_field(player, rvas::PLAYER_MANAGER_OPTIMIZE_NPCS_OFFSET),
            });
        }
        let val = if enabled {
            1u8
        } else {
            st.saved_optimize_npcs
                .filter(|s| s.player_ptr == player_addr)
                .map(|s| s.original_value)
                .unwrap_or(0u8)
        };
        write_value_field(player, rvas::PLAYER_MANAGER_OPTIMIZE_NPCS_OFFSET, val);
        st.snapshot.optimize_npcs_active = val != 0;
        if !silent {
            st.snapshot.last_action = format!("PlayerManager.optimizeNpcs = {}", val != 0);
            log::log_info("profiler-render", &st.snapshot.last_action);
        }
    }
}
