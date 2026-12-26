//! Markdown benchmark snapshot formatting and file export.

use super::UiSnapshot;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Filename for saved Markdown benchmark snapshots.
pub const SNAPSHOT_FILENAME: &str = "perf-snapshot.md";

/// Fallback benchmark snapshot output path when `fots_modloader_sdk::ensure_current_mod_data_dir()` fails.
pub const FALLBACK_SNAPSHOT_PATH: &str = "perf-snapshot.md";

/// Format a `UiSnapshot` (plus optional baseline delta) into a clean Markdown report section.
pub fn format_snapshot_markdown(
    label: &str,
    snap: &UiSnapshot,
    baseline: Option<&UiSnapshot>,
) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let clean_label = if label.trim().is_empty() {
        "snapshot"
    } else {
        label.trim()
    };

    let mut out = String::with_capacity(2560);
    let _ = writeln!(
        out,
        "## Snapshot: `{clean_label}` (unix={ts}, frame={})",
        snap.frame_index
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "### Frame Pacing & Engine Telemetry");
    let _ = writeln!(out, "| Metric | Value | Delta vs Baseline |");
    let _ = writeln!(out, "| --- | ---: | ---: |");

    let delta_str = |cur: f64, base: Option<f64>, unit: &str| -> String {
        match base {
            Some(b) => format!("{:+.2}{unit}", cur - b),
            None => "-".to_string(),
        }
    };

    let _ = writeln!(
        out,
        "| FPS (avg) | {:.1} | {} |",
        snap.fps.fps,
        delta_str(snap.fps.fps, baseline.map(|b| b.fps.fps), " fps")
    );
    let _ = writeln!(
        out,
        "| 1%-Low FPS | {:.1} | {} |",
        snap.fps.one_percent_low_fps,
        delta_str(
            snap.fps.one_percent_low_fps,
            baseline.map(|b| b.fps.one_percent_low_fps),
            " fps"
        )
    );
    let _ = writeln!(
        out,
        "| Frame Avg | {:.2} ms | {} |",
        snap.fps.avg_ms,
        delta_str(snap.fps.avg_ms, baseline.map(|b| b.fps.avg_ms), " ms")
    );
    let _ = writeln!(
        out,
        "| Frame P95 / Max | {:.2} / {:.2} ms | {} |",
        snap.fps.p95_ms,
        snap.fps.max_ms,
        delta_str(snap.fps.p95_ms, baseline.map(|b| b.fps.p95_ms), " ms")
    );
    let _ = writeln!(
        out,
        "| CPU Main Thread | {:.2} ms | {} |",
        snap.engine.main_thread_ms,
        delta_str(
            snap.engine.main_thread_ms,
            baseline.map(|b| b.engine.main_thread_ms),
            " ms"
        )
    );
    let _ = writeln!(
        out,
        "| GPU DX11 Timestamp | {:.2} ms | {} |",
        snap.engine.gpu_dx11_ms,
        delta_str(
            snap.engine.gpu_dx11_ms,
            baseline.map(|b| b.engine.gpu_dx11_ms),
            " ms"
        )
    );
    let _ = writeln!(
        out,
        "| Draw Calls / SetPass / Triangles | {} / {} / {} | {} |",
        snap.engine.draw_calls,
        snap.engine.setpass_calls,
        snap.engine.triangles,
        delta_str(
            snap.engine.draw_calls as f64,
            baseline.map(|b| b.engine.draw_calls as f64),
            " dc"
        )
    );
    let _ = writeln!(
        out,
        "| Batches / Shadow Casters / Visible Skinned Meshes | {} / {} / {} | {} |",
        snap.engine.batches,
        snap.engine.shadow_casters,
        snap.engine.visible_skinned_meshes,
        delta_str(
            snap.engine.shadow_casters as f64,
            baseline.map(|b| b.engine.shadow_casters as f64),
            " casters"
        )
    );
    let _ = writeln!(
        out,
        "| GC Used Memory | {:.2} MB ({:+.1} KB/f) | {} |",
        snap.engine.gc_used_mb(),
        snap.engine.gc_used_delta_kb,
        delta_str(
            snap.engine.gc_used_mb(),
            baseline.map(|b| b.engine.gc_used_mb()),
            " MB"
        )
    );
    let _ = writeln!(
        out,
        "| GC Gen0 Collections (delta / total / spikes) | {} / {} / {} | - |",
        snap.engine.gc_gen0_delta, snap.engine.gc_gen0_total, snap.engine.gc_gen0_spikes
    );
    if let Some(gc) = snap.gc {
        let inc = if gc.incremental { "ON" } else { "OFF" };
        let _ = writeln!(
            out,
            "| Boehm GC Heap (used / heap / inc / slice / mode) | {:.1} / {:.1} MiB / {} / {:.1} ms / {} | - |",
            gc.used_mib(),
            gc.heap_mib(),
            inc,
            gc.time_slice_ms(),
            gc.mode.label()
        );
    }
    let _ = writeln!(
        out,
        "| Unity Logs (rate / total / dropped) | {:.1}/s / {} / {} | - |",
        snap.logs.logs_per_sec, snap.logs.logs_total, snap.logs.logs_dropped
    );
    let _ = writeln!(
        out,
        "| Exceptions (rate / total / dropped) | {:.1}/s / {} / {} | - |",
        snap.logs.exceptions_per_sec, snap.logs.exceptions_total, snap.logs.exceptions_dropped
    );
    let _ = writeln!(
        out,
        "| BTBase::Print Silenced / WatchFiles Prevented / DetectOperables Suppressed | {} / {} / {} | - |",
        snap.logs.grove_bt_print_silenced,
        snap.logs.watchfiles_prevented,
        snap.logs.detect_operables_suppressed
    );

    let r = &snap.rendering;
    let _ = writeln!(out);
    let _ = writeln!(out, "### Smart Shadows, SECTR, DLSS & HDRP Settings");
    let _ = writeln!(
        out,
        "- Ship Lights: total={}, every_frame={}, on_enable={}, on_demand={}, disabled={} (smart_active={}, nearest_dynamic={}, fade={:.0}m/{} capped)",
        r.lights.total_lights,
        r.lights.shadows_every_frame,
        r.lights.shadows_on_enable,
        r.lights.shadows_on_demand,
        r.lights.shadows_disabled,
        r.smart_shadows_active,
        r.smart_shadows_dynamic_count,
        r.light_fade_distance,
        r.light_fade_applied_count
    );
    let res_label = match r.shadow_resolution_override {
        Some(px) => format!("{px}px"),
        None => "Default".to_string(),
    };
    let _ = writeln!(
        out,
        "- Shadow Res: {} | DLSS={} ({}) | SECTR CullShadows=0: {}/{} | optimizeNpcs={} | Offscreen Skinning Disabled={}",
        res_label,
        r.dlss_mode.label(),
        r.dlss_status_label(),
        r.sectr_cull_shadows_disabled_count,
        r.sectr_cameras_total,
        r.optimize_npcs_active,
        r.offscreen_skinning_disabled_count
    );
    let fs = &r.frame_settings;
    let _ = writeln!(
        out,
        "- HDRP Visual Effects (custom={}): Volumetrics={}, ContactShadows={}, SSR={}, SSAO={}, SSS={}, LowResTransparent={}, DepthPrepass={}, MotionBlur={}, DoF={}, Decals={}, Distortion={}",
        r.custom_rendering_settings,
        fs.volumetrics,
        fs.contact_shadows,
        fs.ssr,
        fs.ssao,
        fs.subsurface_scattering,
        fs.low_res_transparent,
        fs.depth_prepass_with_deferred,
        fs.motion_blur,
        fs.depth_of_field,
        fs.decals,
        fs.distortion
    );

    let f = &snap.flags;
    let _ = writeln!(out);
    let _ = writeln!(out, "### Active Optimizer Settings");
    let _ = writeln!(
        out,
        "- `preset={}`, `smart_shadows_auto={}`, `smart_shadows_nearest_n={}`, `sectr_cull_shadows_off={}`, `light_fade_distance={:.0}`, `fix_detect_operables={}`, `optimize_npcs={}`",
        f.active_preset.label(),
        f.smart_shadows_auto,
        f.smart_shadows_nearest_n,
        f.sectr_cull_shadows_off,
        f.light_fade_distance,
        f.fix_detect_operables,
        f.optimize_npcs
    );
    let _ = writeln!(
        out,
        "- `auto_offscreen_skinning={}`, `probes_enabled={}`, `disable_unity_logs={}`, `silence_grove_bt_print={}`, `skip_missing_watchfiles={}`, `high_bg_load_priority={}`",
        f.auto_offscreen_skinning,
        f.probes_enabled,
        f.drop_all_unity_logs && f.drop_unity_exception_logs,
        f.silence_grove_bt_print,
        f.skip_missing_watchfiles,
        f.high_bg_load_priority
    );
    let _ = writeln!(
        out,
        "- `throttle_reflection_probes={}`, `prefetch_actors_asset={}`, `suppress_client_ai_enabled={}`, `gc_mode={}`, `gc_time_slice_ms={:.1}`",
        f.throttle_reflection_probes,
        f.prefetch_actors_asset,
        f.suppress_client_ai_enabled,
        f.gc_mode.label(),
        f.gc_time_slice_ms
    );

    let mut sorted_probes = snap.probes.clone();
    sorted_probes.sort_by(|a, b| b.avg_ms.total_cmp(&a.avg_ms));

    let _ = writeln!(out);
    let _ = writeln!(out, "### Focused Subsystems (QPC Probes)");
    let _ = writeln!(
        out,
        "| Subsystem | Calls/f | Avg ms | P95 ms | Max ms | % Frame |"
    );
    let _ = writeln!(out, "| --- | ---: | ---: | ---: | ---: | ---: |");
    for row in sorted_probes {
        let _ = writeln!(
            out,
            "| `{}` | {:.2} | {:.3} | {:.3} | {:.3} | {:.1}% |",
            row.name, row.calls_per_frame, row.avg_ms, row.p95_ms, row.max_ms, row.pct_frame
        );
    }
    let _ = writeln!(out);
    out
}

