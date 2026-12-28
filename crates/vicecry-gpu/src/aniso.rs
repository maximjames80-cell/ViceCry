//! `VICECRY_ANISO`: an anisotropic minimum for the samplers the title makes
//! (`CreateSampler` and `CreateSamplerX`), off by default.
//!
//! `VICECRY_ANISO=<1..=16>` raises `MaxAnisotropy` to that value on the
//! samplers whose filter is already the plain anisotropic one — where the
//! title pays for the filtering, the value only says how much of it — so
//! ground detail, decals and fence lines stop shimmering and flickering at a
//! card budget's smaller internal scene, where every texture is minified
//! further than the console's 1080p ever was and the title's own sample
//! counts no longer cover the deeper minification chain.
//!
//! Kept as the title made them: point, bilinear and trilinear samplers (their
//! filter is not anisotropic), comparison samplers, minimum and maximum
//! reduction samplers — and a sampler the title already set higher stays
//! higher. Static samplers in root signatures are not touched.
//!
//! The launcher sets `VICECRY_ANISO=8` for a budget of 4 GB or below (part of
//! the VRAM Budget's stability package); a hand-set value wins because it is
//! not a managed key. Timing and logging mirror [`crate::mip_bias`]: one INFO
//! line announces the mode, one summary after 30 s or 256 samplers, after
//! which the enabled path is lock-free.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

/// The environment variable name.
pub(crate) const SWITCH: &str = "VICECRY_ANISO";
/// Optional upper cap on `MaxAnisotropy` (`1..=16`); clamps down on plain
/// anisotropic samplers without touching point/bilinear/comparison/reduction.
pub(crate) const CAP_SWITCH: &str = "VICECRY_ANISO_CAP";

/// Samplers seen after which the summary is logged (or [`SUMMARY_AFTER`]).
const SUMMARY_SAMPLERS: u64 = 256;
const SUMMARY_AFTER: Duration = Duration::from_secs(30);
/// The D3D12 `MaxAnisotropy` range.
const MAX: u32 = 16;

/// Set once the one-time summary has been logged so steady-state sampler
/// creation never touches the stats mutex.
static SUMMARISED: AtomicBool = AtomicBool::new(false);

/// The minimum the switch names (`0`: off). Anything outside `1..=16`,
/// unparseable or negative is off.
fn parse_level(raw: Option<&str>) -> u32 {
    raw.and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&v| (1..=MAX).contains(&v))
        .unwrap_or(0)
}

fn minimum() -> u32 {
    static MINIMUM: OnceLock<u32> = OnceLock::new();
    *MINIMUM.get_or_init(|| parse_level(std::env::var(SWITCH).ok().as_deref()))
}

fn cap() -> u32 {
    static CAP: OnceLock<u32> = OnceLock::new();
    *CAP.get_or_init(|| parse_level(std::env::var(CAP_SWITCH).ok().as_deref()))
}

/// What became of one sampler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// `MaxAnisotropy` was raised to the minimum.
    Changed,
    /// `MaxAnisotropy` was clamped down to the upper cap.
    Capped,
    /// The title's own value already satisfied the bounds.
    Same,
    /// The filter is not anisotropic (point, bilinear, trilinear).
    NotAniso,
    Comparison,
    Reduction,
}

/// `desc` with its anisotropy clamped by `minimum` (floor) and `maximum` (cap).
/// When both are set and `maximum < minimum`, the upper cap wins.
fn apply_bounds(
    mut desc: D3D12_SAMPLER_DESC,
    minimum: u32,
    maximum: u32,
) -> (D3D12_SAMPLER_DESC, Verdict) {
    let filter = desc.Filter.0;
    let reduction = (filter >> 7) & 3;
    let verdict = if reduction == 1 {
        Verdict::Comparison
    } else if reduction != 0 {
        Verdict::Reduction
    } else if filter & 0x40 == 0 {
        Verdict::NotAniso
    } else {
        let before = desc.MaxAnisotropy;
        let mut target = before;
        if minimum > 0 && target < minimum {
            target = minimum;
        }
        if maximum > 0 && target > maximum {
            target = maximum;
        }
        if target == before {
            Verdict::Same
        } else if target < before {
            desc.MaxAnisotropy = target;
            Verdict::Capped
        } else {
            desc.MaxAnisotropy = target;
            Verdict::Changed
        }
    };
    (desc, verdict)
}

