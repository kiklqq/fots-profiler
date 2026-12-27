//! Pure-Rust rendering types, Smart Shadows nearest-N ranking, and scene auto-apply debounce.

use crate::optimizations::OptPreset;
use serde::{Deserialize, Serialize};

/// Debounce delay after scene load / light array change so scene init completes before auto-apply.
pub const AUTO_APPLY_DEBOUNCE_SEC: f64 = 1.0;
/// Gentle main-thread re-evaluation interval for nearest-N dynamic shadow lights.
pub const NEAREST_EVAL_INTERVAL_SEC: f64 = 0.5;
/// Shadow fade distance multiplier relative to light fade distance (`shadowFade = fade * 0.85`).
pub const SHADOW_FADE_RATIO: f32 = 0.85;
/// Maximum configurable light fade distance in meters (0.0 = vanilla).
pub const MAX_LIGHT_FADE_DISTANCE_M: f32 = 120.0;

/// Verified HDRP visual effect `FrameSettingsField` bit indices (from `dump.cs` `TypeDefIndex: 787`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum FrameSettingKind {
    Volumetrics,
    ContactShadows,
    Ssr,
    Ssao,
    SubsurfaceScattering,
    LowResTransparent,
    DepthPrepassWithDeferredRendering,
    MotionBlur,
    DepthOfField,
    Decals,
    Distortion,
}

impl FrameSettingKind {
    pub const ALL: [FrameSettingKind; 11] = [
        Self::Volumetrics,
        Self::ContactShadows,
        Self::Ssr,
        Self::Ssao,
        Self::SubsurfaceScattering,
        Self::LowResTransparent,
        Self::DepthPrepassWithDeferredRendering,
        Self::MotionBlur,
        Self::DepthOfField,
        Self::Decals,
        Self::Distortion,
    ];

    /// Exact `FrameSettingsField` enum integer value.
    #[inline]
    pub const fn bit_index(self) -> u32 {
        match self {
            Self::DepthPrepassWithDeferredRendering => 1,
            Self::Decals => 12,
            Self::Distortion => 14,
            Self::LowResTransparent => 18,
            Self::ContactShadows => 21,
            Self::Ssr => 23,
            Self::Ssao => 24,
            Self::Volumetrics => 28,
            Self::SubsurfaceScattering => 46,
            Self::DepthOfField => 81,
            Self::MotionBlur => 82,
        }
    }

    /// Compact `0..11` bitmask slot for atomic [`FrameSettingsState`] storage on `OptConfig`.
    #[inline]
    pub const fn mask_bit(self) -> u16 {
        match self {
            Self::Volumetrics => 1 << 0,
            Self::ContactShadows => 1 << 1,
            Self::Ssr => 1 << 2,
            Self::Ssao => 1 << 3,
            Self::SubsurfaceScattering => 1 << 4,
            Self::LowResTransparent => 1 << 5,
            Self::DepthPrepassWithDeferredRendering => 1 << 6,
            Self::MotionBlur => 1 << 7,
            Self::DepthOfField => 1 << 8,
            Self::Decals => 1 << 9,
            Self::Distortion => 1 << 10,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Volumetrics => "Volumetrics",
            Self::ContactShadows => "ContactShadows",
            Self::Ssr => "SSR",
            Self::Ssao => "SSAO",
            Self::SubsurfaceScattering => "SubsurfaceScattering",
            Self::LowResTransparent => "LowResTransparent",
            Self::DepthPrepassWithDeferredRendering => "DepthPrepassWithDeferred",
            Self::MotionBlur => "MotionBlur",
            Self::DepthOfField => "DepthOfField",
            Self::Decals => "Decals",
            Self::Distortion => "Distortion",
        }
    }
}

/// Snapshot of the 11 controlled HDRP visual effect `FrameSettingsField` flags.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameSettingsState {
    pub volumetrics: bool,
    pub contact_shadows: bool,
    pub ssr: bool,
    pub ssao: bool,
    pub subsurface_scattering: bool,
    pub low_res_transparent: bool,
    pub depth_prepass_with_deferred: bool,
    pub motion_blur: bool,
    pub depth_of_field: bool,
    pub decals: bool,
    pub distortion: bool,
}

impl Default for FrameSettingsState {
    fn default() -> Self {
        Self::all_vanilla_on()
    }
}

impl FrameSettingsState {
    /// Vanilla-like full-quality HDRP effects (all FX enabled, full-res transparents).
    pub const fn all_vanilla_on() -> Self {
        Self {
            volumetrics: true,
            contact_shadows: true,
            ssr: true,
            ssao: true,
            subsurface_scattering: true,
            low_res_transparent: false,
            depth_prepass_with_deferred: true,
            motion_blur: true,
            depth_of_field: true,
            decals: true,
            distortion: true,
        }
    }

