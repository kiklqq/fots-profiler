//! Host `UiApi` rendering for the single top-level `"Profiler"` tab and its 3 sub-tabs
//! (`Overview`, `Optimizer`, `Hotspots`).

mod optimizer;

use super::host_ui::HostUi;
use super::sync_host_frame_timings;
use crate::optimizations::{self, OptConfig};
use crate::stats::{
    self, ProbeId, ProbeRow, UiSnapshot, baseline_snapshot, default_snapshot_path,
    reset_rolling_stats, save_snapshot_to_path, set_baseline_from_current,
};
use core::ffi::c_void;
use fots_modloader_abi::UiApi;
use fots_modloader_sdk::safety::guard_ffi;
use optimizer::draw_subtab_optimizer;
use std::sync::{Mutex, OnceLock};

/// Stutter highlight thresholds (ms) in `[Hotspots]`.
const STUTTER_ORANGE_MS: f64 = 2.0;
const STUTTER_RED_MS: f64 = 5.0;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum HotspotSortCol {
    Subsystem,
    Calls,
    AvgMs,
    P95Ms,
    MaxMs,
    PctFrame,
}

fn sort_probe_rows(rows: &mut [ProbeRow], col: HotspotSortCol, desc: bool) {
    rows.sort_by(|a, b| {
        let ord = match col {
            HotspotSortCol::Subsystem => a.name.cmp(b.name),
            HotspotSortCol::Calls => a.calls_per_frame.total_cmp(&b.calls_per_frame),
            HotspotSortCol::AvgMs => a.avg_ms.total_cmp(&b.avg_ms),
            HotspotSortCol::P95Ms => a.p95_ms.total_cmp(&b.p95_ms),
            HotspotSortCol::MaxMs => a.max_ms.total_cmp(&b.max_ms),
            HotspotSortCol::PctFrame => a.pct_frame.total_cmp(&b.pct_frame),
        };
        if desc { ord.reverse() } else { ord }
    });
}

/// Sub-tabs inside the single top-level `"Profiler"` tab.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum ProfilerSubTab {
    Overview,
    Optimizer,
    Hotspots,
}

pub(super) struct PluginUiState {
    active_sub_tab: ProfilerSubTab,
    cached_snap: UiSnapshot,
    sort_col: HotspotSortCol,
    sort_desc: bool,
    show_zero_call_probes: bool,
    snapshot_label_buf: [u8; 128],
    snapshot_label_len: usize,
    last_status: Option<String>,
}

impl Default for PluginUiState {
    fn default() -> Self {
        let default_label = b"run-v5";
        let mut buf = [0u8; 128];
        buf[..default_label.len()].copy_from_slice(default_label);
        Self {
            active_sub_tab: ProfilerSubTab::Overview,
            cached_snap: UiSnapshot::default(),
            sort_col: HotspotSortCol::AvgMs,
            sort_desc: true,
            show_zero_call_probes: false,
            snapshot_label_buf: buf,
            snapshot_label_len: default_label.len(),
            last_status: None,
        }
    }
}

impl PluginUiState {
    fn snapshot_label_str(&self) -> &str {
        let len = self.snapshot_label_len.min(self.snapshot_label_buf.len());
        core::str::from_utf8(&self.snapshot_label_buf[..len]).unwrap_or("run-v5")
    }

    fn refresh_snapshot(&mut self) -> UiSnapshot {
        if let Some(fresh) = stats::try_snapshot_for_render_thread() {
            self.cached_snap = fresh;
        }
        self.cached_snap.clone()
    }
}

static PLUGIN_UI_STATE: OnceLock<Mutex<PluginUiState>> = OnceLock::new();

pub(super) fn ui_state() -> &'static Mutex<PluginUiState> {
    PLUGIN_UI_STATE.get_or_init(|| Mutex::new(PluginUiState::default()))
}

pub(super) unsafe extern "C" fn tab_draw_profiler(
    ui_ptr: *mut c_void,
    api_ptr: *const UiApi,
    _user_data: *mut c_void,
) {
    unsafe {
        guard_ffi("profiler_tab_root", (), || {
            if ui_ptr.is_null() || api_ptr.is_null() {
                return;
            }
            let api = &*api_ptr;
            let (live_gpu_ms, live_present_ms) = sync_host_frame_timings(api);
            let ui = HostUi { ui: ui_ptr, api };
            let cfg: &OptConfig = optimizations::config();

            let mut st = ui_state().lock().unwrap_or_else(|e| e.into_inner());
            let snap = st.refresh_snapshot();

            let mut active = st.active_sub_tab;
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (ProfilerSubTab::Overview, "Overview"),
                    (ProfilerSubTab::Optimizer, "Optimizer"),
                    (ProfilerSubTab::Hotspots, "Hotspots"),
                ] {
                    if ui.selectable_tab(label, active == tab) {
                        active = tab;
                    }
                }
            });
            st.active_sub_tab = active;
            ui.separator();

            match active {
                ProfilerSubTab::Overview => {
                    draw_subtab_overview(&ui, &mut st, &snap, live_gpu_ms, live_present_ms);
                }
                ProfilerSubTab::Optimizer => {
                    draw_subtab_optimizer(&ui, &snap, cfg);
                }
                ProfilerSubTab::Hotspots => {
                    draw_subtab_hotspots(&ui, &mut st, &snap, cfg);
                }
            }
        });
    }
}

