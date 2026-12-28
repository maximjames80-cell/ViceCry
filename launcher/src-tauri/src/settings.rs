use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

#[allow(dead_code)]
#[path = "../../../crates/vicecry-game/src/settings.rs"]
mod title;
pub use title::{Page, SETTINGS};

pub type Values = BTreeMap<String, String>;
pub const DEFAULT: &str = "default";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    choices: Vec<&'static str>,
    default_detail: Option<&'static str>,
    advanced: bool,
    launch_only: bool,
}

fn launcher_settings() -> impl Iterator<Item = &'static title::Setting> {
    SETTINGS.iter().filter(|def| !def.ini_only())
}

pub fn definitions() -> Vec<Definition> {
    launcher_settings()
        .map(|def| Definition {
            key: def.key,
            label: def.label,
            description: def.about,
            choices: def.choices.iter().map(|choice| choice.text).collect(),
            default_detail: def.target.layer_default(),
            advanced: def.page == Page::Untested,
            launch_only: def.at_launch(),
        })
        .collect()
}

fn entry(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with([';', '#', '[']) {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.split([';', '#']).next()?.trim()))
}

fn parse_value(def: &title::Setting, value: &str) -> Option<&'static str> {
    if def.is_default_value(value) {
        return Some(DEFAULT);
    }
    def.choices
        .iter()
        .find(|choice| choice.text.eq_ignore_ascii_case(value))
        .or_else(|| {
            let number = value.parse::<f64>().ok()?;
            def.choices
                .iter()
                .find(|choice| (choice.value - number).abs() < 1e-4)
        })
        .map(|choice| choice.text)
}

pub(crate) fn parse(text: &str) -> Values {
    let mut values = Values::new();
    for (key, value) in text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(entry)
    {
        if let Some(def) = launcher_settings().find(|def| !def.at_launch() && def.key == key)
            && let Some(value) = parse_value(def, value)
        {
            if value == DEFAULT {
                values.remove(key);
            } else {
                values.insert(key.into(), value.into());
            }
        }
    }
    values
}

pub fn read_optional(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| format!("Reading {}", path.display())),
    }
}

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    persist_staged(stage_write(path, data)?, path, || Ok(()))
}

// Adapted from readmet3xt-lab/Beer-by-Foxhound 7cfbd14 (GPL-3.0-or-later).
// A scanner can briefly hold the destination open after a read. Keep the
// synced file and recheck any concurrent edits before each replacement.
pub(crate) fn persist_staged(
    file: tempfile::NamedTempFile,
    path: &Path,
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    retry_persist(
        file,
        path,
        |_| check(),
        |file| file.persist(path),
        std::thread::sleep,
    )
}

fn retry_persist(
    mut file: tempfile::NamedTempFile,
    path: &Path,
    mut check: impl FnMut(&mut tempfile::NamedTempFile) -> Result<()>,
    mut persist: impl FnMut(tempfile::NamedTempFile) -> Result<fs::File, tempfile::PersistError>,
    mut sleep: impl FnMut(std::time::Duration),
) -> Result<()> {
    let mut retries = 20;
    loop {
        check(&mut file)?;
        match persist(file) {
            Ok(_) => return Ok(()),
            Err(e) if e.error.kind() == std::io::ErrorKind::PermissionDenied && retries > 0 => {
                file = e.file;
                retries -= 1;
                sleep(std::time::Duration::from_millis(25));
            }
            Err(e) => return Err(e.error).with_context(|| format!("Replacing {}", path.display())),
        }
    }
}