/// `desc` with its anisotropy raised to `minimum`, or as it was when it is one
/// of the kinds kept.
#[cfg(test)]
fn apply(desc: D3D12_SAMPLER_DESC, minimum: u32) -> (D3D12_SAMPLER_DESC, Verdict) {
    apply_bounds(desc, minimum, 0)
}

#[derive(Default)]
struct Stats {
    first: Option<Instant>,
    announced: bool,
    summarised: bool,
    total: u64,
    changed: u64,
    capped: u64,
    same: u64,
    kept: [u64; 3],
}

impl Stats {
    fn add(&mut self, verdict: Verdict) {
        self.total += 1;
        match verdict {
            Verdict::Changed => self.changed += 1,
            Verdict::Capped => self.capped += 1,
            Verdict::Same => self.same += 1,
            Verdict::NotAniso => self.kept[0] += 1,
            Verdict::Comparison => self.kept[1] += 1,
            Verdict::Reduction => self.kept[2] += 1,
        }
    }

    fn summary(&self) -> String {
        format!(
            "VICECRY_ANISO/CAP: {} samplers; raised {}, capped {}, unchanged {}, kept: not anisotropic {}, comparison {}, min/max {}",
            self.total, self.changed, self.capped, self.same, self.kept[0], self.kept[1], self.kept[2]
        )
    }
}

fn stats() -> &'static Mutex<Stats> {
    static STATS: OnceLock<Mutex<Stats>> = OnceLock::new();
    STATS.get_or_init(Mutex::default)
}