    /// Pack all 11 HDRP visual effect flags into a compact `u16` bitmask for atomic storage.
    #[inline]
    pub const fn to_bitmask(self) -> u16 {
        let mut bits = 0u16;
        if self.volumetrics {
            bits |= FrameSettingKind::Volumetrics.mask_bit();
        }
        if self.contact_shadows {
            bits |= FrameSettingKind::ContactShadows.mask_bit();
        }
        if self.ssr {
            bits |= FrameSettingKind::Ssr.mask_bit();
        }
        if self.ssao {
            bits |= FrameSettingKind::Ssao.mask_bit();
        }
        if self.subsurface_scattering {
            bits |= FrameSettingKind::SubsurfaceScattering.mask_bit();
        }
        if self.low_res_transparent {
            bits |= FrameSettingKind::LowResTransparent.mask_bit();
        }
        if self.depth_prepass_with_deferred {
            bits |= FrameSettingKind::DepthPrepassWithDeferredRendering.mask_bit();
        }
        if self.motion_blur {
            bits |= FrameSettingKind::MotionBlur.mask_bit();
        }
        if self.depth_of_field {
            bits |= FrameSettingKind::DepthOfField.mask_bit();
        }
        if self.decals {
            bits |= FrameSettingKind::Decals.mask_bit();
        }
        if self.distortion {
            bits |= FrameSettingKind::Distortion.mask_bit();
        }
        bits
    }

    /// Unpack all 11 HDRP visual effect flags from a `u16` bitmask produced by [`Self::to_bitmask`].
    #[inline]
    pub const fn from_bitmask(bits: u16) -> Self {
        Self {
            volumetrics: (bits & FrameSettingKind::Volumetrics.mask_bit()) != 0,
            contact_shadows: (bits & FrameSettingKind::ContactShadows.mask_bit()) != 0,
            ssr: (bits & FrameSettingKind::Ssr.mask_bit()) != 0,
            ssao: (bits & FrameSettingKind::Ssao.mask_bit()) != 0,
            subsurface_scattering: (bits & FrameSettingKind::SubsurfaceScattering.mask_bit()) != 0,
            low_res_transparent: (bits & FrameSettingKind::LowResTransparent.mask_bit()) != 0,
            depth_prepass_with_deferred: (bits
                & FrameSettingKind::DepthPrepassWithDeferredRendering.mask_bit())
                != 0,
            motion_blur: (bits & FrameSettingKind::MotionBlur.mask_bit()) != 0,
            depth_of_field: (bits & FrameSettingKind::DepthOfField.mask_bit()) != 0,
            decals: (bits & FrameSettingKind::Decals.mask_bit()) != 0,
            distortion: (bits & FrameSettingKind::Distortion.mask_bit()) != 0,
        }
    }

    #[inline]
    pub const fn get(&self, kind: FrameSettingKind) -> bool {
        match kind {
            FrameSettingKind::Volumetrics => self.volumetrics,
            FrameSettingKind::ContactShadows => self.contact_shadows,
            FrameSettingKind::Ssr => self.ssr,
            FrameSettingKind::Ssao => self.ssao,
            FrameSettingKind::SubsurfaceScattering => self.subsurface_scattering,
            FrameSettingKind::LowResTransparent => self.low_res_transparent,
            FrameSettingKind::DepthPrepassWithDeferredRendering => self.depth_prepass_with_deferred,
            FrameSettingKind::MotionBlur => self.motion_blur,
            FrameSettingKind::DepthOfField => self.depth_of_field,
            FrameSettingKind::Decals => self.decals,
            FrameSettingKind::Distortion => self.distortion,
        }
    }

    #[inline]
    pub fn set(&mut self, kind: FrameSettingKind, enabled: bool) {
        match kind {
            FrameSettingKind::Volumetrics => self.volumetrics = enabled,
            FrameSettingKind::ContactShadows => self.contact_shadows = enabled,
            FrameSettingKind::Ssr => self.ssr = enabled,
            FrameSettingKind::Ssao => self.ssao = enabled,
            FrameSettingKind::SubsurfaceScattering => self.subsurface_scattering = enabled,
            FrameSettingKind::LowResTransparent => self.low_res_transparent = enabled,
            FrameSettingKind::DepthPrepassWithDeferredRendering => {
                self.depth_prepass_with_deferred = enabled;
            }
            FrameSettingKind::MotionBlur => self.motion_blur = enabled,
            FrameSettingKind::DepthOfField => self.depth_of_field = enabled,
            FrameSettingKind::Decals => self.decals = enabled,
            FrameSettingKind::Distortion => self.distortion = enabled,
        }
    }
}

