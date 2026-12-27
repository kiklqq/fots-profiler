use super::*;
use crate::rendering::{DlssMode, FrameSettingKind};
use crate::rvas;
use crate::stats::log_counters;
use fots_modloader_il2cpp::{Il2CppObject, Il2CppString, MethodInfo};

#[test]
fn opt_config_defaults_match_balanced_preset_and_invariants() {
    let cfg = OptConfig::new_defaults();
    let snap = cfg.snapshot();
    assert_eq!(snap.active_preset, OptPreset::Balanced);
    assert!(!snap.probes_enabled);
    assert!(snap.smart_shadows_auto);
    assert_eq!(snap.smart_shadows_nearest_n, 1);
    assert!(snap.sectr_cull_shadows_off);
    assert!((snap.light_fade_distance - 35.0).abs() < 1e-6);
    assert!(snap.fix_detect_operables);
    assert!(!snap.optimize_npcs);
    // Hard invariant: never touch SkinnedMeshRenderer.updateWhenOffscreen by default.
    assert!(!snap.auto_offscreen_skinning);
    assert!(snap.drop_all_unity_logs);
    assert!(snap.drop_unity_exception_logs);
    assert!(snap.silence_grove_bt_print);
    assert!(snap.skip_missing_watchfiles);
    assert!(snap.high_bg_load_priority);
    assert!(snap.throttle_reflection_probes);
    assert!(!snap.prefetch_actors_asset);
    assert!(snap.suppress_client_ai_enabled);
    assert_eq!(snap.gc_mode, GcMode::Auto);
    assert!((snap.gc_time_slice_ms - 2.5).abs() < 1e-6);

    cfg.smart_shadows_auto.store(false, Ordering::Relaxed);
    cfg.smart_shadows_nearest_n.store(4, Ordering::Relaxed);
    cfg.set_light_fade_distance(50.0);
    cfg.set_gc_mode(GcMode::Manual);
    cfg.set_gc_time_slice_ms(4.5);

    let snap2 = cfg.snapshot();
    assert!(!snap2.smart_shadows_auto);
    assert_eq!(snap2.smart_shadows_nearest_n, 4);
    assert!((snap2.light_fade_distance - 50.0).abs() < 1e-6);
    assert_eq!(snap2.gc_mode, GcMode::Manual);
    assert!((snap2.gc_time_slice_ms - 4.5).abs() < 1e-6);
}

