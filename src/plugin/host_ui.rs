//! Safe ergonomic Rust wrapper over `fots_modloader_abi::UiApi`.

use core::ffi::{c_char, c_void};
use fots_modloader_abi::{UiApi, UiChildFn};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn with_cstr<R>(text: &str, f: impl FnOnce(*const c_char) -> R) -> R {
    let bytes = text.as_bytes();
    if bytes.len() < 256 && !bytes.contains(&0) {
        let mut stack = [0u8; 256];
        stack[..bytes.len()].copy_from_slice(bytes);
        stack[bytes.len()] = 0;
        f(stack.as_ptr() as *const c_char)
    } else {
        let cstr = fots_modloader_sdk::to_cstring(text);
        f(cstr.as_ptr())
    }
}

unsafe extern "C" fn child_trampoline<F: FnMut(&HostUi<'_>)>(
    ui: *mut c_void,
    api: *const UiApi,
    user_data: *mut c_void,
) {
    unsafe {
        if api.is_null() || user_data.is_null() {
            return;
        }
        let child = HostUi { ui, api: &*api };
        let cb = &mut *(user_data as *mut F);
        cb(&child);
    }
}

pub(super) struct HostUi<'a> {
    pub(super) ui: *mut c_void,
    pub(super) api: &'a UiApi,
}

impl<'a> HostUi<'a> {
    pub(super) fn heading(&self, text: &str) {
        with_cstr(text, |c| unsafe { (self.api.heading)(self.ui, c) });
    }

    pub(super) fn label(&self, text: &str) {
        with_cstr(text, |c| unsafe { (self.api.label)(self.ui, c) });
    }

    pub(super) fn colored_label(&self, r: u8, g: u8, b: u8, text: &str) {
        with_cstr(text, |c| unsafe {
            (self.api.colored_label)(self.ui, r, g, b, c)
        });
    }

    pub(super) fn separator(&self) {
        unsafe { (self.api.separator)(self.ui) };
    }

    pub(super) fn button(&self, text: &str) -> bool {
        with_cstr(text, |c| unsafe { (self.api.button)(self.ui, c) != 0 })
    }

    pub(super) fn selectable_tab(&self, text: &str, selected: bool) -> bool {
        with_cstr(text, |c| unsafe {
            (self.api.selectable_tab)(self.ui, c, u8::from(selected)) != 0
        })
    }

    pub(super) fn checkbox(&self, text: &str, value: &mut bool) -> bool {
        let mut raw = u8::from(*value);
        let changed = with_cstr(text, |c| unsafe {
            (self.api.checkbox)(self.ui, c, &mut raw) != 0
        });
        *value = raw != 0;
        changed
    }

    pub(super) fn atomic_checkbox(&self, flag: &AtomicBool, text: &str) -> bool {
        let mut val = flag.load(Ordering::Relaxed);
        if self.checkbox(text, &mut val) {
            flag.store(val, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    pub(super) fn slider_f32(&self, label: &str, value: &mut f32, min: f32, max: f32) -> bool {
        with_cstr(label, |c| unsafe {
            (self.api.slider_f32)(self.ui, c, value, min, max) != 0
        })
    }

    pub(super) fn slider_i32(&self, label: &str, value: &mut i32, min: i32, max: i32) -> bool {
        with_cstr(label, |c| unsafe {
            (self.api.slider_i32)(self.ui, c, value, min, max) != 0
        })
    }

    pub(super) fn text_input(&self, label: &str, buf: &mut [u8], len: &mut usize) -> bool {
        with_cstr(label, |c| unsafe {
            (self.api.text_input)(self.ui, c, buf.as_mut_ptr(), buf.len(), len) != 0
        })
    }

    pub(super) fn sparkline(&self, samples: &[f32], max_y: f32, height: f32) {
        unsafe {
            (self.api.sparkline)(self.ui, samples.as_ptr(), samples.len(), max_y, height);
        }
    }

    pub(super) fn progress_bar(&self, fraction: f32, overlay_text: &str) {
        with_cstr(overlay_text, |c| unsafe {
            (self.api.progress_bar)(self.ui, fraction, c);
        });
    }

    pub(super) fn horizontal<F: FnMut(&HostUi<'_>)>(&self, mut f: F) {
        let cb_fn: UiChildFn = child_trampoline::<F>;
        unsafe {
            (self.api.horizontal_begin)(self.ui, cb_fn, (&mut f as *mut F) as *mut c_void);
        }
    }

    pub(super) fn collapsing<F: FnMut(&HostUi<'_>)>(
        &self,
        title: &str,
        default_open: bool,
        mut f: F,
    ) {
        let cb_fn: UiChildFn = child_trampoline::<F>;
        with_cstr(title, |c| unsafe {
            (self.api.collapsing)(
                self.ui,
                c,
                u8::from(default_open),
                cb_fn,
                (&mut f as *mut F) as *mut c_void,
            );
        });
    }
}
