//! The Smooth-16 crowd governor's ladder: a small state machine that watches
//! a run's frame cost against its pace and holds density scales for the
//! title's ambient crowd and traffic (`vicecry_hle::population`).
//!
//! Pure logic, host-testable: `vicecry-gpu`'s `smooth` module feeds it the
//! measured frame costs and publishes what it returns. The scales only ever
//! shrink the world (the floor keeps over half of it alive) and restore to
//! 1.0 when headroom returns. A run is the governor's business only at a
//! pace of 33 FPS or slower: the smooth 16 FPS profiles, never a 60 FPS run.

/// The density scales of each ladder stage: (crowd, traffic). Stage 0 is the
/// untouched 1.0. The floor keeps the world alive: even the deepest stage
/// leaves over half the ambient life in place.
pub const STAGES: [(f32, f32); 4] = [(1.0, 1.0), (0.85, 0.90), (0.70, 0.75), (0.55, 0.60)];

/// Deeper crowd/traffic ladder for ultra-low VRAM (<= 4.5 GiB) GPUs struggling
/// in dense downtown areas: sheds ambient CPU/draw-call load down to 15%
/// pedestrians / 20% traffic when frame times stay above ~20.8 FPS (48 ms),
/// restoring smoothly as headroom returns in quieter areas.
pub const ULTRA_LOW_STAGES: [(f32, f32); 5] = [(1.0, 1.0), (0.70, 0.75), (0.45, 0.50), (0.25, 0.30), (0.15, 0.20)];
/// Target frame time (~20.8 FPS) used when an ultra-low VRAM GPU runs uncapped
/// or at a faster cap, actively defending 20 FPS in dense downtown scenes.
pub const ULTRA_LOW_TARGET_US: u32 = 48_000;
/// Faster climb intervals on ultra-low VRAM GPUs (~4.75 s to stage 4).
pub const ULTRA_LOW_STAGE_1_MS: u64 = 1_000;
pub const ULTRA_LOW_STAGE_N_MS: u64 = 1_250;

/// Overshoot must hold this long before the governor climbs to stage 1.
pub const STAGE_1_MS: u64 = 2_000;
/// Each deeper stage needs its own overshoot grade held this long after the
/// stage before it was reached.
pub const STAGE_N_MS: u64 = 2_500;
/// Headroom must hold this long before one step back down the ladder.
pub const RECOVER_MS: u64 = 4_000;
/// A pace of 33 FPS or slower engages the governor; faster paces never do.
pub const ENGAGE_INTERVAL_US: u32 = 30_000;

/// One ladder position: its stage, its overshoot clock and its headroom
/// clock, plus the stage whose scales are currently published.
#[derive(Debug, Default, PartialEq)]
pub struct Governor {
    /// Ladder position; an index into [`STAGES`].
    pub stage: usize,
    /// Milliseconds (any monotonic clock) when the current overshoot began.
    pub over_since: Option<u64>,
    /// Milliseconds when sustained headroom began.
    pub under_since: Option<u64>,
    /// The stage whose scales the sink already holds. Stage 0 is the
    /// implicit starting point: the untouched 1.0 needs no publish.
    pub published_stage: Option<usize>,
}

impl Governor {
    pub const fn new() -> Self {
        Governor { stage: 0, over_since: None, under_since: None, published_stage: Some(0) }
    }

    /// Allocation-free evaluation of the ladder at `now_ms` (monotonic
    /// milliseconds). Returns the new scales only when the stage changed from
    /// what the sink already holds.
    pub fn evaluate_next(&mut self, ema_us: u64, pace_us: u32, now_ms: u64) -> Option<(f32, f32)> {
        self.evaluate_next_for(ema_us, pace_us, now_ms, false)
    }

