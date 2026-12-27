//! Safe `fots-sdk` plugin (`Mods/profiler.dll`) loaded by `fots-modloader`.
//!
//! Registers ONE clean top-level `"Profiler"` tab with 3 sub-tabs (`Overview`, `Optimizer`,
//! `Hotspots`), wires `on_scene_loaded` / `on_active_scene_changed` for Auto Smart Shadows +
//! Auto Offscreen Skinning, and keeps `suppress_client_ai` shared-flag wiring for `multiplayer.dll`.

#![deny(unsafe_code)]

mod tabs;
#[cfg(test)]
mod tests;

use crate::optimizations;
use crate::rendering;
use crate::stats;
use fots_modloader_sdk::game::MainThread;
use fots_modloader_sdk::plugin::{Plugin, PluginContext, PluginMeta};
use fots_modloader_sdk::ui::Ui;
use std::sync::{Mutex, OnceLock};

const SUPPRESS_CLIENT_AI_KEY: &str = "suppress_client_ai";

static UI_STATE: OnceLock<Mutex<tabs::PluginUiState>> = OnceLock::new();

fn ui_state() -> &'static Mutex<tabs::PluginUiState> {
    UI_STATE.get_or_init(|| Mutex::new(tabs::PluginUiState::default()))
}

/// Live profiler & optimizer plugin exported via [`fots_modloader_sdk::export_plugin!`].
#[derive(Default)]
pub struct ProfilerPlugin;

impl ProfilerPlugin {
    /// Render the `"Profiler"` overlay tab and publish live DX11 GPU/Present frame timings.
    #[cfg(test)]
    pub(super) fn draw_ui(&mut self, ui: &mut Ui<'_>) {
        let mut state = ui_state().lock().unwrap_or_else(|e| e.into_inner());
        Self::draw_ui_with_state(ui, &mut state);
    }

    fn draw_ui_with_state(ui: &mut Ui<'_>, state: &mut tabs::PluginUiState) {
        let live_gpu_ms = ui.gpu_frame_ms();
        if live_gpu_ms > 0.0 {
            stats::set_gpu_dx11_ms(live_gpu_ms as f64);
        }
        let live_present_ms = ui.present_frame_ms();
        if live_present_ms > 0.0 {
            stats::set_present_frame_ms(live_present_ms as f64);
        }
        tabs::draw_profiler_tab(ui, state, live_gpu_ms, live_present_ms);
    }
}

impl Plugin for ProfilerPlugin {
    const META: PluginMeta = PluginMeta::new("profiler", "0.3.0")
        // Load after gameplay mods (multiplayer=10, spawner=20) so gameplay hooks
        // take priority on any shared RVAs (e.g. Proto.Character::LateUpdate).
        .load_order(50)
        .with_ui_tab("Profiler");

    fn init(ctx: &PluginContext) -> Result<Self, Box<dyn std::error::Error>> {
        let ga_base = ctx.game_assembly_base();
        if ga_base == 0 {
            return Err("GameAssembly.dll base is zero during plugin init".into());
        }

        optimizations::set_exe_dir(ctx.exe_dir());
        optimizations::set_client_ai_suppressed(ctx.shared_flag(SUPPRESS_CLIENT_AI_KEY) != 0);

        match ctx.mod_data_dir("profiler") {
            Ok(data_dir) => {
                optimizations::init_settings_path_and_load(&data_dir, optimizations::config());
            }
            Err(e) => {
                ctx.warn(format!(
                    "failed to resolve profiler settings directory (using defaults): {e}"
                ));
            }
        }

        let (opt_count, probe_count) = crate::init_with_hooks(ga_base, ctx.hooks())
            .map_err(|e| format!("failed to install host hooks: {e}"))?;

        ctx.info(format!(
            "profiler v0.3.0 initialized via fots-sdk at GameAssembly 0x{ga_base:X} (opt_hooks={opt_count}, probe_hooks={probe_count}, tabs=1)"
        ));

        Ok(Self)
    }

    fn on_scene_loaded(&mut self, _scene_handle: i32, mode: i32, _game: &MainThread) {
        // LoadSceneMode.Single == 0 (full scene switch), Additive == 1 (SECTR chunk).
        rendering::notify_scene_changed(mode == 0);
    }

    fn on_active_scene_changed(&mut self, _prev: i32, _next: i32, _game: &MainThread) {
        rendering::notify_scene_changed(true);
    }

    fn on_update(&mut self, game: &MainThread, _dt_secs: f32, ctx: &PluginContext) {
        optimizations::set_client_ai_suppressed(ctx.shared_flag(SUPPRESS_CLIENT_AI_KEY) != 0);
        crate::on_main_thread_tick(game);
    }

    fn draw_ui_independent(ui: &mut Ui<'_>, _ctx: &PluginContext) -> bool {
        let mut state = ui_state().lock().unwrap_or_else(|e| e.into_inner());
        Self::draw_ui_with_state(ui, &mut state);
        true
    }

    fn shutdown(&mut self, ctx: &PluginContext) {
        ctx.info("cleaning up profiler plugin (disposing ProfilerRecorder handles and host hooks)");
        crate::shutdown_runtime();
        optimizations::set_client_ai_suppressed(false);
    }
}
