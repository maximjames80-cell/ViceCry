//! Live crowd/traffic population scaling (`vicecry_game::hooks::Population`) for
//! reducing dense-scene CPU and draw overhead.
//!
//! Population density getters in the title return a `f32` multiplier in `xmm0`.
//! Multiplying those return values live scales ambient pedestrian counts,
//! scenario peds, active traffic vehicles, and parked vehicles without waiting
//! for a restart or modifying assets.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const MAX_DENSITY_SCALE: f32 = 1.5;

struct HookTargets {
    crowd_cap: &'static AtomicU32,
    crowd: &'static AtomicU32,
    traffic: &'static AtomicU32,
}

struct PopulationState {
    crowd_scale_bits: AtomicU32,
    crowd_cap_scale_bits: AtomicU32,
    traffic_scale_bits: AtomicU32,
    /// The Smooth-16 crowd governor's multiplier (`vicecry_gpu::smooth`):
    /// reduced while crowded scenes outrun the frame pace, back to 1.0 when
    /// headroom returns. Multiplied with the player's own slider values.
    governor_crowd_bits: AtomicU32,
    governor_traffic_bits: AtomicU32,
    crowd_hooked: AtomicBool,
    traffic_hooked: AtomicBool,
    targets: OnceLock<HookTargets>,
}

static STATE: PopulationState = PopulationState::new();

fn clamp_scale(scale: Option<f32>) -> f32 {
    match scale {
        Some(v) if v.is_finite() => v.clamp(0.0, MAX_DENSITY_SCALE),
        _ => 1.0,
    }
}

impl PopulationState {
    const fn new() -> Self {
        Self {
            crowd_scale_bits: AtomicU32::new(1.0_f32.to_bits()),
            crowd_cap_scale_bits: AtomicU32::new(1.0_f32.to_bits()),
            traffic_scale_bits: AtomicU32::new(1.0_f32.to_bits()),
            governor_crowd_bits: AtomicU32::new(1.0_f32.to_bits()),
            governor_traffic_bits: AtomicU32::new(1.0_f32.to_bits()),
            crowd_hooked: AtomicBool::new(false),
            traffic_hooked: AtomicBool::new(false),
            targets: OnceLock::new(),
        }
    }

    fn set_hook_targets(
        &self,
        crowd_cap: &'static AtomicU32,
        crowd: &'static AtomicU32,
        traffic: &'static AtomicU32,
    ) {
        let _ = self.targets.set(HookTargets {
            crowd_cap,
            crowd,
            traffic,
        });
        self.sync_targets();
    }

    fn mark_hooked(&self, crowd: bool, traffic: bool) {
        self.crowd_hooked.store(crowd, Ordering::Release);
        self.traffic_hooked.store(traffic, Ordering::Release);
        self.sync_targets();
    }

    fn sync_targets(&self) {
        if let Some(t) = self.targets.get() {
            t.crowd_cap.store(self.effective_crowd_cap().to_bits(), Ordering::Release);
            t.crowd.store(self.effective_crowd().to_bits(), Ordering::Release);
            t.traffic.store(self.effective_traffic().to_bits(), Ordering::Release);
        }
    }

    /// The governor's scales never boost: they only ever shrink the world to
    /// keep the pace, and restore exactly 1.0 when the scene is affordable.
    fn set_governor(&self, crowd: Option<f32>, traffic: Option<f32>) {
        let crowd = crowd.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 });
        let traffic = traffic.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 });
        self.governor_crowd_bits.store(crowd.to_bits(), Ordering::Release);
        self.governor_traffic_bits.store(traffic.to_bits(), Ordering::Release);
        self.sync_targets();
    }

    fn governor_crowd(&self) -> f32 {
        f32::from_bits(self.governor_crowd_bits.load(Ordering::Acquire))
    }

    fn governor_traffic(&self) -> f32 {
        f32::from_bits(self.governor_traffic_bits.load(Ordering::Acquire))
    }

    fn set_crowd(&self, scale: Option<f32>) {
        let s = clamp_scale(scale);
        let cap = s.min(1.0).to_bits();
        let dens = s.to_bits();
        self.crowd_cap_scale_bits.store(cap, Ordering::Release);
        self.crowd_scale_bits.store(dens, Ordering::Release);
        self.sync_targets();
    }

    fn crowd(&self) -> f32 {
        f32::from_bits(self.crowd_scale_bits.load(Ordering::Acquire))
    }

    fn crowd_cap(&self) -> f32 {
        f32::from_bits(self.crowd_cap_scale_bits.load(Ordering::Acquire))
    }

    fn is_crowd_hooked(&self) -> bool {
        self.crowd_hooked.load(Ordering::Acquire)
    }

    fn effective_crowd(&self) -> f32 {
        if self.is_crowd_hooked() {
            self.crowd() * self.governor_crowd()
        } else {
            1.0
        }
    }

    fn effective_crowd_cap(&self) -> f32 {
        if self.is_crowd_hooked() {
            self.crowd_cap() * self.governor_crowd()
        } else {
            1.0
        }
    }

    fn set_traffic(&self, scale: Option<f32>) {
        let dens = clamp_scale(scale).to_bits();
        self.traffic_scale_bits.store(dens, Ordering::Release);
        self.sync_targets();
    }

    fn traffic(&self) -> f32 {
        f32::from_bits(self.traffic_scale_bits.load(Ordering::Acquire))
    }

    fn is_traffic_hooked(&self) -> bool {
        self.traffic_hooked.load(Ordering::Acquire)
    }

    fn effective_traffic(&self) -> f32 {
        if self.is_traffic_hooked() {
            self.traffic() * self.governor_traffic()
        } else {
            1.0
        }
    }

    fn crowd_status(&self) -> String {
        if self.is_crowd_hooked() {
            String::new()
        } else {
            "Crowd density hooks are unavailable for this build.".to_owned()
        }
    }

    fn traffic_status(&self) -> String {
        if self.is_traffic_hooked() {
            String::new()
        } else {
            "Traffic density hooks are unavailable for this build.".to_owned()
        }
    }
}

