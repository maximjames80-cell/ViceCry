//! The Smooth-16 crowd governor: holds a capped run at its frame budget in
//! crowded scenes by scaling the title's ambient crowd and traffic density
//! (`vicecry_hle::population`) while a scene outruns the pace.
//!
//! A capped frame that cannot be rendered inside its interval shows up as a
//! late frame-event tick: the time between one `ORIGIN` wait and the next
//! (sampled by [`record_origin_tick`], called from `crate::frame`) exceeds
//! the pace. The ladder itself lives in `vicecry_core::smooth16` (pure and
//! host-testable); this module samples the pace, drives the ladder and
//! publishes the scales through a sink registered by `vicecry-hle`
//! ([`on_density_scale`]), so this module stays independent of HLE.
//! `VICECRY_ADAPTIVE_CROWD=0` disables it, and it stays silent unless a sink
//! is registered: the governor exists for the smooth 16 FPS profiles.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use vicecry_core::smooth16::{Governor, ema_step};

/// Frames longer than this are loads and menus, not density: they reset the
/// clocks instead of feeding them.
const SAMPLE_GAP_US: u64 = 500_000;

static SINK: OnceLock<fn(f32, f32)> = OnceLock::new();
static DISABLED: OnceLock<bool> = OnceLock::new();

/// The time between the last two `ORIGIN` waits, in microseconds (process
/// clock), so [`record_origin_tick`] can turn two ticks into a frame cost.
static ORIGIN_LAST_US: AtomicU64 = AtomicU64::new(0);
/// The exponential average of recent frame costs, 0 when unset or reset.
static EMA_US: AtomicU64 = AtomicU64::new(0);

static GOVERNOR: Mutex<Governor> = Mutex::new(Governor::new());

fn process_millis() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

fn is_disabled_value(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false"))
}

fn disabled() -> bool {
    *DISABLED.get_or_init(|| is_disabled_value(std::env::var("VICECRY_ADAPTIVE_CROWD").ok().as_deref()))
}

/// Registers the sink the governor publishes its scales to. Called once by
/// `vicecry-hle` when the title's population hooks are in place, before the
/// first frame. Returns `false` when a sink is already registered.
pub fn on_density_scale(sink: fn(f32, f32)) -> bool {
    SINK.set(sink).is_ok()
}

/// The pace the title is held to (microseconds), or 0 when nothing is paced.
fn pace_us() -> u32 {
    crate::frame::interval_us()
}

/// Records the cost of one title frame (one `ORIGIN`-wait period). A gap
/// longer than [`SAMPLE_GAP_US`] (a load, a pause) resets the average and
/// the clocks instead of feeding them.
pub fn sample_frame(frame_us: u64) {
    let Some(sink) = SINK.get() else { return };
    if disabled() {
        return;
    }
    if frame_us > SAMPLE_GAP_US {
        note_gap();
        return;
    }
    let ema = ema_step(EMA_US.load(Ordering::Relaxed), frame_us);
    EMA_US.store(ema, Ordering::Relaxed);
    let pace = pace_us();
    let now_ms = process_millis();
    let update = GOVERNOR.lock().ok().and_then(|mut state| {
        let stage_before = state.stage;
        let published = state.evaluate_next(ema, pace, now_ms)?;
        Some((stage_before, state.stage, published))
    });
    if let Some((stage_before, stage_after, (crowd, traffic))) = update {
        tracing::info!(
            stage = stage_after,
            crowd,
            traffic,
            ema_ms = ema / 1000,
            pace_ms = pace / 1000,
            climbed = stage_after > stage_before,
            "smooth16: crowd governor scaled ambient density for the frame pace"
        );
        sink(crowd, traffic);
    }
}

/// A load or pause ended: forget the pace so a long stall does not count as
/// sustained overshoot.
pub fn note_gap() {
    EMA_US.store(0, Ordering::Relaxed);
    if let Ok(mut state) = GOVERNOR.lock() {
        state.over_since = None;
        state.under_since = None;
    }
}

/// Turns one `ORIGIN` frame-event tick into a frame cost and feeds it to the
/// governor. Called by [`crate::frame::wait`] on the pace thread.
pub fn record_origin_tick() {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let now_us = START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64;
    let previous = ORIGIN_LAST_US.swap(now_us, Ordering::Relaxed);
    if previous == 0 {
        return;
    }
    let frame_us = now_us.saturating_sub(previous);
    if frame_us > SAMPLE_GAP_US {
        note_gap();
    } else {
        sample_frame(frame_us);
    }
}

/// The scales the governor holds right now (for diagnostics).
pub fn scales() -> (f32, f32) {
    GOVERNOR.lock().map(|state| state.scales()).unwrap_or((1.0, 1.0))
}

// Re-exported for parity with the core ladder's constants in diagnostics.
pub use vicecry_core::smooth16::STAGES;

#[cfg(test)]
mod tests {
    use super::*;
    use vicecry_core::smooth16::ema_step;

    #[test]
    fn the_ladder_logic_lives_in_core_and_stays_tested_there() {
        // The governor here is glue; the pure ladder and its tests are in
        // vicecry-core::smooth16. Guard only the glue's wiring shape.
        let mut state = Governor::new();
        let mut publish = Vec::new();
        state.evaluate(90_000, 62_500, 0, &mut publish);
        assert_eq!(state.scales(), (1.0, 1.0));
        state.evaluate(90_000, 62_500, 2_000, &mut publish);
        assert_eq!(state.scales(), (0.85, 0.90));
        assert_eq!(vicecry_core::smooth16::STAGES[1], (0.85, 0.90));
    }

    #[test]
    fn the_ema_helper_matches_the_core_definition() {
        assert_eq!(ema_step(0, 100_000), 100_000);
        assert_eq!(ema_step(ema_step(0, 62_500), 125_000), 62_500 - 7_812 + 15_625);
    }

    #[test]
    fn disabled_env_parsing_matches_exact_semantics() {
        for off in [Some("0"), Some(" 0 "), Some("off"), Some("OFF"), Some("false"), Some("False")] {
            assert!(is_disabled_value(off), "expected disabled for {off:?}");
        }
        for on in [None, Some(""), Some("1"), Some("on"), Some("true"), Some("auto")] {
            assert!(!is_disabled_value(on), "expected enabled for {on:?}");
        }
    }
}
