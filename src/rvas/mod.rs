//! Verified `GameAssembly.dll` RVAs and field offsets for Flight of the Swallow.
//!
//! Target binary: `GameAssembly.dll` SHA256 `4be738e2...0550` (base `0x180000000`,
//! Unity `2021.3.45f2`, IL2CPP metadata v31). Every RVA below was checked against
//! `script.json` and `zword` disassembly to verify signature and ICF-sharing status.

mod offsets;

pub use offsets::*;

use fots_modloader_sdk::generated::MethodRva;

/// Verified metadata record for a hookable or callable IL2CPP method RVA.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct VerifiedRva {
    pub name: &'static str,
    pub method: MethodRva,
    /// True only when safe to detour (non-zero, not shared with unrelated classes via ICF).
    pub hook_safe: bool,
    pub signature: &'static str,
}

impl VerifiedRva {
    #[inline]
    pub const fn new(
        name: &'static str,
        rva: usize,
        arity: usize,
        icf_shared: bool,
        signature: &'static str,
    ) -> Self {
        Self {
            name,
            method: MethodRva {
                rva,
                arity,
                icf_shared,
            },
            hook_safe: !icf_shared && rva != 0,
            signature,
        }
    }
}

// --- Safe Optimization Targets ---

pub const DEBUG_LOG_HANDLER_INTERNAL_LOG: VerifiedRva = VerifiedRva::new(
    "UnityEngine.DebugLogHandler$$Internal_Log",
    0x2AE9200,
    4,
    false,
    "void(int32_t level, int32_t options, System_String_o* msg, UnityEngine_Object_o* obj, const MethodInfo* method)",
);

pub const DEBUG_LOG_HANDLER_INTERNAL_LOG_EXCEPTION: VerifiedRva = VerifiedRva::new(
    "UnityEngine.DebugLogHandler$$Internal_LogException",
    0x2AE91B0,
    2,
    false,
    "void(System_Exception_o* ex, UnityEngine_Object_o* obj, const MethodInfo* method)",
);

pub const GROVE_BT_BASE_PRINT: VerifiedRva = VerifiedRva::new(
    "Grove.BTBase$$Print",
    0xBF1D30,
    4,
    false,
    "int32_t(Grove_BTBase_o* __this, Grove_Reader_o* r, Grove_Symbol_o _text, Grove_Symbol_o _list, const MethodInfo* method)",
);

pub const DIALOGUE_DATABASE_WATCH_FILES: VerifiedRva = VerifiedRva::new(
    "Proto.Dialogue.DialogueDatabase$$WatchFiles",
    0x9829F0,
    1,
    false,
    "void(Proto_Dialogue_DialogueDatabase_o* __this, const MethodInfo* method)",
);

pub const BRAIN_MAP_WATCH_FILES: VerifiedRva = VerifiedRva::new(
    "Grove.BrainMap$$WatchFiles",
    0xBF8B50,
    1,
    false,
    "void(Grove_BrainMap_o* __this, const MethodInfo* method)",
);

pub const ITEM_CUSTOM_CONVERSATION_WATCH_FILES: VerifiedRva = VerifiedRva::new(
    "Proto.ItemCustomConversation$$WatchFiles",
    0x80EFA0,
    1,
    false,
    "void(Proto_ItemCustomConversation_o* __this, const MethodInfo* method)",
);

pub const CHARACTER_DETECT_OPERABLES: VerifiedRva = VerifiedRva::new(
    "Proto.Character$$DetectOperables",
    0x727EB0,
    1,
    false,
    "void(Proto_Character_o* __this, const MethodInfo* method)",
);

// --- Zero-Hook Native Engine Telemetry (Unity.Profiling.ProfilerRecorder + System.GC) ---

pub const PROFILER_RECORDER_CREATE_INJECTED: VerifiedRva = VerifiedRva::new(
    "Unity.Profiling.ProfilerRecorder$$Create_Injected",
    0x2AFF980,
    4,
    false,
    "void(ProfilerRecorderHandle* statHandle, int32_t maxSampleCount, int32_t options, ProfilerRecorder* ret, const MethodInfo* method)",
);

pub const PROFILER_RECORDER_CONTROL_INJECTED: VerifiedRva = VerifiedRva::new(
    "Unity.Profiling.ProfilerRecorder$$Control_Injected",
    0x2AFF900,
    2,
    false,
    "void(ProfilerRecorder* handle, int32_t options, const MethodInfo* method)",
);

