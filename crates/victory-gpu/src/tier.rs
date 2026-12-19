//! The memory tiers: the ladder the card's memory climbs down before it
//! runs out, and back up when a draw asks for what went down.
//!
//! A card of 4 GB of its own fills faster than the sweep's own line
//! (`VICTORY_SLOT_EVICT_PERCENT`, 62) lets go of anything: the first sign
//! of that was a frame of 5,128 ms with 2,256 draws (an RTX 3050 Ti Laptop,
//! 2026-11-30) while the picture froze on what the card's memory held. The
//! tiers start earlier, and each one asks more of what idles:
//!
//! - tier 0, the card: nothing special; the sweep's own rules.
//! - tier 1, shared: the card is past 65% of its budget. Copies of textures
//!   idle for two seconds go down to the PC's memory early (the memory the
//!   card shares: the title's own copy of the texture lives there), and a
//!   draw that shows one again makes it again from there.
//! - tier 2, the PC's memory: past 80%, or the card over its budget. Copies
//!   idle for one second go; a longer ladder of them goes at a pass.
//! - tier 3, the page file: what is left to commit on the PC is critically
//!   short, or the card is past 90%. The working set is trimmed (at most
//!   once a minute): what nothing touches again, Windows itself pages out
//!   to the page file on the SSD, and faults back when it is wanted.
//!
//! Going up is never forced: a texture's copy comes back by the draw that
//! needs it (`hosted`, `descriptor::make_waiting`), as it always has.
//!
//! `VICTORY_TIER=0` turns the tiers off, `=1..=3` holds a tier; by default
//! they are on for a small card ([`crate::smallcard`]) only. The state of
//! the ladder is on the one-second line (`memory tiers: ...`), next to the
//! slot eviction's.
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

/// The card's own memory; the sweep's rules alone.
pub(crate) const CARD: u8 = 0;
/// Past the first line: idle copies go down early, to the PC's memory.
pub(crate) const SHARED: u8 = 1;
/// Past the second: idle copies go down faster, and more of them.
pub(crate) const RAM: u8 = 2;
/// What is left to commit is critically short: Windows pages what idles out.
pub(crate) const PAGEFILE: u8 = 3;

/// Where the ladder is now.
static LEVEL: AtomicU8 = AtomicU8::new(CARD);

/// The card's percent of its budget the last tick saw (0: never seen).
static CARD_PCT: AtomicU64 = AtomicU64::new(0);

/// Since the start: [0] ticks, [1] ticks at a tier, [2] copies let go while
/// a tier asked for it, [3] their bytes, [4] trims of the working set,
/// [5] moves up or down the ladder.
pub(crate) static STATS: [AtomicU64; 6] = [
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
];

/// Copies [`slot_evict`](crate::resource::slot_evict) let go at a pass, and
/// their bytes, kept apart for this line: what went down because the tiers
/// asked, not the sweep's own line.
static SHED: [AtomicU64; 2] = [const { AtomicU64::new(0) }, const { AtomicU64::new(0) }];

/// Where the ladder is (`tier::CARD`..`tier::PAGEFILE`).
pub(crate) fn level() -> u8 {
    LEVEL.load(Ordering::Relaxed)
}

/// The card's percent of its budget the last tick saw.
pub(crate) fn card_percent() -> u64 {
    CARD_PCT.load(Ordering::Relaxed)
}

/// How `VICTORY_TIER` asks the ladder to run: off, the small card's default
/// (the whole ladder, walked by the card's memory), or a tier held as a
/// floor (`=2`: never below tier 2, deeper only when the card asks).
#[derive(Clone, Copy)]
enum Mode {
    Off,
    Auto,
    Held(u8),
}

fn setting() -> Mode {
    static SET: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *SET.get_or_init(
        || match std::env::var("VICTORY_TIER").ok().as_deref().map(str::trim) {
            Some("0") => Mode::Off,
            Some(v) => v
                .parse::<u8>()
                .ok()
                .map(|l| Mode::Held(l.clamp(1, PAGEFILE)))
                .unwrap_or(Mode::Auto),
            _ if crate::smallcard::small_card() => Mode::Auto,
            _ => Mode::Off,
        },
    )
}

/// The lines of the ladder, by the card's percent of its budget: where a
/// tier starts, and where it ends (below that, one tier down). A held tier
/// (`VICTORY_TIER=2`) never ends. With frame generation on the card
/// ([`crate::streamline::framegen_running`]) every line comes six points
/// sooner: the chains of intermediates of a 2x-6x run ask for card memory
/// of their own, and the room is better made before the card is past its
/// budget than after.
fn lines(level: u8) -> (u64, u64) {
    // (enter percent, exit percent)
    let early = if crate::streamline::framegen_running() {
        6
    } else {
        0
    };
    match level {
        SHARED => (65 - early, 57 - early),
        RAM => (80 - early, 72 - early),
        _ => (90 - early, 82 - early),
    }
}