pub fn stage_write(path: &Path, data: &[u8]) -> Result<tempfile::NamedTempFile> {
    use std::io::Write;
    let parent = path
        .parent()
        .context("Destination has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("Creating {}", parent.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub fn path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("7952987A").join("settings.ini")
}

pub fn load(data_dir: &Path) -> Result<Values> {
    Ok(parse(&read_optional(&path(data_dir))?))
}

pub(crate) use crate::budget::vram::VramObserved;

pub(crate) fn load_vram_observed(data_dir: &Path) -> Option<VramObserved> {
    use std::io::Read;
    const LIMIT: u64 = 64 * 1024;
    let file = path(data_dir).with_file_name("vram-observed.json");
    let meta = fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let file = fs::File::open(file).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let o: VramObserved =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()?;
    (o.schema == 1
        && o.windows >= 3
        && o.median_budget_mb > 0
        && o.median_used_mb <= o.peak_used_mb
        && o.total_samples >= o.windows
        && o.over_target_samples <= o.total_samples
        && !o.gpu.trim().is_empty()
        && !o.driver_version.trim().is_empty())
    .then_some(o)
}

#[test]
fn last_run_requires_a_bounded_valid_session() {
    let dir = tempfile::tempdir().unwrap();
    let file = path(dir.path()).with_file_name("vram-observed.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut record = serde_json::to_value(crate::budget::vram::Settings::default()).unwrap();
    record.as_object_mut().unwrap().extend(
        serde_json::json!({
            "schema": 1, "windows": 3, "gpu": "RTX 3070", "driverVersion": "1.2.3.4",
            "peakUsedMb": 6700, "medianUsedMb": 6400, "medianBudgetMb": 6900,
            "maxPressureLevel": 1, "overTargetSamples": 0, "totalSamples": 900
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    fs::write(&file, format!("\u{feff}{record}")).unwrap();
    assert_eq!(
        load_vram_observed(dir.path()).unwrap().median_budget_mb,
        6900
    );
    for bad in [
        format!("{record}{}", " ".repeat(65536)),
        "{".into(),
        record.to_string().replace("\"windows\":3", "\"windows\":2"),
    ] {
        fs::write(&file, bad).unwrap();
        assert!(load_vram_observed(dir.path()).is_none());
    }
}

fn comment_only(line: &str) -> Option<String> {
    let (_, value) = line.split_once('=')?;
    let i = value.find([';', '#'])?;
    let leading = &line[..line.len() - line.trim_start().len()];
    Some(format!("{leading}{}", &value[i..]))
}

pub(crate) fn valid_choice(def: &title::Setting, value: &str) -> bool {
    value == DEFAULT || def.choices.iter().any(|choice| choice.text == value)
}

fn rewrite(text: &str, changes: &Values) -> Result<String> {
    let defs: HashMap<_, _> = launcher_settings().map(|def| (def.key, def)).collect();
    for (key, value) in changes {
        let def = defs
            .get(key.as_str())
            .with_context(|| format!("Unknown setting {key}"))?;
        ensure!(!def.at_launch(), "{key} is a launch setting");
        ensure!(valid_choice(def, value), "Invalid value for {}", def.label);
    }

    let source = text.trim_start_matches('\u{feff}');
    let bom = &text[..text.len() - source.len()];
    let newline = if source.contains("\r\n") || source.is_empty() {
        "\r\n"
    } else {
        "\n"
    };
    let lines: Vec<_> = source.lines().collect();
    let last: HashMap<_, _> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| entry(line).map(|(key, _)| (key, i)))
        .collect();
    let mut explicit_defaults = HashSet::new();
    for (key, value) in lines.iter().filter_map(|line| entry(line)) {
        if let Some(def) = defs.get(key)
            && let Some(value) = parse_value(def, value)
        {
            if value == DEFAULT {
                explicit_defaults.insert(key);
            } else {
                explicit_defaults.remove(key);
            }
        }
    }
    let mut written = HashSet::new();
    let mut out = Vec::with_capacity(lines.len() + changes.len());
    for (i, line) in lines.into_iter().enumerate() {
        let Some((key, value)) = entry(line) else {
            out.push(line.to_owned());
            continue;
        };
        let Some(def) = defs.get(key) else {
            out.push(line.to_owned());
            continue;
        };

        if let Some(new) = changes.get(key) {
            if new != DEFAULT && last.get(key) == Some(&i) {
                let (prefix, value) = line.split_once('=').unwrap();
                let after_indent = value.trim_start();
                let whitespace = &value[..value.len() - after_indent.len()];
                let suffix = after_indent.find([';', '#']).map_or("", |pos| {
                    let start = after_indent[..pos].trim_end().len();
                    &after_indent[start..]
                });
                let suffix = if suffix.starts_with([';', '#']) {
                    format!(" {suffix}")
                } else {
                    suffix.to_owned()
                };
                out.push(format!("{prefix}={whitespace}{new}{suffix}"));
                written.insert(key);
            } else if let Some(comment) = comment_only(line) {
                out.push(comment);
            }
        } else if def.at_launch()
            || explicit_defaults.contains(key)
            || def.is_default_value(value)
        {
            if let Some(comment) = comment_only(line) {
                out.push(comment);
            }
        } else {
            out.push(line.to_owned());
        }
    }

    for (page, section) in [(Page::Picture, "picture"), (Page::Untested, "untested")] {
        let additions: Vec<_> = launcher_settings()
            .filter_map(|def| {
                let value = changes.get(def.key)?;
                (def.page == page && value != DEFAULT && !written.contains(def.key))
                    .then(|| format!("{} = {value}", def.key))
            })
            .collect();
        if additions.is_empty() {
            continue;
        }
        let header = format!("[{section}]");
        if let Some(start) = out
            .iter()
            .rposition(|line| line.trim().eq_ignore_ascii_case(&header))
        {
            let end = out[start + 1..]
                .iter()
                .position(|line| line.trim_start().starts_with('['))
                .map_or(out.len(), |next| start + 1 + next);
            let after = (start + 1..end)
                .rev()
                .find(|i| entry(&out[*i]).is_some())
                .unwrap_or(start);
            out.splice(after + 1..after + 1, additions);
        } else {
            if out.last().is_some_and(|line| !line.is_empty()) {
                out.push(String::new());
            }
            out.push(header);
            out.extend(additions);
        }
    }

    if out.is_empty() {
        return Ok(bom.to_owned());
    }
    Ok(format!("{bom}{}{newline}", out.join(newline)))
}

pub(crate) fn apply_profile(text: &str, values: &Values) -> Result<String> {
    let mut changes: Values = launcher_settings()
        .filter(|def| !def.at_launch())
        .map(|def| (def.key.to_owned(), DEFAULT.to_owned()))
        .collect();
    changes.extend(values.clone());
    rewrite(text, &changes)
}

/// Build 5 native 1280x800 4 GB defaults — every enum value verified against
/// `crates/vicecry-game/src/settings.rs`. Controls, audio, language, saves and
/// path settings are never touched.
const BUILD5_4GB_MIGRATION: &[(&str, &str)] = &[
    ("upscaler", "off"),
    ("upscaler_mode", "native"),
    ("scaling_mode", "1/1"),
    ("frame_generation", "off"),
    ("frame_rate", "20"),
    ("desired_fps", "30"),
    ("global_illumination_quality", "low"),
    ("lighting_quality", "low"),
    ("water_quality", "low"),
    ("alpha_transmission", "low"),
    ("water_lighting_quality", "low"),
    ("water_simulation_quality", "low"),
    ("water_surface_wave_sim_quality", "low"),
    ("water_tessellation_quality", "low"),
    ("timecycle_quality", "low"),
    ("rt_directional_shadows", "low"),
    ("rt_local_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("rt_dynamic_shadows", "off"),
    ("lod_scale", "0.5"),
    ("grass_lod", "0.25"),
    ("crowd_density", "25%"),
    ("traffic_density", "25%"),
];

const BUILD5_MIGRATION_MARKER: &str = ".build5-4gb-migrated";

/// Safe, idempotent, one-time migration for existing `settings.ini` files on
/// `<= 4.5 GiB` / `small_budget` systems. Creates `settings.ini.bak-build5`
/// (if absent) before changing anything, logs every changed key, and writes a
/// marker file so future launches respect user overrides.
pub fn migrate_build5_4gb(data_dir: &Path) -> Result<Vec<String>> {
    let ini_path = path(data_dir);
    let Some(dir) = ini_path.parent() else {
        return Ok(Vec::new());
    };
    let marker = dir.join(BUILD5_MIGRATION_MARKER);
    if marker.exists() {
        return Ok(Vec::new());
    }
    if !ini_path.is_file() {
        return Ok(Vec::new());
    }
    let current = load(data_dir)?;
    let mut changes = Values::new();
    let mut notes = Vec::new();
    for &(key, target) in BUILD5_4GB_MIGRATION {
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(target));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {target}"));
            changes.insert(key.into(), target.into());
        }
    }
    if !changes.is_empty() {
        let backup = ini_path.with_file_name("settings.ini.bak-build5");
        if !backup.exists() {
            fs::copy(&ini_path, &backup)?;
        }
        save(data_dir, &changes)?;
    }
    atomic_write(&marker, b"build5-4gb-v1\n")?;
    Ok(notes)
}

/// Build 6 native 1280x800 visual-fix + aggressive GPU/VRAM migration.
/// Runs once on top of Build 5's `.build5-4gb-migrated` install using its own
/// marker and backup (`settings.ini.bak-build6`). Every enum value is verified
/// against `crates/vicecry-game/src/settings.rs`. Controls, audio, language,
/// saves, paths, and `dark_edges` (artifact warning) are never touched.
const BUILD6_VISUAL_PERF_MIGRATION: &[(&str, &str)] = &[
    // Keep strictly native 1280x800 (no upscaling / no frame gen).
    ("upscaler", "off"),
    ("upscaler_mode", "native"),
    ("scaling_mode", "1/1"),
    ("frame_generation", "off"),
    ("frame_rate", "20"),
    ("desired_fps", "30"),
    // Photo 1 fix: restore interior GI, lighting & tone-mapping quality.
    ("global_illumination_quality", "medium"),
    ("lighting_quality", "medium"),
    ("timecycle_quality", "medium"),
    // Keep hardware RT active for interior GI probes while minimizing shadow cost.
    ("bvh_quality", "low"),
    ("rt_directional_shadows", "low"),
    ("rt_local_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("rt_dynamic_shadows", "off"),
    // Photo 2 VRAM & driving-stutter cuts (missed by Build 5).
    ("texture_detail", "1 level down"),
    ("decoration_resolution_shift", "1"),
    ("ped_max_texture_quality", "low"),
    ("ped_prop_max_texture_quality", "low"),
    ("vehicle_max_texture_quality", "low"),
    ("weapon_max_texture_quality", "medium"),
    ("texture_streaming_quality", "low"),
    ("max_tex_upgrades_per_frame", "2"),
    ("draw_scale", "50%"),
    ("small_cull_threshold", "2"),
    ("lod_scale", "0.5"),
    ("grass_lod", "0.25"),
    ("crowd_density", "25%"),
    ("traffic_density", "25%"),
    // Shadows (major GPU 100% relief).
    ("directional_shadow_quality", "low"),
    ("local_shadow_quality", "low"),
    ("shadow_soft_shadows", "low"),
    ("shadow_alpha_shadow_quality", "low"),
    ("shadow_alpha_tinted_shadows", "off"),
    ("shadow_grass_shadows", "low"),
    ("shadow_long_shadows", "off"),
    ("shadow_particle_shadows", "off"),
    ("world_height_shadow_quality", "0"),
    ("directional_screen_space_shadow_quality", "0"),
    // Volumetrics, reflections, screen-space & post-FX.
    ("volumetrics_quality", "low"),
    ("volumetrics_lighting_quality", "low"),
    ("volumetrics_raymarch_resolution_unclamped", "off"),
    ("reflection_quality", "low"),
    ("mirror_quality", "low"),
    ("water_reflection_ssr", "off"),
    ("water_reflection_res_x", "256"),
    ("water_reflection_res_y", "128"),
    ("ssro_sample_count", "1"),
    ("lens_flares_screen_res_div_exponent", "4"),
    ("vrs_enabled", "on"),
    ("map_msaa", "off"),
    ("depth_of_field", "off"),
    ("motion_blur", "off"),
    ("heat_haze", "off"),
    ("vignette", "off"),
    // Geometry / materials / particles / vehicles.
    ("decal_quality", "low"),
    ("deepsurface_quality", "low"),
    ("fur_display_quality", "low"),
    ("hair_gpu_memory_budget", "low"),
    ("hair_simulation_quality", "low"),
    ("pom_quality", "low"),
    ("tessellation", "low"),
    ("tree_tessellation_enabled", "off"),
    ("tree_quality", "low"),
    ("imposter_quality", "low"),
    ("particle_quality", "low"),
    ("subsurface_scatter_quality", "low"),
    ("vehicle_hd_count", "0"),
];

const BUILD6_MIGRATION_MARKER: &str = ".build6-visual-perf-v1";

/// Idempotent one-time Build 6 migration running on top of Build 5's install.
/// Creates `settings.ini.bak-build6` (if absent) before editing, returns every
/// changed key for logging, and writes `.build6-visual-perf-v1`.
pub fn migrate_build6_visual_perf(data_dir: &Path) -> Result<Vec<String>> {
    let ini_path = path(data_dir);
    let Some(dir) = ini_path.parent() else {
        return Ok(Vec::new());
    };
    let marker = dir.join(BUILD6_MIGRATION_MARKER);
    if marker.exists() || !ini_path.is_file() {
        return Ok(Vec::new());
    }
    let current = load(data_dir)?;
    let mut changes = Values::new();
    let mut notes = Vec::new();
    for &(key, target) in BUILD6_VISUAL_PERF_MIGRATION {
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(target));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {target}"));
            changes.insert(key.into(), target.into());
        }
    }
    if !changes.is_empty() {
        let backup = ini_path.with_file_name("settings.ini.bak-build6");
        if !backup.exists() {
            fs::copy(&ini_path, &backup)?;
        }
        save(data_dir, &changes)?;
    }
    atomic_write(&marker, b"build6-visual-perf-v1\n")?;
    Ok(notes)
}

/// Build 7 native 1280x800 4 GB profile: keeps hardware RT ON for clean
/// interiors, fixes manual_mip_bias (-2 -> 0), raises frame_rate cap (20 -> 40)
/// for 30-40 FPS peaks, and sets all aggressive non-upscaling perf/VRAM keys.
/// Controls, audio, language, saves, paths, and dark_edges are untouched.
const BUILD7_NATIVE_4GB_MIGRATION: &[(&str, &str)] = &[
    // Strictly native 1280x800 (no DLSS/FSR/XeSS/upscaling/FG).
    ("upscaler", "off"),
    ("upscaler_mode", "native"),
    ("scaling_mode", "1/1"),
    ("frame_generation", "off"),
    ("frame_rate", "40"),
    ("desired_fps", "40"),
    ("taa", "2"),
    ("manual_mip_bias", "0"),
    // Clean interiors with hardware RT active and lean shadow cost.
    ("global_illumination_quality", "medium"),
    ("lighting_quality", "medium"),
    ("timecycle_quality", "medium"),
    ("bvh_quality", "low"),
    ("rt_directional_shadows", "low"),
    ("rt_local_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("rt_dynamic_shadows", "off"),
    // VRAM & streaming relief (balanced for crisp native visuals).
    ("texture_detail", "1 level down"),
    ("decoration_resolution_shift", "1"),
    ("ped_max_texture_quality", "low"),
    ("ped_prop_max_texture_quality", "low"),
    ("vehicle_max_texture_quality", "low"),
    ("weapon_max_texture_quality", "medium"),
    ("texture_streaming_quality", "low"),
    ("max_tex_upgrades_per_frame", "2"),
    ("draw_scale", "40%"),
    ("small_cull_threshold", "2"),
    ("lod_scale", "0.5"),
    ("grass_lod", "0.25"),
    ("vehicle_lod_bias", "0.5"),
    ("crowd_density", "25%"),
    ("traffic_density", "25%"),
    // Water / alpha / shadows.
    ("alpha_transmission", "low"),
    ("water_quality", "low"),
    ("water_lighting_quality", "low"),
    ("water_simulation_quality", "low"),
    ("water_surface_wave_sim_quality", "low"),
    ("water_tessellation_quality", "low"),
    ("directional_shadow_quality", "low"),
    ("local_shadow_quality", "low"),
    ("shadow_soft_shadows", "low"),
    ("shadow_alpha_shadow_quality", "low"),
    ("shadow_alpha_tinted_shadows", "off"),
    ("shadow_grass_shadows", "low"),
    ("shadow_long_shadows", "off"),
    ("shadow_particle_shadows", "off"),
    ("world_height_shadow_quality", "0"),
    ("directional_screen_space_shadow_quality", "0"),
    // Volumetrics, reflections, screen-space & post-FX.
    ("volumetrics_quality", "low"),
    ("volumetrics_lighting_quality", "low"),
    ("volumetrics_raymarch_resolution_unclamped", "off"),
    ("reflection_quality", "low"),
    ("mirror_quality", "low"),
    ("water_reflection_ssr", "off"),
    ("water_reflection_res_x", "256"),
    ("water_reflection_res_y", "128"),
    ("ssro_sample_count", "1"),
    ("lens_flares_screen_res_div_exponent", "4"),
    ("vrs_enabled", "on"),
    ("map_msaa", "off"),
    ("depth_of_field", "off"),
    ("motion_blur", "off"),
    ("heat_haze", "off"),
    ("vignette", "off"),
    // Geometry / materials / particles / vehicles.
    ("decal_quality", "low"),
    ("deepsurface_quality", "low"),
    ("fur_display_quality", "low"),
    ("hair_gpu_memory_budget", "low"),
    ("hair_simulation_quality", "low"),
    ("pom_quality", "low"),
    ("tessellation", "low"),
    ("tree_tessellation_enabled", "off"),
    ("tree_quality", "low"),
    ("imposter_quality", "low"),
    ("particle_quality", "low"),
    ("subsurface_scatter_quality", "low"),
    ("vehicle_hd_count", "0"),
];

const BUILD7_MIGRATION_MARKER: &str = ".build7-native-4gb-v1";

pub struct MigrationReport {
    pub target_path: std::path::PathBuf,
    pub status: String,
    pub applied: bool,
    pub notes: Vec<String>,
}

/// Idempotent Build 7 migration that ALWAYS reports its exact target path and
/// outcome so silent skips (like Build 5/6) can never go unnoticed.
pub fn migrate_build7_native_4gb(data_dir: &Path) -> Result<MigrationReport> {
    let ini_path = path(data_dir);
    let Some(dir) = ini_path.parent() else {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: no parent directory".into(),
            applied: false,
            notes: Vec::new(),
        });
    };
    let marker = dir.join(BUILD7_MIGRATION_MARKER);
    if marker.exists() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: format!("already migrated (marker {BUILD7_MIGRATION_MARKER} present)"),
            applied: false,
            notes: Vec::new(),
        });
    }
    if !ini_path.is_file() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: settings.ini does not exist yet".into(),
            applied: false,
            notes: Vec::new(),
        });
    }
    let current = load(data_dir)?;
    let mut changes = Values::new();
    let mut notes = Vec::new();
    for &(key, target) in BUILD7_NATIVE_4GB_MIGRATION {
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(target));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {target}"));
            changes.insert(key.into(), target.into());
        }
    }
    if !changes.is_empty() {
        let backup = ini_path.with_file_name("settings.ini.bak-build7");
        if !backup.exists() {
            fs::copy(&ini_path, &backup)?;
        }
        save(data_dir, &changes)?;
    }
    atomic_write(&marker, b"build7-native-4gb-v1\n")?;
    let status = format!("applied ({} changes; backup: settings.ini.bak-build7)", notes.len());
    Ok(MigrationReport {
        target_path: ini_path,
        status,
        applied: true,
        notes,
    })
}