/// DLSS quality selection applied to `HDRenderPipelineAsset` + `HDAdditionalCameraData`.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum DlssMode {
    #[default]
    Off = 0,
    /// `deepLearningSuperSamplingQuality = 2` (Maximum Quality).
    Quality = 1,
    /// `deepLearningSuperSamplingQuality = 1` (Balanced).
    Balanced = 2,
    /// `deepLearningSuperSamplingQuality = 0` (Maximum Performance).
    Performance = 3,
}

impl DlssMode {
    /// UI display order: `Off` / `Quality` / `Balanced` / `Performance`.
    pub const ALL: [DlssMode; 4] = [Self::Off, Self::Quality, Self::Balanced, Self::Performance];

    #[inline]
    pub const fn as_raw(self) -> i32 {
        self as i32
    }

    #[inline]
    pub const fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::Quality,
            2 => Self::Balanced,
            3 => Self::Performance,
            _ => Self::Off,
        }
    }

    #[inline]
    pub const fn quality_value(self) -> Option<u32> {
        match self {
            Self::Off => None,
            Self::Performance => Some(0),
            Self::Balanced => Some(1),
            Self::Quality => Some(2),
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
        }
    }
}

/// Live counts from `Proto.GameManager.lights` (`+0x478`: `Util.HDLight[]`).
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
pub struct LightInspectorStats {
    pub total_lights: u32,
    pub shadows_every_frame: u32,
    pub shadows_on_enable: u32,
    pub shadows_on_demand: u32,
    pub shadows_disabled: u32,
}

/// Immutable snapshot of Smart Shadows, SECTR, DLSS, HDRP visual effects, and skinning state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RenderingSnapshot {
    pub lights: LightInspectorStats,
    pub smart_shadows_active: bool,
    pub smart_shadows_dynamic_count: u32,
    pub camera_found: bool,
    pub frame_settings: FrameSettingsState,
    pub custom_rendering_settings: bool,
    pub dlss_mode: DlssMode,
    /// True when `HDDynamicResolutionPlatformCapabilities::get_DLSSDetected()` returns true.
    pub dlss_detected: bool,
    /// Live `HDAdditionalCameraData.cameraCanRenderDLSS` (`+0xB8`).
    pub dlss_camera_can_render: bool,
    /// True when `HDRenderPipelineAsset` has `dynamicResolutionSettings.enabled` and `enableDLSS`.
    pub dlss_pipeline_enabled: bool,
    /// `None` = vanilla default, `Some(512)` or `Some(1024)` = safe override.
    pub shadow_resolution_override: Option<i32>,
    /// Active light fade distance cap in meters (`0.0` = vanilla).
    pub light_fade_distance: f32,
    /// Number of non-nearest ship lights currently capped with fade/volumetric culling.
    pub light_fade_applied_count: u32,
    /// Number of alive `SECTR_CullingCamera` instances enumerated via `SECTR_CullingCamera::get_All`.
    pub sectr_cameras_total: u32,
    /// Number of `SECTR_CullingCamera` instances with `CullShadows (+0x121) == 0`.
    pub sectr_cull_shadows_disabled_count: u32,
    /// Live `PlayerManager.optimizeNpcs` (`+0x53C`) state.
    pub optimize_npcs_active: bool,
    pub offscreen_skinning_disabled_count: u32,
    pub last_action: String,
}

impl RenderingSnapshot {
    /// Human-readable live DLSS status string for UI and Markdown snapshots.
    pub fn dlss_status_label(&self) -> String {
        if !self.dlss_detected {
            return "DLSS: Unavailable".to_string();
        }
        if self.dlss_mode == DlssMode::Off {
            return "DLSS: Off (Detected)".to_string();
        }
        if self.dlss_camera_can_render && self.dlss_pipeline_enabled {
            format!("DLSS: Active ({})", self.dlss_mode.label())
        } else if self.dlss_pipeline_enabled {
            format!("DLSS: Configured ({})", self.dlss_mode.label())
        } else {
            format!("DLSS: Pending ({})", self.dlss_mode.label())
        }
    }
}

/// Commands queued from the DX11 render thread and executed strictly on the Unity main thread.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum RenderCommand {
    RefreshInspector,
    ApplyPreset(OptPreset),
    RestoreVanilla,
    ApplySmartShadowsNow,
    RestoreShadowsEveryFrame,
    /// `None` = Default (disable override), `Some(512 | 1024)` = safe shadow resolution override.
    SetShadowResolution(Option<i32>),
    SetLightFadeDistance(f32),
    SetSectrCullShadowsOff(bool),
    SetFrameSetting {
        field: FrameSettingKind,
        enabled: bool,
    },
    SetDlssMode(DlssMode),
    SetOptimizeNpcs(bool),
    DisableOffscreenSkinning,
}

/// Pure-Rust candidate record for deterministic nearest-N dynamic shadow light selection.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct LightCandidate {
    pub id: usize,
    pub pos: [f32; 3],
}

