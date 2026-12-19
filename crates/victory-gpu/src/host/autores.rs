//! Auto resolution: the run holds a frame rate the player asks for on a card
//! whose memory cannot always keep what the title draws with. Below the
//! target it sheds, in the order of what a card of 4 GB misses first: frame
//! generation (its chains of intermediates live at the picture's size, and
//! past 2x they ask for more of the card than the card has to give), then
//! the size of the picture the window shows -- the title goes on drawing its
//! scene as it was asked, and what it presents is sampled into a smaller
//! swap chain, which the window stretches over itself. Above the target for
//! a while, the steps are taken back, picture first, frame generation last.
//!
//! A card past its budget line sheds at once, without waiting for the
//! frames to fall: the stall that ends a run in a device removal (the GPU
//! does not answer within Windows' two seconds) starts there, and the run
//! the warning was read from died exactly so, with the card 160 MB past its
//! budget and frames of five to nineteen seconds (2026-11-30).
//!
//! - `VICTORY_AUTO_RES` decides (unset: a card of 4 GB of its own or less
//!   runs it; `=0` turns it off anywhere).
//! - `VICTORY_AUTO_RES_FPS` (15): the frames rendered a second to hold. With
//!   frame generation the window shows more than that.
//! - `VICTORY_FG_FLOOR` (6): frame generation is shed below this, and comes
//!   back at the full picture once the frames have been twice above it.
//! - `VICTORY_AUTO_RES_MIN_PCT` (50): the smallest picture, as a per cent of
//!   what the title presents.
//! - `VICTORY_AUTO_RES_CARD_PCT` (95): a card in use past this per cent of
//!   its budget sheds at once.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The steps of the picture, as parts of what the title presents (the width
/// follows the height): on a 1920x1080 picture, 1600x900, 1440x810,
/// 1200x675 and 960x540. Both are rounded down to a multiple of 8.
const STEPS: [u32; 5] = [100, 83, 75, 62, 50];

/// How long the frames must be below the target before the picture is cut.
const BELOW_FOR: Duration = Duration::from_secs(5);
/// How long the frames must be above it before a step is taken back (longer
/// than below: a step taken and given back in the same streaming minute is
/// the churn the tiers exist to avoid).
const ABOVE_FOR: Duration = Duration::from_secs(15);
/// The least time between two changes of anything.
const BETWEEN: Duration = Duration::from_secs(6);
/// The least time between two changes while the card is past its line (a
/// step of the memory ladder a second is not a policy, it is a panic).
const EMERGENCY_EVERY: Duration = Duration::from_secs(3);

/// The index of the picture's step (`STEPS`) now: 0 until the first step.
static STEP: AtomicU32 = AtomicU32::new(0);
/// Frame generation was shed here, and comes back at the full picture.
static FG_SHELVED: AtomicBool = AtomicBool::new(false);
/// What the player asked of frame generation, as it was seen before it was
/// shed (the menu's ask, which [`crate::streamline::set_framegen`] holds, is
/// overwritten by the shed).
static FG_KEPT: AtomicU32 = AtomicU32::new(0);

#[derive(Debug)]
struct Decider {
    /// The frames fell below the target and have stayed there since.
    below: Option<Instant>,
    /// The frames rose above it and have stayed there since.
    above: Option<Instant>,
    /// The last change of anything.
    last: Option<Instant>,
    /// The floor was reached and said (said once, not once a frame).
    said_floor: bool,
}

impl Decider {
    const fn new() -> Self {
        Decider {
            below: None,
            above: None,
            last: None,
            said_floor: false,
        }
    }
}

static DECIDER: Mutex<Decider> = Mutex::new(Decider::new());

/// Whether the run runs it.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var_os("VICTORY_AUTO_RES") {
        Some(value) => match value.to_str() {
            Some(s) => {
                let t = s.trim_ascii();
                !t.is_empty() && t != "0"
            }
            None => !value.is_empty(),
        },
        None => crate::smallcard::small_card(),
    })
}

