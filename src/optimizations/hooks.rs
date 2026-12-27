//! Hook detours and main-thread / background fast-load helpers for `optimizations`.

use super::{config, detect_operables};
use crate::install_rva_hook;
use crate::rvas;
use crate::stats::log_counters;
use core::ffi::c_void;
use fots_modloader_il2cpp::{Il2CppObject, Il2CppString, MethodInfo};
use fots_modloader_sdk::game::MainThread;
use fots_modloader_sdk::hooks::{HookGroup, HookManager};
use fots_modloader_sdk::log;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// `UnityEngine.LogType::Log` (info level).
const UNITY_LOG_TYPE_LOG: i32 = 3;
/// `UnityEngine.LogOption::NoStacktrace`.
pub(super) const UNITY_LOG_OPTION_NO_STACKTRACE: i32 = 1;
/// `UnityEngine.ThreadPriority::High` (Low=0, BelowNormal=2, Normal=2, High=4).
const UNITY_THREAD_PRIORITY_HIGH: i32 = 4;
/// `UnityEngine.ThreadPriority::Normal`.
const UNITY_THREAD_PRIORITY_NORMAL: i32 = 2;

static OPT_HOOKS: OnceLock<Mutex<HookGroup>> = OnceLock::new();
static EXE_DIR: OnceLock<PathBuf> = OnceLock::new();
pub(super) static ORIG_INTERNAL_LOG: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_INTERNAL_LOG_EXCEPTION: AtomicUsize = AtomicUsize::new(0);
static ORIG_GROVE_BT_PRINT: AtomicUsize = AtomicUsize::new(0);
static ORIG_DIALOGUE_WATCH_FILES: AtomicUsize = AtomicUsize::new(0);
static ORIG_BRAIN_MAP_WATCH_FILES: AtomicUsize = AtomicUsize::new(0);
static ORIG_ITEM_CONV_WATCH_FILES: AtomicUsize = AtomicUsize::new(0);

static APPLIED_BG_PRIORITY_STATE: AtomicI32 = AtomicI32::new(-1);
static PREFETCH_STARTED: AtomicBool = AtomicBool::new(false);

type FnInternalLog = unsafe extern "C-unwind" fn(
    level: i32,
    options: i32,
    msg: *mut Il2CppString,
    obj: *mut Il2CppObject,
    method: *const MethodInfo,
);
type FnInternalLogException = unsafe extern "C-unwind" fn(
    ex: *mut Il2CppObject,
    obj: *mut Il2CppObject,
    method: *const MethodInfo,
);
type FnGroveBtPrint = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    reader: *mut Il2CppObject,
    text: u64,
    list: u64,
    method: *const MethodInfo,
) -> i32;
type FnWatchFiles = unsafe extern "C-unwind" fn(this: *mut Il2CppObject, method: *const MethodInfo);

/// Record the game executable directory (e.g. from `PluginContext::exe_dir`) for asset prefetch.
pub fn set_exe_dir(dir: &Path) {
    if !dir.as_os_str().is_empty() {
        let _ = EXE_DIR.set(dir.to_path_buf());
    }
}

/// Apply `UnityEngine.Application::set_backgroundLoadingPriority` on the Unity main thread
/// whenever `OptConfig::high_bg_load_priority` changes (or on first tick).
pub fn sync_background_loading_priority_on_main_thread(game: &MainThread) {
    let want_high = config().high_bg_load_priority.load(Ordering::Relaxed);
    let desired_val = if want_high {
        UNITY_THREAD_PRIORITY_HIGH
    } else {
        UNITY_THREAD_PRIORITY_NORMAL
    };
    if APPLIED_BG_PRIORITY_STATE.load(Ordering::Relaxed) == desired_val {
        return;
    }
    if game.set_high_background_loading_priority(want_high) {
        APPLIED_BG_PRIORITY_STATE.store(desired_val, Ordering::Relaxed);
        log::log_info(
            "profiler-opt",
            format!("Application.backgroundLoadingPriority set to {desired_val}"),
        );
    }
}