    /// Evaluates the ladder, optionally using the ultra-low VRAM policy:
    /// - Engages even when uncapped (`pace_us == 0`) or capped above 33 FPS,
    ///   targeting `ULTRA_LOW_TARGET_US` (~18 FPS).
    /// - Uses the deeper `ULTRA_LOW_STAGES` ladder and faster climb intervals.
    /// - Publishes recovered stages immediately on the recovery tick.
    pub fn evaluate_next_for(
        &mut self,
        ema_us: u64,
        pace_us: u32,
        now_ms: u64,
        ultra_low: bool,
    ) -> Option<(f32, f32)> {
        let effective_pace = if ultra_low && pace_us < ENGAGE_INTERVAL_US {
            ULTRA_LOW_TARGET_US
        } else if pace_us < ENGAGE_INTERVAL_US {
            self.over_since = None;
            self.under_since = None;
            return None;
        } else {
            pace_us
        };
        let stages: &[(f32, f32)] = if ultra_low { &ULTRA_LOW_STAGES } else { &STAGES };
        let stage_1_ms = if ultra_low { ULTRA_LOW_STAGE_1_MS } else { STAGE_1_MS };
        let stage_n_ms = if ultra_low { ULTRA_LOW_STAGE_N_MS } else { STAGE_N_MS };
        let pace = u64::from(effective_pace);
        // Grade of the current overshoot, and what the next stage needs held:
        // stage 1 needs any overshoot, stage 2 a deeper one, stage 3+ the deepest.
        let over_1 = ema_us > pace;
        let over_2 = ema_us > pace + pace / 5;
        let over_3 = ema_us > pace + 2 * pace / 5;
        let under = ema_us < pace - pace / 8;

        if under {
            // Headroom held long enough takes one step back down the ladder.
            self.over_since = None;
            let since = self.under_since.get_or_insert(now_ms);
            if now_ms - *since >= RECOVER_MS && self.stage > 0 {
                self.stage -= 1;
                *since = now_ms;
                if ultra_low {
                    let idx = self.stage.min(stages.len() - 1);
                    if self.published_stage != Some(idx) {
                        self.published_stage = Some(idx);
                        return Some(stages[idx]);
                    }
                }
            }
            return None;
        }
        self.under_since = None;

        let (grade_held, hold_ms) = match self.stage {
            0 => (over_1, stage_1_ms),
            1 => (over_2, stage_n_ms),
            _ => (over_3, stage_n_ms),
        };
        if grade_held {
            let since = self.over_since.get_or_insert(now_ms);
            if now_ms - *since >= hold_ms {
                self.stage = (self.stage + 1).min(stages.len() - 1);
                self.over_since = None;
            }
        } else {
            self.over_since = None;
        }

        let idx = self.stage.min(stages.len() - 1);
        let scales = stages[idx];
        if self.published_stage != Some(idx) {
            self.published_stage = Some(idx);
            Some(scales)
        } else {
            None
        }
    }

    /// One evaluation of the ladder at `now_ms` (monotonic milliseconds).
    /// Appends the scales that must be published after this evaluation; a
    /// repeat of the published scales is not appended again.
    pub fn evaluate(&mut self, ema_us: u64, pace_us: u32, now_ms: u64, publish: &mut Vec<(f32, f32)>) {
        if let Some(scales) = self.evaluate_next(ema_us, pace_us, now_ms) {
            publish.push(scales);
        }
    }

    /// The scales the governor holds right now.
    pub fn scales(&self) -> (f32, f32) {
        STAGES[self.stage.min(STAGES.len() - 1)]
    }
}

