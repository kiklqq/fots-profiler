use super::camera::read_bit_array_128;
use super::lights::compute_capped_fade;
use super::*;

#[test]
fn frame_settings_bit_indices_match_all_11_hdrp_visual_effects() {
    assert_eq!(FrameSettingKind::ALL.len(), 11);
    assert_eq!(
        FrameSettingKind::DepthPrepassWithDeferredRendering.bit_index(),
        1
    );
    assert_eq!(FrameSettingKind::Decals.bit_index(), 12);
    assert_eq!(FrameSettingKind::Distortion.bit_index(), 14);
    assert_eq!(FrameSettingKind::LowResTransparent.bit_index(), 18);
    assert_eq!(FrameSettingKind::ContactShadows.bit_index(), 21);
    assert_eq!(FrameSettingKind::Ssr.bit_index(), 23);
    assert_eq!(FrameSettingKind::Ssao.bit_index(), 24);
    assert_eq!(FrameSettingKind::Volumetrics.bit_index(), 28);
    assert_eq!(FrameSettingKind::SubsurfaceScattering.bit_index(), 46);
    assert_eq!(FrameSettingKind::DepthOfField.bit_index(), 81);
    assert_eq!(FrameSettingKind::MotionBlur.bit_index(), 82);
}

#[test]
fn frame_settings_state_toggles_and_dlss_telemetry_labels() {
    let mut fs = FrameSettingsState::default();
    assert!(fs.get(FrameSettingKind::Volumetrics));
    assert!(fs.get(FrameSettingKind::MotionBlur));
    assert!(fs.get(FrameSettingKind::DepthOfField));
    assert!(fs.get(FrameSettingKind::DepthPrepassWithDeferredRendering));
    assert!(!fs.get(FrameSettingKind::LowResTransparent));

    fs.set(FrameSettingKind::Volumetrics, false);
    fs.set(FrameSettingKind::SubsurfaceScattering, false);
    fs.set(FrameSettingKind::MotionBlur, false);
    fs.set(FrameSettingKind::LowResTransparent, true);
    assert!(!fs.get(FrameSettingKind::Volumetrics));
    assert!(!fs.get(FrameSettingKind::SubsurfaceScattering));
    assert!(!fs.get(FrameSettingKind::MotionBlur));
    assert!(fs.get(FrameSettingKind::LowResTransparent));
    assert!(fs.get(FrameSettingKind::Ssao));

    assert_eq!(
        DlssMode::ALL,
        [
            DlssMode::Off,
            DlssMode::Quality,
            DlssMode::Balanced,
            DlssMode::Performance,
        ]
    );
    assert_eq!(DlssMode::Off.quality_value(), None);
    assert_eq!(DlssMode::Performance.quality_value(), Some(0));
    assert_eq!(DlssMode::Balanced.quality_value(), Some(1));
    assert_eq!(DlssMode::Quality.quality_value(), Some(2));

    let mut snap = RenderingSnapshot::default();
    assert_eq!(snap.dlss_status_label(), "DLSS: Unavailable");
    snap.dlss_detected = true;
    assert_eq!(snap.dlss_status_label(), "DLSS: Off (Detected)");
    snap.dlss_mode = DlssMode::Quality;
    snap.dlss_pipeline_enabled = true;
    assert_eq!(snap.dlss_status_label(), "DLSS: Configured (Quality)");
    snap.dlss_camera_can_render = true;
    assert_eq!(snap.dlss_status_label(), "DLSS: Active (Quality)");
}

#[test]
fn compute_capped_fade_never_extends_shorter_vanilla_distances() {
    assert!((compute_capped_fade(100.0, 35.0) - 35.0).abs() < 1e-6);
    assert!((compute_capped_fade(18.0, 35.0) - 18.0).abs() < 1e-6);
    assert!((compute_capped_fade(0.0, 35.0) - 35.0).abs() < 1e-6);
    assert!((compute_capped_fade(f32::NAN, 22.0) - 22.0).abs() < 1e-6);
}

#[test]
fn select_nearest_n_lights_ranks_by_squared_distance_and_handles_edge_cases() {
    let cam = [10.0, 2.0, -5.0];
    let candidates = [
        LightCandidate {
            id: 100,
            pos: [25.0, 2.0, -5.0],
        },
        LightCandidate {
            id: 200,
            pos: [11.0, 2.0, -5.0],
        },
        LightCandidate {
            id: 300,
            pos: [10.0, 5.0, -5.0],
        },
        LightCandidate {
            id: 400,
            pos: [f32::NAN, 0.0, 0.0],
        },
        LightCandidate {
            id: 150,
            pos: [10.0, 2.0, -8.0],
        },
        LightCandidate {
            id: 500,
            pos: [10.5, 2.0, -5.0],
        },
    ];

    assert_eq!(
        select_nearest_n_lights(cam, &candidates, 0),
        Vec::<usize>::new()
    );
    assert_eq!(select_nearest_n_lights(cam, &candidates, 1), vec![500]);
    assert_eq!(select_nearest_n_lights(cam, &candidates, 2), vec![500, 200]);
    assert_eq!(
        select_nearest_n_lights(cam, &candidates, 3),
        vec![500, 200, 150]
    );
    assert_eq!(
        select_nearest_n_lights(cam, &candidates, 4),
        vec![500, 200, 150, 300]
    );
    assert_eq!(
        select_nearest_n_lights([f32::INFINITY, 0.0, 0.0], &candidates, 2),
        Vec::<usize>::new()
    );
}

