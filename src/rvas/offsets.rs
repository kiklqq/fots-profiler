//! Verified IL2CPP field offsets for Flight of the Swallow (`GameAssembly.dll` `4be738e2...0550`).

/// `UnityEngine.Object.m_CachedPtr` (`IntPtr`, non-zero when native Unity object is alive).
pub const UNITY_OBJECT_CACHED_PTR_OFFSET: usize = 0x10;

/// `Proto.GameManager.isPlaying` (`bool`: false in Main Menu, true while in a loaded world).
pub const GAME_MANAGER_IS_PLAYING_OFFSET: usize = 0x311;
/// `Proto.GameManager.isPaused` (`bool`: true while the pause menu is open).
pub const GAME_MANAGER_IS_PAUSED_OFFSET: usize = 0x312;
/// `Proto.GameManager.localPlayer` (`Proto.PlayerManager`).
pub const GAME_MANAGER_PLAYER_OFFSET: usize = 0x370;
/// `Proto.GameManager.lights` (`Util.HDLight[]`).
pub const GAME_MANAGER_LIGHTS_OFFSET: usize = 0x478;
/// `Proto.GameManager.loadingScenes` (`bool`: true while additive scenes are streaming in).
pub const GAME_MANAGER_LOADING_SCENES_OFFSET: usize = 0x488;
/// `Proto.GameManager.loadingGame` (`bool`: true while `LoadGame` is restoring a save).
pub const GAME_MANAGER_LOADING_GAME_OFFSET: usize = 0x489;

/// `Proto.PlayerManager.<cameraController>k__BackingField` (`Proto.CameraController`).
pub const PLAYER_MANAGER_CAMERA_CONTROLLER_OFFSET: usize = 0x310;
/// `Proto.PlayerManager.optimizeNpcs` (`bool`, matches `fots_modloader_sdk::generated::offsets::proto::player_manager::OPTIMIZE_NPCS`).
pub const PLAYER_MANAGER_OPTIMIZE_NPCS_OFFSET: usize = 0x53C;

/// `Proto.Character.operableOfInterest` (`Proto.Operable`).
pub const CHARACTER_OPERABLE_OF_INTEREST_OFFSET: usize = 0xAF8;
/// `Proto.Character.closestColliderToFocus` (`UnityEngine.Collider`).
pub const CHARACTER_CLOSEST_COLLIDER_OFFSET: usize = 0xB00;
/// `Proto.Character.operableHasChanged` (`bool`).
pub const CHARACTER_OPERABLE_HAS_CHANGED_OFFSET: usize = 0xB08;

/// `Util.HDLight.sd` (`UnityEngine.Light`).
pub const HD_LIGHT_ENTRY_SD_OFFSET: usize = 0x10;
/// `Util.HDLight.hd` (`HDAdditionalLightData`).
pub const HD_LIGHT_ENTRY_HD_OFFSET: usize = 0x18;

/// `HDAdditionalLightData.volumetricDimmer` (`float`).
pub const HD_LIGHT_DATA_VOLUMETRIC_DIMMER_OFFSET: usize = 0x34;
/// `HDAdditionalLightData.fadeDistance` (`float`).
pub const HD_LIGHT_DATA_FADE_DISTANCE_OFFSET: usize = 0x3C;
/// `HDAdditionalLightData.m_ShadowFadeDistance` (`float`).
pub const HD_LIGHT_DATA_SHADOW_FADE_DISTANCE_OFFSET: usize = 0x130;
/// `HDAdditionalLightData.m_ShadowUpdateMode` (`ShadowUpdateMode` i32: 0=EveryFrame, 1=OnEnable, 2=OnDemand).
pub const HD_LIGHT_DATA_SHADOW_UPDATE_MODE_OFFSET: usize = 0x160;
/// `HDAdditionalLightData.m_AlwaysDrawDynamicShadows` (`bool`).
pub const HD_LIGHT_DATA_ALWAYS_DRAW_DYN_SHADOWS_OFFSET: usize = 0x164;