/// The exponential average of recent frame costs with a 1/8 decay weight
/// (the average spans roughly the last eight frames, half a second at 16
/// FPS), or the sample itself when `previous` is 0 (unset or reset).
pub fn ema_step(previous: u64, frame_us: u64) -> u64 {
    if previous == 0 {
        frame_us
    } else {
        previous - (previous >> 3) + (frame_us >> 3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(state: &mut Governor, pace: u32, ema: u64, from: u64, until: u64) -> Vec<(f32, f32)> {
        let mut publish = Vec::new();
        for ms in from..until {
            state.evaluate(ema, pace, ms, &mut publish);
        }
        publish
    }

    #[test]
    fn ultra_low_engages_when_uncapped_and_reaches_deep_stage_and_recovers() {
        let mut state = Governor::new();
        let mut published = Vec::new();
        // 140 ms (~7 FPS) uncapped: must climb all the way to (0.15, 0.20).
        for ms in (0..12_000).step_by(100) {
            if let Some(s) = state.evaluate_next_for(140_000, 0, ms, true) {
                published.push(s);
            }
        }
        assert_eq!(published.last().copied(), Some((0.15, 0.20)));
        assert_eq!(state.stage, ULTRA_LOW_STAGES.len() - 1);
        // Sustained headroom (< 42 ms) steps down and immediately publishes.
        let mut recovered = Vec::new();
        for ms in (12_000..17_000).step_by(100) {
            if let Some(s) = state.evaluate_next_for(38_000, 0, ms, true) {
                recovered.push(s);
            }
        }
        assert_eq!(recovered, vec![(0.25, 0.30)]);
    }

    #[test]
    fn fast_paces_and_unpaced_runs_never_engage() {
        let mut state = Governor::new();
        let publish = run(&mut state, 16_667, 90_000, 0, 30_000);
        assert_eq!(state.stage, 0);
        assert!(publish.is_empty());
        let mut state = Governor::new();
        let publish = run(&mut state, 0, 90_000, 0, 30_000);
        assert_eq!(state.stage, 0);
        assert!(publish.is_empty());
    }

    #[test]
    fn sustained_overshoot_climbs_the_ladder_and_publishes_each_stage() {
        let mut state = Governor::new();
        let pace = 62_500u32;
        // 70 ms frames: over the budget (62.5 ms) but under the second grade
        // (75 ms): only stage 1's hold runs.
        let publish = run(&mut state, pace, 70_000, 0, 5_000);
        assert_eq!(state.stage, 1);
        assert_eq!(publish, [(0.85, 0.90)]);
        // 80 ms frames clear the second grade (75 ms) but not the third
        // (87.5 ms); stage 2 needs its own hold after stage 1.
        let publish = run(&mut state, pace, 80_000, 5_000, 7_000);
        assert_eq!(state.stage, 1, "stage 2 needs its full hold");
        assert!(publish.is_empty(), "no new scales until the stage moves");
        let publish = run(&mut state, pace, 80_000, 7_000, 12_000);
        assert_eq!(state.stage, 2);
        assert_eq!(publish, [(0.70, 0.75)]);
        // 120 ms frames clear the third grade; stage 3 likewise.
        let publish = run(&mut state, pace, 120_000, 12_000, 14_000);
        assert_eq!(state.stage, 2);
        assert!(publish.is_empty(), "no new scales until the stage moves");
        let publish = run(&mut state, pace, 120_000, 14_000, 19_000);
        assert_eq!(state.stage, 3);
        assert_eq!(publish, [(0.55, 0.60)]);
    }

    #[test]
    fn headroom_walks_back_down_one_stage_per_hold() {
        let mut state = Governor::new();
        let pace = 62_500u32;
        run(&mut state, pace, 120_000, 0, 19_000);
        assert_eq!(state.stage, 3);
        // 54 ms is under budget with margin (budget - 12.5% = 54 687 µs).
        run(&mut state, pace, 54_000, 19_000, 23_200);
        assert_eq!(state.stage, 2);
        run(&mut state, pace, 54_000, 23_200, 27_400);
        assert_eq!(state.stage, 1);
        run(&mut state, pace, 54_000, 27_400, 40_000);
        assert_eq!(state.stage, 0);
    }

    #[test]
    fn a_stage_needs_its_full_hold_every_time() {
        let mut state = Governor::new();
        let pace = 62_500u32;
        // Over for one millisecond under the hold, then headroom resets the
        // clock: three rounds of that and the ladder still has not moved.
        for round in 0..3u64 {
            let base = round * 6_000;
            run(&mut state, pace, 90_000, base, base + STAGE_1_MS - 1);
            run(&mut state, pace, 54_000, base + STAGE_1_MS, base + 2_500);
        }
        assert_eq!(state.stage, 0);
    }

    #[test]
    fn the_stage_floor_never_boots_the_world() {
        let mut state = Governor::new();
        run(&mut state, 62_500, 200_000, 0, 120_000);
        assert_eq!(state.stage, 3);
        let (crowd, traffic) = state.scales();
        assert!((0.5..=1.0).contains(&crowd) && (0.5..=1.0).contains(&traffic));
    }

    #[test]
    fn the_ema_tracks_a_ramp_and_seeds_from_the_first_sample() {
        assert_eq!(ema_step(0, 125_000), 125_000, "the first sample seeds");
        assert_eq!(ema_step(62_500, 125_000), 62_500 - 7_812 + 15_625);
    }
}