/// Spawn a one-shot background thread performing a sequential 1 MiB page-cache prefetch of
/// `Flight of the Swallow_Data/sharedassets2.assets` when `prefetch_actors_asset` is enabled.
pub fn maybe_start_asset_prefetch() {
    if !config().prefetch_actors_asset.load(Ordering::Relaxed) {
        return;
    }
    if PREFETCH_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    let _ = std::thread::Builder::new()
        .name("fots-asset-prefetch".to_string())
        .spawn(|| {
            if let Some(asset_path) = locate_sharedassets2()
                && let Ok(mut file) = File::open(&asset_path)
            {
                let mut buf = vec![0u8; 1024 * 1024];
                let mut total: u64 = 0;
                while let Ok(n) = file.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    total += n as u64;
                }
                log::log_info(
                    "profiler-opt",
                    format!(
                        "prefetched {} ({:.1} MiB)",
                        asset_path.display(),
                        (total as f64) / (1024.0 * 1024.0)
                    ),
                );
            }
        });
}

fn locate_sharedassets2() -> Option<PathBuf> {
    let base_dir = if let Some(dir) = EXE_DIR.get() {
        dir.clone()
    } else {
        std::env::current_exe().ok()?.parent()?.to_path_buf()
    };
    let candidate = base_dir
        .join("Flight of the Swallow_Data")
        .join("sharedassets2.assets");
    candidate.exists().then_some(candidate)
}

/// Install all safe optimization detours against `GameAssembly.dll` at `module_base`
/// using local `minhook`.
///
/// # Safety
/// `module_base` must be the loaded base address of verified `GameAssembly.dll` (`4be738e2...0550`).
pub unsafe fn install_hooks(module_base: usize) -> Result<usize, String> {
    if module_base == 0 {
        return Err("module_base is zero".to_string());
    }
    let hooks = HookManager::local(module_base);
    unsafe { install_hooks_with_manager(&hooks) }
}

/// Install all safe optimization detours through `hooks` (`ctx.hooks()` or `HookManager::local`).
///
/// # Safety
/// `hooks` must target the loaded, SHA256-verified `GameAssembly.dll` (`4be738e2...0550`).
pub unsafe fn install_hooks_with_manager(hooks: &HookManager) -> Result<usize, String> {
    let store = OPT_HOOKS.get_or_init(|| Mutex::new(HookGroup::new()));
    let mut guard = store.lock().unwrap_or_else(|e| e.into_inner());
    if !guard.is_empty() {
        return Ok(guard.len());
    }

    let targets: &[(rvas::VerifiedRva, *mut c_void, &AtomicUsize)] = &[
        (
            rvas::DEBUG_LOG_HANDLER_INTERNAL_LOG,
            detour_internal_log as *mut c_void,
            &ORIG_INTERNAL_LOG,
        ),
        (
            rvas::DEBUG_LOG_HANDLER_INTERNAL_LOG_EXCEPTION,
            detour_internal_log_exception as *mut c_void,
            &ORIG_INTERNAL_LOG_EXCEPTION,
        ),
        (
            rvas::GROVE_BT_BASE_PRINT,
            detour_grove_bt_print as *mut c_void,
            &ORIG_GROVE_BT_PRINT,
        ),
        (
            rvas::DIALOGUE_DATABASE_WATCH_FILES,
            detour_dialogue_watch_files as *mut c_void,
            &ORIG_DIALOGUE_WATCH_FILES,
        ),
        (
            rvas::BRAIN_MAP_WATCH_FILES,
            detour_brain_map_watch_files as *mut c_void,
            &ORIG_BRAIN_MAP_WATCH_FILES,
        ),
        (
            rvas::ITEM_CUSTOM_CONVERSATION_WATCH_FILES,
            detour_item_conv_watch_files as *mut c_void,
            &ORIG_ITEM_CONV_WATCH_FILES,
        ),
        (
            rvas::CHARACTER_DETECT_OPERABLES,
            detect_operables::detour_detect_operables as *mut c_void,
            &detect_operables::ORIG_DETECT_OPERABLES,
        ),
    ];

    let mut installed = HookGroup::new();
    for &(entry, detour, orig_slot) in targets {
        let handle = unsafe { install_rva_hook(hooks, entry, detour, orig_slot)? };
        installed.push(handle);
    }

    let count = installed.len();
    *guard = installed;
    log::log_info(
        "profiler-opt",
        format!("installed {count} safe optimization hooks"),
    );
    Ok(count)
}

