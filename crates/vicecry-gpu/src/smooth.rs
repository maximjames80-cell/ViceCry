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
/// clocks instead of feeding them. Raised from 500 ms to 1.5 s so single
/// gameplay hitches on 4 GB laptops do not wipe `over_since` before stage 1.
const SAMPLE_GAP_US: u64 = 1_500_000;
/// Periodic status log interval (ms).
const STATUS_INTERVAL_MS: u64 = 30_000;
/// Present-tick fallback engages only if no ORIGIN tick arrived in this long.
const ORIGIN_STALE_US: u64 = 2_000_000;

static SINK: OnceLock<fn(f32, f32)> = OnceLock::new();
static DISABLED: OnceLock<bool> = OnceLock::new();

/// The time between the last two `ORIGIN` waits, in microseconds (process
/// clock), so [`record_origin_tick`] can turn two ticks into a frame cost.
static ORIGIN_LAST_US: AtomicU64 = AtomicU64::new(0);
static PRESENT_LAST_US: AtomicU64 = AtomicU64::new(0);
/// The exponential average of recent frame costs, 0 when unset or reset.
static EMA_US: AtomicU64 = AtomicU64::new(0);
static SAMPLES: AtomicU64 = AtomicU64::new(0);
static GAPS: AtomicU64 = AtomicU64::new(0);
static ORIGIN_TICKS: AtomicU64 = AtomicU64::new(0);
static PRESENT_FALLBACK_TICKS: AtomicU64 = AtomicU64::new(0);
static LAST_STATUS_MS: AtomicU64 = AtomicU64::new(0);

static GOVERNOR: Mutex<Governor> = Mutex::new(Governor::new());

fn process_micros() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

fn process_millis() -> u64 {
    process_micros() / 1_000
}

fn stage_scales(stage: usize, ultra_low: bool) -> (f32, f32) {
    let table: &[(f32, f32)] = if ultra_low { &vicecry_core::smooth16::ULTRA_LOW_STAGES } else { &STAGES };
    table[stage.min(table.len() - 1)]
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
    SAMPLES.fetch_add(1, Ordering::Relaxed);
    let ema = ema_step(EMA_US.load(Ordering::Relaxed), frame_us);
    EMA_US.store(ema, Ordering::Relaxed);
    let pace = pace_us();
    let now_ms = process_millis();
    let ultra_low = crate::cardmem::ultra_low_budget();
    let (update, stage_now) = match GOVERNOR.lock() {
        Ok(mut state) => {
            let stage_before = state.stage;
            let published = state.evaluate_next_for(ema, pace, now_ms, ultra_low);
            let update = published.map(|s| (stage_before, state.stage, s));
            (update, state.stage)
        }
        Err(_) => return,
    };
    if let Some((stage_before, stage_after, (crowd, traffic))) = update {
        tracing::info!(
            stage = stage_after,
            crowd,
            traffic,
            ema_ms = ema / 1000,
            pace_ms = pace / 1000,
            ultra_low,
            climbed = stage_after > stage_before,
            "smooth16: crowd governor scaled ambient density for the frame pace"
        );
        sink(crowd, traffic);
    }
    let last_status = LAST_STATUS_MS.load(Ordering::Relaxed);
    if (last_status == 0 || now_ms.saturating_sub(last_status) >= STATUS_INTERVAL_MS)
        && LAST_STATUS_MS
            .compare_exchange(last_status, now_ms.max(1), Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        let (crowd, traffic) = stage_scales(stage_now, ultra_low);
        tracing::info!(
            stage = stage_now,
            crowd,
            traffic,
            ema_ms = ema / 1000,
            pace_ms = pace / 1000,
            ultra_low,
            samples = SAMPLES.load(Ordering::Relaxed),
            gaps = GAPS.load(Ordering::Relaxed),
            origin_ticks = ORIGIN_TICKS.load(Ordering::Relaxed),
            present_fallback_ticks = PRESENT_FALLBACK_TICKS.load(Ordering::Relaxed),
            sink_set = SINK.get().is_some(),
            disabled = disabled(),
            "smooth16: status"
        );
    }
}

/// A load or pause ended: forget the pace so a long stall does not count as
/// sustained overshoot.
pub fn note_gap() {
    GAPS.fetch_add(1, Ordering::Relaxed);
    EMA_US.store(0, Ordering::Relaxed);
    if let Ok(mut state) = GOVERNOR.lock() {
        state.over_since = None;
        state.under_since = None;
    }
}

/// Turns one `ORIGIN` frame-event tick into a frame cost and feeds it to the
/// governor. Called by [`crate::frame::wait`] whenever an `ORIGIN` token is issued.
pub fn record_origin_tick() {
    let now_us = process_micros();
    ORIGIN_TICKS.fetch_add(1, Ordering::Relaxed);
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

/// Present-thread fallback: feeds `sample_frame` only when no `ORIGIN` tick
/// has fired for over [`ORIGIN_STALE_US`] (2 s).
pub fn record_present_tick() {
    let now_us = process_micros();
    let last_origin = ORIGIN_LAST_US.load(Ordering::Relaxed);
    if last_origin != 0 && now_us.saturating_sub(last_origin) < ORIGIN_STALE_US {
        return;
    }
    PRESENT_FALLBACK_TICKS.fetch_add(1, Ordering::Relaxed);
    let previous = PRESENT_LAST_US.swap(now_us, Ordering::Relaxed);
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
    let ultra_low = crate::cardmem::ultra_low_budget();
    GOVERNOR
        .lock()
        .map(|state| stage_scales(state.stage, ultra_low))
        .unwrap_or((1.0, 1.0))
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
    fn ultra_low_scales_down_at_80_to_120ms_across_20_30_40_and_unpaced() {
        for pace_us in [50_000u32, 33_333, 25_000, 0] {
            let mut state = Governor::new();
            let mut fired = Vec::new();
            let mut now_ms = 0u64;
            for _ in 0..80 {
                if let Some(scales) = state.evaluate_next_for(105_000, pace_us, now_ms, true) {
                    fired.push((state.stage, scales));
                }
                now_ms += 105;
            }
            assert!(
                !fired.is_empty(),
                "governor must fire at 105 ms frame time with pace_us={pace_us}"
            );
            assert!(
                state.stage >= 2,
                "governor should climb past stage 1 with sustained 105 ms frames (pace_us={pace_us}, stage={})",
                state.stage
            );
            let (crowd, traffic) = stage_scales(state.stage, true);
            assert!(crowd < 0.75 && traffic < 0.80, "expected meaningful scale-down, got ({crowd}, {traffic})");
        }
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
