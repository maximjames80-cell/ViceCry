//! The small-card profile: what a card of 4 GB of its own or less runs with.
//!
//! The layer's card-memory decisions were measured on cards of 8 GB and more,
//! and they show it: the texture queue's line on a card of 7.5 GB or less is
//! 90 % of its budget ([`crate::resource::line_for`]), the whole-card limit
//! with frame generation is 92 % ([`crate::resource::whole_card_budget`]), and
//! the frame-generation reserve is a fixed 1,792 MiB
//! ([`crate::resource::fg_line_for`]), sized for the 12-24 GB cards the
//! reserve was measured on. On a 4 GB card those three leave the desktop's
//! compositor, the driver's own hidden pools, and every allocation that has
//! no room test to fight over what is left of the card: the run ends in a
//! device removal, or in the `E_OUTOFMEMORY` pipeline blacklists that
//! [`crate::memguard`] exists to keep rare (the shape of that failure on a
//! card that was filled to a 97 % line: #971, an RTX 3070).
//!
//! So this profile tightens the defaults that size card memory, and only the
//! defaults: every one of them keeps its switch, and an explicit switch
//! decides as before. The ones it tightens, where they live:
//!
//! - the texture queue's line, 87.5 % of a 4 GB budget instead of 90 %
//!   ([`crate::resource::line_for`]);
//! - the frame-generation reserve, 768 MiB with frame generation live and
//!   384 MiB without, instead of 1,792 MiB and 1,280 MiB
//!   ([`crate::resource::fg_line_for`], [`crate::resource::room_line_for`]);
//! - the whole-card limit with frame generation, 86 % instead of 92 %
//!   ([`crate::resource::whole_card_budget`]);
//! - the room kept ahead for face uploads, 128 MiB instead of 256 MiB
//!   ([`crate::resource::face_headroom_bytes`]);
//! - the idle sweep, every 2 s instead of 15 s
//!   ([`crate::host`] `sweep_every_ms`), so idle card memory is let go
//!   sooner;
//! - slot eviction on under pressure ([`crate::resource::slot_evict_settings`]):
//!   when the card passes 62 % of its budget, idle texture copies are let go
//!   and their content stays in the PC's memory, to be made again on the card
//!   when a draw needs them — the card, the PC's memory and the disk take
//!   turns instead of the driver's late shared-memory paging stalling frames
//!   (was 75 %, which the first world frames of a laptop RTX 3050 Ti ran
//!   past: every texture copy was then held, the picture was noise and
//!   zebra stripes, and frames ran to seconds, 2026-11-29);
//! - the windows the CPU fills, an eighth of the card's budget in the card's
//!   own memory instead of 4 GiB ([`crate::shadow::window_mapped_most`]):
//!   the default that a small shared budget picks -- 4,096 MiB -- is most of
//!   a 4 GB card, and it was the biggest reason the same session's draws
//!   sampled slots that were never made. The rest of the windows live in the
//!   PC's memory, as they do on big cards;
//! - the ray-tracing arenas, an eighth of the card's budget instead of
//!   4 GiB ([`crate::shadow::arena_card_most`]), the rest of them in the
//!   PC's memory ([`crate::shadow::ARENA_SPILLED_BYTES`]);
//! - the pages shaders fault on, 256 MiB instead of 1,024 MiB
//!   ([`crate::memory::fault_pages`]);
//! - submission send buffers stay in the PC's memory instead of the card's
//!   ([`crate::host::send::on_card`]);
//! - the texture pass gets 300 ms of every frame and no more
//!   ([`crate::residency::admit_texture_pass`]), so one frame's streaming
//!   never holds the window for seconds again; and the texture refreshes
//!   never wait for title memory to hold still
//!   ([`crate::texture::no_wait`]) -- a texture arrives a frame later
//!   instead.
//! - the render-target reserve, 768 MiB with an 8 s settle instead of 2.5-3
//!   GiB with a 20 s one ([`crate::resource::targets_room_kept`]), the sizes
//!   the laptop RTX 3050 session asked for (docs/windows-memory.md, "On a
//!   4 GB card");
//! - DLSS's default scene scale, PERFORMANCE instead of QUALITY
//!   (`crate::streamline::Asked::from_env`): a smaller scene is the one
//!   change that frees render-target memory itself.
//!
//! What the profile does not do, on purpose: it does not pick the Series S
//! console profile for the run (the launcher prints the recommendation; the
//! title's own memory tables differ between the two, and a silent change of
//! profile would move a run's saves and settings out from under it).