fn draw_subtab_overview(
    ui: &HostUi<'_>,
    st: &mut PluginUiState,
    snap: &UiSnapshot,
    live_gpu_ms: f32,
    live_present_ms: f32,
) {
    let disp = snap.display_or_raw();
    let gpu_ms = if disp.gpu_dx11_ms > 0.0 {
        disp.gpu_dx11_ms
    } else {
        live_gpu_ms as f64
    };
    let present_ms = if disp.present_frame_ms > 0.0 {
        disp.present_frame_ms
    } else {
        live_present_ms as f64
    };

    let (fps_r, fps_g, fps_b) = if disp.fps >= 60.0 {
        (80, 225, 120)
    } else if disp.fps >= 40.0 {
        (245, 205, 75)
    } else {
        (245, 90, 90)
    };

    ui.horizontal(|ui| {
        ui.colored_label(
            fps_r,
            fps_g,
            fps_b,
            &format!(
                "FPS: {:.1} | 1%-Low: {:.1}",
                disp.fps, disp.one_percent_low_fps
            ),
        );
        ui.label(&format!(
            "Avg: {:.2} ms | P95: {:.2} ms | Max: {:.2} ms",
            disp.frame_avg_ms, disp.frame_p95_ms, disp.frame_max_ms
        ));
    });

    ui.horizontal(|ui| {
        ui.label(&format!(
            "CPU Main: {:.2} ms | GPU DX11: {:.2} ms | Present: {:.2} ms",
            disp.main_thread_ms, gpu_ms, present_ms
        ));
        if ui.button("Reset Stats") {
            reset_rolling_stats();
        }
        if ui.button("Set Baseline") {
            set_baseline_from_current();
            st.last_status = Some("Baseline captured.".to_string());
        }
    });

    ui.separator();
    ui.label("Frame Time History (256 frames, ms):");
    let max_y = snap
        .frame_history_ms
        .iter()
        .copied()
        .fold(35.0f32, f32::max)
        .clamp(35.0, 120.0);
    ui.sparkline(&snap.frame_history_ms, max_y, 68.0);

    let scale_ms = disp
        .frame_avg_ms
        .max(disp.main_thread_ms)
        .max(gpu_ms)
        .max(present_ms)
        .max(16.67) as f32;

    ui.progress_bar(
        (disp.main_thread_ms as f32 / scale_ms).clamp(0.0, 1.0),
        &format!("CPU Main Thread: {:.2} ms", disp.main_thread_ms),
    );
    ui.progress_bar(
        (gpu_ms as f32 / scale_ms).clamp(0.0, 1.0),
        &format!("GPU DX11: {:.2} ms", gpu_ms),
    );
    ui.progress_bar(
        (present_ms as f32 / scale_ms).clamp(0.0, 1.0),
        &format!("Present Frame: {:.2} ms", present_ms),
    );
    ui.label(&crate::gc_tuner::format_overview_line(
        snap.gc,
        snap.engine.gc_used_mb(),
        snap.engine.gc_gen0_total,
    ));
    ui.label(&format!(
        "Preset: {} | {} | SECTR CullShadows=0: {}/{}",
        snap.flags.active_preset.label(),
        snap.rendering.dlss_status_label(),
        snap.rendering.sectr_cull_shadows_disabled_count,
        snap.rendering.sectr_cameras_total
    ));

    ui.separator();
    ui.collapsing(
        &format!(
            "Release ProfilerRecorder Counters ({}/{})",
            snap.engine.recorders_active, snap.engine.recorders_total
        ),
        true,
        |ui| {
            ui.label(&format!(
                "Draw Calls: {} | SetPass: {} | Batches: {}",
                snap.engine.draw_calls, snap.engine.setpass_calls, snap.engine.batches
            ));
            ui.label(&format!(
                "Triangles: {} ({:.2}M) | Shadow Casters: {} | Visible Skinned Meshes: {}",
                snap.engine.triangles,
                (snap.engine.triangles as f64) / 1_000_000.0,
                snap.engine.shadow_casters,
                snap.engine.visible_skinned_meshes
            ));
            ui.label(&format!(
                "GC Used MB: {:.1} MB ({:+.1} KB/f)",
                snap.engine.gc_used_mb(),
                snap.engine.gc_used_delta_kb
            ));
            let gc_text = format!(
                "GC Gen0 Spikes: {} (delta={}, total={})",
                snap.engine.gc_gen0_spikes, snap.engine.gc_gen0_delta, snap.engine.gc_gen0_total
            );
            if snap.engine.gc_gen0_delta > 0 || snap.engine.gc_gen0_spikes > 0 {
                ui.colored_label(255, 175, 65, &gc_text);
            } else {
                ui.label(&gc_text);
            }
        },
    );

    ui.collapsing("Unity Logs & Engine Overhead Prevented", true, |ui| {
        ui.label(&format!(
            "Unity Logs: {:.1}/s | Total: {} | Dropped: {}",
            snap.logs.logs_per_sec, snap.logs.logs_total, snap.logs.logs_dropped
        ));
        ui.label(&format!(
            "Exceptions: {:.1}/s | Total: {} | Dropped: {}",
            snap.logs.exceptions_per_sec, snap.logs.exceptions_total, snap.logs.exceptions_dropped
        ));
        ui.label(&format!(
            "BTBase::Print: {} | WatchFiles: {} | DetectOperables Suppressed: {}",
            snap.logs.grove_bt_print_silenced,
            snap.logs.watchfiles_prevented,
            snap.logs.detect_operables_suppressed
        ));
    });

    ui.separator();
    ui.heading("Benchmark Snapshot");
    let mut len = st.snapshot_label_len;
    let _ = ui.text_input("Label:", &mut st.snapshot_label_buf, &mut len);
    st.snapshot_label_len = len;

    let label_copy = st.snapshot_label_str().to_string();
    let mut status_update: Option<String> = None;
    ui.horizontal(|ui| {
        if ui.button("Save Benchmark Snapshot") {
            let path = default_snapshot_path();
            let base = baseline_snapshot();
            match save_snapshot_to_path(&path, &label_copy, snap, base.as_ref()) {
                Ok(saved) => {
                    status_update = Some(format!("Saved to {}", saved.display()));
                }
                Err(e) => {
                    status_update = Some(format!("Save failed: {e}"));
                }
            }
        }
    });
    if let Some(msg) = status_update {
        st.last_status = Some(msg);
    }
    if let Some(msg) = &st.last_status {
        ui.label(msg);
    }
}

