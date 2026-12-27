# fots-profiler

Performance booster, **NVIDIA DLSS unlocker**, and live FPS monitor for **Flight of the Swallow**.

> **Compatibility:** Tested on **Flight of the Swallow v0.23** (Windows). No guarantee of compatibility with other game versions.

## Install

1. Install **[`fots-modloader`](https://github.com/kiklqq/fots-modloader)** ([Download latest](https://github.com/kiklqq/fots-modloader/releases/latest)) (`FotS_Modded.exe` and `modloader.dll`) into your game folder.
2. Download `profiler.dll` from the **[Latest Release](https://github.com/kiklqq/fots-profiler/releases/latest)** and place it in `<GameFolder>/Mods/profiler.dll`.
3. Launch **`FotS_Modded.exe`** and press **`F9`** to open the **Profiler** tab.

## Screenshots

| Overview (FPS, frame graph & DLSS) | Optimizer (Smart Shadows, DLSS & HDRP FX) |
|---|---|
| ![Profiler Overview tab](docs/images/profiler-overview.png) | ![Profiler Optimizer tab](docs/images/profiler-optimizer.png) |

## Features

- **NVIDIA DLSS Unlock (RTX GPUs):** Enables native in-game **NVIDIA DLSS** with live **`Off` / `Quality` / `Balanced` / `Performance`** switching — also enabled automatically by the 1-click optimization presets (`Quality` & `Balanced` use DLSS Quality; `Performance` uses DLSS Performance).
- **1-Click Performance Presets & Tweaks:** Instant **`Quality`**, **`Balanced`**, and **`Performance`** profiles, plus individual toggles for Smart Shadows, lights, post-processing/render effects, offscreen character optimization, and smoother garbage collection.
- **Main-Menu 30 FPS Bug Fix:** Automatically fixes the vanilla bug where returning to the Main Menu and loading back into a save leaves the game stuck at 30 FPS.
- **Live FPS & Stutter Monitor:** Real-time FPS, 1% lows, frame-time graph, GC spike tracking, subsystem timing breakdown, and 1-click Markdown benchmark reports saved to `Mods/data/profiler/perf-snapshot.md`.
- **Multiplayer-safe:** Works cleanly alongside `fots-multiplayer` with zero hook conflicts.

## Building from Source

Requires Rust (stable, `x86_64-pc-windows-msvc`):

```powershell
cargo build --release
# Output: target/release/profiler.dll
```

---

*Unofficial project — not affiliated with, endorsed by, or associated with the original creator of Flight of the Swallow.*