/// Registers local hook atomics in the binary crate so naked detours can
/// load scale factors with a single local RIP-relative `vmulss`.
pub fn set_hook_targets(
    crowd_cap: &'static AtomicU32,
    crowd: &'static AtomicU32,
    traffic: &'static AtomicU32,
) {
    STATE.set_hook_targets(crowd_cap, crowd, traffic);
}

/// Marks whether crowd (`ped_desired_scale`, `ped_density`, `ped_scenario_density`)
/// and traffic (`vehicle_density`, `vehicle_parked_density`) hook groups were all
/// placed cleanly for this executable build. Incomplete groups stay locked at `1.0`.
/// With any group hooked, this also arms the Smooth-16 crowd governor
/// (`vicecry_gpu::smooth`): it publishes density scales while crowded scenes
/// outrun the frame pace, multiplied with the player's own sliders here.
pub fn mark_hooked(crowd: bool, traffic: bool) {
    STATE.mark_hooked(crowd, traffic);
    if (crowd || traffic) && !SINK_ARMED.swap(true, Ordering::AcqRel) {
        let armed = vicecry_gpu::smooth::on_density_scale(governor_sink);
        tracing::info!(armed, "population: Smooth-16 crowd governor armed (adaptive density under load)");
    }
}

static SINK_ARMED: AtomicBool = AtomicBool::new(false);

/// The governor's sink: its (crowd, traffic) scales ride on top of the
/// player's own slider values (`set_governor` never boosts).
fn governor_sink(crowd: f32, traffic: f32) {
    STATE.set_governor(Some(crowd), Some(traffic));
}

/// Sets the live ambient pedestrian & scenario crowd density multiplier (`0.0..=1.5`, `None` -> `1.0`).
/// Desired active-pool cap scale is clamped to `<= 1.0` so pool capacity is never exceeded.
pub fn set_crowd(scale: Option<f32>) {
    STATE.set_crowd(scale);
}

/// Current requested pedestrian crowd density multiplier.
pub fn crowd() -> f32 {
    STATE.crowd()
}

/// Current requested pedestrian desired-cap multiplier (clamped to `<= 1.0`).
pub fn crowd_cap() -> f32 {
    STATE.crowd_cap()
}

/// Sets the live road & parked traffic density multiplier (`0.0..=1.5`, `None` -> `1.0`).
pub fn set_traffic(scale: Option<f32>) {
    STATE.set_traffic(scale);
}

/// Current requested vehicle traffic density multiplier.
pub fn traffic() -> f32 {
    STATE.traffic()
}

/// The governor's scales in effect right now: (crowd, traffic). Both are
/// `1.0` unless the Smooth-16 governor is trimming density under load.
pub fn governor_scales() -> (f32, f32) {
    (STATE.governor_crowd(), STATE.governor_traffic())
}

/// Status string for F10 `crowd_density` diagnostics when crowd hooks are unavailable.
pub fn crowd_status() -> String {
    STATE.crowd_status()
}

