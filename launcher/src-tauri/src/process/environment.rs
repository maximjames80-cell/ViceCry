use super::*;

pub(super) const RAW_MOUSE_THREAD: &str = "VICECRY_MOUSE_RAW_THREAD";

// A manual uninstall can leave the backup and INI beside the restored
// loader. Only read contents when the two nonempty files are the same size.
pub(super) fn different_loaders(game_dir: &Path) -> std::io::Result<bool> {
    let original = game_dir.join("amd_fidelityfx_loader_xbox_original.dll");
    let active = game_dir.join("amd_fidelityfx_loader_xbox.dll");
    let (a, b) = (original.metadata()?, active.metadata()?);
    if !a.is_file() || !b.is_file() || a.len() == 0 || b.len() == 0 {
        return Ok(false);
    }
    if a.len() != b.len() {
        return Ok(true);
    }
    let (mut original, mut active) = (File::open(original)?, File::open(active)?);
    let (mut left, mut right) = ([0; 8192], [0; 8192]);
    let mut remaining = a.len();
    while remaining > 0 {
        let n = remaining.min(left.len() as u64) as usize;
        original.read_exact(&mut left[..n])?;
        active.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(true);
        }
        remaining -= n as u64;
    }
    Ok(false)
}

/// TrueKeys needs WM_INPUT on the game window (#250). Its INI can survive an
/// uninstall, and the original loader may have been renamed before the replacement
/// was installed. Require all three files before changing the Play child.
pub(super) fn apply_truekeys_compat(
    child: &mut Command,
    kind: Kind,
    game_dir: &Path,
    user_value: Option<&std::ffi::OsStr>,
) -> bool {
    if kind != Kind::Play || user_value.is_some() || game_dir.as_os_str().is_empty() {
        return false;
    }
    if !game_dir.join("truekeys.ini").is_file() || !different_loaders(game_dir).unwrap_or(false) {
        return false;
    }
    child.env(RAW_MOUSE_THREAD, "0");
    true
}

pub(super) fn overlay_theme_env(theme: &config::Theme) -> String {
    let mut parts = Vec::with_capacity(1 + theme.colors.len());
    parts.push(theme.preset.clone());
    for (key, value) in &theme.colors {
        parts.push(format!("{key}={value}"));
    }
    parts.join(";")
}

/// The `VICECRY_*` variables `prepare_command` sets (or leaves unset on purpose) from the
/// launcher's settings. The settings page's own launch keys (`SETTINGS` entries with an `env`,
/// such as `VICECRY_RESOLUTION`) are managed too, through [`is_managed_vicecry_env`].
#[cfg(windows)]
pub(super) const MANAGED_VICECRY_ENV_KEYS: &[&str] = &[
    "VICECRY_LOG",
    "VICECRY_GAME_DIR",
    "VICECRY_CACHE_DIR",
    "VICECRY_SHADER_REPLACE",
    "VICECRY_DATA_DIR",
    "VICECRY_DLSS_PATH",
    "VICECRY_FSR_PATH",
    "VICECRY_XESS_PATH",
    "VICECRY_STREAMLINE_DIR",
    "VICECRY_MNK_BINDINGS",
    "VICECRY_OVERLAY_THEME",
    "VICECRY_XESS_FG",
    "VICECRY_MFG_UNLOCKER",
    "VICECRY_DLSS_PRESET",
    "VICECRY_DLSS_INT8",
    "VICECRY_DLSS_INT8_DIR",
    "VICECRY_OWNED",
    "VICECRY_RT",
    "VICECRY_SUBRENDER_WORKERS",
    "VICECRY_LAZY_PIPELINES",
    "VICECRY_PERF_OVERLAY",
    "VICECRY_HIDE_PIPELINE_BANNER",
    "VICECRY_GAME_LANGUAGE",
    "VICECRY_ULTRAWIDE",
    "VICECRY_MODS_DIR",
    "VICECRY_NO_TEARING",
    "VICECRY_VSYNC",
    "VICECRY_ASYNC_COMPUTE",
    "VICECRY_WEATHER_FIX",
    "VICECRY_DS_TRIGGERS",
    "VICECRY_DS_HAPTICS",
    "VICECRY_DS_TRIGGER_STRENGTH",
    "VICECRY_DS_LIGHTBAR",
    "VICECRY_MIP_BIAS",
    "VICECRY_KEPT_MIPS_MB",
    "VICECRY_DSTORAGE_CACHE_GB",
];

