//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)
//!
//! Two quality policies run over every sampler the title makes, in
//! [`host_policy`], before the description reaches the device:
//!
//! - **The mip bias** (`VICECRY_MIP_BIAS`, off by default): an offset added
//!   to the sampler's `MipLODBias`. `auto` is NVIDIA's advice for DLSS
//!   (Programming Guide 3.5, `DlssMipLevelBias = NativeBias +
//!   log2(render width / display width) - 1.0`); `auto-soft` is
//!   `log2(ratio)` alone (the guide's bound where `auto` flickers; Intel's
//!   XeSS and AMD's FSR formula). Both count only while an upscaler is
//!   active ([`set_render_ratio`]); a number is that offset. Unset, a run
//!   with a card budget (`VICTORY_VRAM_BUDGET_MB`, the launcher's VRAM
//!   Budget) defaults to `auto-soft`: the budget's smaller scene samples its
//!   mip chain at the display's rate, and without a bias distant and fine
//!   detail shimmers and flickers as the camera moves. The offset never
//!   touches comparison, reduction, flat-LOD-range or point samplers.
//! - **The anisotropic minimum** (`VICECRY_ANISO=<1..=16>`, off by default):
//!   `MaxAnisotropy` raised to the value named on the samplers whose filter
//!   is already the plain anisotropic one — where the title pays for the
//!   filtering, the value only says how much of it — so ground detail,
//!   decals and fence lines stop shimmering at the small scene's deeper
//!   minification chain. Point, bilinear, trilinear, comparison and
//!   reduction samplers are untouched, and a higher title value stays.
//!
//! The two compose (independent fields of one description), and both leave
//! the root signatures' static samplers as the title made them.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

/// The environment variable of the mip bias.
pub(crate) const MIP_BIAS_SWITCH: &str = "VICECRY_MIP_BIAS";
/// The environment variable of the anisotropic minimum.
pub(crate) const ANISO_SWITCH: &str = "VICECRY_ANISO";

/// The most a bias offset can be (the D3D12 range's size).
const MAX_OFFSET: f32 = 16.0;

/// The render-to-display width ratio while an upscaler is active, as f32
/// bits (`0`: upscaler off or unknown). Set by [`set_render_ratio`] from the
/// upscaler's dispatch.
static RENDER_RATIO: AtomicU32 = AtomicU32::new(0);

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    /// `aniso_point_mip`: the host filters anisotropically with point mips
    /// ([`aniso_point_mip`]).
    fn host(&self, aniso_point_mip: bool) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            // Anisotropic with point mips where the host has it, as for
            // static samplers (`victory_shader::emit::StaticSampler`);
            // else with linear mips, the nearest.
            0x54 | u32::from(self.mip == 2 || !aniso_point_mip)
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        let min_lod = finite_lod(self.min_lod, 0.0);
        // Without a mip filter the console clamps sampling to `min_lod`.
        let max_lod = if self.mip == 0 {
            min_lod
        } else {
            finite_lod(self.max_lod, min_lod).max(min_lod)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: address_mode(self.address[0]),
            AddressV: address_mode(self.address[1]),
            AddressW: address_mode(self.address[2]),
            MipLODBias: if self.bias.is_nan() {
                0.0
            } else {
                self.bias
                    .clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
            },
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: if reduction == 1 {
                D3D12_COMPARISON_FUNC(self.compare as i32)
            } else {
                D3D12_COMPARISON_FUNC_NEVER
            },
            BorderColor: self.border,
            MinLOD: min_lod,
            MaxLOD: max_lod,
        }
    }
}

struct HeldDevice(#[allow(dead_code)] ID3D12Device);

// SAFETY: `ID3D12Device` is a free-threaded COM object; held only to keep its
// reference count positive so its raw pointer cannot be reused by a new device.
unsafe impl Send for HeldDevice {}
// SAFETY: as above.
unsafe impl Sync for HeldDevice {}

fn query_aniso_point_mip(device: &ID3D12Device) -> bool {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
    // SAFETY: the feature query writes the structure of the given size.
    // Older runtimes may not recognize OPTIONS19; that means no support.
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS19,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    }
    .is_ok()
        && options.AnisoFilterWithPointMipSupported.as_bool()
}