/// Called by the once-per-second sweep, with the card's memory as the sweep
/// sampled it, and the PC's memory shared with the card ([`video`]'s third
/// and fourth figures). Moves the ladder, and says so when it moves.
///
/// The shared memory is the ladder's own blind spot no more: the copies the
/// tiers let go down to it are committed there, and its budget is half the
/// PC's RAM. When it is full (85 % and more) the ladder goes to tier 2 even
/// while the card has room, and past 92 % to tier 3 -- on the run that died
/// (`0x8007000E`, 2026-11-30) 5,968 of 6,483 MiB of shared memory were in
/// use and the ladder never looked at it.
pub(crate) fn tick(video: Option<[u64; 4]>) {
    let Some([budget, used, shared_budget, shared_used]) = video else {
        return;
    };
    if budget == 0 {
        return;
    }
    let floor = match setting() {
        Mode::Off => return,
        Mode::Auto => CARD,
        Mode::Held(at) => at,
    };
    STATS[0].fetch_add(1, Ordering::Relaxed);
    let pct = used * 100 / budget;
    let shared_pct = if shared_budget > 0 {
        shared_used * 100 / shared_budget
    } else {
        0
    };
    CARD_PCT.store(pct, Ordering::Relaxed);
    let pressed = crate::residency::pressured();
    let critical = crate::residency::critical_commit();
    let over = used >= budget;
    let shared_full = shared_pct >= 85;
    let shared_past = shared_pct >= 92;

    // Where the ladder should be: the deepest tier whose line is past (or
    // whose condition holds), and never below the held tier.
    let mut want = CARD;
    for level in [SHARED, RAM, PAGEFILE] {
        let (enter, _) = lines(level);
        let in_it = match level {
            SHARED => pct >= enter,
            RAM => pct >= enter || over || shared_full,
            _ => critical || pct >= enter || shared_past,
        };
        if in_it {
            want = want.max(level);
        }
    }
    if pressed {
        // The PC's own memory is tight too: nothing new may wait on the card.
        want = want.max(SHARED);
    }
    want = want.max(floor);

    // Where it is: one it climbed to stays until its exit line, so a card
    // sitting on one line does not walk up and down every second.
    let was = LEVEL.load(Ordering::Relaxed);
    let mut level = was;
    if want > level {
        level = want;
    } else if want < level && level > floor {
        // A held tier is a floor: only one above it may come back down.
        let (_, exit) = lines(level);
        let leave = match level {
            RAM => pct < exit && !over && !shared_full,
            PAGEFILE => !critical && pct < exit && !shared_past,
            _ => pct < exit && !pressed,
        };
        if leave {
            level -= 1;
        }
    }
    if level != was {
        STATS[5].fetch_add(1, Ordering::Relaxed);
        let name = |l: u8| match l {
            CARD => "the card",
            SHARED => "shared",
            RAM => "the PC's memory",
            _ => "the page file",
        };
        if level > was {
            tracing::warn!(
                card_pct = pct,
                shared_pct = shared_pct,
                used_mib = used >> 20,
                budget_mib = budget >> 20,
                "memory tiers: {} -> {}: idle copies of textures go down early now, and come back when a draw needs them (VICTORY_TIER=0 turns the tiers off)",
                name(was),
                name(level),
            );
        } else {
            tracing::info!(
                card_pct = pct,
                shared_pct = shared_pct,
                "memory tiers: {} -> {}: the card has room again",
                name(was),
                name(level),
            );
        }
    }
    LEVEL.store(level, Ordering::Relaxed);
    crate::residency::set_tier(level);
    if level > CARD {
        STATS[1].fetch_add(1, Ordering::Relaxed);
    }

    // At the bottom of the ladder: what nothing touches again, Windows pages
    // to the page file itself. At most once a minute: the trim faults back
    // everything touched after it, and doing it often would page the game's
    // own hot memory out with the rest.
    if level == PAGEFILE {
        static NEXT_TRIM: AtomicU64 = AtomicU64::new(0);
        let now = crate::host::coarse_ms();
        let next = NEXT_TRIM.load(Ordering::Relaxed);
        if now >= next
            && NEXT_TRIM
                .compare_exchange(
                    next,
                    now.saturating_add(60_000),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .is_ok()
        {
            if crate::resource::trim_working_set() {
                STATS[4].fetch_add(1, Ordering::Relaxed);
                tracing::info!(
                    "memory tiers: the working set is trimmed: what nothing touches again Windows pages out to the page file, and faults back when it is wanted"
                );
            }
        }
    }
}

/// How long a copy must have been idle to go down while the ladder is at
/// `level`: two seconds at tier 1, one at the deeper ones. `None`: the
/// sweep's own rule.
pub(crate) fn evict_idle_ms() -> Option<u64> {
    match level() {
        SHARED => Some(2_000),
        RAM | PAGEFILE => Some(1_000),
        _ => None,
    }
}

/// How many bytes the ladder asks to let go at a pass while at `level`:
/// down to its line, from what the card's `used` is of its `budget` (the
/// bytes already counted to the card's room taken out first). 0: nothing.
/// In the ladder's emergency (an allocation was refused, or a compile put
/// off for the commit floor -- [`crate::residency::emergency`]) every line
/// is deeper, so the room is really made while the wall is near.
pub(crate) fn need(budget: u64, used: u64) -> u64 {
    let deep = crate::residency::emergency();
    let line = match level() {
        SHARED => {
            if deep {
                50
            } else {
                55
            }
        }
        RAM => {
            if deep {
                40
            } else {
                45
            }
        }
        PAGEFILE => {
            if deep {
                30
            } else {
                40
            }
        }
        _ => return 0,
    };
    used.saturating_sub(budget / 100 * line)
}

/// [`slot_evict`](crate::resource::slot_evict) says what it let go at the
/// last pass; the tiers' share goes on this line.
pub(crate) fn note_shed(n: u64, bytes: u64) {
    if level() > CARD && n > 0 {
        STATS[2].fetch_add(n, Ordering::Relaxed);
        STATS[3].fetch_add(bytes, Ordering::Relaxed);
        SHED[0].fetch_add(n, Ordering::Relaxed);
        SHED[1].fetch_add(bytes, Ordering::Relaxed);
    }
}

/// The one-second line, next to the slot eviction's: where the ladder is,
/// and what went down it since the last line.
pub(crate) fn line() {
    if matches!(setting(), Mode::Off) {
        return;
    }
    let (n, bytes) = (
        SHED[0].swap(0, Ordering::Relaxed),
        SHED[1].swap(0, Ordering::Relaxed),
    );
    let [ticks, at_a_tier, since_n, since_bytes, trims, moves] =
        STATS.each_ref().map(|c| c.load(Ordering::Relaxed));
    if n == 0 && moves == 0 {
        return;
    }
    tracing::info!(
        "memory tiers: {} ({}/{} of the budget), {} move{} of the ladder since the start; \
         the tiers asked for {} copie{} ({:.1} MB) since the last line, {} ({:.1} MB) since the start; \
         the working set was trimmed {} ({} tick{} at a tier of {})",
        match level() {
            CARD => "tier 0, the card".to_owned(),
            l => format!("tier {l}"),
        },
        card_percent(),
        100,
        moves,
        if moves == 1 { "" } else { "s" },
        n,
        if n == 1 { "" } else { "s" },
        bytes as f64 / 1e6,
        since_n,
        since_bytes as f64 / 1e6,
        trims,
        at_a_tier,
        if ticks == 1 { "" } else { "s" },
        ticks,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    #[test]
    fn a_switch_of_zero_is_off_and_a_number_is_a_held_tier() {
        // (The OnceLock of `setting` is process-wide, so the switch itself is
        // read once; these ask for the shape of the numbers only.)
        let held = |v: &str| v.parse::<u8>().ok().map(|l| l.clamp(1, PAGEFILE));
        assert_eq!(held("2"), Some(2));
        assert_eq!(held("9"), Some(3));
        assert_eq!(held("x"), None);
        assert_eq!(held(""), None);
    }

    #[test]
    fn a_tier_asks_for_bytes_past_its_line_only() {
        let budget = 4_000_000_000; // of a hundred: the rounding is exact.
        LEVEL.store(SHARED, Relaxed);
        assert_eq!(need(budget, budget * 50 / 100), 0);
        assert_eq!(need(budget, budget * 70 / 100), budget * 15 / 100);
        LEVEL.store(RAM, Relaxed);
        assert_eq!(need(budget, budget * 40 / 100), 0);
        assert_eq!(need(budget, budget * 70 / 100), budget * 25 / 100);
        LEVEL.store(CARD, Relaxed);
        assert_eq!(need(budget, budget), 0);
    }

    #[test]
    fn an_idle_time_comes_with_every_tier_above_the_card() {
        LEVEL.store(CARD, Relaxed);
        assert_eq!(evict_idle_ms(), None);
        LEVEL.store(SHARED, Relaxed);
        assert_eq!(evict_idle_ms(), Some(2_000));
        LEVEL.store(PAGEFILE, Relaxed);
        assert_eq!(evict_idle_ms(), Some(1_000));
        LEVEL.store(CARD, Relaxed);
    }
}