/// The frames rendered a second to hold (`VICTORY_AUTO_RES_FPS`).
fn target() -> f64 {
    static TARGET: OnceLock<f64> = OnceLock::new();
    *TARGET.get_or_init(|| {
        asked("VICTORY_AUTO_RES_FPS", 15.0)
            .clamp(10.0, 120.0)
    })
}

/// Frame generation is shed below this (`VICTORY_FG_FLOOR`); `0` keeps it.
fn fg_floor() -> f64 {
    static FLOOR: OnceLock<f64> = OnceLock::new();
    *FLOOR.get_or_init(|| asked("VICTORY_FG_FLOOR", 6.0).clamp(0.0, 60.0))
}

/// The smallest picture, as a per cent of what the title presents
/// (`VICTORY_AUTO_RES_MIN_PCT`).
fn min_pct() -> u32 {
    static MIN: OnceLock<u32> = OnceLock::new();
    *MIN.get_or_init(|| {
        std::env::var("VICTORY_AUTO_RES_MIN_PCT")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .map_or(50, |v| v.clamp(25, 100))
    })
}

/// A card in use past this per cent of its budget sheds at once
/// (`VICTORY_AUTO_RES_CARD_PCT`).
fn card_line() -> u64 {
    static LINE: OnceLock<u64> = OnceLock::new();
    *LINE.get_or_init(|| {
        std::env::var("VICTORY_AUTO_RES_CARD_PCT")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(95, |v| v.clamp(80, 100))
    })
}

fn asked(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .unwrap_or(default)
}

/// The last step the picture may take.
fn last_step() -> usize {
    STEPS
        .iter()
        .rposition(|&pct| pct >= min_pct())
        .unwrap_or(STEPS.len() - 1)
}

/// Whether the card is in use past its line, as the system counts it.
fn card_hot() -> bool {
    let Some(host) = super::host() else {
        return false;
    };
    let Some([budget, used, ..]) = host.video_memory() else {
        return false;
    };
    budget > 0 && used >= budget * card_line() / 100
}

/// The swap chain's size for a picture the title presents `width` by
/// `height`: the current step of the picture, rounded to a multiple of 8.
/// Asked of every present, so it reads two atomics and nothing else.
pub(crate) fn swap_chain_size(width: u32, height: u32) -> (u32, u32) {
    let step = (STEP.load(Ordering::Relaxed) as usize).min(STEPS.len() - 1);
    let pct = STEPS[step];
    if pct >= 100 {
        return (width, height);
    }
    let scaled = |v: u32| (((u64::from(v) * u64::from(pct)) / 100) as u32).max(64) / 8 * 8;
    (scaled(width), scaled(height))
}

/// The picture's state, for the frame-rate line and the window's caption:
/// empty while the picture is whole and frame generation is on.
pub(crate) fn note() -> String {
    if !on() {
        return String::new();
    }
    let step = (STEP.load(Ordering::Relaxed) as usize).min(STEPS.len() - 1);
    let mut note = String::new();
    if STEPS[step] < 100 {
        note.push_str(&format!(" RES {}%", STEPS[step]));
    }
    if FG_SHELVED.load(Ordering::Relaxed) {
        note.push_str(" FG OFF");
    }
    note
}

/// A frame rate was measured: what it asks of the picture. Called once a
/// second from the frame meter, on the presenting thread.
pub(crate) fn tick(fps: f64) {
    if !on() {
        return;
    }
    let Ok(mut decider) = DECIDER.lock() else {
        return;
    };
    let now = Instant::now();
    let target = target();
    let (low, high) = (target * 0.8, target * 1.4);
    decider.below = (fps < low).then(|| *decider.below.get_or_insert(now));
    decider.above = (fps > high).then(|| *decider.above.get_or_insert(now));
    // The card past its line, or the host short of memory: shed at once.
    let emergency = card_hot() || crate::residency::emergency();
    if !emergency {
        if decider.last.is_some_and(|last| now.duration_since(last) < BETWEEN) {
            return;
        }
        let below = decider
            .below
            .is_some_and(|since| now.duration_since(since) >= BELOW_FOR);
        let above = decider
            .above
            .is_some_and(|since| now.duration_since(since) >= ABOVE_FOR);
        if below {
            down(fps, false, now, &mut decider);
        } else if above {
            up(now, &mut decider);
        }
    } else if decider
        .last
        .is_none_or(|last| now.duration_since(last) >= EMERGENCY_EVERY)
    {
        down(fps, true, now, &mut decider);
    }
}