/// Whether `device` filters anisotropically with point mips
/// (`D3D12_OPTIONS19`, optional): cached per `ID3D12Device` while retaining a
/// COM reference so raw device pointers cannot suffer ABA reuse across
/// temporary test devices. Older runtimes do not know the query, which means no.
pub(crate) fn aniso_point_mip(device: &ID3D12Device) -> bool {
    use std::sync::{OnceLock, RwLock};
    use windows::core::Interface;
    static FIRST: OnceLock<(usize, HeldDevice, bool)> = OnceLock::new();
    let raw = device.as_raw() as usize;
    let &(first_raw, _, first_val) = FIRST.get_or_init(|| {
        (
            raw,
            HeldDevice(device.clone()),
            query_aniso_point_mip(device),
        )
    });
    if first_raw == raw {
        return first_val;
    }
    static OTHERS: RwLock<Vec<(usize, HeldDevice, bool)>> = RwLock::new(Vec::new());
    if let Some(&(_, _, val)) = OTHERS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|&&(d, _, _)| d == raw)
    {
        return val;
    }
    let val = query_aniso_point_mip(device);
    let mut others = OTHERS.write().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, _, existing)) = others.iter().find(|&&(d, _, _)| d == raw) {
        return existing;
    }
    others.push((raw, HeldDevice(device.clone()), val));
    val
}

/// Maps a console address mode (`1..=5`) to host D3D12, falling back to `CLAMP`.
fn address_mode(mode: u32) -> D3D12_TEXTURE_ADDRESS_MODE {
    match mode {
        1..=5 => D3D12_TEXTURE_ADDRESS_MODE(mode as i32),
        _ => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    }
}

/// Sanitizes an LOD bound for D3D12, substituting `fallback` for `NaN` and clamping infinities.
fn finite_lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() {
        fallback
    } else {
        value.clamp(-D3D12_FLOAT32_MAX, D3D12_FLOAT32_MAX)
    }
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
/// `aniso_point_mip`: as [`aniso_point_mip`] says.
pub(crate) fn console(words: &[u32; 27], aniso_point_mip: bool) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    host_policy(Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: f(11),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host(aniso_point_mip))
}

/// The render-to-display width ratio an upscaler runs at: called from the
/// upscaler's dispatch each frame it records (`render` over `output`, both
/// widths), and with `None` where no upscaler runs or the sizes are not
/// known. `auto` and `auto-soft` sample this through [`bias_offset`].
pub(crate) fn set_render_ratio(ratio: Option<f32>) {
    let bits = ratio.filter(|r| r.is_finite() && *r > 0.0).map_or(0, f32::to_bits);
    RENDER_RATIO.store(bits, Relaxed);
}

fn render_ratio() -> Option<f32> {
    let bits = RENDER_RATIO.load(Relaxed);
    (bits != 0).then(|| f32::from_bits(bits))
}

/// The mip-bias mode `VICECRY_MIP_BIAS` names. Unset or empty: [`default_mode`].
/// `auto`, `auto-soft` (case-insensitive) or a finite number; anything else is off.
fn bias_mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        match std::env::var(MIP_BIAS_SWITCH)
            .ok()
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            Some(v) => parse_bias(v),
            None => {
                let budgeted = std::env::var("VICTORY_VRAM_BUDGET_MB")
                    .is_ok_and(|v| !v.trim().is_empty());
                if budgeted {
                    tracing::info!(
                        "samplers: {MIP_BIAS_SWITCH} is auto-soft while a VRAM budget is set (the smaller \
                         scene samples its mip chain at the display's rate and shimmers otherwise; set the \
                         switch to change it)"
                    );
                }
                default_mode(budgeted)
            }
        }
    })
}

/// The mode where the switch names nothing: `auto-soft` for a budgeted run
/// (see [`bias_mode`]), off as before without a budget. On its own for a test.
fn default_mode(budgeted: bool) -> Mode {
    if budgeted { Mode::AutoSoft } else { Mode::Off }
}