/// Select up to `max_dynamic` shadow-casting lights closest to `camera_pos` by squared distance.
///
/// Non-finite coordinates are ignored; ties break deterministically by `id`.
pub fn select_nearest_n_lights(
    camera_pos: [f32; 3],
    candidates: &[LightCandidate],
    max_dynamic: usize,
) -> Vec<usize> {
    if max_dynamic == 0 || !camera_pos.iter().all(|v| v.is_finite()) {
        return Vec::new();
    }
    let cx = camera_pos[0] as f64;
    let cy = camera_pos[1] as f64;
    let cz = camera_pos[2] as f64;

    let mut scored: Vec<(f64, usize)> = candidates
        .iter()
        .filter(|c| c.pos.iter().all(|v| v.is_finite()))
        .map(|c| {
            let dx = (c.pos[0] as f64) - cx;
            let dy = (c.pos[1] as f64) - cy;
            let dz = (c.pos[2] as f64) - cz;
            (dx * dx + dy * dy + dz * dz, c.id)
        })
        .collect();

    scored.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(max_dynamic)
        .map(|(_, id)| id)
        .collect()
}

/// Identity snapshot of the live world objects that an Optimizer preset targets.
///
/// Capturing `gm_ptr`, `lights_ptr`, `alive_lights`, and `camera_ptr` ensures additive scene
/// reloads (such as `Scene -> Main Menu -> Load Save`) always trigger a clean re-apply even when
/// `LoadSceneMode.Single` never fires or the light array is populated gradually.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
pub struct WorldApplySignature {
    pub gm_ptr: usize,
    pub lights_ptr: usize,
    pub alive_lights: usize,
    pub camera_ptr: usize,
}

/// Returns `true` when transitioning out of a playable world (e.g. returning to Main Menu or
/// starting a save reload) so stale cached light/camera/SECTR pointers must be purged.
#[inline]
pub const fn should_reset_caches_on_world_transition(prev_ready: bool, cur_ready: bool) -> bool {
    prev_ready && !cur_ready
}

/// Pure-Rust debounce helper that arms a one-shot auto-apply timer whenever a playable world
/// becomes ready after Main Menu / save reload, a scene loads, or the live world signature
/// (`GameManager`, alive lights, or camera) changes.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SceneAutoApplyTracker {
    applied_signature: Option<WorldApplySignature>,
    pending_due_sec: Option<f64>,
    seen_scene_gen: u64,
    was_world_ready: bool,
}

impl SceneAutoApplyTracker {
    /// Advance tracker state on the Unity main thread; returns `true` once `world_ready` is true,
    /// alive lights are present, and the debounce window has matured.
    pub fn poll_world(
        &mut self,
        now_sec: f64,
        scene_gen: u64,
        world_ready: bool,
        world_sig: Option<WorldApplySignature>,
        debounce_sec: f64,
    ) -> bool {
        if !world_ready {
            self.was_world_ready = false;
            self.seen_scene_gen = scene_gen;
            self.applied_signature = None;
            self.pending_due_sec = None;
            return false;
        }

        if !self.was_world_ready {
            self.was_world_ready = true;
            self.seen_scene_gen = scene_gen;
            self.applied_signature = None;
            self.pending_due_sec = None;
        }

        if scene_gen != self.seen_scene_gen {
            self.seen_scene_gen = scene_gen;
            self.applied_signature = None;
            self.pending_due_sec = Some(now_sec + debounce_sec);
            return false;
        }

        let Some(sig) = world_sig.filter(|s| s.alive_lights > 0) else {
            return false;
        };

        if self.applied_signature != Some(sig) && self.pending_due_sec.is_none() {
            self.pending_due_sec = Some(now_sec + debounce_sec);
            return false;
        }

        if let Some(due) = self.pending_due_sec
            && now_sec >= due
        {
            self.pending_due_sec = None;
            self.applied_signature = Some(sig);
            return true;
        }
        false
    }

    /// Backward-compatible wrapper for callers passing `(lights_ptr, count)` with `world_ready = true`.
    pub fn poll(
        &mut self,
        now_sec: f64,
        scene_gen: u64,
        lights_sig: Option<(usize, usize)>,
        debounce_sec: f64,
    ) -> bool {
        let world_sig = lights_sig.map(|(lights_ptr, alive_lights)| WorldApplySignature {
            gm_ptr: 1,
            lights_ptr,
            alive_lights,
            camera_ptr: 1,
        });
        self.poll_world(now_sec, scene_gen, true, world_sig, debounce_sec)
    }

    pub fn mark_applied(&mut self, world_sig: Option<WorldApplySignature>) {
        if let Some(sig) = world_sig.filter(|s| s.alive_lights > 0) {
            self.applied_signature = Some(sig);
        }
        self.pending_due_sec = None;
    }
}