/// Resolve snapshot output path from a mod data dir result (`Mods\data\profiler\perf-snapshot.md`)
/// with fallback to `Multiplayer/Scratch/perf-snapshot.md`.
pub fn resolve_snapshot_path(mod_data_dir: Result<PathBuf, String>) -> PathBuf {
    match mod_data_dir {
        Ok(dir) => dir.join(SNAPSHOT_FILENAME),
        Err(_) => PathBuf::from(FALLBACK_SNAPSHOT_PATH),
    }
}

/// Resolve the default Markdown snapshot path (`Mods\data\profiler\perf-snapshot.md` with fallback
/// to `Multiplayer/Scratch/perf-snapshot.md`).
pub fn default_snapshot_path() -> PathBuf {
    resolve_snapshot_path(fots_modloader_sdk::ensure_current_mod_data_dir())
}

/// Append a formatted benchmark snapshot to `path` (creating parent directories if needed).
pub fn save_snapshot_to_path(
    path: &Path,
    label: &str,
    snap: &UiSnapshot,
    baseline: Option<&UiSnapshot>,
) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create_dir_all({}) failed: {e}", parent.display()))?;
    }
    let needs_header = !path.exists() || fs::metadata(path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("open({}) failed: {e}", path.display()))?;

    if needs_header {
        file.write_all(b"# Flight of the Swallow - Performance Snapshots\n\n")
            .map_err(|e| format!("write header failed: {e}"))?;
    }
    let body = format_snapshot_markdown(label, snap, baseline);
    file.write_all(body.as_bytes())
        .map_err(|e| format!("write snapshot failed: {e}"))?;
    Ok(path.to_path_buf())
}