#[test]
fn all_three_presets_match_spec_and_enforce_hard_invariants() {
    let q = OptPreset::Quality.spec().expect("Quality spec");
    assert_eq!(q.smart_shadows_nearest_n, 2);
    assert_eq!(q.shadow_resolution_override, None);
    assert!(q.sectr_cull_shadows_off);
    assert!(q.fix_detect_operables);
    assert!(!q.auto_offscreen_skinning);
    assert_eq!(q.dlss_mode, DlssMode::Quality);
    assert!((q.light_fade_distance - 0.0).abs() < 1e-6);
    assert!(!q.throttle_reflection_probes);
    assert!(!q.optimize_npcs);
    assert_eq!(q.gc_mode, GcMode::Auto);
    assert!((q.gc_time_slice_ms - 3.0).abs() < 1e-6);
    assert!(q.frame_settings.get(FrameSettingKind::Volumetrics));
    assert!(q.frame_settings.get(FrameSettingKind::ContactShadows));
    assert!(q.frame_settings.get(FrameSettingKind::MotionBlur));
    assert!(q.frame_settings.get(FrameSettingKind::DepthOfField));
    assert!(!q.frame_settings.get(FrameSettingKind::LowResTransparent));

    let b = OptPreset::Balanced.spec().expect("Balanced spec");
    assert_eq!(b.smart_shadows_nearest_n, 1);
    assert_eq!(b.shadow_resolution_override, Some(512));
    assert!(b.sectr_cull_shadows_off);
    assert!(b.fix_detect_operables);
    assert!(!b.auto_offscreen_skinning);
    assert_eq!(b.dlss_mode, DlssMode::Quality);
    assert!((b.light_fade_distance - 35.0).abs() < 1e-6);
    assert!(b.throttle_reflection_probes);
    assert!(!b.optimize_npcs);
    assert_eq!(b.gc_mode, GcMode::Auto);
    assert!((b.gc_time_slice_ms - 2.5).abs() < 1e-6);
    assert!(b.frame_settings.get(FrameSettingKind::Volumetrics));
    assert!(b.frame_settings.get(FrameSettingKind::Ssr));
    assert!(b.frame_settings.get(FrameSettingKind::Ssao));
    assert!(b.frame_settings.get(FrameSettingKind::SubsurfaceScattering));
    assert!(!b.frame_settings.get(FrameSettingKind::ContactShadows));
    assert!(!b.frame_settings.get(FrameSettingKind::MotionBlur));
    assert!(!b.frame_settings.get(FrameSettingKind::DepthOfField));
    assert!(b.frame_settings.get(FrameSettingKind::LowResTransparent));

    let p = OptPreset::Performance.spec().expect("Performance spec");
    assert_eq!(p.smart_shadows_nearest_n, 0);
    assert_eq!(p.shadow_resolution_override, Some(512));
    assert!(p.sectr_cull_shadows_off);
    assert!(p.fix_detect_operables);
    assert!(!p.auto_offscreen_skinning);
    assert_eq!(p.dlss_mode, DlssMode::Performance);
    assert!((p.light_fade_distance - 22.0).abs() < 1e-6);
    assert!(p.throttle_reflection_probes);
    assert!(p.optimize_npcs);
    assert_eq!(p.gc_mode, GcMode::Auto);
    assert!((p.gc_time_slice_ms - 2.0).abs() < 1e-6);
    assert!(!p.frame_settings.get(FrameSettingKind::Volumetrics));
    assert!(!p.frame_settings.get(FrameSettingKind::ContactShadows));
    assert!(!p.frame_settings.get(FrameSettingKind::Ssr));
    assert!(!p.frame_settings.get(FrameSettingKind::MotionBlur));
    assert!(!p.frame_settings.get(FrameSettingKind::DepthOfField));
    assert!(!p.frame_settings.get(FrameSettingKind::Distortion));
    assert!(
        !p.frame_settings
            .get(FrameSettingKind::DepthPrepassWithDeferredRendering)
    );
    assert!(p.frame_settings.get(FrameSettingKind::LowResTransparent));

    // Verify apply_preset + restore_vanilla round-trip on an isolated OptConfig.
    let cfg = OptConfig::new_defaults();
    for preset in OptPreset::SELECTABLE {
        let spec = preset.spec().unwrap();
        assert!(!spec.auto_offscreen_skinning);
        if let Some(res) = spec.shadow_resolution_override {
            assert!(
                res >= 512,
                "preset {} must never force <512px",
                preset.label()
            );
        }
        cfg.apply_preset(preset);
        let snap = cfg.snapshot();
        assert_eq!(snap.active_preset, preset);
        assert_eq!(snap.smart_shadows_nearest_n, spec.smart_shadows_nearest_n);
        assert_eq!(snap.sectr_cull_shadows_off, spec.sectr_cull_shadows_off);
        assert!((snap.light_fade_distance - spec.light_fade_distance).abs() < 1e-6);
        assert_eq!(snap.optimize_npcs, spec.optimize_npcs);
        assert!(!snap.auto_offscreen_skinning);
        assert_eq!(cfg.dlss_mode(), spec.dlss_mode);
        assert_eq!(
            cfg.shadow_resolution_override(),
            spec.shadow_resolution_override
        );
        assert_eq!(cfg.frame_settings(), spec.frame_settings);
        assert!(cfg.has_custom_frame_settings());
    }

    cfg.restore_vanilla();
    let v = cfg.snapshot();
    assert_eq!(v.active_preset, OptPreset::Custom);
    assert!(!v.smart_shadows_auto);
    assert!(!v.sectr_cull_shadows_off);
    assert!((v.light_fade_distance - 0.0).abs() < 1e-6);
    assert!(!v.fix_detect_operables);
    assert!(!v.optimize_npcs);
    assert!(!v.throttle_reflection_probes);
    assert_eq!(v.gc_mode, GcMode::Auto);
    assert!((v.gc_time_slice_ms - DEFAULT_GC_TIME_SLICE_MS).abs() < 1e-6);
    assert_eq!(cfg.dlss_mode(), DlssMode::Off);
    assert_eq!(cfg.shadow_resolution_override(), None);
    assert!(!cfg.has_custom_frame_settings());
    assert_eq!(
        cfg.frame_settings(),
        crate::rendering::FrameSettingsState::all_vanilla_on()
    );
}