pub const PROFILER_RECORDER_GET_LAST_VALUE_INJECTED: VerifiedRva = VerifiedRva::new(
    "Unity.Profiling.ProfilerRecorder$$GetLastValue_Injected",
    0x2AFFB10,
    1,
    false,
    "int64_t(ProfilerRecorder* handle, const MethodInfo* method)",
);

pub const PROFILER_RECORDER_GET_VALID_INJECTED: VerifiedRva = VerifiedRva::new(
    "Unity.Profiling.ProfilerRecorder$$GetValid_Injected",
    0x2AFFDA0,
    1,
    false,
    "bool(ProfilerRecorder* handle, const MethodInfo* method)",
);

pub const PROFILER_RECORDER_DISPOSE: VerifiedRva = VerifiedRva::new(
    "Unity.Profiling.ProfilerRecorder$$Dispose",
    0x2AFFA40,
    1,
    false,
    "void(ProfilerRecorder* __this, const MethodInfo* method)",
);

pub const PROFILER_UNSAFE_GET_CATEGORY_DESC_INJECTED: VerifiedRva = VerifiedRva::new(
    "Unity.Profiling.LowLevel.Unsafe.ProfilerUnsafeUtility$$GetCategoryDescription_Injected",
    0x2B00300,
    2,
    false,
    "void(uint16_t categoryId, ProfilerCategoryDescription* ret, const MethodInfo* method)",
);

pub const SYSTEM_GC_COLLECTION_COUNT: VerifiedRva = VerifiedRva::new(
    "System.GC$$CollectionCount",
    0x1DE9B70,
    1,
    false,
    "int32_t(int32_t generation, const MethodInfo* method)",
);

// --- Rendering, Smart Shadows, SECTR, HDRP Camera, DLSS & Skinning Callable RVAs ---

pub const GAME_MANAGER_GET_INSTANCE: VerifiedRva = VerifiedRva::new(
    "Proto.GameManager$$get_Instance",
    0x849990,
    0,
    false,
    "Proto_GameManager_o*(const MethodInfo* method)",
);

/// Restores `Application.targetFrameRate` from `Config.targetFrameRate` (unpaused) vs
/// `Config.targetFrameRateWhenPaused` (paused). Vanilla `GoToMainMenu()` zeroes `isPaused`
/// directly without calling this, leaving `targetFrameRate` stuck at 30 FPS after reload.
pub const GAME_MANAGER_REFRESH_TARGET_FRAME_RATE: VerifiedRva = VerifiedRva::new(
    "Proto.GameManager$$RefreshTargetFrameRate",
    0x843080,
    1,
    false,
    "void(Proto_GameManager_o* __this, const MethodInfo* method)",
);

/// Property setter `set_shadowUpdateMode` (shares code with alias `SetShadowUpdateMode` on same class).
pub const HD_LIGHT_DATA_SET_SHADOW_UPDATE_MODE: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDAdditionalLightData$$set_shadowUpdateMode",
    0x2824EC0,
    2,
    false,
    "void(HDAdditionalLightData_o* __this, int32_t value, const MethodInfo* method)",
);

pub const HD_LIGHT_DATA_SET_SHADOW_RES_OVERRIDE: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDAdditionalLightData$$SetShadowResolutionOverride",
    0x2824DE0,
    2,
    false,
    "void(HDAdditionalLightData_o* __this, bool useOverride, const MethodInfo* method)",
);

pub const HD_LIGHT_DATA_SET_SHADOW_RESOLUTION: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDAdditionalLightData$$SetShadowResolution",
    0x2824E50,
    2,
    false,
    "void(HDAdditionalLightData_o* __this, int32_t resolution, const MethodInfo* method)",
);

pub const HD_LIGHT_DATA_SET_FADE_DISTANCE: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDAdditionalLightData$$set_fadeDistance",
    0x282A4C0,
    2,
    false,
    "void(HDAdditionalLightData_o* __this, float value, const MethodInfo* method)",
);

pub const HD_LIGHT_DATA_SET_SHADOW_FADE_DISTANCE: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDAdditionalLightData$$set_shadowFadeDistance",
    0x2824B50,
    2,
    false,
    "void(HDAdditionalLightData_o* __this, float value, const MethodInfo* method)",
);

