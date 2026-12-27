#![allow(unsafe_code)]

use super::ProfilerPlugin;
use crate::install_rva_hook;
use crate::rvas;
use crate::stats::{self, ProbeId};
use core::ffi::{CStr, c_char, c_void};
use fots_modloader_abi::{FOTS_ABI_VERSION, HookApi, PLUGIN_FLAG_RUNTIME_INIT, UiApi, UiChildFn};
use fots_modloader_sdk::hooks::HookManager;
use fots_modloader_sdk::plugin::Plugin;
use fots_modloader_sdk::ui::Ui;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

#[test]
fn fots_plugin_info_returns_expected_metadata() {
    assert_eq!(ProfilerPlugin::META.name, "profiler");
    assert_eq!(ProfilerPlugin::META.version, "0.3.0");
    assert_eq!(ProfilerPlugin::META.load_order, 50);
    assert_eq!(ProfilerPlugin::META.ui_tab, Some("Profiler"));

    let info_ptr = crate::__fots_plugin_abi::fots_plugin_info();
    assert!(!info_ptr.is_null());
    let info = unsafe { *info_ptr };
    assert_eq!(info.abi_version, FOTS_ABI_VERSION);
    assert_eq!(info.flags, PLUGIN_FLAG_RUNTIME_INIT);
    assert_eq!(info.load_order, 50);
    assert!(!info.name.is_null());
    assert!(!info.version.is_null());

    let name = unsafe { CStr::from_ptr(info.name).to_str().unwrap() };
    let version = unsafe { CStr::from_ptr(info.version).to_str().unwrap() };
    assert_eq!(name, "profiler");
    assert_eq!(version, "0.3.0");
}

#[test]
fn host_hook_manager_lifecycle_creates_enables_and_removes_on_drop() {
    static CREATED: AtomicU64 = AtomicU64::new(0);
    static ENABLED: AtomicU64 = AtomicU64::new(0);
    static DISABLED: AtomicU64 = AtomicU64::new(0);
    static REMOVED: AtomicU64 = AtomicU64::new(0);

    unsafe extern "C" fn mock_create_raw(
        _target: *mut c_void,
        _detour: *mut c_void,
        _out_orig: *mut *mut c_void,
    ) -> u64 {
        0
    }
    unsafe extern "C" fn mock_create_rva(
        rva: usize,
        icf_shared: u8,
        _detour: *mut c_void,
        out_orig: *mut *mut c_void,
    ) -> u64 {
        unsafe {
            if icf_shared != 0 || rva == 0 {
                return 0;
            }
            if !out_orig.is_null() {
                *out_orig = (0x1000_0000usize + rva) as *mut c_void;
            }
            CREATED.fetch_add(1, Ordering::Relaxed) + 1
        }
    }
    unsafe extern "C" fn mock_enable(handle: u64) -> i32 {
        if handle != 0 {
            ENABLED.fetch_add(1, Ordering::Relaxed);
            1
        } else {
            0
        }
    }
    unsafe extern "C" fn mock_disable(handle: u64) -> i32 {
        if handle != 0 {
            DISABLED.fetch_add(1, Ordering::Relaxed);
            1
        } else {
            0
        }
    }
    unsafe extern "C" fn mock_remove(handle: u64) -> i32 {
        if handle != 0 {
            REMOVED.fetch_add(1, Ordering::Relaxed);
            1
        } else {
            0
        }
    }

    let hooks = HookManager::from_host(HookApi {
        create_raw: mock_create_raw,
        create_rva: mock_create_rva,
        enable: mock_enable,
        disable: mock_disable,
        remove: mock_remove,
    });
    let orig_slot = AtomicUsize::new(0);
    {
        let hook = unsafe {
            install_rva_hook(
                &hooks,
                rvas::DEBUG_LOG_HANDLER_INTERNAL_LOG,
                mock_disable as *mut c_void,
                &orig_slot,
            )
        }
        .expect("host HookManager install should succeed");
        assert_eq!(
            orig_slot.load(Ordering::Acquire),
            0x1000_0000 + rvas::DEBUG_LOG_HANDLER_INTERNAL_LOG.method.rva
        );
        assert_eq!(CREATED.load(Ordering::Relaxed), 1);
        assert_eq!(ENABLED.load(Ordering::Relaxed), 1);
        assert_eq!(DISABLED.load(Ordering::Relaxed), 0);
        assert_eq!(REMOVED.load(Ordering::Relaxed), 0);
        drop(hook);
    }
    assert_eq!(DISABLED.load(Ordering::Relaxed), 1);
    assert_eq!(REMOVED.load(Ordering::Relaxed), 1);
}