/// Build 8 DLSS Ultra Quality profile for 4 GB cards (RTX 3050 Ti Laptop):
/// keeps every Build 7 VRAM/shadow/GI relief cut while enabling DLSS Ultra Quality
/// (0.77 render scale, mapped to NGX MaxQuality) with RCAS sharpening, FG off
/// (Streamline skipped!), and fast CNN preset E targeting ~20 FPS.
const BUILD8_DLSS_UQ_OVERRIDES: &[(&str, &str)] = &[
    ("upscaler", "dlss"),
    ("upscaler_mode", "ultra quality"),
    ("upscaler_sharpening", "0.4"),
    ("upscaler_sharpener", "rcas"),
    ("frame_generation", "off"),
    ("frame_rate", "40"),
    ("desired_fps", "40"),
    ("taa", "2"),
    ("manual_mip_bias", "0"),
];

const BUILD8_MIGRATION_MARKER: &str = ".build8-dlss-uq-mods-v1";

pub fn migrate_build8_dlss_uq_4gb(data_dir: &Path) -> Result<MigrationReport> {
    let ini_path = path(data_dir);
    let Some(dir) = ini_path.parent() else {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: no parent directory".into(),
            applied: false,
            notes: Vec::new(),
        });
    };
    let marker = dir.join(BUILD8_MIGRATION_MARKER);
    if marker.exists() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: format!("already migrated (marker {BUILD8_MIGRATION_MARKER} present)"),
            applied: false,
            notes: Vec::new(),
        });
    }
    if !ini_path.is_file() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: settings.ini does not exist yet".into(),
            applied: false,
            notes: Vec::new(),
        });
    }
    let current = load(data_dir)?;
    let mut changes = Values::new();
    let mut notes = Vec::new();
    for &(key, target) in BUILD7_NATIVE_4GB_MIGRATION {
        let effective = BUILD8_DLSS_UQ_OVERRIDES
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
            .unwrap_or(target);
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(effective));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {effective}"));
            changes.insert(key.into(), effective.into());
        }
    }
    for &(key, effective) in BUILD8_DLSS_UQ_OVERRIDES {
        if BUILD7_NATIVE_4GB_MIGRATION.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(effective));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {effective}"));
            changes.insert(key.into(), effective.into());
        }
    }
    if !changes.is_empty() {
        let backup = ini_path.with_file_name("settings.ini.bak-build8");
        if !backup.exists() {
            fs::copy(&ini_path, &backup)?;
        }
        save(data_dir, &changes)?;
    }
    atomic_write(&marker, b"build8-dlss-uq-mods-v1
")?;
    let status = format!("applied ({} changes; backup: settings.ini.bak-build8)", notes.len());
    Ok(MigrationReport {
        target_path: ini_path,
        status,
        applied: true,
        notes,
    })
}