pub const HD_LIGHT_DATA_SET_VOLUMETRIC_DIMMER: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDAdditionalLightData$$set_volumetricDimmer",
    0x282C2B0,
    2,
    false,
    "void(HDAdditionalLightData_o* __this, float value, const MethodInfo* method)",
);

pub const UNITY_LIGHT_GET_SHADOWS: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Light$$get_shadows",
    0x2AF2900,
    1,
    false,
    "int32_t(UnityEngine_Light_o* __this, const MethodInfo* method)",
);

pub const UNITY_LIGHT_SET_SHADOWS: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Light$$set_shadows",
    0x2AF3040,
    2,
    false,
    "void(UnityEngine_Light_o* __this, int32_t value, const MethodInfo* method)",
);

pub const CAMERA_CONTROLLER_GET_HD_CAM_DATA: VerifiedRva = VerifiedRva::new(
    "Proto.CameraController$$get_HDAdditionalCameraData",
    0x773C10,
    1,
    false,
    "HDAdditionalCameraData_o*(Proto_CameraController_o* __this, const MethodInfo* method)",
);

pub const CAMERA_GET_MAIN: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Camera$$get_main",
    0x2AE6510,
    0,
    false,
    "UnityEngine_Camera_o*(const MethodInfo* method)",
);

pub const COMPONENT_GET_TRANSFORM: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Component$$get_transform",
    0x2B1EB10,
    1,
    false,
    "UnityEngine_Transform_o*(UnityEngine_Component_o* __this, const MethodInfo* method)",
);

pub const TRANSFORM_GET_POSITION: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Transform$$get_position",
    0x2B35100,
    1,
    false,
    "UnityEngine_Vector3_o(UnityEngine_Transform_o* __this, const MethodInfo* method)",
);

/// Value-type instance method: `rcx` receives `*mut BitArray128` (unboxed pointer to struct).
pub const BIT_ARRAY_128_SET_ITEM: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.BitArray128$$set_Item",
    0x27D3A70,
    3,
    false,
    "void(UnityEngine_Rendering_BitArray128_o* __this, uint32_t index, bool value, const MethodInfo* method)",
);

/// Value-type instance method: `rcx` receives `*mut FrameSettings` (tail-calls `BitArray128::set_Item`).
pub const FRAME_SETTINGS_SET_ENABLED: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.FrameSettings$$SetEnabled",
    0x2846B60,
    3,
    false,
    "void(UnityEngine_Rendering_HighDefinition_FrameSettings_o* __this, int32_t field, bool value, const MethodInfo* method)",
);

pub const HD_RENDER_PIPELINE_GET_CURRENT_PIPELINE: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDRenderPipeline$$get_currentPipeline",
    0x293CD70,
    0,
    false,
    "HDRenderPipeline_o*(const MethodInfo* method)",
);

pub const HD_RENDER_PIPELINE_GET_ASSET: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDRenderPipeline$$get_asset",
    0x293CAC0,
    1,
    false,
    "HDRenderPipelineAsset_o*(HDRenderPipeline_o* __this, const MethodInfo* method)",
);

pub const HD_DYN_RES_CAPS_GET_DLSS_DETECTED: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDDynamicResolutionPlatformCapabilities$$get_DLSSDetected",
    0x29C3CA0,
    0,
    false,
    "bool(const MethodInfo* method)",
);

pub const SECTR_CULLING_CAMERA_GET_ALL: VerifiedRva = VerifiedRva::new(
    "SECTR_CullingCamera$$get_All",
    0xB4D300,
    0,
    false,
    "System_Collections_Generic_List_SECTR_CullingCamera__o*(const MethodInfo* method)",
);

pub const SKINNED_MESH_RENDERER_SET_UPDATE_OFFSCREEN: VerifiedRva = VerifiedRva::new(
    "UnityEngine.SkinnedMeshRenderer$$set_updateWhenOffscreen",
    0x2B06650,
    2,
    false,
    "void(UnityEngine_SkinnedMeshRenderer_o* __this, bool value, const MethodInfo* method)",
);

// --- Multiplayer Client AI Suppression Hooks (shared flag `suppress_client_ai`) ---

pub const BEHAVIOR_MANAGER_UPDATE: VerifiedRva = VerifiedRva::new(
    "BehaviorDesigner.Runtime.BehaviorManager$$Update",
    0xC32B70,
    1,
    false,
    "void(BehaviorDesigner_Runtime_BehaviorManager_o* __this, const MethodInfo* method)",
);

