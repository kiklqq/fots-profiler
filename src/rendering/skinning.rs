//! Main-thread opt-in offscreen skinning (`SkinnedMeshRenderer.updateWhenOffscreen = false`).
//!
//! Hard invariant: NEVER enabled by default in any preset (`auto_offscreen_skinning = false`).

use super::MainThreadRenderState;
use super::camera::is_unity_object_alive;
use crate::rvas;
use core::ffi::c_void;
use fots_modloader_il2cpp::{Il2CppObject, MethodInfo};
use fots_modloader_sdk::generated::TypeMeta;
use fots_modloader_sdk::il2cpp::Il2CppClassRef;
use fots_modloader_sdk::log;
use fots_modloader_sdk::unity::Object;

/// Local `Il2CppClassRef` descriptor for `UnityEngine.SkinnedMeshRenderer`.
struct SkinnedMeshRendererRef;

impl Il2CppClassRef for SkinnedMeshRendererRef {
    const META: TypeMeta = TypeMeta {
        assembly: "UnityEngine.CoreModule.dll",
        namespace: "UnityEngine",
        name: "SkinnedMeshRenderer",
        typedef_index: 9879,
    };
}

type FnSetUpdateWhenOffscreen =
    unsafe extern "C" fn(this: *mut Il2CppObject, value: bool, method: *const MethodInfo);

pub(super) unsafe fn apply_disable_offscreen_skinning(
    module_base: usize,
    st: &mut MainThreadRenderState,
    is_auto: bool,
) {
    unsafe {
        match Object::find_objects_of_type::<SkinnedMeshRendererRef>(true) {
            Ok(arr) => {
                let set_offscreen: FnSetUpdateWhenOffscreen = core::mem::transmute(
                    (module_base + rvas::SKINNED_MESH_RENDERER_SET_UPDATE_OFFSCREEN.method.rva)
                        as *const c_void,
                );
                let mut count = 0u32;
                for &smr in arr.as_slice() {
                    if is_unity_object_alive(smr) {
                        set_offscreen(smr, false, core::ptr::null());
                        count += 1;
                    }
                }
                st.snapshot.offscreen_skinning_disabled_count = count;
                let prefix = if is_auto { "Auto " } else { "" };
                let msg =
                    format!("{prefix}Disabled offscreen skinning on {count} SkinnedMeshRenderers");
                if !is_auto || st.snapshot.last_action.is_empty() {
                    st.snapshot.last_action = msg.clone();
                }
                log::log_info("profiler-render", msg);
            }
            Err(e) => {
                let msg = format!("FindObjectsOfType<SkinnedMeshRenderer> failed: {e}");
                if !is_auto {
                    st.snapshot.last_action = msg.clone();
                }
                log::log_error("profiler-render", msg);
            }
        }
    }
}