fn default_zero_probes() -> Vec<ProbeRow> {
    ProbeId::ALL
        .iter()
        .map(|&id| ProbeRow {
            id,
            name: id.display_name(),
            calls_per_frame: 0.0,
            avg_ms: 0.0,
            p95_ms: 0.0,
            max_ms: 0.0,
            pct_frame: 0.0,
        })
        .collect()
}

fn sort_button(
    ui: &HostUi<'_>,
    sort_col: &mut HotspotSortCol,
    sort_desc: &mut bool,
    target: HotspotSortCol,
    label: &str,
) {
    let selected = *sort_col == target;
    let suffix = if selected {
        if *sort_desc { " v" } else { " ^" }
    } else {
        ""
    };
    if ui.selectable_tab(&format!("{label}{suffix}"), selected) {
        if selected {
            *sort_desc = !*sort_desc;
        } else {
            *sort_col = target;
            *sort_desc = true;
        }
    }
}

fn draw_subtab_hotspots(
    ui: &HostUi<'_>,
    st: &mut PluginUiState,
    snap: &UiSnapshot,
    cfg: &OptConfig,
) {
    ui.horizontal(|ui| {
        ui.atomic_checkbox(
            &cfg.probes_enabled,
            "Enable QPC Probes (zero-cost when OFF)",
        );
        ui.checkbox("Show zero-call probes", &mut st.show_zero_call_probes);
        if ui.button("Reset Stats") {
            reset_rolling_stats();
        }
        if ui.button("Set Baseline") {
            set_baseline_from_current();
        }
    });

    ui.horizontal(|ui| {
        ui.label("Sort:");
        for (col, label) in [
            (HotspotSortCol::Subsystem, "Name"),
            (HotspotSortCol::Calls, "Calls/f"),
            (HotspotSortCol::AvgMs, "Avg"),
            (HotspotSortCol::P95Ms, "P95"),
            (HotspotSortCol::MaxMs, "Max"),
            (HotspotSortCol::PctFrame, "%Frame"),
        ] {
            sort_button(ui, &mut st.sort_col, &mut st.sort_desc, col, label);
        }
    });

    ui.label("Highlight: Max >= 2.0 ms orange | >= 5.0 ms red (12 focused probes)");
    ui.separator();

    let mut rows = if snap.probes.is_empty() {
        default_zero_probes()
    } else {
        snap.probes.clone()
    };
    if !st.show_zero_call_probes {
        rows.retain(ProbeRow::is_active);
    }

    sort_probe_rows(&mut rows, st.sort_col, st.sort_desc);

    if rows.is_empty() {
        ui.label(
            "No active probe samples yet (enable QPC Probes or check 'Show zero-call probes').",
        );
        return;
    }

    for row in rows {
        let line = format!(
            "{:<34} | {:>5.1}/f | avg {:>6.3} | p95 {:>6.3} | max {:>6.3}ms ({:>4.1}%)",
            row.name, row.calls_per_frame, row.avg_ms, row.p95_ms, row.max_ms, row.pct_frame
        );
        if row.max_ms >= STUTTER_RED_MS {
            ui.colored_label(255, 90, 90, &line);
        } else if row.max_ms >= STUTTER_ORANGE_MS {
            ui.colored_label(255, 175, 65, &line);
        } else {
            ui.label(&line);
        }
    }
}