pub const BEHAVIOR_MANAGER_TICK: VerifiedRva = VerifiedRva::new(
    "BehaviorDesigner.Runtime.BehaviorManager$$Tick",
    0xC323B0,
    2,
    false,
    "void(BehaviorDesigner_Runtime_BehaviorManager_o* __this, BehaviorTree_o* behaviorTree, const MethodInfo* method)",
);

// --- Focused QPC Method Probes & Stutter Targets (all count=1 non-ICF in script.json) ---

/// Already hooked by `fots-sdk` bootstrap; measured via tick callback rather than double-hooked.
pub const GAME_MANAGER_UPDATE: VerifiedRva = VerifiedRva::new(
    "Proto.GameManager$$Update",
    0x848930,
    1,
    false,
    "void(Proto_GameManager_o* __this, const MethodInfo* method)",
);

pub const CHARACTER_LATE_UPDATE: VerifiedRva = VerifiedRva::new(
    "Proto.Character$$LateUpdate",
    0x73AF80,
    1,
    false,
    "void(Proto_Character_o* __this, const MethodInfo* method)",
);

/// Verified `HDRenderPipeline::Render(ScriptableRenderContext, List<Camera>)` (`count=1` in `script.json`).
pub const HD_RENDER_PIPELINE_RENDER: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDRenderPipeline$$Render",
    0x290B310,
    3,
    false,
    "void(HDRenderPipeline_o* __this, ScriptableRenderContext renderContext, List<Camera>* cameras, const MethodInfo* method)",
);

/// Verified `HDShadowManager::RenderShadows` (`count=1` in `script.json`).
pub const HD_SHADOW_MANAGER_RENDER_SHADOWS: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Rendering.HighDefinition.HDShadowManager$$RenderShadows",
    0x29832D0,
    6,
    false,
    "void(HDShadowManager_o* __this, RenderGraph_o* renderGraph, ShaderVariablesGlobal_o* globalCB, HDCamera_o* hdCamera, CullingResults* cullResults, ShadowResult_o* result, const MethodInfo* method)",
);

pub const REFLECTION_PROBE_UPDATER_REFRESH: VerifiedRva = VerifiedRva::new(
    "Proto.ReflectionProbeUpdater$$Refresh",
    0x8BAC60,
    3,
    false,
    "void(Proto_ReflectionProbeUpdater_o* __this, bool with_simple_culling, bool force, const MethodInfo* method)",
);

pub const SECTR_CULLING_CAMERA_ON_PRE_CULL: VerifiedRva = VerifiedRva::new(
    "SECTR_CullingCamera$$OnPreCull",
    0xB45140,
    1,
    false,
    "void(SECTR_CullingCamera_o* __this, const MethodInfo* method)",
);

pub const RESOURCES_UNLOAD_UNUSED_ASSETS: VerifiedRva = VerifiedRva::new(
    "UnityEngine.Resources$$UnloadUnusedAssets",
    0x2B2B430,
    0,
    false,
    "UnityEngine_AsyncOperation_o*(const MethodInfo* method)",
);

pub const GAME_MANAGER_REFRESH_SCENES: VerifiedRva = VerifiedRva::new(
    "Proto.GameManager$$RefreshScenes",
    0x842B90,
    1,
    false,
    "void(Proto_GameManager_o* __this, const MethodInfo* method)",
);

pub const GROVE_BRAIN_TICK: VerifiedRva = VerifiedRva::new(
    "Grove.Brain$$Tick",
    0xBFC0B0,
    4,
    false,
    "void(Grove_Brain_o* __this, Grove_Brain_o* master, int32_t mask, bool force, const MethodInfo* method)",
);

pub const CHARACTER_MODEL_GENERATE_DECALS: VerifiedRva = VerifiedRva::new(
    "Proto.CharacterModel$$GenerateDecals",
    0x777150,
    2,
    false,
    "void(Proto_CharacterModel_o* __this, int32_t splatType, const MethodInfo* method)",
);

pub const FPS_CUSTOM_LIGHT_UPDATE: VerifiedRva = VerifiedRva::new(
    "FPS_CustomLight$$Update",
    0x68C640,
    1,
    false,
    "void(FPS_CustomLight_o* __this, const MethodInfo* method)",
);

pub const PLAYER_MANAGER_AUTOSAVE: VerifiedRva = VerifiedRva::new(
    "Proto.PlayerManager$$Autosave",
    0x8566A0,
    1,
    false,
    "void(Proto_PlayerManager_o* __this, const MethodInfo* method)",
);