/// The bias mode a value names; anything unreadable is off. On its own for a test.
fn parse_bias(value: &str) -> Mode {
    let value = value.trim();
    if value.eq_ignore_ascii_case("auto") {
        return Mode::Auto;
    }
    if value.eq_ignore_ascii_case("auto-soft") {
        return Mode::AutoSoft;
    }
    match value.parse::<f32>() {
        Ok(v) if v.is_finite() => Mode::Offset(v.clamp(-MAX_OFFSET, MAX_OFFSET)),
        _ => Mode::Off,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Off,
    Auto,
    AutoSoft,
    Offset(f32),
}

/// The offset to add for `mode`, given the scene's width over the display's
/// (`None`: upscaler off). Always finite. On its own for a test.
fn bias_offset(mode: Mode, ratio: Option<f32>) -> f32 {
    let log = |ratio: Option<f32>| ratio.filter(|r| r.is_finite() && *r > 0.0).map(f32::log2);
    let v = match mode {
        Mode::Off => 0.0,
        Mode::Auto => log(ratio).map_or(0.0, |l| l - 1.0),
        Mode::AutoSoft => log(ratio).unwrap_or(0.0),
        Mode::Offset(v) => v,
    };
    if v.is_finite() { v.clamp(-MAX_OFFSET, MAX_OFFSET) } else { 0.0 }
}

/// `desc` with the mode's offset added to its bias, or as it was when it is
/// one of the kinds kept (comparison, reduction, flat LOD range, point) or
/// the offset is nothing. On its own for a test.
fn bias_apply(mut desc: D3D12_SAMPLER_DESC, offset: f32) -> D3D12_SAMPLER_DESC {
    let filter = desc.Filter.0;
    let reduction = (filter >> 7) & 3;
    let kept = reduction != 0
        || desc.ComparisonFunc != D3D12_COMPARISON_FUNC_NEVER
        || desc.MinLOD >= desc.MaxLOD
        || (filter & 0x40 == 0 && filter & 0x14 == 0);
    if kept || offset == 0.0 {
        return desc;
    }
    let bias = if desc.MipLODBias.is_nan() { 0.0 } else { desc.MipLODBias };
    desc.MipLODBias = (bias + offset).clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX);
    desc
}

/// The mip-bias policy over one sampler description.
fn mip_bias(desc: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    let mode = bias_mode();
    if mode == Mode::Off {
        return desc;
    }
    bias_apply(desc, bias_offset(mode, render_ratio()))
}

/// The value `ANISO_SWITCH` names: `Some(1..=16)`, `None` when unset, empty
/// or unreadable. Read once.
fn aniso_forced() -> Option<u32> {
    static FORCED: OnceLock<Option<u32>> = OnceLock::new();
    *FORCED.get_or_init(|| {
        std::env::var(ANISO_SWITCH)
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .and_then(|n| (1..=16).contains(&n).then_some(n))
    })
}

/// `desc` with `MaxAnisotropy` raised to the value `ANISO_SWITCH` names
/// (`n`), where its filter is already anisotropic without a comparison and
/// without a min/max reduction (the anisotropic flag `0x40`, nothing in the
/// comparison and reduction bits above it): the title asked for the
/// filtering, the value only says how much of it — a raise, never a lower.
/// On its own for a test with the value read out.
fn aniso_boost_with(desc: D3D12_SAMPLER_DESC, n: Option<u32>) -> D3D12_SAMPLER_DESC {
    let Some(n) = n else { return desc };
    let filter = desc.Filter.0;
    let plain_aniso = (filter & 0x40) != 0
        && ((filter >> 7) & 3) == 0
        && desc.ComparisonFunc == D3D12_COMPARISON_FUNC_NEVER;
    if !plain_aniso {
        return desc;
    }
    let mut out = desc;
    out.MaxAnisotropy = out.MaxAnisotropy.max(n).min(16);
    out
}

/// The anisotropic policy over one sampler description.
fn anisotropy_boost(desc: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    aniso_boost_with(desc, aniso_forced())
}