/// A `VICECRY_*` variable (its name in upper case) the launcher owns: cleared before each launch
/// so a value from an earlier run or the launcher's own environment cannot leak into this one.
/// Any other `VICECRY_*` variable is a user's diagnostic or tuning override and passes through.
#[cfg(windows)]
pub(crate) fn is_managed_vicecry_env(upper_name: &str) -> bool {
    MANAGED_VICECRY_ENV_KEYS.contains(&upper_name)
        || SETTINGS
            .iter()
            .filter_map(|def| def.env)
            .any(|key| key.eq_ignore_ascii_case(upper_name))
}

pub(super) const NATIVE_MODS_OVERRIDE: &str = "VICECRY_NO_MODS";

#[cfg(all(windows, test))]
pub(super) fn prepare_command(config: &Config, root: &Path, kind: Kind) -> Result<Command> {
    prepare_command_for_adapter(config, root, kind, std::env::var_os("VICECRY_WARP").as_deref())
}
#[cfg(all(windows, test))]
pub(super) fn prepare_command_for_adapter(
    config: &Config,
    root: &Path,
    kind: Kind,
    warp: Option<&std::ffi::OsStr>,
) -> Result<Command> {
    build(&LaunchContext, config, root, kind, warp, true)
}

#[cfg(target_os = "linux")]
pub(crate) fn dry_check(mut config: Config) -> Result<String> {
    config.validate()?;
    let ctx = LaunchContext::new(&mut config, Kind::Play)?;
    configure_for_vendor(&mut config, Kind::Play, crate::hardware::detect().vendor_id)?;
    let root = config.paths.vicecry_exe.parent().unwrap();
    let child = build(
        &ctx,
        &config,
        root,
        Kind::Play,
        ctx.inherited("VICECRY_WARP"),
        false,
    )?;
    ctx.preflight(&child, true)
}