#[test]
fn detect_operables_debounce_suppresses_within_250ms_and_passes_real_changes() {
    let mut tracker = OperableDebounceTracker::default();
    let ch_a = 0x1000;
    let ch_b = 0x2000;

    // First call with unchanged (op, col) allows refresh and starts the 250 ms timer.
    assert!(!tracker.should_suppress(ch_a, 0xAA, 0xBB, 0xAA, 0xBB, 1000.0));
    // Repeated identical pairs within <250 ms are suppressed.
    assert!(tracker.should_suppress(ch_a, 0xAA, 0xBB, 0xAA, 0xBB, 1016.0));
    assert!(tracker.should_suppress(ch_a, 0xAA, 0xBB, 0xAA, 0xBB, 1249.9));
    // Independent character B is not blocked by character A's timer.
    assert!(!tracker.should_suppress(ch_b, 0xAA, 0xBB, 0xAA, 0xBB, 1050.0));
    assert!(tracker.should_suppress(ch_b, 0xAA, 0xBB, 0xAA, 0xBB, 1100.0));
    // At >=250 ms elapsed, periodic refresh is allowed and restarts the 250 ms window.
    assert!(!tracker.should_suppress(ch_a, 0xAA, 0xBB, 0xAA, 0xBB, 1250.0));
    assert!(tracker.should_suppress(ch_a, 0xAA, 0xBB, 0xAA, 0xBB, 1300.0));
    // Actual change in operableOfInterest passes immediately and resets window.
    assert!(!tracker.should_suppress(ch_a, 0xAA, 0xBB, 0xCC, 0xBB, 1310.0));
    assert!(tracker.should_suppress(ch_a, 0xCC, 0xBB, 0xCC, 0xBB, 1400.0));
    // Actual change in closestColliderToFocus passes immediately too.
    assert!(!tracker.should_suppress(ch_a, 0xCC, 0xBB, 0xCC, 0xDD, 1410.0));
    assert!(tracker.should_suppress(ch_a, 0xCC, 0xDD, 0xCC, 0xDD, 1500.0));
}

#[test]
fn detect_operables_detour_clears_redundant_flag_and_counts_suppressions() {
    #[repr(C, align(8))]
    struct FakeCharacter {
        raw: [u8; 0xB20],
    }

    unsafe extern "C-unwind" fn fake_orig_detect(
        this: *mut Il2CppObject,
        _method: *const MethodInfo,
    ) {
        unsafe {
            // Simulate vanilla bug: leaves operable/collider unchanged but sets +0xB08 = 1.
            let p = (this as *mut u8).add(rvas::CHARACTER_OPERABLE_HAS_CHANGED_OFFSET);
            *p = 1;
        }
    }

    detect_operables::reset_tracker();
    let prev = detect_operables::ORIG_DETECT_OPERABLES
        .swap(fake_orig_detect as *const () as usize, Ordering::AcqRel);
    let prev_flag = config().fix_detect_operables.swap(true, Ordering::AcqRel);

    let mut ch = FakeCharacter { raw: [0u8; 0xB20] };
    let ptr = (&mut ch as *mut FakeCharacter) as *mut Il2CppObject;
    unsafe {
        *((ptr as *mut u8).add(rvas::CHARACTER_OPERABLE_OF_INTEREST_OFFSET) as *mut usize) = 0x1234;
        *((ptr as *mut u8).add(rvas::CHARACTER_CLOSEST_COLLIDER_OFFSET) as *mut usize) = 0x5678;
    }

    let before = log_counters()
        .detect_operables_suppressed
        .load(Ordering::Relaxed);

    unsafe {
        // First call allows refresh (+0xB08 stays 1).
        detect_operables::detour_detect_operables(ptr, core::ptr::null());
        assert_eq!(ch.raw[rvas::CHARACTER_OPERABLE_HAS_CHANGED_OFFSET], 1);
        // Immediate second call with unchanged (op, col) clears +0xB08 to 0 and increments counter.
        detect_operables::detour_detect_operables(ptr, core::ptr::null());
        assert_eq!(ch.raw[rvas::CHARACTER_OPERABLE_HAS_CHANGED_OFFSET], 0);
    }

    let after = log_counters()
        .detect_operables_suppressed
        .load(Ordering::Relaxed);
    assert_eq!(after, before + 1);

    config()
        .fix_detect_operables
        .store(prev_flag, Ordering::Release);
    detect_operables::ORIG_DETECT_OPERABLES.store(prev, Ordering::Release);
    detect_operables::reset_tracker();
}