/// Both quality policies over one sampler description, in order: the aniso
/// minimum, then the mip bias. Every sampler the title makes goes through
/// this; the root signatures' static samplers do not.
pub(crate) fn host_policy(desc: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    mip_bias(anisotropy_boost(desc))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An anisotropic description as the title makes one (minification and
    /// magnification anisotropic, linear mips, anisotropy 4, a bias of its own).
    fn aniso_desc() -> D3D12_SAMPLER_DESC {
        let mut w = [0u32; 27];
        (w[1], w[2], w[3], w[11], w[13]) = (3, 3, 2, 0.25f32.to_bits(), 4);
        console(&w, false)
    }

    #[test]
    fn the_bias_switch_parses() {
        assert_eq!(parse_bias(""), Mode::Off);
        assert_eq!(parse_bias("  "), Mode::Off);
        assert_eq!(parse_bias("nonsense"), Mode::Off);
        assert_eq!(parse_bias("NaN"), Mode::Off);
        assert_eq!(parse_bias("inf"), Mode::Off);
        assert_eq!(parse_bias(" AUTO "), Mode::Auto);
        assert_eq!(parse_bias("auto-soft"), Mode::AutoSoft);
        assert_eq!(parse_bias("AUTO-SOFT"), Mode::AutoSoft);
        assert_eq!(parse_bias("-1.5"), Mode::Offset(-1.5));
        assert_eq!(parse_bias("-99"), Mode::Offset(-MAX_OFFSET));
        // Where the switch names nothing: auto-soft for a budgeted run, off
        // without one.
        assert_eq!(default_mode(true), Mode::AutoSoft);
        assert_eq!(default_mode(false), Mode::Off);
    }

    #[test]
    fn the_bias_offsets_follow_the_guide() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let r = |render: f32, display: f32| Some(render / display);
        assert!(close(bias_offset(Mode::Auto, r(720.0, 1080.0)), -1.585));
        assert!(close(bias_offset(Mode::Auto, r(720.0, 1440.0)), -2.0));
        assert!(close(bias_offset(Mode::Auto, r(720.0, 2160.0)), -2.585));
        assert!(close(bias_offset(Mode::AutoSoft, r(720.0, 1080.0)), -0.585));
        assert!(close(bias_offset(Mode::AutoSoft, r(720.0, 1440.0)), -1.0));
        assert!(close(bias_offset(Mode::AutoSoft, r(720.0, 2160.0)), -1.585));
        // Without upscaler, or an unusable ratio: nothing.
        for ratio in [None, Some(0.0), Some(-1.0), Some(f32::NAN), Some(f32::INFINITY)] {
            assert_eq!(bias_offset(Mode::Auto, ratio), 0.0, "{ratio:?}");
            assert_eq!(bias_offset(Mode::AutoSoft, ratio), 0.0, "{ratio:?}");
        }
        assert_eq!(bias_offset(Mode::Offset(0.5), None), 0.5);
        assert_eq!(bias_offset(Mode::Offset(f32::NAN), None), 0.0);
    }

    #[test]
    fn the_bias_adds_to_the_titles_bias_and_clamps() {
        let mut own = aniso_desc();
        own.MipLODBias = -0.5;
        let biased = bias_apply(own, -1.5);
        assert_eq!(biased.MipLODBias, -2.0);
        // Everything else is as it was.
        let mut back = biased;
        back.MipLODBias = own.MipLODBias;
        assert_eq!(format!("{back:?}"), format!("{own:?}"));
        assert_eq!(bias_apply(own, -100.0).MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
        assert_eq!(bias_apply(own, 100.0).MipLODBias, D3D12_MIP_LOD_BIAS_MAX);
        assert_eq!(bias_apply(own, 0.0), own);
    }

    #[test]
    fn the_bias_keeps_the_kinds_of_samplers_that_mean_something_else() {
        // A comparison sampler keeps its bias.
        let mut w = [0u32; 27];
        (w[1], w[2], w[3], w[11], w[13], w[16]) = (3, 3, 2, 0.25f32.to_bits(), 4, 4);
        let comparison = console(&w, false);
        assert_eq!(bias_apply(comparison, -2.0), comparison);
        // A minimum reduction keeps its bias.
        let mut w = [0u32; 27];
        (w[1], w[2], w[3], w[5], w[11], w[13]) = (3, 3, 2, 1, 0.25f32.to_bits(), 4);
        let reduction = console(&w, false);
        assert_eq!(bias_apply(reduction, -2.0), reduction);
        // A flat LOD range (no mip filter) keeps its bias.
        let mut w = [0u32; 27];
        (w[1], w[2], w[3], w[11], w[13]) = (3, 3, 0, 0.25f32.to_bits(), 4);
        let flat = console(&w, false);
        assert_eq!(bias_apply(flat, -2.0), flat);
    }

    #[test]
    fn the_aniso_minimum_raises_only_anisotropic_samplers() {
        let desc = aniso_desc();
        assert_eq!(desc.MaxAnisotropy, 4);
        // The title's own 4 is raised to the 8 named; a higher title value
        // stays; unset is as it came.
        assert_eq!(aniso_boost_with(desc, Some(8)).MaxAnisotropy, 8);
        assert_eq!(aniso_boost_with(desc, Some(2)).MaxAnisotropy, 4);
        assert_eq!(aniso_boost_with(desc, Some(16)).MaxAnisotropy, 16);
        assert_eq!(aniso_boost_with(desc, None), desc);
        // Point, bilinear and trilinear samplers keep the title's value.
        let mut w = [0u32; 27];
        for filters in [[0u32, 0, 0], [1, 1, 0], [1, 1, 2], [1, 1, 1]] {
            w[1..=3].copy_from_slice(&filters);
            let desc = console(&w, false);
            assert_eq!(aniso_boost_with(desc, Some(8)), desc, "{filters:?}");
        }
        // A comparison sampler keeps its description.
        let mut w = [0u32; 27];
        (w[1], w[2], w[3], w[13], w[16]) = (3, 3, 2, 4, 4);
        let comparison = console(&w, false);
        assert_eq!(aniso_boost_with(comparison, Some(8)), comparison);
        // A maximum reduction keeps its description.
        let mut w = [0u32; 27];
        (w[1], w[2], w[3], w[5], w[13]) = (3, 3, 2, 2, 4);
        let reduction = console(&w, false);
        assert_eq!(aniso_boost_with(reduction, Some(8)), reduction);
    }

    #[test]
    fn console_descriptions_decode() {
        let mut w = [0u32; 27];
        w[1] = 1; // bilinear magnification
        w[2] = 0; // point minification
        w[3] = 2; // linear mips
        w[6..9].copy_from_slice(&[3, 3, 3]);
        w[10] = 1000.0f32.to_bits();
        let d = console(&w, true);
        assert_eq!(d.Filter.0, 0x5, "min point, mag and mip linear");
        assert_eq!(d.AddressW, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
        assert_eq!(d.MaxLOD, 1000.0);
        // A less-or-equal test makes a comparison sampler; never does not.
        w[16] = 4;
        assert_eq!(console(&w, true).Filter.0, 0x85);
        assert_eq!(
            console(&w, true).ComparisonFunc,
            D3D12_COMPARISON_FUNC_LESS_EQUAL
        );
        w[16] = 1;
        assert_eq!(console(&w, true).Filter.0, 0x5);
    }

    /// Anisotropic samplers keep their mip filter: point mips where the
    /// host has anisotropic point-mip filtering (as static samplers do),
    /// linear mips where it has not; comparison and min/max reduction
    /// stay.
    #[test]
    fn anisotropic_samplers_keep_point_mips_where_the_host_can() {
        let mut w = [0u32; 27];
        w[1] = 3; // anisotropic bilinear magnification
        w[2] = 3; // and minification
        w[13] = 8;
        for (mip, supported, filter) in [
            (1, true, 0x54),
            (1, false, 0x55),
            (2, true, 0x55),
            (2, false, 0x55),
            (0, true, 0x54),
        ] {
            w[3] = mip;
            let d = console(&w, supported);
            assert_eq!(
                d.Filter.0, filter,
                "mip filter {mip}, point-mip support {supported}"
            );
            assert_eq!(d.MaxAnisotropy, 8);
        }
        w[3] = 1;
        w[16] = 4; // less or equal: a comparison sampler
        assert_eq!(console(&w, true).Filter.0, 0xd4);
        assert_eq!(console(&w, false).Filter.0, 0xd5);
        w[16] = 0;
        w[5] = 2; // maximum reduction
        assert_eq!(console(&w, true).Filter.0, 0x1d4);
        assert_eq!(console(&w, false).Filter.0, 0x1d5);
        w[5] = 1; // minimum reduction
        assert_eq!(console(&w, true).Filter.0, 0x154);
        assert_eq!(console(&w, false).Filter.0, 0x155);
    }

    /// The host takes the anisotropic samplers it says it can filter: a
    /// point-mip one where it has the feature, made in a sampler heap of
    /// ours, leaves the device as it was. It says which it made (a run
    /// without a device says it was skipped).
    #[test]
    fn the_host_takes_its_anisotropic_samplers() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let supported = aniso_point_mip(&host.device);
        let mut w = [0u32; 27];
        (w[1], w[2], w[3], w[13]) = (3, 3, 1, 16);
        let desc = console(&w, supported);
        assert_eq!(desc.Filter.0, if supported { 0x54 } else { 0x55 });
        let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        // SAFETY: plain creation; the slot is the heap's first.
        unsafe {
            let heap: ID3D12DescriptorHeap = host.device.CreateDescriptorHeap(&heap_desc).unwrap();
            host.device
                .CreateSampler(&desc, heap.GetCPUDescriptorHandleForHeapStart());
            assert!(
                host.device.GetDeviceRemovedReason().is_ok(),
                "point-mip support {supported}"
            );
        }
        eprintln!("made an anisotropic sampler, filter {:#x}", desc.Filter.0);
    }

    #[test]
    fn mip_none_clamps_to_min_lod_and_inverted_lod_range_clamps() {
        let mut w = [0u32; 27];
        w[3] = 0; // mip none
        w[9] = 3.0f32.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (3.0, 3.0));

        w[9] = f32::NAN.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, 0.0));

        w[9] = f32::INFINITY.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (D3D12_FLOAT32_MAX, D3D12_FLOAT32_MAX));

        w[3] = 2; // linear mips
        w[9] = 4.0f32.to_bits();
        w[10] = 1.0f32.to_bits();
        let d = console(&w, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (4.0, 4.0));

        w[9] = f32::NAN.to_bits();
        w[10] = f32::INFINITY.to_bits();
        let d = console(&w, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, D3D12_FLOAT32_MAX));

        w[9] = 2.5f32.to_bits();
        w[10] = f32::NAN.to_bits();
        let d = console(&w, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (2.5, 2.5));

        w[9] = f32::NEG_INFINITY.to_bits();
        w[10] = f32::NEG_INFINITY.to_bits();
        let d = console(&w, true);
        assert_eq!(
            (d.MinLOD, d.MaxLOD),
            (-D3D12_FLOAT32_MAX, -D3D12_FLOAT32_MAX)
        );
    }

    #[test]
    fn bias_address_and_comparison_stay_in_host_bounds() {
        let mut w = [0u32; 27];
        w[6..9].copy_from_slice(&[0, 6, 3]);
        w[11] = 24.0f32.to_bits();
        w[16] = 99;
        let d = console(&w, true);
        assert_eq!(d.MipLODBias, D3D12_MIP_LOD_BIAS_MAX);
        assert_eq!(
            [d.AddressU, d.AddressV, d.AddressW],
            [D3D12_TEXTURE_ADDRESS_MODE_CLAMP; 3]
        );
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);

        w[11] = (-24.0f32).to_bits();
        w[5] = 1; // minimum reduction
        w[16] = 4; // less-or-equal, ignored when reduction != 1
        let d = console(&w, true);
        assert_eq!(d.MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);

        w[11] = f32::NAN.to_bits();
        w[5] = 0; // plain mode, reduction == 1 from compare == 4
        w[6..9].copy_from_slice(&[1, 4, 5]);
        w[16] = 4;
        let d = console(&w, true);
        assert_eq!(d.MipLODBias, 0.0);
        assert_eq!(
            [d.AddressU, d.AddressV, d.AddressW],
            [
                D3D12_TEXTURE_ADDRESS_MODE_WRAP,
                D3D12_TEXTURE_ADDRESS_MODE_BORDER,
                D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE,
            ]
        );
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_LESS_EQUAL);
    }
}
