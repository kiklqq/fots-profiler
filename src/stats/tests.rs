use super::*;
use crate::rendering::{DlssMode, LightInspectorStats};
use std::fs;
use std::path::PathBuf;

#[test]
fn probe_id_all_matches_focused_12_probes() {
    assert_eq!(ProbeId::ALL.len(), ProbeId::COUNT);
    assert_eq!(ProbeId::COUNT, 12);
    for (i, &id) in ProbeId::ALL.iter().enumerate() {
        assert_eq!(id as usize, i);
        assert!(!id.display_name().is_empty());
    }
}

#[test]
fn resolve_snapshot_path_prefers_mod_data_dir_with_scratch_fallback() {
    let mod_path = resolve_snapshot_path(Ok(PathBuf::from(r"C:\Games\Mods\data\profiler")));
    assert_eq!(
        mod_path,
        PathBuf::from(r"C:\Games\Mods\data\profiler\perf-snapshot.md")
    );

    let fallback = resolve_snapshot_path(Err("no module".to_string()));
    assert_eq!(fallback, PathBuf::from(FALLBACK_SNAPSHOT_PATH));
}

#[test]
fn ring_buffer_computes_p50_p95_max_and_one_percent_low() {
    let mut ring = RingBuffer::<RING_CAPACITY>::new();
    for _ in 0..99 {
        ring.push(10.0);
    }
    ring.push(50.0);

    let st = ring.stats();
    assert_eq!(st.sample_count, 100);
    assert!((st.avg_ms - 10.4).abs() < 1e-6);
    assert!((st.p50_ms - 10.0).abs() < 1e-6);
    assert!((st.p95_ms - 10.0).abs() < 1e-6);
    assert!((st.max_ms - 50.0).abs() < 1e-6);
    assert!((st.min_ms - 10.0).abs() < 1e-6);

    let fps = ring.fps_stats();
    assert!((fps.fps - (1000.0 / 10.4)).abs() < 1e-4);
    assert!((fps.one_percent_low_fps - 20.0).abs() < 1e-4);
}

#[test]
fn ring_buffer_wraps_after_capacity_and_preserves_order() {
    let mut ring = RingBuffer::<4>::new();
    for i in 1..=6 {
        ring.push(i as f64);
    }
    assert_eq!(ring.len(), 4);
    assert_eq!(ring.history_ordered(), vec![3.0, 4.0, 5.0, 6.0]);
    let st = ring.stats();
    assert!((st.avg_ms - 4.5).abs() < 1e-6);
    assert!((st.p50_ms - 4.5).abs() < 1e-6);
    assert!((st.p95_ms - 5.85).abs() < 1e-6);
    assert!((st.max_ms - 6.0).abs() < 1e-6);
}

#[test]
fn markdown_snapshot_contains_release_counters_smart_shadows_and_focused_probes() {
    let mut base = UiSnapshot {
        fps: FpsStats {
            fps: 45.0,
            one_percent_low_fps: 22.0,
            avg_ms: 22.22,
            p50_ms: 21.0,
            p95_ms: 34.0,
            max_ms: 48.0,
            sample_count: 256,
        },
        ..UiSnapshot::default()
    };
    base.engine.draw_calls = 6737;
    base.engine.shadow_casters = 4120;

    let mut cur = base.clone();
    cur.frame_index = 1024;
    cur.fps.fps = 75.0;
    cur.fps.one_percent_low_fps = 55.0;
    cur.fps.avg_ms = 13.33;
    cur.engine.gpu_dx11_ms = 8.5;
    cur.engine.draw_calls = 2400;
    cur.engine.batches = 2380;
    cur.engine.shadow_casters = 650;
    cur.engine.visible_skinned_meshes = 14;
    cur.engine.gc_used_memory_bytes = 256 * 1024 * 1024;
    cur.engine.gc_used_delta_kb = 12.5;
    cur.engine.gc_gen0_delta = 1;
    cur.engine.gc_gen0_total = 42;
    cur.engine.gc_gen0_spikes = 7;
    cur.logs.logs_total = 1500;
    cur.logs.logs_dropped = 1500;
    cur.flags.smart_shadows_auto = true;
    cur.flags.smart_shadows_nearest_n = 2;
    cur.flags.auto_offscreen_skinning = true;
    cur.flags.drop_all_unity_logs = true;
    cur.flags.drop_unity_exception_logs = true;
    cur.flags.throttle_reflection_probes = true;
    cur.rendering.lights = LightInspectorStats {
        total_lights: 107,
        shadows_every_frame: 2,
        shadows_on_enable: 105,
        shadows_on_demand: 0,
        shadows_disabled: 0,
    };
    cur.rendering.smart_shadows_active = true;
    cur.rendering.smart_shadows_dynamic_count = 2;
    cur.rendering.dlss_mode = DlssMode::Quality;
    cur.rendering.shadow_resolution_override = Some(512);
    cur.rendering.offscreen_skinning_disabled_count = 910;
    cur.probes.push(ProbeRow {
        id: ProbeId::HdShadowManagerRenderShadows,
        name: ProbeId::HdShadowManagerRenderShadows.display_name(),
        calls_per_frame: 1.0,
        avg_ms: 1.250,
        p95_ms: 1.800,
        max_ms: 2.900,
        pct_frame: 9.4,
    });

    let md = format_snapshot_markdown("after-smart-shadows", &cur, Some(&base));
    assert!(md.contains("## Snapshot: `after-smart-shadows`"));
    assert!(md.contains("+30.00 fps"));
    assert!(md.contains("Batches / Shadow Casters / Visible Skinned Meshes | 2380 / 650 / 14"));
    assert!(md.contains("GC Used Memory | 256.00 MB (+12.5 KB/f)"));
    assert!(md.contains("GC Gen0 Collections (delta / total / spikes) | 1 / 42 / 7"));
    assert!(md.contains("Ship Lights: total=107, every_frame=2, on_enable=105"));
    assert!(md.contains("smart_active=true, nearest_dynamic=2"));
    assert!(md.contains("Shadow Res: 512px | DLSS=Quality"));
    assert!(md.contains("throttle_reflection_probes=true"));
    assert!(md.contains("HDShadowManager::RenderShadows"));
}

