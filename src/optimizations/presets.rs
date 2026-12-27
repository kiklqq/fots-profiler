//! 1-click optimization presets (`Quality` | `Balanced` (Default) | `Performance` | `Custom`).

use crate::gc_tuner::GcMode;
use crate::rendering::{DlssMode, FrameSettingsState};
use serde::{Deserialize, Serialize};

/// High-level 1-click optimizer preset selection.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum OptPreset {
    /// Maximum visual fidelity with Smart Shadows, SECTR CullShadows fix, DetectOperables fix, and DLSS Quality.
    Quality = 0,
    /// Default out-of-the-box high-FPS full-res profile (auto-applied 1s post-scene-load).
    #[default]
    Balanced = 1,
    /// Maximum FPS profile for heavy scenes and 4K/high-refresh targets.
    Performance = 2,
    /// User-customized combination or restored vanilla state.
    Custom = 3,
}

impl OptPreset {
    /// Presets selectable from the 1-click top bar in `Profiler -> Optimizer`.
    pub const SELECTABLE: [OptPreset; 3] = [Self::Quality, Self::Balanced, Self::Performance];

    #[inline]
    pub const fn as_raw(self) -> i32 {
        self as i32
    }

    #[inline]
    pub const fn from_raw(raw: i32) -> Self {
        match raw {
            0 => Self::Quality,
            1 => Self::Balanced,
            2 => Self::Performance,
            _ => Self::Custom,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::Custom => "Custom",
        }
    }

    /// Return the full verified parameter specification for a built-in preset.
    ///
    /// Returns `None` for [`OptPreset::Custom`].
    pub const fn spec(self) -> Option<PresetSpec> {
        match self {
            Self::Quality => Some(PRESET_QUALITY),
            Self::Balanced => Some(PRESET_BALANCED),
            Self::Performance => Some(PRESET_PERFORMANCE),
            Self::Custom => None,
        }
    }
}

/// Complete, invariant-checked configuration bundle for a 1-click optimization preset.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct PresetSpec {
    pub preset: OptPreset,
    pub smart_shadows_auto: bool,
    pub smart_shadows_nearest_n: i32,
    /// `None` = vanilla default, `Some(512)` = safe 512px override (never `< 512px`).
    pub shadow_resolution_override: Option<i32>,
    pub sectr_cull_shadows_off: bool,
    pub fix_detect_operables: bool,
    /// Hard invariant: always `false` in built-in presets (`SkinnedMeshRenderer.updateWhenOffscreen` untouched).
    pub auto_offscreen_skinning: bool,
    /// Preferred DLSS mode (only applied when `HDDynamicResolutionPlatformCapabilities::get_DLSSDetected()` is true).
    pub dlss_mode: DlssMode,
    pub frame_settings: FrameSettingsState,
    /// Non-nearest ship light fade cap in meters (`0.0` = vanilla).
    pub light_fade_distance: f32,
    pub throttle_reflection_probes: bool,
    pub optimize_npcs: bool,
    pub gc_mode: GcMode,
    pub gc_time_slice_ms: f32,
}

pub const PRESET_QUALITY: PresetSpec = PresetSpec {
    preset: OptPreset::Quality,
    smart_shadows_auto: true,
    smart_shadows_nearest_n: 2,
    shadow_resolution_override: None,
    sectr_cull_shadows_off: true,
    fix_detect_operables: true,
    auto_offscreen_skinning: false,
    dlss_mode: DlssMode::Quality,
    frame_settings: FrameSettingsState::all_vanilla_on(),
    light_fade_distance: 0.0,
    throttle_reflection_probes: false,
    optimize_npcs: false,
    gc_mode: GcMode::Auto,
    gc_time_slice_ms: 3.0,
};

pub const PRESET_BALANCED: PresetSpec = PresetSpec {
    preset: OptPreset::Balanced,
    smart_shadows_auto: true,
    smart_shadows_nearest_n: 1,
    shadow_resolution_override: Some(512),
    sectr_cull_shadows_off: true,
    fix_detect_operables: true,
    auto_offscreen_skinning: false,
    dlss_mode: DlssMode::Quality,
    frame_settings: FrameSettingsState {
        volumetrics: true,
        contact_shadows: false,
        ssr: true,
        ssao: true,
        subsurface_scattering: true,
        low_res_transparent: true,
        depth_prepass_with_deferred: true,
        motion_blur: false,
        depth_of_field: false,
        decals: true,
        distortion: true,
    },
    light_fade_distance: 35.0,
    throttle_reflection_probes: true,
    optimize_npcs: false,
    gc_mode: GcMode::Auto,
    gc_time_slice_ms: 2.5,
};

pub const PRESET_PERFORMANCE: PresetSpec = PresetSpec {
    preset: OptPreset::Performance,
    smart_shadows_auto: true,
    smart_shadows_nearest_n: 0,
    shadow_resolution_override: Some(512),
    sectr_cull_shadows_off: true,
    fix_detect_operables: true,
    auto_offscreen_skinning: false,
    dlss_mode: DlssMode::Performance,
    frame_settings: FrameSettingsState {
        volumetrics: false,
        contact_shadows: false,
        ssr: false,
        ssao: true,
        subsurface_scattering: true,
        low_res_transparent: true,
        depth_prepass_with_deferred: false,
        motion_blur: false,
        depth_of_field: false,
        decals: true,
        distortion: false,
    },
    light_fade_distance: 22.0,
    throttle_reflection_probes: true,
    optimize_npcs: true,
    gc_mode: GcMode::Auto,
    gc_time_slice_ms: 2.0,
};
