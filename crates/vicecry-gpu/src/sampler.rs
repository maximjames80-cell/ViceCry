//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)
//!
//! `VICECRY_ANISO=<1..=16>` raises `MaxAnisotropy` on the samplers the title
//! already makes anisotropic, to the value named (default: untouched). A run
//! at a small internal resolution (the VRAM Budget's smaller scene, a Series
//! S picture) minifies every texture far more than the console's 1080p ever
//! did; wherever the title pays for anisotropic filtering its fixed sample
//! count no longer covers the chain, and ground detail, decals and fence
//! lines shimmer and flicker as the camera moves. Raising the count — the
//! same lever the driver's own "texture filtering quality" setting has —
//! calms that, at a bandwidth cost the texture caches mostly absorb. Only
//! samplers whose filter is already anisotropic are touched: point, bilinear
//! and trilinear samplers, comparisons and reductions keep the title's
//! description exactly. The switch composes with `VICECRY_MIP_BIAS`
//! (independent fields of the same description).

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;

/// The environment variable name.
pub(crate) const SWITCH: &str = "VICECRY_ANISO";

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
    /// The console's 27 words as the fields both forms share.
    fn from_words(words: &[u32; 27]) -> Self {
        let f = |i: usize| f32::from_bits(words[i]);
        Fields {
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
    }

    fn host(&self) -> D3D12_SAMPLER_DESC {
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
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            // Tequila 94e3ef8: leave VICECRY_MIP_BIAS to the shared host policy.
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    anisotropy_boost(Fields::from_words(words).host())
}

/// The value `VICECRY_ANISO` names: `Some(1..=16)`, `None` when unset,
/// empty or unreadable. Read once.
fn forced() -> Option<u32> {
    static FORCED: OnceLock<Option<u32>> = OnceLock::new();
    *FORCED.get_or_init(|| {
        std::env::var(SWITCH)
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .and_then(|n| (1..=16).contains(&n).then_some(n))
    })
}

/// The parse `forced` does, on its own for a test: a value of `1..=16`, or
/// `None` for anything else.
fn parse(value: Option<&str>) -> Option<u32> {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .and_then(|n| (1..=16).contains(&n).then_some(n))
}

/// `desc` with `MaxAnisotropy` raised to the value `VICECRY_ANISO` names
/// (`n`), where its filter is already anisotropic (the plain anisotropic
/// filter, `0x55`, without a comparison): the title asked for the filtering,
/// the value only says how much of it — a raise, never a lower. Point,
/// bilinear and trilinear samplers, comparisons and reductions come back as
/// they came. On its own for a test with the value read out.
fn boost_with(desc: D3D12_SAMPLER_DESC, n: Option<u32>) -> D3D12_SAMPLER_DESC {
    let Some(n) = n else { return desc };
    if desc.Filter.0 != 0x55 || desc.ComparisonFunc != D3D12_COMPARISON_FUNC_NEVER {
        return desc;
    }
    let mut out = desc;
    out.MaxAnisotropy = out.MaxAnisotropy.max(n).min(16);
    out
}

/// [`boost_with`] with the value `VICECRY_ANISO` names, at the cost of one
/// `OnceLock` read.
pub(crate) fn anisotropy_boost(desc: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    boost_with(desc, forced())
}

#[cfg(test)]
mod tests {
    use super::{boost_with, console, parse, SWITCH};
    use windows::Win32::Graphics::Direct3D12::{D3D12_COMPARISON_FUNC_NEVER, D3D12_FILTER_ANISOTROPIC};

    fn aniso_words() -> [u32; 27] {
        let mut words = [0; 27];
        // Anisotropic minification (min 2), bilinear magnification, linear mips.
        (words[1], words[2], words[3], words[13]) = (1, 2, 2, 4);
        words
    }

    #[test]
    fn the_switch_names_a_sample_count_and_nothing_else_does() {
        for (value, want) in [
            ("8", Some(8)),
            (" 16 ", Some(16)),
            ("1", Some(1)),
            ("0", None),
            ("17", None),
            ("999", None),
            ("nonsense", None),
            ("", None),
            (" ", None),
        ] {
            assert_eq!(parse(Some(value)), want, "{value:?}");
            assert_eq!(parse(None), None, "unset");
        }
    }

    #[test]
    fn an_anisotropic_sampler_is_boosted_and_others_are_not() {
        let desc = super::Fields::from_words(&aniso_words()).host();
        assert_eq!(desc.Filter, D3D12_FILTER_ANISOTROPIC);
        assert_eq!(desc.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);
        // The title's own 4 is raised to the 8 named.
        assert_eq!(boost_with(desc, Some(8)).MaxAnisotropy, 8);
        // A higher title value stays: a raise, never a lower.
        assert_eq!(boost_with(desc, Some(2)).MaxAnisotropy, 4);
        assert_eq!(boost_with(desc, Some(16)).MaxAnisotropy, 16);
        // Unset: as it came.
        assert_eq!(boost_with(desc, None), desc);
        // Point, bilinear and trilinear samplers keep the title's value.
        for filters in [[0u32, 0, 0], [1, 1, 0], [1, 1, 2], [1, 1, 1]] {
            let mut words = aniso_words();
            words[1..=3].copy_from_slice(&filters);
            let desc = super::Fields::from_words(&words).host();
            assert_eq!(boost_with(desc, Some(8)), desc, "{filters:?}");
        }
        // A comparison sampler keeps its description, its filter's reduction
        // bits are not the plain anisotropic filter's.
        let mut words = aniso_words();
        words[16] = 2; // less
        let desc = super::Fields::from_words(&words).host();
        assert_ne!(desc.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);
        assert_eq!(boost_with(desc, Some(8)), desc);
    }

    #[test]
    fn console_passes_title_bias_to_the_shared_policy_unchanged() {
        let mut words = [0; 27];
        words[10] = 8.0f32.to_bits();
        for filters in [[1, 1, 2], [3, 3, 2], [0, 0, 1], [1, 1, 0]] {
            words[1..=3].copy_from_slice(&filters);
            for bias in [-1.5f32, -0.0, 0.5] {
                words[11] = bias.to_bits();
                assert_eq!(console(&words).MipLODBias.to_bits(), words[11]);
            }
        }
    }
}