/// Status string for F10 `traffic_density` diagnostics when traffic hooks are unavailable.
pub fn traffic_status() -> String {
    STATE.traffic_status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_governor_layer_multiplies_never_boosts_and_restores() {
        static TEST_CROWD_CAP: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
        static TEST_CROWD: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
        static TEST_TRAFFIC: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

        let state = PopulationState::new();
        let bits = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Acquire));

        state.set_crowd(Some(0.8));
        state.set_traffic(Some(1.2));
        state.set_hook_targets(&TEST_CROWD_CAP, &TEST_CROWD, &TEST_TRAFFIC);
        state.mark_hooked(true, true);
        assert!((bits(&TEST_CROWD) - 0.8).abs() < 1e-6);

        // The governor trims on top of the player's own values.
        state.set_governor(Some(0.5), Some(0.75));
        assert!((bits(&TEST_CROWD) - 0.4).abs() < 1e-6, "0.8 * 0.5");
        assert!((bits(&TEST_CROWD_CAP) - 0.4).abs() < 1e-6, "cap 0.8 * 0.5");
        assert!((bits(&TEST_TRAFFIC) - 0.9).abs() < 1e-6, "1.2 * 0.75");

        // A boost attempt is clamped back to a no-op.
        state.set_governor(Some(1.7), Some(-0.2));
        assert!((bits(&TEST_CROWD) - 0.8).abs() < 1e-6);
        assert!((bits(&TEST_TRAFFIC) - 0.0).abs() < 1e-6);

        // NaN and full restore put the player's own values back alone.
        state.set_governor(Some(f32::NAN), None);
        assert!((bits(&TEST_CROWD) - 0.8).abs() < 1e-6);
        assert!((bits(&TEST_TRAFFIC) - 1.2).abs() < 1e-6);

        state.set_governor(None, None);
        state.set_crowd(None);
        state.set_traffic(None);
        state.mark_hooked(false, false);
    }

    #[test]
    fn the_governor_stays_inert_without_hooks() {
        static TEST_CROWD_CAP: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
        static TEST_CROWD: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
        static TEST_TRAFFIC: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

        let state = PopulationState::new();
        let bits = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Acquire));
        state.set_hook_targets(&TEST_CROWD_CAP, &TEST_CROWD, &TEST_TRAFFIC);
        state.set_governor(Some(0.4), Some(0.4));
        // Hooks unavailable: nothing may scale, whatever the governor wants.
        assert_eq!(bits(&TEST_CROWD), 1.0);
        assert_eq!(bits(&TEST_CROWD_CAP), 1.0);
        assert_eq!(bits(&TEST_TRAFFIC), 1.0);
    }

    #[test]
    fn crowd_and_traffic_scales_clamp_safely() {
        set_crowd(None);
        assert_eq!(crowd(), 1.0);
        assert_eq!(crowd_cap(), 1.0);
        set_crowd(Some(-0.5));
        assert_eq!(crowd(), 0.0);
        assert_eq!(crowd_cap(), 0.0);
        set_crowd(Some(2.5));
        assert_eq!(crowd(), 1.5);
        assert_eq!(crowd_cap(), 1.0);
        set_crowd(Some(f32::NAN));
        assert_eq!(crowd(), 1.0);

        set_traffic(None);
        assert_eq!(traffic(), 1.0);
        set_traffic(Some(-1.0));
        assert_eq!(traffic(), 0.0);
        set_traffic(Some(3.0));
        assert_eq!(traffic(), 1.5);
        set_traffic(Some(f32::INFINITY));
        assert_eq!(traffic(), 1.0);

        set_crowd(None);
        set_traffic(None);
    }

    #[test]
    fn partial_hook_readiness_locks_failed_group_scales() {
        static TEST_CROWD_CAP: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
        static TEST_CROWD: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
        static TEST_TRAFFIC: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

        let state = PopulationState::new();
        let bits = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Acquire));

        state.set_crowd(Some(0.4));
        state.set_traffic(Some(0.6));
        state.set_hook_targets(&TEST_CROWD_CAP, &TEST_CROWD, &TEST_TRAFFIC);
        assert_eq!(bits(&TEST_CROWD_CAP), 1.0);
        assert_eq!(bits(&TEST_CROWD), 1.0);
        assert_eq!(bits(&TEST_TRAFFIC), 1.0);

        state.mark_hooked(false, true);
        assert_eq!(bits(&TEST_CROWD_CAP), 1.0);
        assert_eq!(bits(&TEST_CROWD), 1.0);
        assert!((bits(&TEST_TRAFFIC) - 0.6).abs() < 1e-6);

        state.mark_hooked(true, true);
        assert!((bits(&TEST_CROWD_CAP) - 0.4).abs() < 1e-6);
        assert!((bits(&TEST_CROWD) - 0.4).abs() < 1e-6);
        assert!((bits(&TEST_TRAFFIC) - 0.6).abs() < 1e-6);
    }
}