pub(super) fn build(
    ctx: &LaunchContext,
    config: &Config,
    root: &Path,
    kind: Kind,
    warp: Option<&std::ffi::OsStr>,
    write: bool,
) -> Result<Command> {
    let paths = &config.paths;
    config::validate_runner_target(&paths.vicecry_exe)?;
    if let Some(reason) = crate::cpu::incompatibility(&paths.vicecry_exe) {
        anyhow::bail!(reason);
    }
    let mut child = ctx.child(config, root, kind);
    child
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    child.env("VICECRY_LOG", "info").env("NO_COLOR", "1");
    if kind == Kind::Profile {
        return Ok(child);
    }

    #[cfg(windows)]
    config::validate_path("gameDir", &paths.game_dir)?;
    config::validate_path("cacheDir", &paths.cache_dir)?;
    config::validate_path("shaderReplace", &paths.shader_replace)?;

    // Both run and prepare-shaders open this subdirectory. A valid cache
    // root can still contain a file or an inaccessible folder named shaders.
    let shaders = config::writable_dir(&paths.cache_dir.join("shaders"))?;
    if write {
        fs::create_dir_all(&shaders).with_context(|| {
            format!("Creating the shader cache directory: {}", shaders.display())
        })?;
    }
    child
        .env("VICECRY_GAME_DIR", &paths.game_dir)
        .env("VICECRY_CACHE_DIR", &paths.cache_dir);
    let shader_replace = crate::pcsetup::resolve_shader_replace_dir(config, root);
    let Some(dir) = shader_replace else {
        #[cfg(target_os = "linux")]
        anyhow::bail!(
            "Missing shader-replace folder. Extract the complete Linux archive or fix Shader Replacements in Settings."
        );
        #[cfg(windows)]
        anyhow::bail!(
            "Missing 'shader-replace' folder next to vicecry.exe ({}). Extract the full vicecry-win64.zip archive (including the shader-replace folder) into one folder, not just the .exe files.",
            root.join("shader-replace").display()
        );
    };
    child.env("VICECRY_SHADER_REPLACE", dir);
    let launch = &config.launch;
    if kind == Kind::Shaders {
        // Match the screen effects selected during play without requiring a writable profile.
        if paths.data_dir.is_absolute() {
            child.env("VICECRY_DATA_DIR", &paths.data_dir);
        }
        // shader_cache::pipeline_host bypasses the offline hardware host for WARP.
        // Keep software validation independent of gameplay's plugin settings.
        if (!crate::platform::WRAPPED && launch.prepare_mode != "balanced")
            || warp.is_some_and(|v| v == "1")
        {
            return Ok(child);
        }
    } else {
        // A moved game folder can leave a stale, automatically saved path (#311).
        // Only a missing file should fall back. Keep reporting invalid or inaccessible paths.
        let saved_bindings = !paths.bindings.as_os_str().is_empty()
            && paths
                .bindings
                .try_exists()
                .context("Checking the key bindings file (Settings -> Keybinds)")?;
        if saved_bindings {
            config::validate_path("bindings", &paths.bindings)
                .context("Key bindings file (Settings -> Keybinds)")?;
        }
        let data = config::data_dir(&paths.data_dir)?;
        child.env("VICECRY_DATA_DIR", data);
        let bindings_file = if saved_bindings {
            Some(paths.bindings.clone())
        } else if ctx.inherited("VICECRY_MNK_BINDINGS").is_some() {
            None
        } else if !write {
            Some(crate::bindings::resolve_path(
                Path::new(""),
                &paths.game_dir,
                &paths.data_dir,
                root,
            ))
        } else {
            // A stale saved path falls back just like an unset one (#311).
            crate::bindings::write_resolved(
                Path::new(""),
                &paths.game_dir,
                &paths.data_dir,
                root,
                None,
                |file| {
                    if !file.is_file()
                        && let Err(err) = crate::bindings::create_defaults(file)
                    {
                        // A simultaneous editor save may have created it first.
                        if !file.is_file() {
                            return Err(err);
                        }
                    }
                    Ok(file.to_owned())
                },
            )
            .ok()
        };
        if let Some(bindings) = bindings_file {
            child.env("VICECRY_MNK_BINDINGS", bindings);
        }
        child.env("VICECRY_OVERLAY_THEME", overlay_theme_env(&config.theme));
    }

    // Balanced looks up Play's warm manifest before checking previously drawn shaders.
    // It hashes these environment values, including explicit defaults like VICECRY_RT.
    // The offline host skips presentation plugins and the title's mod loader.
    let dlss_dir = resolve_runtime_dir(root, &paths.game_dir, "dlss", "nvngx_dlss.dll")
        .unwrap_or_else(|| root.join("dlss"));
    let fsr_dir = resolve_runtime_dir(
        root,
        &paths.game_dir,
        "fsr",
        "amd_fidelityfx_loader_dx12.dll",
    )
    .unwrap_or_else(|| root.join("fsr"));
    let xess_dir = resolve_runtime_dir(root, &paths.game_dir, "xess", "libxess.dll")
        .or_else(|| resolve_runtime_dir(root, &paths.game_dir, "xess", "libxess_fg.dll"))
        .unwrap_or_else(|| root.join("xess"));
    let streamline_dir =
        resolve_runtime_dir(root, &paths.game_dir, "streamline", "sl.interposer.dll");
    child
        .env(
            "VICECRY_DLSS_PATH",
            ctx.inherited("VICECRY_DLSS_PATH")
                .unwrap_or(dlss_dir.as_os_str()),
        )
        .env(
            "VICECRY_FSR_PATH",
            ctx.inherited("VICECRY_FSR_PATH")
                .unwrap_or(fsr_dir.as_os_str()),
        )
        .env(
            "VICECRY_XESS_PATH",
            ctx.inherited("VICECRY_XESS_PATH")
                .unwrap_or(xess_dir.as_os_str()),
        );
    if let Some(ref dir) = streamline_dir {
        child.env(
            "VICECRY_STREAMLINE_DIR",
            ctx.inherited("VICECRY_STREAMLINE_DIR")
                .unwrap_or(dir.as_os_str()),
        );
    }
    let saved_settings = if paths.data_dir.is_absolute() {
        settings::load(&paths.data_dir).unwrap_or_default()
    } else {
        Values::new()
    };
    let xess_fg_mult = if saved_settings.get("frame_generator").map(String::as_str) == Some("xess")
    {
        match ctx
            .inherited("VICECRY_FRAME_GENERATION")
            .and_then(|s| s.to_str())
            .or_else(|| saved_settings.get("frame_generation").map(String::as_str))
        {
            Some("2x") => Some("2"),
            Some("3x") => Some("3"),
            Some("4x") => Some("4"),
            _ => None,
        }
    } else {
        None
    };
    if let Some(mult) = xess_fg_mult {
        if kind == Kind::Play {
            child.env("VICECRY_XESS_FG", mult);
        }
    } else {
        match resolve_mfg_unlocker(root, &paths.game_dir, launch, streamline_dir.is_some()) {
            Ok(Some(mfg)) => {
                child.env("VICECRY_MFG_UNLOCKER", mfg);
                if write && kind == Kind::Play {
                    mark_mfg_menu_seen(root);
                }
            }
            // A stale optional DLL path must not block offline preparation.
            Err(error) if kind == Kind::Play => return Err(error),
            _ => {}
        }
    }
    if launch.resolution != DEFAULT {
        let resolution = SETTINGS.iter().find(|def| def.key == "resolution").unwrap();
        child.env(resolution.env.unwrap(), &launch.resolution);
    }
    if launch.dlss_int8 != "off" {
        let dir = resolve_runtime_dir(root, &paths.game_dir, "dlss-int8", "dlssg_sm86.dll")
            .unwrap_or_else(|| root.join("dlss-int8"));
        child
            .env("VICECRY_DLSS_INT8", &launch.dlss_int8)
            .env("VICECRY_DLSS_INT8_DIR", dir);
    }
    child
        .env("VICECRY_RT", "hardware")
        .env("VICECRY_ULTRAWIDE", if launch.ultrawide { "1" } else { "0" });
    // Optional mods never block shader preparation or Play. A missing
    // custom folder is reported in Mods and can be cleared there.
    if kind == Kind::Play || !crate::platform::WRAPPED {
        if launch.disable_native_mods {
            child.env(NATIVE_MODS_OVERRIDE, "1");
        } else if let Ok(Some(dir)) = crate::mods::extra_dir(config) {
            child.env("VICECRY_MODS_DIR", dir);
        }
    }
    if let Some(bias) = launch.mip_bias {
        child.env("VICECRY_MIP_BIAS", bias.to_string());
    }
    // GPU crash diagnostics: the engine's device-removed data (DRED) switch,
    // set only when on. Not managed: a `VICECRY_D3D12_DRED` a user set by hand
    // is a diagnostic override and still reaches the game with this off.
    if launch.gpu_crash_diagnostics {
        child.env("VICECRY_D3D12_DRED", "1");
    }
    // Auto inherits both overrides, including a disabled HID reader. Native
    // wins over SDL in the runtime, so reset that preference when requesting
    // SDL. Auto mode still allows HID fallback if SDL cannot open the pad.
    match launch.ds_input {
        PlayStationInput::Auto => {}
        PlayStationInput::Native => {
            child
                .env("VICECRY_DUALSENSE", "native")
                .env("VICECRY_DS_SDL", "0");
        }
        PlayStationInput::Sdl => {
            child.env("VICECRY_DUALSENSE", "auto").env("VICECRY_DS_SDL", "1");
        }
    }
    if !crate::platform::WRAPPED && kind == Kind::Shaders {
        return Ok(child);
    }

    if launch.dlss_preset != DEFAULT {
        child.env("VICECRY_DLSS_PRESET", &launch.dlss_preset);
    }
    let owned = [
        (launch.ultimate_edition, "9PN4LLBR8RCH"),
        (launch.vice_city_pack, "9PLVSSH8849X"),
    ]
    .into_iter()
    .filter_map(|(owned, id)| owned.then_some(id))
    .collect::<Vec<_>>();
    if !owned.is_empty() {
        child.env("VICECRY_OWNED", owned.join(","));
    }

    child
        .env(
            "VICECRY_SUBRENDER_WORKERS",
            launch.subrender_workers.to_string(),
        )
        .env(
            "VICECRY_LAZY_PIPELINES",
            if launch.lazy_pipelines { "1" } else { "0" },
        )
        .env(
            "VICECRY_PERF_OVERLAY",
            if launch.perf_overlay { "1" } else { "0" },
        );
    if launch.hide_pipeline_banner {
        child.env("VICECRY_HIDE_PIPELINE_BANNER", "1");
    }
    if !launch.game_language.is_empty() && launch.game_language != "auto" {
        child.env("VICECRY_GAME_LANGUAGE", &launch.game_language);
    }
    if !launch.allow_tearing {
        child.env("VICECRY_NO_TEARING", "1");
    }
    if launch.vsync {
        child.env("VICECRY_VSYNC", "1");
    }
    if !launch.async_compute {
        child.env("VICECRY_ASYNC_COMPUTE", "0");
    }
    if launch.weather_fix {
        child.env("VICECRY_WEATHER_FIX", "1");
    }
    // DualSense: left unset when on, so they turn on only while a PlayStation
    // pad is connected (`1` would force the PS5 rumble curve on Xbox pads too).
    if !launch.ds_triggers {
        child.env("VICECRY_DS_TRIGGERS", "0");
    }
    if !launch.ds_haptics {
        child.env("VICECRY_DS_HAPTICS", "0");
    }
    if matches!(
        launch.ds_trigger_strength.as_str(),
        "strong" | "medium" | "weak" | "off"
    ) {
        child.env("VICECRY_DS_TRIGGER_STRENGTH", &launch.ds_trigger_strength);
    }
    if launch.ds_lightbar != "dynamic" && !launch.ds_lightbar.is_empty() {
        child.env("VICECRY_DS_LIGHTBAR", &launch.ds_lightbar);
    }
    if let Some(mb) = launch.kept_mips_mb {
        child.env("VICECRY_KEPT_MIPS_MB", mb.to_string());
    }
    if let Some(cap) = launch.dstorage_cache_gb {
        child.env("VICECRY_DSTORAGE_CACHE_GB", cap.to_string());
    }

    // Small-card mode (ViceCry Boost sets a 3 GB budget on ~4 GB cards).
    // Upstream 0.7.x leaves these opt-in; on a 4 GB card they trade nothing:
    // adaptive texture job limits and matched storage priority smooth frame
    // pacing, upload-tail reuse and striped sweeps cut per-frame overhead,
    // pipeline preloads and early-depth recovery remove in-game hitches, and
    // none of them lowers rendered quality. Set before the shader-preparation
    // return so translations and gameplay always agree (one cache rebuild).
    if launch.card_budget.is_some_and(|mb| mb > 0 && mb <= 4096) {
        child
            .env("VICECRY_ADAPTIVE_MIP_LIMITS", "1")
            .env("VICECRY_UPLOAD_TAILS", "1")
            .env("VICECRY_STRIPED_SWEEP", "1")
            .env("VICECRY_WARM_SIBLINGS", "1")
            .env("VICECRY_CUT_PSO_PRELOAD", "1")
            .env("VICECRY_DSTORAGE_PRIORITY", "match")
            .env("VICECRY_RECORD_PRIORITY", "1")
            .env("VICECRY_TEXTURE_AT_CACHE", "1")
            .env("VICECRY_EARLY_DEPTH_RECOVER", "1")
            .env("VICECRY_HOST_RAM_FLOOR_MB", "512");
        // Texture shimmer and flicker at the budget's smaller internal scene:
        // the mip chain sampled at the display's rate shimmers (the engine
        // defaults VICECRY_MIP_BIAS to auto-soft for a budgeted run), and the
        // title's own anisotropic sample counts no longer cover the deeper
        // minification chain. An 8x minimum on the samplers that already pay
        // for anisotropic filtering calms the shimmer; point, bilinear and
        // comparison samplers are untouched. A value the player set by hand
        // wins: not a managed key, and only set when none is inherited.
        if ctx.inherited("VICECRY_ANISO").is_none() {
            child.env("VICECRY_ANISO", "8");
        }
    }

    if kind == Kind::Shaders {
        return Ok(child);
    }
    ctx.play(&mut child, config);
    child.args(["--console", &launch.console]);
    // The VRAM Budget (Settings -> Quality & World): a `--card-budget` the
    // engine's run command names (`VICTORY_VRAM_BUDGET_MB` inside it), or no
    // flag and the card's own memory when the slider says Auto.
    if let Some(value) = launch.card_budget {
        child.arg("--card-budget").arg(value.to_string());
    }
    child.arg("--");
    if launch.skip_intro {
        child.arg("-skipToIIS");
    }
    Ok(child)
}