/// `HDRenderPipeline.m_Asset` (`HDRenderPipelineAsset`).
pub const HD_RENDER_PIPELINE_ASSET_OFFSET: usize = 0x890;
/// `HDRenderPipelineAsset.m_RenderPipelineSettings` (`RenderPipelineSettings` struct).
pub const HD_ASSET_RENDER_PIPELINE_SETTINGS_OFFSET: usize = 0x20;
/// `RenderPipelineSettings.dynamicResolutionSettings` (`GlobalDynamicResolutionSettings` struct).
pub const HD_SETTINGS_DYN_RES_SETTINGS_OFFSET: usize = 0x124;
/// `HDRenderPipelineAsset.m_RenderPipelineSettings.dynamicResolutionSettings.enabled` (`bool`).
pub const HD_ASSET_DYN_RES_ENABLED_OFFSET: usize =
    HD_ASSET_RENDER_PIPELINE_SETTINGS_OFFSET + HD_SETTINGS_DYN_RES_SETTINGS_OFFSET;
/// `HDRenderPipelineAsset.m_RenderPipelineSettings.dynamicResolutionSettings.enableDLSS` (`bool`).
pub const HD_ASSET_DYN_RES_ENABLE_DLSS_OFFSET: usize = HD_ASSET_DYN_RES_ENABLED_OFFSET + 0x2;

/// `HDAdditionalCameraData.antialiasing` (`AntialiasingMode` i32: 0=None).
pub const HD_CAM_DATA_ANTIALIASING_OFFSET: usize = 0x48;
/// `HDAdditionalCameraData.allowDynamicResolution` (`bool`).
pub const HD_CAM_DATA_ALLOW_DYN_RES_OFFSET: usize = 0x9E;
/// `HDAdditionalCameraData.customRenderingSettings` (`bool`).
pub const HD_CAM_DATA_CUSTOM_RENDERING_SETTINGS_OFFSET: usize = 0x9F;
/// `HDAdditionalCameraData.allowDeepLearningSuperSampling` (`bool`).
pub const HD_CAM_DATA_ALLOW_DLSS_OFFSET: usize = 0xA9;
/// `HDAdditionalCameraData.deepLearningSuperSamplingUseCustomQualitySettings` (`bool`).
pub const HD_CAM_DATA_DLSS_USE_CUSTOM_QUALITY_OFFSET: usize = 0xAA;
/// `HDAdditionalCameraData.deepLearningSuperSamplingQuality` (`uint32_t`).
pub const HD_CAM_DATA_DLSS_QUALITY_OFFSET: usize = 0xAC;
/// `HDAdditionalCameraData.deepLearningSuperSamplingUseCustomAttributes` (`bool`).
pub const HD_CAM_DATA_DLSS_USE_CUSTOM_ATTRS_OFFSET: usize = 0xB0;
/// `HDAdditionalCameraData.deepLearningSuperSamplingUseOptimalSettings` (`bool`).
pub const HD_CAM_DATA_DLSS_USE_OPTIMAL_SETTINGS_OFFSET: usize = 0xB1;
/// `HDAdditionalCameraData.cameraCanRenderDLSS` (`bool`).
pub const HD_CAM_DATA_CAN_RENDER_DLSS_OFFSET: usize = 0xB8;
/// `HDAdditionalCameraData.m_RenderingPathCustomFrameSettings` (`FrameSettings`, `bitDatas` at +0x0).
pub const HD_CAM_DATA_CUSTOM_FRAME_SETTINGS_OFFSET: usize = 0xE8;
/// `HDAdditionalCameraData.renderingPathCustomFrameSettingsOverrideMask` (`FrameSettingsOverrideMask`, `BitArray128` at +0x0).
pub const HD_CAM_DATA_OVERRIDE_MASK_OFFSET: usize = 0x128;

/// `SECTR_CullingCamera.CullShadows` (`bool`).
pub const SECTR_CULLING_CAMERA_CULL_SHADOWS_OFFSET: usize = 0x121;