#[test]
fn internal_log_and_exception_detours_respect_drop_and_fallback_flags() {
    use std::sync::atomic::AtomicUsize;

    static CALL_COUNT: AtomicUsize = AtomicUsize::new(0);
    static LAST_OPTIONS: AtomicI32 = AtomicI32::new(-1);
    static EXC_CALL_COUNT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C-unwind" fn fake_orig_log(
        _level: i32,
        options: i32,
        _msg: *mut Il2CppString,
        _obj: *mut Il2CppObject,
        _method: *const MethodInfo,
    ) {
        CALL_COUNT.fetch_add(1, Ordering::Relaxed);
        LAST_OPTIONS.store(options, Ordering::Relaxed);
    }

    unsafe extern "C-unwind" fn fake_orig_exc(
        _ex: *mut Il2CppObject,
        _obj: *mut Il2CppObject,
        _method: *const MethodInfo,
    ) {
        EXC_CALL_COUNT.fetch_add(1, Ordering::Relaxed);
    }

    let prev_log = ORIG_INTERNAL_LOG.swap(fake_orig_log as *const () as usize, Ordering::AcqRel);
    let prev_exc =
        ORIG_INTERNAL_LOG_EXCEPTION.swap(fake_orig_exc as *const () as usize, Ordering::AcqRel);

    let cfg = config();
    let lc = log_counters();
    let before_total = lc.logs_total.load(Ordering::Relaxed);
    let before_dropped = lc.logs_dropped.load(Ordering::Relaxed);
    let before_exc_total = lc.exceptions_total.load(Ordering::Relaxed);
    let before_exc_dropped = lc.exceptions_dropped.load(Ordering::Relaxed);

    cfg.drop_all_unity_logs.store(true, Ordering::Relaxed);
    cfg.drop_unity_exception_logs.store(true, Ordering::Relaxed);
    unsafe {
        detour_internal_log(
            0,
            0,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            core::ptr::null(),
        );
        detour_internal_log_exception(
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            core::ptr::null(),
        );
    }
    assert_eq!(CALL_COUNT.load(Ordering::Relaxed), 0);
    assert_eq!(EXC_CALL_COUNT.load(Ordering::Relaxed), 0);
    assert_eq!(lc.logs_total.load(Ordering::Relaxed), before_total + 1);
    assert_eq!(lc.logs_dropped.load(Ordering::Relaxed), before_dropped + 1);
    assert_eq!(
        lc.exceptions_total.load(Ordering::Relaxed),
        before_exc_total + 1
    );
    assert_eq!(
        lc.exceptions_dropped.load(Ordering::Relaxed),
        before_exc_dropped + 1
    );

    cfg.drop_all_unity_logs.store(false, Ordering::Relaxed);
    cfg.disable_log_stacktraces.store(true, Ordering::Relaxed);
    cfg.drop_info_logs.store(false, Ordering::Relaxed);
    cfg.drop_unity_exception_logs
        .store(false, Ordering::Relaxed);
    unsafe {
        detour_internal_log(
            2,
            0,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            core::ptr::null(),
        );
        detour_internal_log_exception(
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            core::ptr::null(),
        );
    }
    assert_eq!(CALL_COUNT.load(Ordering::Relaxed), 1);
    assert_eq!(
        LAST_OPTIONS.load(Ordering::Relaxed),
        UNITY_LOG_OPTION_NO_STACKTRACE
    );
    assert_eq!(EXC_CALL_COUNT.load(Ordering::Relaxed), 1);

    cfg.drop_all_unity_logs.store(true, Ordering::Relaxed);
    cfg.drop_unity_exception_logs.store(true, Ordering::Relaxed);
    ORIG_INTERNAL_LOG.store(prev_log, Ordering::Release);
    ORIG_INTERNAL_LOG_EXCEPTION.store(prev_exc, Ordering::Release);
}

#[test]
fn client_ai_suppression_requires_both_config_flag_and_host_flag() {
    let cfg = config();
    let prev_cfg = cfg.suppress_client_ai_enabled.swap(false, Ordering::AcqRel);
    set_client_ai_suppressed(false);
    assert!(!should_suppress_client_ai_now());

    set_client_ai_suppressed(true);
    assert!(!should_suppress_client_ai_now());

    cfg.suppress_client_ai_enabled
        .store(true, Ordering::Release);
    assert!(should_suppress_client_ai_now());

    set_client_ai_suppressed(false);
    assert!(!should_suppress_client_ai_now());

    cfg.suppress_client_ai_enabled
        .store(prev_cfg, Ordering::Release);
}