#[test]
fn single_profiler_tab_renders_all_three_subtabs_without_removed_junk() {
    #[derive(Default)]
    struct MockUiState {
        texts: Vec<String>,
        buttons: Vec<String>,
        selectable_tabs: Vec<(String, bool)>,
        checkboxes: Vec<String>,
        sliders: Vec<String>,
        sparklines: usize,
        progress_bars: usize,
        click_button: Option<String>,
        click_tab: Option<String>,
        toggle_checkbox: Option<String>,
    }

    unsafe fn cstr_to_string(ptr: *const c_char) -> String {
        unsafe {
            if ptr.is_null() {
                String::new()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    unsafe extern "C" fn m_heading(ui: *mut c_void, text: *const c_char) {
        unsafe {
            (*(ui as *mut MockUiState)).texts.push(cstr_to_string(text));
        }
    }
    unsafe extern "C" fn m_label(ui: *mut c_void, text: *const c_char) {
        unsafe {
            (*(ui as *mut MockUiState)).texts.push(cstr_to_string(text));
        }
    }
    unsafe extern "C" fn m_colored_label(
        ui: *mut c_void,
        _r: u8,
        _g: u8,
        _b: u8,
        text: *const c_char,
    ) {
        unsafe {
            (*(ui as *mut MockUiState)).texts.push(cstr_to_string(text));
        }
    }
    unsafe extern "C" fn m_separator(_ui: *mut c_void) {}
    unsafe extern "C" fn m_button(ui: *mut c_void, text: *const c_char) -> u8 {
        unsafe {
            let st = &mut *(ui as *mut MockUiState);
            let s = cstr_to_string(text);
            let clicked = st.click_button.as_deref() == Some(s.as_str());
            st.buttons.push(s);
            u8::from(clicked)
        }
    }
    unsafe extern "C" fn m_checkbox(ui: *mut c_void, text: *const c_char, val: *mut u8) -> u8 {
        unsafe {
            let st = &mut *(ui as *mut MockUiState);
            let s = cstr_to_string(text);
            let toggled = st.toggle_checkbox.as_deref() == Some(s.as_str());
            st.checkboxes.push(s);
            if toggled && !val.is_null() {
                *val = u8::from(*val == 0);
                1
            } else {
                0
            }
        }
    }
    unsafe extern "C" fn m_slider_f32(
        ui: *mut c_void,
        label: *const c_char,
        _val: *mut f32,
        _min: f32,
        _max: f32,
    ) -> u8 {
        unsafe {
            (*(ui as *mut MockUiState))
                .sliders
                .push(cstr_to_string(label));
            0
        }
    }
    unsafe extern "C" fn m_slider_i32(
        ui: *mut c_void,
        label: *const c_char,
        _val: *mut i32,
        _min: i32,
        _max: i32,
    ) -> u8 {
        unsafe {
            (*(ui as *mut MockUiState))
                .sliders
                .push(cstr_to_string(label));
            0
        }
    }
    unsafe extern "C" fn m_text_input(
        _ui: *mut c_void,
        _label: *const c_char,
        _buf: *mut u8,
        _cap: usize,
        _len_out: *mut usize,
    ) -> u8 {
        0
    }
    unsafe extern "C" fn m_sparkline(
        ui: *mut c_void,
        _samples: *const f32,
        _count: usize,
        _max_y: f32,
        _height: f32,
    ) {
        unsafe {
            (*(ui as *mut MockUiState)).sparklines += 1;
        }
    }
    unsafe extern "C" fn m_progress_bar(ui: *mut c_void, _fraction: f32, text: *const c_char) {
        unsafe {
            let st = &mut *(ui as *mut MockUiState);
            st.progress_bars += 1;
            st.texts.push(cstr_to_string(text));
        }
    }
    unsafe extern "C" fn m_horizontal_begin(
        ui: *mut c_void,
        cb: UiChildFn,
        user_data: *mut c_void,
    ) {
        unsafe {
            cb(ui, &MOCK_UI_API as *const UiApi, user_data);
        }
    }
    unsafe extern "C" fn m_collapsing(
        ui: *mut c_void,
        title: *const c_char,
        _default_open: u8,
        cb: UiChildFn,
        user_data: *mut c_void,
    ) {
        unsafe {
            (*(ui as *mut MockUiState))
                .texts
                .push(cstr_to_string(title));
            cb(ui, &MOCK_UI_API as *const UiApi, user_data);
        }
    }
    unsafe extern "C" fn m_gpu_ms() -> f32 {
        7.25
    }
    unsafe extern "C" fn m_present_ms() -> f32 {
        16.5
    }
    unsafe extern "C" fn m_selectable_tab(
        ui: *mut c_void,
        text: *const c_char,
        selected: u8,
    ) -> u8 {
        unsafe {
            let st = &mut *(ui as *mut MockUiState);
            let s = cstr_to_string(text);
            let clicked = st.click_tab.as_deref() == Some(s.as_str());
            st.selectable_tabs.push((s, selected != 0));
            u8::from(clicked)
        }
    }
    unsafe extern "C" fn m_combo_box(
        _ui: *mut c_void,
        _id_and_label: *const c_char,
        _items: *const *const c_char,
        _item_count: usize,
        _selected_idx: *mut usize,
    ) -> u8 {
        0
    }
    unsafe extern "C" fn m_draw_native_texture(
        _ui: *mut c_void,
        _srv_ptr: *mut c_void,
        _width: f32,
        _height: f32,
        _u0: f32,
        _v0: f32,
        _u1: f32,
        _v1: f32,
    ) {
    }
    unsafe extern "C" fn m_columns(
        ui: *mut c_void,
        count: usize,
        cb: fots_modloader_abi::UiColumnFn,
        ud: *mut c_void,
    ) {
        unsafe {
            for idx in 0..count {
                cb(ui, &MOCK_UI_API, idx, ud);
            }
        }
    }
    unsafe extern "C" fn m_card_begin(
        ui: *mut c_void,
        cb: fots_modloader_abi::UiChildFn,
        ud: *mut c_void,
    ) {
        unsafe {
            cb(ui, &MOCK_UI_API, ud);
        }
    }

    static MOCK_UI_API: UiApi = UiApi {
        heading: m_heading,
        label: m_label,
        colored_label: m_colored_label,
        separator: m_separator,
        button: m_button,
        checkbox: m_checkbox,
        slider_f32: m_slider_f32,
        slider_i32: m_slider_i32,
        text_input: m_text_input,
        sparkline: m_sparkline,
        progress_bar: m_progress_bar,
        horizontal_begin: m_horizontal_begin,
        collapsing: m_collapsing,
        gpu_frame_ms: m_gpu_ms,
        present_frame_ms: m_present_ms,
        selectable_tab: m_selectable_tab,
        combo_box: m_combo_box,
        draw_native_texture: m_draw_native_texture,
        columns: m_columns,
        card_begin: m_card_begin,
    };

    let render_with = |plugin: &mut ProfilerPlugin, state: &mut MockUiState| {
        let mut ui =
            unsafe { Ui::from_raw((state as *mut MockUiState).cast::<c_void>(), &MOCK_UI_API) };
        plugin.draw_ui(&mut ui);
    };

    let mut plugin = ProfilerPlugin;

    let mut overview = MockUiState::default();
    render_with(&mut plugin, &mut overview);
    assert!((stats::gpu_dx11_ms() - 7.25).abs() < 1e-4);
    assert!((stats::present_frame_ms() - 16.5).abs() < 1e-4);
    assert_eq!(overview.sparklines, 1);
    assert_eq!(overview.progress_bars, 3);
    assert!(
        overview
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Overview" && *sel)
    );
    assert!(
        overview
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Optimizer" && !*sel)
    );
    assert!(
        overview
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Hotspots" && !*sel)
    );
    assert!(
        overview
            .buttons
            .iter()
            .any(|b| b == "Save Benchmark Snapshot")
    );
    assert!(overview.texts.iter().any(|t| t.starts_with("GC Heap:")));

    let mut optimizer = MockUiState {
        click_tab: Some("Optimizer".to_string()),
        ..MockUiState::default()
    };
    render_with(&mut plugin, &mut optimizer);
    assert!(optimizer.buttons.iter().any(|b| b == "Restore Vanilla"));
    assert!(
        optimizer
            .buttons
            .iter()
            .any(|b| b == "Apply Smart Shadows Now")
    );
    assert!(
        optimizer
            .buttons
            .iter()
            .any(|b| b == "Restore Vanilla (EveryFrame)")
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Default" && !*sel)
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "512" && *sel)
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "1024" && !*sel)
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Off" && !*sel)
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Quality" && *sel)
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Balanced" && *sel)
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, _)| t == "Performance")
    );
    assert!(optimizer.texts.iter().any(|t| t.starts_with("DLSS:")));
    assert_eq!(
        optimizer.sliders,
        vec![
            "Nearest Dynamic Lights".to_string(),
            "Light Fade Distance (m)".to_string(),
            "GC Time Slice (ms)".to_string()
        ]
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Auto" && *sel)
    );
    assert!(
        optimizer
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Manual" && !*sel)
    );
    for expected_cb in [
        "SECTR CullShadows = 0 (skip off-sector shadow un-culling)",
        "Volumetrics",
        "ContactShadows",
        "SSR",
        "SSAO",
        "SubsurfaceScattering",
        "LowResTransparent",
        "DepthPrepassWithDeferred",
        "MotionBlur",
        "DepthOfField",
        "Decals",
        "Distortion",
        "Fix DetectOperables Churn (+0xB08 250ms debounce)",
        "Optimize NPCs (PlayerManager)",
        "Disable Unity Logs",
        "Silence Grove.BTBase::Print",
        "Fix WatchFiles",
        "High Background Load Priority",
        "Throttle ReflectionProbes",
        "Prefetch Actors Asset",
    ] {
        assert!(
            optimizer.checkboxes.iter().any(|c| c == expected_cb),
            "missing expected Optimizer checkbox: {expected_cb}"
        );
    }

    let mut hotspots_hidden = MockUiState {
        click_tab: Some("Hotspots".to_string()),
        ..MockUiState::default()
    };
    render_with(&mut plugin, &mut hotspots_hidden);
    assert!(
        hotspots_hidden
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Avg v" && *sel)
    );
    assert!(
        hotspots_hidden
            .selectable_tabs
            .iter()
            .any(|(t, sel)| t == "Max" && !*sel)
    );
    assert!(
        hotspots_hidden
            .texts
            .iter()
            .any(|t| t.contains("No active probe samples yet"))
    );

    let mut hotspots_all = MockUiState {
        toggle_checkbox: Some("Show zero-call probes".to_string()),
        ..MockUiState::default()
    };
    render_with(&mut plugin, &mut hotspots_all);
    for id in ProbeId::ALL {
        assert!(
            hotspots_all
                .texts
                .iter()
                .any(|t| t.contains(id.display_name())),
            "missing focused probe {}",
            id.display_name()
        );
    }

    let banned = [
        "Obi",
        "MagicaCloth",
        "PuppetMaster",
        "BlendShapes",
        "Disable All",
        "256px",
        "LOD Bias",
        "Skip HDShadowManager",
        "Skip BehaviorManager",
    ];
    for state in [&overview, &optimizer, &hotspots_hidden, &hotspots_all] {
        for (tab_text, _) in &state.selectable_tabs {
            assert!(
                !tab_text.contains('[') && !tab_text.contains(']'),
                "bracketed selectable_tab label found: '{tab_text}'"
            );
        }
        for text in state
            .texts
            .iter()
            .chain(state.buttons.iter())
            .chain(state.selectable_tabs.iter().map(|(t, _)| t))
            .chain(state.checkboxes.iter())
            .chain(state.sliders.iter())
        {
            for word in banned {
                assert!(
                    !text.contains(word),
                    "banned junk label '{word}' found in UI text: '{text}'"
                );
            }
        }
    }
}
