//! Main-thread `SECTR_CullingCamera` enumeration and `CullShadows (+0x121)` optimization.
//!
//! When Smart Shadows caches static ship lights to `OnEnable`, `SECTR_CullingCamera::_ShadowCull`
//! (`0xB4C070`) otherwise spends ~1.0–1.5 ms CPU un-culling 300–600 off-sector shadow casters
//! every frame. Setting `CullShadows (+0x121) = 0` eliminates that off-sector shadow un-culling
//! while preserving exact original values for `Restore Vanilla`.

use super::MainThreadRenderState;
use super::camera::is_unity_object_alive;
use crate::rvas;
use core::ffi::c_void;
use fots_modloader_il2cpp::{Il2CppObject, MethodInfo};
use fots_modloader_sdk::il2cpp::{Il2CppList, read_field, write_value_field};
use fots_modloader_sdk::log;

type FnSectrGetAll = unsafe extern "C" fn(method: *const MethodInfo) -> *mut Il2CppObject;

unsafe fn enumerate_sectr_cameras(module_base: usize) -> Vec<*mut Il2CppObject> {
    unsafe {
        let get_all: FnSectrGetAll = core::mem::transmute(
            (module_base + rvas::SECTR_CULLING_CAMERA_GET_ALL.method.rva) as *const c_void,
        );
        let list_ptr = get_all(core::ptr::null());
        let Some(list) = Il2CppList::<*mut Il2CppObject>::from_raw(list_ptr) else {
            return Vec::new();
        };
        list.as_slice()
            .iter()
            .copied()
            .filter(|&cam| is_unity_object_alive(cam))
            .collect()
    }
}

/// Inspect active `SECTR_CullingCamera` instances and refresh snapshot counts.
pub(super) unsafe fn inspect_sectr_cameras(module_base: usize, st: &mut MainThreadRenderState) {
    unsafe {
        let cams = enumerate_sectr_cameras(module_base);
        let mut disabled = 0u32;
        for &cam in &cams {
            let cull_shadows: u8 = read_field(cam, rvas::SECTR_CULLING_CAMERA_CULL_SHADOWS_OFFSET);
            if cull_shadows == 0 {
                disabled += 1;
            }
        }
        st.snapshot.sectr_cameras_total = cams.len() as u32;
        st.snapshot.sectr_cull_shadows_disabled_count = disabled;
    }
}

/// Disable (`disable_cull_shadows = true`) or restore (`false`) `SECTR_CullingCamera.CullShadows`
/// (`+0x121`) across all active `SECTR_CullingCamera` instances.
pub(super) unsafe fn apply_sectr_cull_shadows(
    module_base: usize,
    st: &mut MainThreadRenderState,
    disable_cull_shadows: bool,
    silent: bool,
) {
    unsafe {
        let cams = enumerate_sectr_cameras(module_base);
        let mut updated = 0u32;

        if disable_cull_shadows {
            for &cam in &cams {
                let cur: u8 = read_field(cam, rvas::SECTR_CULLING_CAMERA_CULL_SHADOWS_OFFSET);
                st.saved_sectr_cull_shadows
                    .entry(cam as usize)
                    .or_insert(cur);
                if cur != 0 {
                    write_value_field(cam, rvas::SECTR_CULLING_CAMERA_CULL_SHADOWS_OFFSET, 0u8);
                    updated += 1;
                }
            }
        } else {
            for &cam in &cams {
                if let Some(&orig) = st.saved_sectr_cull_shadows.get(&(cam as usize)) {
                    let cur: u8 = read_field(cam, rvas::SECTR_CULLING_CAMERA_CULL_SHADOWS_OFFSET);
                    if cur != orig {
                        write_value_field(
                            cam,
                            rvas::SECTR_CULLING_CAMERA_CULL_SHADOWS_OFFSET,
                            orig,
                        );
                        updated += 1;
                    }
                }
            }
        }

        inspect_sectr_cameras(module_base, st);
        if !silent {
            let state_str = if disable_cull_shadows {
                "CullShadows = 0"
            } else {
                "CullShadows restored"
            };
            st.snapshot.last_action = format!(
                "SECTR {state_str} ({updated}/{} cameras)",
                st.snapshot.sectr_cameras_total
            );
            log::log_info("profiler-render", &st.snapshot.last_action);
        }
    }
}