#[test]
fn save_snapshot_writes_and_appends_markdown_file() {
    let tmp_dir = std::env::temp_dir().join("fots-profiler-test");
    let path = tmp_dir.join("test-perf-snapshot.md");
    let _ = fs::remove_file(&path);

    let snap1 = UiSnapshot::default();
    let saved = save_snapshot_to_path(&path, "baseline", &snap1, None).expect("save baseline");
    assert_eq!(saved, path);

    let mut snap2 = UiSnapshot::default();
    snap2.fps.fps = 72.0;
    save_snapshot_to_path(&path, "tuned", &snap2, Some(&snap1)).expect("save tuned");

    let content = fs::read_to_string(&path).expect("read snapshot file");
    assert!(content.starts_with("# Flight of the Swallow - Performance Snapshots"));
    assert!(content.contains("## Snapshot: `baseline`"));
    assert!(content.contains("## Snapshot: `tuned`"));
    assert!(content.contains("+72.00 fps"));

    let _ = fs::remove_file(&path);
}

#[test]
fn display_smoother_holds_250ms_cadence_while_preserving_exact_raw_snapshot() {
    let mut smoother = DisplaySmoother::default();
    let fps_1 = FpsStats {
        fps: 60.0,
        one_percent_low_fps: 50.0,
        avg_ms: 16.6667,
        p50_ms: 16.5,
        p95_ms: 18.0,
        max_ms: 20.0,
        sample_count: 64,
    };
    let eng_1 = EngineTelemetry {
        main_thread_ms: 9.0,
        gpu_dx11_ms: 7.0,
        present_frame_ms: 16.67,
        ..EngineTelemetry::default()
    };

    let d0 = smoother.update(10.0, &fps_1, &eng_1);
    assert!((d0.frame_avg_ms - 16.6667).abs() < 1e-3);
    assert!((d0.fps - 60.0).abs() < 0.1);
    assert!((d0.main_thread_ms - 9.0).abs() < 1e-3);
    assert!((d0.gpu_dx11_ms - 7.0).abs() < 1e-3);

    let fps_2 = FpsStats {
        fps: 30.0,
        one_percent_low_fps: 25.0,
        avg_ms: 33.3333,
        p50_ms: 33.0,
        p95_ms: 40.0,
        max_ms: 50.0,
        sample_count: 64,
    };
    let eng_2 = EngineTelemetry {
        main_thread_ms: 22.0,
        gpu_dx11_ms: 19.0,
        present_frame_ms: 33.33,
        ..EngineTelemetry::default()
    };

    let d_held = smoother.update(10.12, &fps_2, &eng_2);
    assert_eq!(
        d_held, d0,
        "display metrics must hold constant within 250ms window"
    );

    let d_next = smoother.update(10.26, &fps_2, &eng_2);
    assert!(d_next.frame_avg_ms > 16.7 && d_next.frame_avg_ms < 33.3);
    assert!(d_next.main_thread_ms > 9.0 && d_next.main_thread_ms < 22.0);
    assert!(d_next.gpu_dx11_ms > 7.0 && d_next.gpu_dx11_ms < 19.0);

    let snap = UiSnapshot {
        frame_index: 500,
        fps: fps_2,
        display: d_next,
        engine: eng_2,
        ..UiSnapshot::default()
    };
    let md = format_snapshot_markdown("exact-raw-check", &snap, None);
    assert!(md.contains("| FPS (avg) | 30.0 |"));
    assert!(md.contains("| Frame Avg | 33.33 ms |"));
    assert!(md.contains("| CPU Main Thread | 22.00 ms |"));
    assert!(md.contains("| GPU DX11 Timestamp | 19.00 ms |"));
}