/// A step down: frame generation first (below its floor, or whenever the
/// card is past its line), then the picture, one step at a time.
fn down(fps: f64, emergency: bool, now: Instant, decider: &mut Decider) {
    decider.last = Some(now);
    decider.above = None;
    let floor = fg_floor();
    let wanted = crate::streamline::framegen_wanted();
    if wanted > 0 && floor > 0.0 && (emergency || fps < floor) {
        FG_KEPT.store(wanted.max(2), Ordering::Relaxed);
        crate::streamline::set_framegen(0);
        if !FG_SHELVED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                fps,
                floor,
                emergency,
                asked = wanted,
                "auto resolution: frame generation is shed for now (its intermediates live at the picture's size, and the card is short of it); it comes back at the full picture when the frames have been over {:.0} for a while",
                floor * 2.0
            );
        }
        return;
    }
    let step = (STEP.load(Ordering::Relaxed) as usize).min(STEPS.len() - 1);
    if step < last_step() {
        let next = STEPS[step + 1];
        STEP.store((step + 1) as u32, Ordering::Relaxed);
        tracing::warn!(
            pct = next,
            was = STEPS[step],
            fps,
            "auto resolution: the picture the window shows is one step smaller ({next}% of the title's own; the scene itself is as the title draws it), and the idle texture copies are let go, for the frames ({fps:.1}) to hold; it comes back when they have",
        );
        #[cfg(windows)]
        crate::resource::ask_flush(crate::resource::FLUSH_SOFT);
    } else if !decider.said_floor {
        decider.said_floor = true;
        tracing::warn!(
            pct = STEPS[step],
            "auto resolution: the picture is already at its smallest and frame generation is off; VICTORY_AUTO_RES_MIN_PCT raises the floor, VICTORY_DLSS_MODE=ultraperformance asks the title for a smaller scene, and VICTORY_MENU_CONSOLE=series-s runs the title's smaller console profile",
        );
    }
}

/// A step up: the picture first, frame generation last (it is the first to
/// go and the last to come back, so that the memory it asks for is there
/// when it does).
fn up(now: Instant, decider: &mut Decider) {
    decider.last = Some(now);
    decider.below = None;
    let step = (STEP.load(Ordering::Relaxed) as usize).min(STEPS.len() - 1);
    if step > 0 {
        let pct = STEPS[step - 1];
        STEP.store((step - 1) as u32, Ordering::Relaxed);
        decider.said_floor = false;
        tracing::info!(
            pct,
            "auto resolution: the picture the window shows is one step larger again ({pct}% of the title's own), the frames having been over the target",
        );
    } else if FG_SHELVED.swap(false, Ordering::Relaxed) {
        let kept = FG_KEPT.swap(0, Ordering::Relaxed).max(2);
        crate::streamline::set_framegen(kept);
        tracing::info!(
            times = kept,
            "auto resolution: frame generation is back, the frames having been over the target at the full picture",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{STEPS, last_step, swap_chain_size};

    #[test]
    fn a_whole_picture_is_the_titles_own() {
        assert_eq!(swap_chain_size(1920, 1080), (1920, 1080));
    }

    #[test]
    fn steps_end_at_the_smallest() {
        assert!(STEPS.last().copied().unwrap_or(100) <= 50);
        assert!(last_step() < STEPS.len());
    }

    #[test]
    fn sizes_stay_multiples_of_eight() {
        for &pct in STEPS.iter() {
            let scaled = |v: u32| (((u64::from(v) * u64::from(pct)) / 100) as u32).max(64) / 8 * 8;
            assert_eq!(scaled(1920) % 8, 0);
            assert_eq!(scaled(1080) % 8, 0);
            assert!(scaled(1080) >= 64);
        }
    }
}