/// Build 10 sharp native 1280x800 DLAA + <= 3.5 GB VRAM profile for 4 GB cards:
/// - DLSS Native (DLAA at full 1280x800 internal, zero 608p pixelation)
/// - VRS OFF (eliminates 2x2 coarse pixel blocks) & RCAS sharpening OFF
/// - Medium foreground textures (ped/vehicle/weapon) + lod_scale=0.75 + draw_scale=50%
/// - frame_rate=30 / desired_fps=30 for clean Smooth-16 pacing around 20+ FPS
/// - Retains all Build 7/8/9 shadow/volumetric/water/GI/RT-hardware VRAM cuts.
const BUILD10_NATIVE_DLAA_OVERRIDES: &[(&str, &str)] = &[
    ("upscaler", "dlss"),
    ("upscaler_mode", "native"),
    ("upscaler_sharpening", "off"),
    ("vrs_enabled", "off"),
    ("frame_generation", "off"),
    ("manual_mip_bias", "0"),
    ("taa", "2"),
    ("ped_max_texture_quality", "medium"),
    ("vehicle_max_texture_quality", "medium"),
    ("weapon_max_texture_quality", "medium"),
    ("lod_scale", "0.75"),
    ("draw_scale", "50%"),
    ("frame_rate", "30"),
    ("desired_fps", "30"),
];

const BUILD10_MIGRATION_MARKER: &str = ".build10-35gb-native-dlaa-v1";