/// The sampler the title made, with its anisotropy bounded by
/// `VICECRY_ANISO` (floor) and `VICECRY_ANISO_CAP` (upper cap). Off (default):
/// `desc` as it came, at the cost of two `OnceLock` reads.
pub(crate) fn adjust(desc: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    let minimum = minimum();
    let maximum = cap();
    if minimum == 0 && maximum == 0 {
        return desc;
    }
    let (out, verdict) = apply_bounds(desc, minimum, maximum);
    if SUMMARISED.load(Relaxed) {
        return out;
    }
    let mut stats = stats().lock().unwrap_or_else(|e| e.into_inner());
    let first = *stats.first.get_or_insert_with(Instant::now);
    if !stats.announced {
        stats.announced = true;
        tracing::info!(
            min = minimum,
            cap = maximum,
            "VICECRY_ANISO: anisotropic sampler bounds active"
        );
    }
    stats.add(verdict);
    if !stats.summarised && (stats.total >= SUMMARY_SAMPLERS || first.elapsed() >= SUMMARY_AFTER) {
        stats.summarised = true;
        SUMMARISED.store(true, Relaxed);
        tracing::info!("{}", stats.summary());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(words: impl FnOnce(&mut [u32; 27])) -> D3D12_SAMPLER_DESC {
        let mut w = [0u32; 27];
        // Anisotropic bilinear magnification and minification, linear mips,
        // like the title's ground detail samplers.
        w[1] = 3;
        w[2] = 3;
        w[3] = 2;
        words(&mut w);
        crate::sampler::console(&w)
    }

    #[test]
    fn the_switch_parses() {
        // SAFETY: test-only single-threaded environment edits, mirroring the
        // existing env-switch tests in this crate.
        unsafe {
            std::env::remove_var(SWITCH);
        }
        assert_eq!(minimum(), 0);
        for value in ["", "0", "17", "x", "-4", "2.5"] {
            // SAFETY: as above.
            unsafe {
                std::env::set_var(SWITCH, value);
            }
            assert_eq!(minimum(), 0, "{value}");
        }
        unsafe {
            std::env::set_var(SWITCH, "8");
        }
        assert_eq!(minimum(), 8);
        unsafe {
            std::env::remove_var(SWITCH);
        }
    }

    #[test]
    fn only_anisotropic_filters_are_raised() {
        let raised = desc(|w| w[13] = 1); // the title's own MaxAnisotropy
        let (out, verdict) = apply(raised, 8);
        assert_eq!((out.MaxAnisotropy, verdict), (8, Verdict::Changed));
        // Everything else is as it was.
        let mut back = out;
        back.MaxAnisotropy = raised.MaxAnisotropy;
        assert_eq!(format!("{back:?}"), format!("{raised:?}"));

        for (mag, min) in [(1, 1), (0, 1), (1, 0), (0, 0)] {
            let plain = desc(|w| (w[1], w[2]) = (mag, min));
            assert_eq!(apply(plain, 8).1, Verdict::NotAniso, "{mag}/{min}");
        }
        for mode in 0..=2u32 {
            let mut aniso = desc(|w| w[13] = 1);
            let expected = if mode == 0 { Verdict::Comparison } else { Verdict::Reduction };
            // A comparison or min/max reduction filter keeps its shape.
            aniso.Filter = D3D12_FILTER(((mode << 7) | 0x55) as i32);
            assert_eq!(apply(aniso, 8).1, expected, "{mode}");
        }
    }

    #[test]
    fn a_higher_title_value_stays() {
        let strong = desc(|w| w[13] = 16);
        assert_eq!(apply(strong, 8).1, Verdict::Same);
        assert_eq!(apply(strong, 8).0, strong);
        let equal = desc(|w| w[13] = 8);
        assert_eq!(apply(equal, 8).1, Verdict::Same);
    }

    #[test]
    fn cap_clamps_down_and_preserves_non_aniso_filters() {
        assert_eq!(parse_level(None), 0);
        for bad in ["", "0", "17", "x", "-4", "2.5"] {
            assert_eq!(parse_level(Some(bad)), 0, "{bad}");
        }
        assert_eq!(parse_level(Some(" 2 ")), 2);

        let high = desc(|w| w[13] = 16);
        let (out, verdict) = apply_bounds(high, 0, 2);
        assert_eq!((out.MaxAnisotropy, verdict), (2, Verdict::Capped));

        let low = desc(|w| w[13] = 1);
        assert_eq!(apply_bounds(low, 0, 2), (low, Verdict::Same));

        let equal = desc(|w| w[13] = 2);
        assert_eq!(apply_bounds(equal, 0, 2), (equal, Verdict::Same));

        // Cap wins when both min and cap are set and cap < min.
        assert_eq!(apply_bounds(high, 8, 2), (out, Verdict::Capped));
        assert_eq!(apply_bounds(low, 8, 2).0.MaxAnisotropy, 2);

        // Non-anisotropic, comparison, and reduction filters stay untouched.
        let linear = desc(|w| (w[1], w[2]) = (1, 1));
        assert_eq!(apply_bounds(linear, 0, 2).1, Verdict::NotAniso);
        let mut cmp = desc(|w| w[13] = 16);
        cmp.Filter = D3D12_FILTER(((1 << 7) | 0x55) as i32);
        assert_eq!(apply_bounds(cmp, 0, 2).1, Verdict::Comparison);
        let mut red = desc(|w| w[13] = 16);
        red.Filter = D3D12_FILTER(((2 << 7) | 0x55) as i32);
        assert_eq!(apply_bounds(red, 0, 2).1, Verdict::Reduction);
    }

    /// Off (the default) hands the description back as it came.
    #[test]
    fn unset_leaves_the_descriptor_alone() {
        if minimum() != 0 || cap() != 0 {
            return; // the environment sets it
        }
        for d in [desc(|w| w[13] = 1), desc(|w| (w[1], w[2]) = (1, 1)), desc(|w| w[5] = 1)] {
            assert_eq!(format!("{:?}", adjust(d)), format!("{d:?}"));
        }
        assert_eq!(stats().lock().unwrap_or_else(|e| e.into_inner()).total, 0);
    }

    #[test]
    fn the_summary_counts_the_verdicts() {
        let mut s = Stats::default();
        for v in [
            Verdict::Changed,
            Verdict::Changed,
            Verdict::Same,
            Verdict::NotAniso,
            Verdict::Comparison,
            Verdict::Reduction,
        ] {
            s.add(v);
        }
        assert_eq!((s.total, s.changed, s.same, s.kept), (6, 2, 1, [1, 1, 1]));
        assert!(s.summary().contains("6 samplers"));
    }
}