/// All hook targets installed by `fots-profiler` (excludes `GAME_MANAGER_UPDATE` owned by `fots-sdk`).
pub const ALL_HOOK_TARGETS: &[VerifiedRva] = &[
    DEBUG_LOG_HANDLER_INTERNAL_LOG,
    DEBUG_LOG_HANDLER_INTERNAL_LOG_EXCEPTION,
    GROVE_BT_BASE_PRINT,
    DIALOGUE_DATABASE_WATCH_FILES,
    BRAIN_MAP_WATCH_FILES,
    ITEM_CUSTOM_CONVERSATION_WATCH_FILES,
    CHARACTER_DETECT_OPERABLES,
    BEHAVIOR_MANAGER_UPDATE,
    BEHAVIOR_MANAGER_TICK,
    CHARACTER_LATE_UPDATE,
    HD_RENDER_PIPELINE_RENDER,
    HD_SHADOW_MANAGER_RENDER_SHADOWS,
    REFLECTION_PROBE_UPDATER_REFRESH,
    SECTR_CULLING_CAMERA_ON_PRE_CULL,
    RESOURCES_UNLOAD_UNUSED_ASSETS,
    GAME_MANAGER_REFRESH_SCENES,
    GROVE_BRAIN_TICK,
    CHARACTER_MODEL_GENERATE_DECALS,
    FPS_CUSTOM_LIGHT_UPDATE,
    PLAYER_MANAGER_AUTOSAVE,
];

/// All callable (non-hooked) `ProfilerRecorder` and telemetry RVAs.
pub const ALL_PROFILER_CALL_RVAS: &[VerifiedRva] = &[
    PROFILER_RECORDER_CREATE_INJECTED,
    PROFILER_RECORDER_CONTROL_INJECTED,
    PROFILER_RECORDER_GET_LAST_VALUE_INJECTED,
    PROFILER_RECORDER_GET_VALID_INJECTED,
    PROFILER_RECORDER_DISPOSE,
    PROFILER_UNSAFE_GET_CATEGORY_DESC_INJECTED,
    SYSTEM_GC_COLLECTION_COUNT,
];