pub fn migrate_build10_native_dlaa_4gb(data_dir: &Path) -> Result<MigrationReport> {
    let ini_path = path(data_dir);
    let Some(dir) = ini_path.parent() else {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: no parent directory".into(),
            applied: false,
            notes: Vec::new(),
        });
    };
    let marker = dir.join(BUILD10_MIGRATION_MARKER);
    if marker.exists() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: format!("already migrated (marker {BUILD10_MIGRATION_MARKER} present)"),
            applied: false,
            notes: Vec::new(),
        });
    }
    if !ini_path.is_file() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: settings.ini does not exist yet".into(),
            applied: false,
            notes: Vec::new(),
        });
    }
    let current = load(data_dir)?;
    let mut changes = Values::new();
    let mut notes = Vec::new();
    for &(key, target) in BUILD7_NATIVE_4GB_MIGRATION {
        let effective = BUILD10_NATIVE_DLAA_OVERRIDES
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
            .unwrap_or(target);
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(effective));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {effective}"));
            changes.insert(key.into(), effective.into());
        }
    }
    for &(key, effective) in BUILD10_NATIVE_DLAA_OVERRIDES {
        if BUILD7_NATIVE_4GB_MIGRATION.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(effective));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {effective}"));
            changes.insert(key.into(), effective.into());
        }
    }
    if !changes.is_empty() {
        let backup = ini_path.with_file_name("settings.ini.bak-build10");
        if !backup.exists() {
            fs::copy(&ini_path, &backup)?;
        }
        save(data_dir, &changes)?;
    }
    atomic_write(&marker, b"build10-35gb-native-dlaa-v1\n")?;
    let status = format!("applied ({} changes; backup: settings.ini.bak-build10)", notes.len());
    Ok(MigrationReport {
        target_path: ini_path,
        status,
        applied: true,
        notes,
    })
}

/// Build 11 downtown 20 FPS + live DLSS 5 profile for 4 GB cards:
/// - Keeps sharp Native 1280x800 DLAA (upscaler_mode=native, vrs_enabled=off,
///   upscaler_sharpening=off, medium ped/vehicle/weapon textures, Hardware RT ON)
/// - Cuts dense downtown draw-call & RT-BVH load (draw_scale=40%, lod_scale=0.5,
///   small_cull_threshold=4, vehicle_lod_bias=-0.5, bvh/rt shadows low, crowd/traffic 40%)
/// - Pre-tunes neural_rendering_scale=50% so pressing F12 (or toggling in F10)
///   enables DLSS 5 Neural Rendering live without 100%-scale 4 GB OOM.
const BUILD11_DOWNTOWN_DLSS5_OVERRIDES: &[(&str, &str)] = &[
    ("upscaler", "dlss"),
    ("upscaler_mode", "native"),
    ("upscaler_sharpening", "off"),
    ("vrs_enabled", "off"),
    ("frame_generation", "off"),
    ("manual_mip_bias", "0"),
    ("taa", "2"),
    ("ped_max_texture_quality", "medium"),
    ("vehicle_max_texture_quality", "medium"),
    ("weapon_max_texture_quality", "medium"),
    ("draw_scale", "40%"),
    ("lod_scale", "0.5"),
    ("small_cull_threshold", "4"),
    ("vehicle_lod_bias", "-0.5"),
    ("crowd_density", "40%"),
    ("traffic_density", "40%"),
    ("bvh_quality", "low"),
    ("rt_directional_shadows", "low"),
    ("rt_local_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("neural_rendering_scale", "50%"),
    ("frame_rate", "30"),
    ("desired_fps", "30"),
];

const BUILD11_MIGRATION_MARKER: &str = ".build11-downtown-20fps-dlss5-v1";

pub fn migrate_build11_downtown_20fps_dlss5_4gb(data_dir: &Path) -> Result<MigrationReport> {
    let ini_path = path(data_dir);
    let Some(dir) = ini_path.parent() else {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: no parent directory".into(),
            applied: false,
            notes: Vec::new(),
        });
    };
    let marker = dir.join(BUILD11_MIGRATION_MARKER);
    if marker.exists() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: format!("already migrated (marker {BUILD11_MIGRATION_MARKER} present)"),
            applied: false,
            notes: Vec::new(),
        });
    }
    if !ini_path.is_file() {
        return Ok(MigrationReport {
            target_path: ini_path,
            status: "skipped: settings.ini does not exist yet".into(),
            applied: false,
            notes: Vec::new(),
        });
    }
    let current = load(data_dir)?;
    let mut changes = Values::new();
    let mut notes = Vec::new();
    for &(key, target) in BUILD7_NATIVE_4GB_MIGRATION {
        let effective = BUILD11_DOWNTOWN_DLSS5_OVERRIDES
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
            .unwrap_or(target);
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(effective));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {effective}"));
            changes.insert(key.into(), effective.into());
        }
    }
    for &(key, effective) in BUILD11_DOWNTOWN_DLSS5_OVERRIDES {
        if BUILD7_NATIVE_4GB_MIGRATION.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let prev = current.get(key).map(|s| s.trim());
        let same = prev.is_some_and(|v| v.eq_ignore_ascii_case(effective));
        if !same {
            let old_label = prev.unwrap_or("<unset>");
            notes.push(format!("{key}: {old_label} -> {effective}"));
            changes.insert(key.into(), effective.into());
        }
    }
    if !changes.is_empty() {
        let backup = ini_path.with_file_name("settings.ini.bak-build11");
        if !backup.exists() {
            fs::copy(&ini_path, &backup)?;
        }
        save(data_dir, &changes)?;
    }
    atomic_write(&marker, b"build11-downtown-20fps-dlss5-v1\n")?;
    let status = format!("applied ({} changes; backup: settings.ini.bak-build11)", notes.len());
    Ok(MigrationReport {
        target_path: ini_path,
        status,
        applied: true,
        notes,
    })
}

pub fn save(data_dir: &Path, changes: &Values) -> Result<Values> {
    let path = path(data_dir);
    save_with(&path, changes, |file| file.persist(&path))
}

