//! Fix for vanilla `Proto.Character::DetectOperables` (`0x727EB0`) per-frame `operableHasChanged`
//! (`+0xB08`) churn bug.
//!
//! Vanilla `DetectOperables` unconditionally marks `operableHasChanged = true` on repeated frames
//! even when both `operableOfInterest (+0xAF8)` and `closestColliderToFocus (+0xB00)` are
//! unchanged, forcing redundant TMP/Canvas UI rebuilds and managed allocations every frame.
//! This detour debounces unchanged pairs to at most once every 250 ms while passing real target
//! changes through immediately.

use crate::optimizations::config;
use crate::probes::{qpc_delta_to_ms, qpc_now};
use crate::rvas;
use crate::stats::log_counters;
use fots_modloader_il2cpp::{Il2CppObject, MethodInfo};
use fots_modloader_sdk::il2cpp::{read_field, write_value_field};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Debounce window (ms) during which unchanged `(operableOfInterest, closestColliderToFocus)`
/// pairs suppress redundant `operableHasChanged = true` writes.
pub const DETECT_OPERABLES_DEBOUNCE_MS: f64 = 250.0;

/// Maximum tracked character entries before stale-entry pruning triggers.
const MAX_TRACKED_CHARACTERS: usize = 256;

/// Pure-Rust per-character 250 ms debounce state machine for `Proto.Character::DetectOperables`.
#[derive(Debug, Default)]
pub struct OperableDebounceTracker {
    last_allowed_ms: HashMap<usize, f64>,
}

impl OperableDebounceTracker {
    /// Evaluate whether `operableHasChanged (+0xB08)` should be suppressed for `char_id`.
    ///
    /// Returns `true` only when `(prev_op, prev_col) == (cur_op, cur_col)` AND less than
    /// `DETECT_OPERABLES_DEBOUNCE_MS` (250 ms) elapsed since the last allowed refresh.
    pub fn should_suppress(
        &mut self,
        char_id: usize,
        prev_op: usize,
        prev_col: usize,
        cur_op: usize,
        cur_col: usize,
        now_ms: f64,
    ) -> bool {
        if cur_op != prev_op || cur_col != prev_col {
            self.record_allowed(char_id, now_ms);
            return false;
        }

        if let Some(&last_ms) = self.last_allowed_ms.get(&char_id)
            && now_ms >= last_ms
            && (now_ms - last_ms) < DETECT_OPERABLES_DEBOUNCE_MS
        {
            return true;
        }

        self.record_allowed(char_id, now_ms);
        false
    }

    /// Clear all tracked character timestamps (e.g., on shutdown or scene reset).
    pub fn clear(&mut self) {
        self.last_allowed_ms.clear();
    }

    fn record_allowed(&mut self, char_id: usize, now_ms: f64) {
        if self.last_allowed_ms.len() >= MAX_TRACKED_CHARACTERS
            && !self.last_allowed_ms.contains_key(&char_id)
        {
            self.last_allowed_ms
                .retain(|_, &mut ts| now_ms >= ts && (now_ms - ts) < 60_000.0);
            if self.last_allowed_ms.len() >= MAX_TRACKED_CHARACTERS {
                self.last_allowed_ms.clear();
            }
        }
        self.last_allowed_ms.insert(char_id, now_ms);
    }
}

pub(super) static ORIG_DETECT_OPERABLES: AtomicUsize = AtomicUsize::new(0);

static DEBOUNCE_TRACKER: OnceLock<Mutex<OperableDebounceTracker>> = OnceLock::new();

fn tracker() -> &'static Mutex<OperableDebounceTracker> {
    DEBOUNCE_TRACKER.get_or_init(|| Mutex::new(OperableDebounceTracker::default()))
}

/// Reset per-character `DetectOperables` debounce state (called on hook removal / shutdown).
pub fn reset_tracker() {
    if let Some(m) = DEBOUNCE_TRACKER.get() {
        let mut guard = m.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
    }
}

type FnDetectOperables =
    unsafe extern "C-unwind" fn(this: *mut Il2CppObject, method: *const MethodInfo);

/// `extern "C-unwind"` MinHook detour for `Proto.Character::DetectOperables` (`0x727EB0`).
///
/// Uses `extern "C-unwind"` so IL2CPP managed exceptions thrown inside original `DetectOperables`
/// unwind cleanly instead of aborting the process.
pub(super) unsafe extern "C-unwind" fn detour_detect_operables(
    this: *mut Il2CppObject,
    method: *const MethodInfo,
) {
    unsafe {
        let orig_addr = ORIG_DETECT_OPERABLES.load(Ordering::Acquire);
        if orig_addr == 0 {
            return;
        }
        let orig: FnDetectOperables = core::mem::transmute(orig_addr);

        if this.is_null() || !config().fix_detect_operables.load(Ordering::Relaxed) {
            orig(this, method);
            return;
        }

        let prev_op: usize = read_field(this, rvas::CHARACTER_OPERABLE_OF_INTEREST_OFFSET);
        let prev_col: usize = read_field(this, rvas::CHARACTER_CLOSEST_COLLIDER_OFFSET);

        orig(this, method);

        let cur_op: usize = read_field(this, rvas::CHARACTER_OPERABLE_OF_INTEREST_OFFSET);
        let cur_col: usize = read_field(this, rvas::CHARACTER_CLOSEST_COLLIDER_OFFSET);
        let has_changed: u8 = read_field(this, rvas::CHARACTER_OPERABLE_HAS_CHANGED_OFFSET);

        if cur_op != prev_op || cur_col != prev_col || has_changed != 0 {
            let now_ms = qpc_delta_to_ms(qpc_now());
            let suppress = {
                let mut guard = tracker().lock().unwrap_or_else(|e| e.into_inner());
                guard.should_suppress(this as usize, prev_op, prev_col, cur_op, cur_col, now_ms)
            };
            if suppress && has_changed != 0 {
                write_value_field(this, rvas::CHARACTER_OPERABLE_HAS_CHANGED_OFFSET, 0u8);
                log_counters()
                    .detect_operables_suppressed
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}