/// All callable (non-hooked) rendering, Smart Shadows, SECTR, DLSS, HDRP camera, and skinning RVAs.
pub const ALL_RENDERING_CALL_RVAS: &[VerifiedRva] = &[
    GAME_MANAGER_GET_INSTANCE,
    GAME_MANAGER_REFRESH_TARGET_FRAME_RATE,
    HD_LIGHT_DATA_SET_SHADOW_UPDATE_MODE,
    HD_LIGHT_DATA_SET_SHADOW_RES_OVERRIDE,
    HD_LIGHT_DATA_SET_SHADOW_RESOLUTION,
    HD_LIGHT_DATA_SET_FADE_DISTANCE,
    HD_LIGHT_DATA_SET_SHADOW_FADE_DISTANCE,
    HD_LIGHT_DATA_SET_VOLUMETRIC_DIMMER,
    UNITY_LIGHT_GET_SHADOWS,
    UNITY_LIGHT_SET_SHADOWS,
    CAMERA_CONTROLLER_GET_HD_CAM_DATA,
    CAMERA_GET_MAIN,
    COMPONENT_GET_TRANSFORM,
    TRANSFORM_GET_POSITION,
    BIT_ARRAY_128_SET_ITEM,
    FRAME_SETTINGS_SET_ENABLED,
    HD_RENDER_PIPELINE_GET_CURRENT_PIPELINE,
    HD_RENDER_PIPELINE_GET_ASSET,
    HD_DYN_RES_CAPS_GET_DLSS_DETECTED,
    SECTR_CULLING_CAMERA_GET_ALL,
    SKINNED_MESH_RENDERER_SET_UPDATE_OFFSCREEN,
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_hook_targets_are_unique_nonzero_and_non_icf() {
        let mut seen = HashSet::new();
        for entry in ALL_HOOK_TARGETS {
            assert_ne!(entry.method.rva, 0, "{} has zero RVA", entry.name);
            assert!(
                !entry.method.icf_shared,
                "{} must not be marked icf_shared",
                entry.name
            );
            assert!(entry.hook_safe, "{} must be hook_safe", entry.name);
            assert!(
                seen.insert(entry.method.rva),
                "duplicate hook target RVA 0x{:X} ({})",
                entry.method.rva,
                entry.name
            );
            assert_ne!(
                entry.method.rva, GAME_MANAGER_UPDATE.method.rva,
                "must not double-hook Proto.GameManager$$Update owned by fots-sdk"
            );
        }
        assert_eq!(ALL_HOOK_TARGETS.len(), 20);
        assert_eq!(
            CHARACTER_DETECT_OPERABLES.method.rva,
            fots_modloader_sdk::generated::rvas::proto::character::DETECT_OPERABLES.rva
        );
    }

    #[test]
    fn profiler_and_rendering_call_rvas_are_nonzero_and_unique() {
        let mut seen = HashSet::new();
        for entry in ALL_PROFILER_CALL_RVAS
            .iter()
            .chain(ALL_RENDERING_CALL_RVAS.iter())
        {
            assert_ne!(entry.method.rva, 0, "{} has zero RVA", entry.name);
            assert!(!entry.method.icf_shared);
            assert!(
                seen.insert(entry.method.rva),
                "duplicate callable RVA 0x{:X} ({})",
                entry.method.rva,
                entry.name
            );
        }
    }

    #[test]
    fn dlss_and_character_offsets_match_verified_layout() {
        assert_eq!(HD_RENDER_PIPELINE_ASSET_OFFSET, 0x890);
        assert_eq!(HD_ASSET_RENDER_PIPELINE_SETTINGS_OFFSET, 0x20);
        assert_eq!(HD_SETTINGS_DYN_RES_SETTINGS_OFFSET, 0x124);
        assert_eq!(HD_ASSET_DYN_RES_ENABLED_OFFSET, 0x144);
        assert_eq!(HD_ASSET_DYN_RES_ENABLE_DLSS_OFFSET, 0x146);
        assert_eq!(HD_CAM_DATA_ANTIALIASING_OFFSET, 0x48);
        assert_eq!(HD_CAM_DATA_ALLOW_DYN_RES_OFFSET, 0x9E);
        assert_eq!(HD_CAM_DATA_ALLOW_DLSS_OFFSET, 0xA9);
        assert_eq!(HD_CAM_DATA_DLSS_USE_CUSTOM_QUALITY_OFFSET, 0xAA);
        assert_eq!(HD_CAM_DATA_DLSS_QUALITY_OFFSET, 0xAC);
        assert_eq!(HD_CAM_DATA_DLSS_USE_CUSTOM_ATTRS_OFFSET, 0xB0);
        assert_eq!(HD_CAM_DATA_DLSS_USE_OPTIMAL_SETTINGS_OFFSET, 0xB1);
        assert_eq!(HD_CAM_DATA_CAN_RENDER_DLSS_OFFSET, 0xB8);
        assert_eq!(SECTR_CULLING_CAMERA_CULL_SHADOWS_OFFSET, 0x121);
        assert_eq!(
            CHARACTER_OPERABLE_OF_INTEREST_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::character::instance::OPERABLE_OF_INTEREST
        );
        assert_eq!(
            CHARACTER_CLOSEST_COLLIDER_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::character::instance::CLOSEST_COLLIDER_TO_FOCUS
        );
        assert_eq!(
            CHARACTER_OPERABLE_HAS_CHANGED_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::character::instance::OPERABLE_HAS_CHANGED
        );
        assert_eq!(
            PLAYER_MANAGER_OPTIMIZE_NPCS_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::player_manager::instance::OPTIMIZE_NPCS
        );
        assert_eq!(
            GAME_MANAGER_IS_PLAYING_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::game_manager::instance::IS_PLAYING
        );
        assert_eq!(
            GAME_MANAGER_IS_PAUSED_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::game_manager::instance::IS_PAUSED
        );
        assert_eq!(
            GAME_MANAGER_LOADING_SCENES_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::game_manager::instance::LOADING_SCENES
        );
        assert_eq!(
            GAME_MANAGER_LOADING_GAME_OFFSET,
            fots_modloader_sdk::generated::offsets::proto::game_manager::instance::LOADING_GAME
        );
        assert_eq!(
            GAME_MANAGER_REFRESH_TARGET_FRAME_RATE.method.rva,
            fots_modloader_sdk::generated::rvas::proto::game_manager::REFRESH_TARGET_FRAME_RATE.rva
        );
        const {
            assert!(
                !fots_modloader_sdk::generated::rvas::proto::game_manager::REFRESH_TARGET_FRAME_RATE
                    .icf_shared
            );
        }
    }
}