fn save_with(
    path: &Path,
    changes: &Values,
    persist: impl FnMut(tempfile::NamedTempFile) -> Result<fs::File, tempfile::PersistError>,
) -> Result<Values> {
    let mut before = read_optional(path)?;
    let mut after = rewrite(&before, changes)?;
    if before != after || !path.try_exists()? {
        let mut merges = 0;
        retry_persist(
            stage_write(path, after.as_bytes())?,
            path,
            |staged| loop {
                // F10 writes outside the launcher's lock. Recheck after each
                // sync and sharing violation, including a sync after a merge.
                let latest = read_optional(path)?;
                if latest == before {
                    return Ok(());
                }
                ensure!(merges < 4, "Settings keep changing. Please retry the save.");
                merges += 1;
                before = latest;
                after = rewrite(&before, changes)?;
                *staged = stage_write(path, after.as_bytes())?;
            },
            persist,
            std::thread::sleep,
        )?;
    }
    Ok(parse(&after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build5_4gb_migration_backs_up_once_and_preserves_other_keys() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let ini = path(dir);
        let original = "global_illumination_quality = ultra\n                        upscaler = dlss\n                        upscaler_mode = native\n                        frame_rate = 40\n                        rt_directional_shadows = high\n                        crowd_density = 40%\n                        traffic_density = 25%\n                        master_volume = 80\n                        language = de\n";
        atomic_write(&ini, original.as_bytes()).unwrap();

        let notes = migrate_build5_4gb(dir).unwrap();
        assert!(!notes.is_empty());
        assert!(notes.iter().any(|n| n == "global_illumination_quality: ultra -> low"));
        assert!(notes.iter().any(|n| n == "upscaler: dlss -> off"));
        assert!(notes.iter().any(|n| n == "frame_rate: 40 -> 20"));
        assert!(notes.iter().any(|n| n == "crowd_density: 40% -> 25%"));
        assert!(!notes.iter().any(|n| n.starts_with("traffic_density:")));

        let backup = ini.with_file_name("settings.ini.bak-build5");
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);

        let after = load(dir).unwrap();
        assert_eq!(after["upscaler"], "off");
        assert_eq!(after["scaling_mode"], "1/1");
        assert_eq!(after["frame_rate"], "20");
        assert_eq!(after["desired_fps"], "30");
        assert_eq!(after["rt_directional_shadows"], "low");
        assert_eq!(after["rt_local_shadows"], "low");
        assert_eq!(after["lod_scale"], "0.5");
        assert_eq!(after["grass_lod"], "0.25");
        assert_eq!(after["crowd_density"], "25%");
        assert_eq!(after["traffic_density"], "25%");
        assert_eq!(after["master_volume"], "80");
        assert_eq!(after["language"], "de");

        // Second run is a no-op even if user raises a setting back up.
        save(dir, &Values::from([("frame_rate".into(), "30".into())])).unwrap();
        let second = migrate_build5_4gb(dir).unwrap();
        assert!(second.is_empty());
        assert_eq!(load(dir).unwrap()["frame_rate"], "30");
    }

    #[test]
    fn build6_migration_runs_on_top_of_build5_and_preserves_user_keys() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let ini = path(dir);
        let original = "upscaler = off\nupscaler_mode = native\nscaling_mode = 1/1\nframe_generation = off\nglobal_illumination_quality = low\nlighting_quality = low\ntimecycle_quality = low\ndirectional_shadow_quality = ultra\nvolumetrics_quality = high\nmaster_volume = 75\nlanguage = de\ndark_edges = on\n";
        atomic_write(&ini, original.as_bytes()).unwrap();
        atomic_write(&ini.with_file_name(BUILD5_MIGRATION_MARKER), b"build5-4gb-v1\n").unwrap();

        let notes = migrate_build6_visual_perf(dir).unwrap();
        assert!(!notes.is_empty());
        assert!(notes.iter().any(|n| n == "global_illumination_quality: low -> medium"));
        assert!(notes.iter().any(|n| n == "lighting_quality: low -> medium"));
        assert!(notes.iter().any(|n| n == "timecycle_quality: low -> medium"));
        assert!(notes.iter().any(|n| n == "texture_detail: <unset> -> 1 level down"));
        assert!(notes.iter().any(|n| n == "directional_shadow_quality: ultra -> low"));
        assert!(notes.iter().any(|n| n == "volumetrics_quality: high -> low"));
        assert!(notes.iter().any(|n| n == "vrs_enabled: <unset> -> on"));
        assert!(!notes.iter().any(|n| n.starts_with("dark_edges:")));

        let backup = ini.with_file_name("settings.ini.bak-build6");
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);

        let after = load(dir).unwrap();
        assert_eq!(after["upscaler"], "off");
        assert_eq!(after["scaling_mode"], "1/1");
        assert_eq!(after["global_illumination_quality"], "medium");
        assert_eq!(after["lighting_quality"], "medium");
        assert_eq!(after["timecycle_quality"], "medium");
        assert_eq!(after["texture_detail"], "1 level down");
        assert_eq!(after["weapon_max_texture_quality"], "medium");
        assert_eq!(after["shadow_grass_shadows"], "low");
        assert_eq!(after["max_tex_upgrades_per_frame"], "2");
        assert_eq!(after["dark_edges"], "on");
        assert_eq!(after["master_volume"], "75");
        assert_eq!(after["language"], "de");

        // Second run is a no-op even after user changes a setting.
        save(dir, &Values::from([("texture_detail".into(), "full".into())])).unwrap();
        assert!(migrate_build6_visual_perf(dir).unwrap().is_empty());
        assert_eq!(load(dir).unwrap()["texture_detail"], "full");
    }

    #[test]
    fn build7_migration_reports_path_fixes_mip_bias_and_frame_cap() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let ini = path(dir);
        let original = "upscaler = dlss\nframe_rate = 20\nmanual_mip_bias = -2\nglobal_illumination_quality = ultra\nlighting_quality = ultra\ntimecycle_quality = ultra\nwater_reflection_res_x = 2048\nmaster_volume = 80\nlanguage = de\ndark_edges = on\n";
        atomic_write(&ini, original.as_bytes()).unwrap();
        atomic_write(&ini.with_file_name(BUILD5_MIGRATION_MARKER), b"build5-4gb-v1\n").unwrap();
        atomic_write(&ini.with_file_name(BUILD6_MIGRATION_MARKER), b"build6-visual-perf-v1\n").unwrap();

        let report = migrate_build7_native_4gb(dir).unwrap();
        assert!(report.applied);
        assert_eq!(report.target_path, ini);
        assert!(report.notes.iter().any(|n| n == "upscaler: dlss -> off"));
        assert!(report.notes.iter().any(|n| n == "manual_mip_bias: -2 -> 0"));
        assert!(report.notes.iter().any(|n| n == "frame_rate: 20 -> 40"));
        assert!(report.notes.iter().any(|n| n == "desired_fps: <unset> -> 40"));
        assert!(report.notes.iter().any(|n| n == "global_illumination_quality: ultra -> medium"));
        assert!(report.notes.iter().any(|n| n == "draw_scale: <unset> -> 40%"));
        assert!(!report.notes.iter().any(|n| n.starts_with("dark_edges:")));

        let backup = ini.with_file_name("settings.ini.bak-build7");
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);

        let after = load(dir).unwrap();
        assert_eq!(after["upscaler"], "off");
        assert_eq!(after["manual_mip_bias"], "0");
        assert_eq!(after["frame_rate"], "40");
        assert_eq!(after["desired_fps"], "40");
        assert_eq!(after["global_illumination_quality"], "medium");
        assert_eq!(after["water_reflection_res_x"], "256");
        assert_eq!(after["master_volume"], "80");
        assert_eq!(after["language"], "de");
        assert_eq!(after["dark_edges"], "on");

        // Second run reports already migrated without overwriting user changes.
        save(dir, &Values::from([("frame_rate".into(), "60".into())])).unwrap();
        let second = migrate_build7_native_4gb(dir).unwrap();
        assert!(!second.applied);
        assert!(second.status.contains("already migrated"));
        assert_eq!(load(dir).unwrap()["frame_rate"], "60");
    }

    #[test]
    fn build8_migration_enables_dlss_ultra_quality_with_rcas_and_fg_off() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ini = path(dir);
        fs::create_dir_all(ini.parent().unwrap()).unwrap();
        fs::write(&ini, "[Graphics]\nupscaler=off\nupscaler_mode=native\nframe_generation=2x\nmanual_mip_bias=-2\n").unwrap();

        let report = migrate_build8_dlss_uq_4gb(dir).unwrap();
        assert!(report.applied);
        assert!(report.status.contains("settings.ini.bak-build8"));
        let saved = load(dir).unwrap();
        assert_eq!(saved.get("upscaler").map(String::as_str), Some("dlss"));
        assert_eq!(saved.get("upscaler_mode").map(String::as_str), Some("ultra quality"));
        assert_eq!(saved.get("upscaler_sharpening").map(String::as_str), Some("0.4"));
        assert_eq!(saved.get("upscaler_sharpener").map(String::as_str), Some("rcas"));
        assert_eq!(saved.get("frame_generation").map(String::as_str), Some("off"));
        assert_eq!(saved.get("manual_mip_bias").map(String::as_str), Some("0"));
        assert!(ini.with_file_name("settings.ini.bak-build8").is_file());

        let second = migrate_build8_dlss_uq_4gb(dir).unwrap();
        assert!(!second.applied);
        assert!(second.status.contains("already migrated"));
    }

    #[test]
    fn build10_migration_sets_sharp_native_dlaa_vrs_off_and_30fps_pacing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ini = path(dir);
        fs::create_dir_all(ini.parent().unwrap()).unwrap();
        fs::write(&ini, "[Graphics]\nupscaler=dlss\nupscaler_mode=ultra quality\nupscaler_sharpening=0.4\nvrs_enabled=on\nlod_scale=0.5\ndraw_scale=40%\nframe_rate=40\n").unwrap();

        let report = migrate_build10_native_dlaa_4gb(dir).unwrap();
        assert!(report.applied);
        assert!(report.status.contains("settings.ini.bak-build10"));
        let saved = load(dir).unwrap();
        assert_eq!(saved.get("upscaler").map(String::as_str), Some("dlss"));
        assert_eq!(saved.get("upscaler_mode").map(String::as_str), Some("native"));
        assert_eq!(saved.get("upscaler_sharpening").map(String::as_str), Some("off"));
        assert_eq!(saved.get("vrs_enabled").map(String::as_str), Some("off"));
        assert_eq!(saved.get("ped_max_texture_quality").map(String::as_str), Some("medium"));
        assert_eq!(saved.get("vehicle_max_texture_quality").map(String::as_str), Some("medium"));
        assert_eq!(saved.get("weapon_max_texture_quality").map(String::as_str), Some("medium"));
        assert_eq!(saved.get("lod_scale").map(String::as_str), Some("0.75"));
        assert_eq!(saved.get("draw_scale").map(String::as_str), Some("50%"));
        assert_eq!(saved.get("frame_rate").map(String::as_str), Some("30"));
        assert_eq!(saved.get("desired_fps").map(String::as_str), Some("30"));
        assert!(ini.with_file_name("settings.ini.bak-build10").is_file());

        let second = migrate_build10_native_dlaa_4gb(dir).unwrap();
        assert!(!second.applied);
        assert!(second.status.contains("already migrated"));
    }

    #[test]
    fn reads_and_rewrites_bom_prefixed_first_ini_key() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let original = "\u{feff}\u{feff}frame_rate = 30\n";
        atomic_write(&path(dir), original.as_bytes()).unwrap();
        assert_eq!(load(dir).unwrap()["frame_rate"], "30");
        let values = save(dir, &Values::from([("frame_rate".into(), "40".into())])).unwrap();
        assert_eq!(values["frame_rate"], "40");
        assert_eq!(fs::read_to_string(path(dir)).unwrap(), original.replace("30", "40"));
    }

    #[test]
    fn persist_retries_only_permission_denied_and_keeps_the_staged_file() {
        use std::io::ErrorKind;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        for (kind, failures, retries) in [
            (ErrorKind::PermissionDenied, 20, 20),
            (ErrorKind::PermissionDenied, 21, 20),
            (ErrorKind::InvalidInput, 1, 0),
        ] {
            let (mut checks, mut attempts, mut waits) = (0, 0, 0);
            let result = retry_persist(
                stage_write(&path, b"saved").unwrap(),
                &path,
                |_| {
                    checks += 1;
                    Ok(())
                },
                |file| {
                    attempts += 1;
                    if attempts <= failures {
                        Err(tempfile::PersistError { file, error: kind.into() })
                    } else {
                        file.persist(&path)
                    }
                },
                |delay| {
                    assert_eq!(delay, std::time::Duration::from_millis(25));
                    waits += 1;
                },
            );
            assert_eq!((checks, attempts, waits), (retries + 1, retries + 1, retries));
            if failures == retries {
                result.unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"saved");
            } else {
                assert_eq!(result.unwrap_err().downcast::<std::io::Error>().unwrap().kind(), kind);
            }
        }
    }

    #[test]
    fn concurrent_edit_stops_a_pending_persist_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bindings.ini");
        fs::write(&path, b"original").unwrap();
        let result = retry_persist(
            stage_write(&path, b"staged").unwrap(),
            &path,
            |_| {
                ensure!(fs::read(&path)? == b"original", "bindings-changed");
                Ok(())
            },
            |file| Err(tempfile::PersistError { file, error: std::io::ErrorKind::PermissionDenied.into() }),
            |_| fs::write(&path, b"edited").unwrap(),
        );
        assert_eq!(result.unwrap_err().to_string(), "bindings-changed");
        assert_eq!(fs::read(&path).unwrap(), b"edited");
    }

    #[test]
    fn save_merges_an_f10_edit_during_a_replacement_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(dir.path());
        atomic_write(&path, b"frame_rate = 30\nmotion_blur = on\n").unwrap();
        let changes = Values::from([("frame_rate".into(), "40".into())]);
        let mut attempts = 0;
        let saved = save_with(&path, &changes, |file| {
            attempts += 1;
            if attempts == 1 {
                fs::write(&path, "frame_rate = 30\nmotion_blur = off ; F10\n").unwrap();
                return Err(tempfile::PersistError {
                    file,
                    error: std::io::ErrorKind::PermissionDenied.into(),
                });
            }
            file.persist(&path)
        })
        .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(saved["frame_rate"], "40");
        assert_eq!(saved["motion_blur"], "off");
        assert_eq!(saved, load(dir.path()).unwrap());
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "frame_rate = 40\nmotion_blur = off ; F10\n"
        );
    }

    #[test]
    fn first_person_fov_has_a_distinct_default_and_preserves_camera_mode() {
        let key = "first_person_fov";
        let def = definitions().into_iter().find(|d| d.key == key).unwrap();
        assert_eq!(def.choices, (70..=120).map(|v| v.to_string()).collect::<Vec<_>>());
        let change = |value: &str| Values::from([(key.into(), value.into())]);
        let text = "[picture]\nfirst_person = off\n";
        for value in ["70", "91", "120"] {
            let saved = rewrite(text, &change(value)).unwrap();
            assert_eq!(parse(&saved)[key], value);
            assert_eq!(parse(&saved)["first_person"], "off");
            assert!(!parse(&rewrite(&saved, &change("default")).unwrap()).contains_key(key));
        }
        for invalid in ["69", "121", "90.5", "NaN"] {
            assert!(rewrite(text, &change(invalid)).is_err());
        }
    }

    #[test]
    fn frame_warp_and_neural_scale_round_trip_in_picture_settings() {
        let warp = "frame_warp";
        let scale = "neural_rendering_scale";
        let def = definitions().into_iter().find(|d| d.key == warp).unwrap();
        assert_eq!(def.default_detail, Some("off"));
        assert_eq!(def.choices, ["off", "on"]);
        assert_eq!(parse("neural_rendering_scale = 0.25")[scale], "25%");
        let changes = Values::from([(warp.into(), "on".into()), (scale.into(), "25%".into())]);
        let text = rewrite("", &changes).unwrap();
        assert!(text.starts_with("[picture]"));
        assert_eq!(parse(&text), changes);
        let text = text.replace("frame_warp = on", "frame_warp = on ; local experiment");
        let reset = Values::from([(warp.into(), "off".into()), (scale.into(), DEFAULT.into())]);
        let saved = rewrite(&text, &reset).unwrap();
        assert!(saved.contains("frame_warp = off ; local experiment"));
        assert_eq!(parse(&saved), Values::from([(warp.into(), "off".into())]));
        for (key, invalid) in [(warp, "boost"), (scale, "20%")] {
            assert!(rewrite("", &Values::from([(key.into(), invalid.into())])).is_err());
        }
    }

    #[test]
    fn stick_response_round_trips_in_picture_and_resets_without_losing_comments() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        assert!(load(dir.path()).unwrap().is_empty());
        let original = concat!(
            "; keep this profile\r\n[picture]\r\n",
            "frame_rate = 60 # cap\r\n",
            "[other]\r\ncustom = untouched ; note\r\n",
        );
        atomic_write(&file, original.as_bytes()).unwrap();
        let edits = Values::from([
            ("left_stick_sensitivity".into(), "25%".into()),
            ("left_stick_curve".into(), "quadratic".into()),
            ("right_stick_sensitivity".into(), "175%".into()),
            ("right_stick_curve".into(), "linear".into()),
        ]);
        let mut expected = edits.clone();
        expected.insert("frame_rate".into(), "60".into());
        assert_eq!(save(dir.path(), &edits).unwrap(), expected);
        assert_eq!(load(dir.path()).unwrap(), expected);
        let saved = fs::read_to_string(&file).unwrap();
        let (_, section) = saved.split_once("[picture]\r\n").unwrap();
        let (picture, _) = section.split_once("[other]").unwrap();
        for (key, value) in &edits {
            let entry = format!("{key} = {value}");
            assert!(picture.lines().any(|line| line == entry), "{entry}");
        }

        let reset = edits
            .keys()
            .map(|key| (key.clone(), DEFAULT.into()))
            .collect();
        assert_eq!(save(dir.path(), &reset).unwrap(), parse(original));
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn stick_defaults_and_invalid_values_do_not_create_overrides() {
        let defs = definitions();
        for (key, default, invalid) in [
            ("left_stick_sensitivity", "100%", "30%"),
            ("left_stick_curve", "linear", "cubic"),
            ("right_stick_sensitivity", "100%", "201%"),
            ("right_stick_curve", "linear", "2"),
        ] {
            let def = defs.iter().find(|d| d.key == key).unwrap();
            assert_eq!(def.default_detail, Some(default), "{key}");
            assert!(!def.advanced && !def.launch_only, "{key}");
            let change = |value: &str| Values::from([(key.into(), value.into())]);
            let saved = rewrite("", &change(default)).unwrap();
            assert_eq!(parse(&saved), change(default));
            for value in [DEFAULT, invalid] {
                let text = format!("[picture]\n{key} = {value}\n");
                assert!(parse(&text).is_empty(), "{key} = {value}");
            }
            assert!(rewrite(&saved, &change(invalid)).is_err(), "{key}");
        }
    }

    #[test]
    fn upscaler_auto_is_unpinned_and_performance_remains_explicit() {
        let key = "upscaler_mode";
        assert!(definitions().iter().find(|d| d.key == key).unwrap().default_detail.is_none());
        let text = "upscaler = off\nupscaler_mode = performance\nupscaler_mode = Auto\n";
        assert!(!parse(text).contains_key(key));
        let explicit = rewrite(text, &Values::from([(key.into(), "performance".into())])).unwrap();
        assert_eq!(parse(&explicit)[key], "performance");
        let reset = rewrite(&explicit, &Values::from([(key.into(), DEFAULT.into())])).unwrap();
        assert!(!reset.contains(key));
        assert_eq!(parse(&reset)["upscaler"], "off");
    }

    #[test]
    fn upscaler_mode_native_loads_by_text_and_number() {
        for line in ["upscaler_mode = native\r\n", "upscaler_mode = 1.0\r\n"] {
            let temp = tempfile::tempdir().unwrap();
            let text = format!("[picture]\r\n{line}");
            atomic_write(&path(temp.path()), text.as_bytes()).unwrap();
            assert_eq!(load(temp.path()).unwrap()["upscaler_mode"], "native", "{line}");
        }
    }

    #[test]
    fn round_trip_preserves_comments_sections_and_f10_edits() {
        let temp = tempfile::tempdir().unwrap();
        let original = concat!(
            "\u{feff}; header\r\n[picture]\r\n",
            "frame_rate = 40 ; cap\r\n",
            "frame_rate = 60 # active\r\n",
            "resolution = 1280x720 ; launch only\r\n",
            "taa = default ; existing note\r\n",
            "upscaler_mode = 0.5\r\n",
            "newer_key = setting\r\n",
            "[untested]\r\n",
            "water_quality = high\r\n",
        );
        atomic_write(&path(temp.path()), original.as_bytes()).unwrap();
        assert_eq!(load(temp.path()).unwrap()["upscaler_mode"], "performance");
        let edits = Values::from([
            ("frame_rate".into(), "30".into()),
            ("motion_blur".into(), "off".into()),
            ("vehicle_hd_count".into(), "4".into()),
        ]);
        let loaded = save(temp.path(), &edits).unwrap();
        let updated = fs::read_to_string(path(temp.path())).unwrap();
        assert!(updated.starts_with("\u{feff}; header\r\n[picture]"));
        for comment in ["; cap", "# active", "; launch only", "; existing note"] {
            assert!(updated.contains(comment));
        }
        assert!(updated.contains("newer_key = setting"));
        assert_eq!(loaded["water_quality"], "high");
        assert_eq!(loaded["frame_rate"], "30");
        assert_eq!(loaded, load(temp.path()).unwrap());
        assert!(!updated.contains("resolution ="));
        assert!(!updated.contains(" = default"));
        assert_eq!(rewrite(&updated, &edits).unwrap(), updated);
    }

    #[test]
    fn removing_a_default_override_does_not_reactivate_a_duplicate() {
        let text = "taa = 1\ntaa = default\n";
        let cleaned = rewrite(text, &Values::new()).unwrap();
        assert!(parse(&cleaned).is_empty());
    }

    #[test]
    fn screen_effect_toggles_round_trip_through_settings_ini() {
        let temp = tempfile::tempdir().unwrap();
        let edits = Values::from([
            ("depth_of_field".into(), "off".into()),
            ("vignette".into(), "off".into()),
            ("aim_vignette".into(), "off".into()),
            ("dark_edges".into(), "off".into()),
            ("heat_haze".into(), "off".into()),
        ]);
        let loaded = save(temp.path(), &edits).unwrap();
        for key in ["depth_of_field", "vignette", "aim_vignette", "dark_edges", "heat_haze"] {
            assert_eq!(loaded.get(key).map(String::as_str), Some("off"), "{key}");
        }
        assert!(rewrite("", &Values::from([("resolution".into(), "1920x1080".into())])).is_err());
    }
}