#[test]
fn scene_auto_apply_tracker_debounces_1s_and_retriggers_on_scene_or_lights_change() {
    let mut tracker = SceneAutoApplyTracker::default();

    assert!(!tracker.poll(1.0, 0, None, 1.0));
    assert!(!tracker.poll(1.5, 0, Some((0x1000, 0)), 1.0));

    assert!(!tracker.poll(2.0, 0, Some((0x1000, 107)), 1.0));
    assert!(!tracker.poll(2.9, 0, Some((0x1000, 107)), 1.0));
    assert!(tracker.poll(3.0, 0, Some((0x1000, 107)), 1.0));

    assert!(!tracker.poll(4.0, 0, Some((0x1000, 107)), 1.0));

    assert!(!tracker.poll(5.0, 1, Some((0x1000, 107)), 1.0));
    assert!(!tracker.poll(5.5, 1, Some((0x2000, 96)), 1.0));
    assert!(tracker.poll(6.0, 1, Some((0x2000, 96)), 1.0));
    assert!(!tracker.poll(7.0, 1, Some((0x2000, 96)), 1.0));

    assert!(!tracker.poll(8.0, 1, Some((0x2000, 112)), 1.0));
    assert!(tracker.poll(9.0, 1, Some((0x2000, 112)), 1.0));
}

#[test]
fn scene_auto_apply_retriggers_after_main_menu_and_save_reload_even_with_same_lights_sig() {
    let mut tracker = SceneAutoApplyTracker::default();
    let sig_a = WorldApplySignature {
        gm_ptr: 0xAA00,
        lights_ptr: 0x1000,
        alive_lights: 671,
        camera_ptr: 0xCA01,
    };

    // Initial load: world_ready transitions false -> true at t=10.0, matures at t=11.0.
    assert!(!tracker.poll_world(9.0, 1, false, None, 1.0));
    assert!(!tracker.poll_world(10.0, 1, true, Some(sig_a), 1.0));
    assert!(!tracker.poll_world(10.9, 1, true, Some(sig_a), 1.0));
    assert!(tracker.poll_world(11.0, 1, true, Some(sig_a), 1.0));
    assert!(!tracker.poll_world(12.0, 1, true, Some(sig_a), 1.0));

    // Return to Main Menu (world_ready=false, additive scene_gen unchanged or incremented).
    assert!(should_reset_caches_on_world_transition(true, false));
    assert!(!should_reset_caches_on_world_transition(false, true));
    assert!(!tracker.poll_world(15.0, 1, false, None, 1.0));
    // Mid-load: additive sub-scenes streaming while loadingScenes=true -> must NOT prematurely fire!
    assert!(!tracker.poll_world(16.0, 2, false, Some(sig_a), 1.0));
    assert!(!tracker.poll_world(19.0, 3, false, Some(sig_a), 1.0));

    // Load finishes (world_ready=true) with the SAME lights_ptr & count -> MUST re-apply after 1s!
    assert!(!tracker.poll_world(20.0, 3, true, Some(sig_a), 1.0));
    assert!(!tracker.poll_world(20.9, 3, true, Some(sig_a), 1.0));
    assert!(tracker.poll_world(21.0, 3, true, Some(sig_a), 1.0));
    assert!(!tracker.poll_world(22.0, 3, true, Some(sig_a), 1.0));

    // Camera recreated (new HDAdditionalCameraData pointer) -> MUST re-apply DLSS & FrameSettings!
    let sig_new_cam = WorldApplySignature {
        camera_ptr: 0xCA02,
        ..sig_a
    };
    assert!(!tracker.poll_world(23.0, 3, true, Some(sig_new_cam), 1.0));
    assert!(tracker.poll_world(24.0, 3, true, Some(sig_new_cam), 1.0));
}

#[test]
fn read_bit_array_128_decodes_low_and_high_words() {
    let words: [u64; 2] = [
        (1u64 << 1) | (1u64 << 18) | (1u64 << 28),
        (1u64 << (81 - 64)) | (1u64 << (82 - 64)),
    ];
    let ptr = words.as_ptr() as *const u8;
    unsafe {
        assert!(read_bit_array_128(ptr, 1));
        assert!(read_bit_array_128(ptr, 18));
        assert!(read_bit_array_128(ptr, 28));
        assert!(!read_bit_array_128(ptr, 20));
        assert!(read_bit_array_128(ptr, 81));
        assert!(read_bit_array_128(ptr, 82));
        assert!(!read_bit_array_128(ptr, 94));
    }
}
