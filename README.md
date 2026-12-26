# fots-profiler

Live performance profiler, telemetry overlay, and runtime optimizer plugin (`profiler.dll`) for **Flight of the Swallow**, built on [`fots-modloader`](https://github.com/kiklqq/fots-modloader).

> **Status:** Experimental prototype / proof of concept — not a production-grade project. Expect rough edges, bugs, and breaking changes.
>
> **Compatibility:** Tested on **Flight of the Swallow v0.23**; no guarantee of compatibility with other game versions.
>
> *Unofficial project — not affiliated with, endorsed by, or associated with the original creator of Flight of the Swallow.*

## Installation

1. Install [`fots-modloader`](https://github.com/kiklqq/fots-modloader) ([Download latest](https://github.com/kiklqq/fots-modloader/releases/latest)) (`FotS_Modded.exe` + `modloader.dll`) in your game root.
2. Download `profiler.dll` from the **[Latest Release](https://github.com/kiklqq/fots-profiler/releases/latest)** and copy it into `<GameRoot>/Mods/profiler.dll`.
3. Launch `FotS_Modded.exe` and press **`F9`** to open the **Profiler** tab.

## Features & How It Works

- **NVIDIA DLSS Unlock (HDRP):** Unlocks native HDRP **NVIDIA DLSS** at runtime on RTX GPUs (using the game's bundled `nvngx_dlss.dll` / `NVUnityPlugin.dll`) by configuring `HDRenderPipelineAsset` dynamic resolution and `HDAdditionalCameraData`, with live **`Off` / `Quality` / `Balanced` / `Performance`** switching, `DLSSDetected` / `cameraCanRenderDLSS` telemetry, and automatic activation in the 1-click optimization presets (`Quality` & `Balanced` → DLSS Quality, `Performance` → DLSS Performance).
- **Frame-pacing & engine telemetry:** Samples 256-frame rolling FPS / 1% lows / p50 / p95 / max frame times, Release `Unity.Profiling.ProfilerRecorder` counters, `GC.CollectionCount(0)` spike tracking, and 11 QPC method probes over verified non-ICF `GameAssembly.dll` RVAs (leaving `Character::LateUpdate` unhooked for zero conflict with `fots-multiplayer`).
- **Live runtime optimizations & FPS fix:** 1-click `Quality` / `Balanced` / `Performance` presets, HDRP Smart Shadows & light inspector, SECTR culling helpers, Auto Offscreen Skinning, 11 toggleable HDRP `FrameSettings` effects, `DetectOperables` throttling, incremental GC tuning, background asset prefetch inside the `F9` overlay **Profiler** tab, and an automatic fix for the vanilla Main-Menu 30 FPS cap persisting after reloading a level.
- **Markdown benchmark snapshots:** Saves formatted before/after delta reports directly to `Mods/data/profiler/perf-snapshot.md` for reproducible performance comparisons.

## Building from Source

```powershell
cargo build --release
```

Output DLL: `target/release/profiler.dll`.

## License

MIT — Copyright (c) 2026 kiklqq.