/// A card with this much memory of its own, or less, runs the profile.
const SMALL_CARD: u64 = 4 << 30;

/// Whether the card this run plays on is a small one. `VICTORY_SMALL_CARD`
/// decides when it is `1` or `0`; otherwise the card the run takes
/// (`victory_shader::emit::host::hardware_adapter`: the one the monitor is
/// on, else the one with the most memory of its own) decides by its own
/// memory, and `VICTORY_VRAM_BUDGET_MB` counts too, for a big card shared
/// out thin. Not known (no hardware adapter, no cap): not small, as before.
pub fn small_card() -> bool {
    static SMALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SMALL.get_or_init(|| {
        let own = own_memory();
        let small = match std::env::var("VICTORY_SMALL_CARD").ok().as_deref().map(str::trim) {
            Some("1") => true,
            Some("0") => false,
            _ => own.is_some_and(|own| own <= SMALL_CARD),
        };
        if small {
            tracing::info!(
                own_memory_mb = own.map_or(0, |own| own >> 20),
                "small card: the low-VRAM profile is on (a tighter texture line and whole-card limit, a smaller frame-generation reserve, sweeps every 2 s, slot eviction from 62 % -- idle texture copies give the card's memory to the PC's and come back when a draw needs them, mapped windows and arenas an eighth of the card each, fault pages 256 MiB, sends in the PC's memory, the texture pass 300 ms of each frame, refreshes never wait, DLSS ULTRA PERFORMANCE by default; VICTORY_SMALL_CARD=1 or =0 decides, every default keeps its switch)"
            );
        }
        small
    })
}

/// The card's own memory, as the profile counts it: what the adapter the run
/// takes has, no more than the cap `VICTORY_VRAM_BUDGET_MB` names when one is
/// set. A card whose memory is not known (no hardware adapter) is counted by
/// the cap alone, and without either is `None`.
fn own_memory() -> Option<u64> {
    let cap = std::env::var("VICTORY_VRAM_BUDGET_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|mb| mb.max(2048) << 20);
    match adapter_own_memory() {
        Some(own) => Some(cap.map_or(own, |cap| cap.min(own))),
        None => cap,
    }
}

/// The memory of its own the adapter the run would take has
/// (`victory_shader::emit::host::hardware_adapter`, which asks DXGI). Asked
/// of Windows only: that module is Windows', and nothing elsewhere names a
/// card.
#[cfg(windows)]
fn adapter_own_memory() -> Option<u64> {
    victory_shader::emit::host::hardware_adapter().map(|(_, _, own)| own)
}

#[cfg(not(windows))]
fn adapter_own_memory() -> Option<u64> {
    None
}

/// The threshold itself, on its own for a test.
#[cfg(test)]
fn card_is_small(own: u64) -> bool {
    own <= SMALL_CARD
}

#[cfg(test)]
mod tests {
    use super::{SMALL_CARD, card_is_small};

    const GIB: u64 = 1 << 30;

    #[test]
    fn a_card_of_four_gib_or_less_is_small_and_a_larger_one_is_not() {
        assert!(card_is_small(SMALL_CARD), "exactly 4 GB: the profile is on");
        assert!(card_is_small(3 * GIB));
        assert!(card_is_small(2 * GIB + 512 * (1 << 20)));
        assert!(!card_is_small(SMALL_CARD + 1), "a byte over 4 GB is not");
        assert!(!card_is_small(6 * GIB));
        assert!(!card_is_small(8 * GIB));
    }
}