/// Remove all installed optimization detours cleanly.
pub fn remove_hooks() {
    if let Some(store) = OPT_HOOKS.get() {
        let mut guard = store.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
    }
    detect_operables::reset_tracker();
}

pub(super) unsafe extern "C-unwind" fn detour_internal_log(
    level: i32,
    mut options: i32,
    msg: *mut Il2CppString,
    obj: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        let lc = log_counters();
        lc.record_log_level(level);

        let cfg = config();
        if cfg.drop_all_unity_logs.load(Ordering::Relaxed) {
            lc.logs_dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if cfg.drop_info_logs.load(Ordering::Relaxed) && level == UNITY_LOG_TYPE_LOG {
            lc.logs_dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if cfg.disable_log_stacktraces.load(Ordering::Relaxed)
            && options != UNITY_LOG_OPTION_NO_STACKTRACE
        {
            options = UNITY_LOG_OPTION_NO_STACKTRACE;
            lc.stacktraces_stripped.fetch_add(1, Ordering::Relaxed);
        }

        let orig_addr = ORIG_INTERNAL_LOG.load(Ordering::Acquire);
        if orig_addr != 0 {
            let orig: FnInternalLog = core::mem::transmute(orig_addr);
            orig(level, options, msg, obj, method);
        }
    }
}

pub(super) unsafe extern "C-unwind" fn detour_internal_log_exception(
    ex: *mut Il2CppObject,
    obj: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        let lc = log_counters();
        lc.exceptions_total.fetch_add(1, Ordering::Relaxed);

        if config().drop_unity_exception_logs.load(Ordering::Relaxed) {
            lc.exceptions_dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }

        let orig_addr = ORIG_INTERNAL_LOG_EXCEPTION.load(Ordering::Acquire);
        if orig_addr != 0 {
            let orig: FnInternalLogException = core::mem::transmute(orig_addr);
            orig(ex, obj, method);
        }
    }
}

unsafe extern "C-unwind" fn detour_grove_bt_print(
    this: *mut Il2CppObject,
    reader: *mut Il2CppObject,
    text: u64,
    list: u64,
    method: *const MethodInfo,
) -> i32 {
    unsafe {
        if config().silence_grove_bt_print.load(Ordering::Relaxed) {
            log_counters()
                .grove_bt_print_silenced
                .fetch_add(1, Ordering::Relaxed);
            return 1;
        }
        let orig_addr = ORIG_GROVE_BT_PRINT.load(Ordering::Acquire);
        if orig_addr != 0 {
            let orig: FnGroveBtPrint = core::mem::transmute(orig_addr);
            orig(this, reader, text, list, method)
        } else {
            1
        }
    }
}

unsafe fn handle_watch_files(
    orig_slot: &AtomicUsize,
    this: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        if config().skip_missing_watchfiles.load(Ordering::Relaxed) {
            log_counters()
                .watchfiles_prevented
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let orig_addr = orig_slot.load(Ordering::Acquire);
        if orig_addr != 0 {
            let orig: FnWatchFiles = core::mem::transmute(orig_addr);
            orig(this, method);
        }
    }
}

unsafe extern "C-unwind" fn detour_dialogue_watch_files(
    this: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        handle_watch_files(&ORIG_DIALOGUE_WATCH_FILES, this, method);
    }
}

unsafe extern "C-unwind" fn detour_brain_map_watch_files(
    this: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        handle_watch_files(&ORIG_BRAIN_MAP_WATCH_FILES, this, method);
    }
}

unsafe extern "C-unwind" fn detour_item_conv_watch_files(
    this: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        handle_watch_files(&ORIG_ITEM_CONV_WATCH_FILES, this, method);
    }
}
