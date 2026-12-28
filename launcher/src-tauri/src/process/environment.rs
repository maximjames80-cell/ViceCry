use super::*;

pub(super) const RAW_MOUSE_THREAD: &str = "VICECRY_MOUSE_RAW_THREAD";

/// The ray tracing mode every launch passes as `VICECRY_RT`, whatever the stored
/// `launch.rt` says (the config loader normalizes it to this too). PC Setup
/// reads it to describe the mode the game actually runs with.
pub(crate) const LAUNCH_RT: &str = "hardware";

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
    "VICECRY_DLSS_INT8_FG",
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
    "VICECRY_RAIN_FIX",
    "VICECRY_DS_TRIGGERS",
    "VICECRY_DS_HAPTICS",
    "VICECRY_DS_TRIGGER_STRENGTH",
    "VICECRY_DS_LIGHTBAR",
    "VICECRY_MIP_BIAS",
    "VICECRY_KEPT_MIPS_MB",
    "VICECRY_DSTORAGE_CACHE_GB",
    "VICECRY_ANISO_CAP",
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

/// True when `settings.ini` disables frame generation (unset, empty, "off", or "0").
fn frame_generation_off(settings: &Values) -> bool {
    settings
        .get("frame_generation")
        .map(|v| v.trim())
        .is_none_or(|v| v.is_empty() || v.eq_ignore_ascii_case("off") || v == "0")
}

/// True when `settings.ini` explicitly disables both upscaling and frame
/// generation, allowing Streamline and `dlssg_sm86.dll` to stay unloaded.
fn pure_native_off(settings: &Values) -> bool {
    let upscaler_off = settings
        .get("upscaler")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("off"));
    upscaler_off && frame_generation_off(settings)
}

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
    prepare_command_for_gpu(config, root, kind, warp, || Some("ampere".into()))
}

#[cfg(all(windows, test))]
pub(super) fn prepare_command_for_gpu(
    config: &Config,
    root: &Path,
    kind: Kind,
    warp: Option<&std::ffi::OsStr>,
    nvidia_arch: fn() -> Option<String>,
) -> Result<Command> {
    build_for_adapter(
        &LaunchContext,
        config,
        root,
        kind,
        true,
        LaunchAdapter {
            warp,
            display: None,
            nvidia_arch,
        },
    )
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
        None,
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
    display: Option<(u32, u32)>,
) -> Result<Command> {
    build_for_adapter(
        ctx,
        config,
        root,
        kind,
        write,
        LaunchAdapter {
            warp,
            display,
            nvidia_arch: || {
                let hw = crate::hardware::detect();
                (hw.vendor_id == Some(0x10de)).then_some(hw.arch)
            },
        },
    )
}

struct LaunchAdapter<'a> {
    warp: Option<&'a std::ffi::OsStr>,
    display: Option<(u32, u32)>,
    nvidia_arch: fn() -> Option<String>,
}

fn build_for_adapter(
    ctx: &LaunchContext,
    config: &Config,
    root: &Path,
    kind: Kind,
    write: bool,
    adapter: LaunchAdapter<'_>,
) -> Result<Command> {
    let LaunchAdapter {
        warp,
        display,
        nvidia_arch,
    } = adapter;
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
            "Missing shader-replace folder. Extract the complete Linux archive or fix Settings → Advanced → Overrides → Shader replacements folder."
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
                .context("Checking the key bindings file (Settings → Launcher → Folders → Key bindings file)")?;
        if saved_bindings {
            config::validate_path("bindings", &paths.bindings)
                .context("Key bindings file (Settings → Launcher → Folders → Key bindings file)")?;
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
    let streamline_dir = ctx
        .inherited("VICECRY_STREAMLINE_DIR")
        .or_else(|| streamline_dir.as_deref().map(Path::as_os_str));
    if let Some(dir) = streamline_dir {
        child.env("VICECRY_STREAMLINE_DIR", dir);
    }
    let saved_settings = if paths.data_dir.is_absolute() {
        settings::load(&paths.data_dir).unwrap_or_default()
    } else {
        Values::new()
    };
    let choice = FrameGenChoice::resolve(|key| ctx.inherited(key), &saved_settings);
    if kind == Kind::Play
        && let Some(rate) = choice.xess
    {
        child.env("VICECRY_XESS_FG", rate.to_string());
    }
    let small_budget = launch.card_budget.is_some_and(|mb| mb <= 4096)
        || crate::hardware::detect()
            .vram_bytes
            .is_some_and(|bytes| bytes > 0 && bytes <= 9 * (1 << 30) / 2);
    // Build 9: on <= 4.5 GiB cards with frame_generation=off, skip Streamline FG
    // plugins (MFG Unlocker & DLSS INT8 proxy) so direct NGX DLSS Ultra Quality
    // runs without Streamline's ~250-350 MiB VRAM + swapchain proxy overhead.
    let skip_fg_plugins_4gb = small_budget && frame_generation_off(&saved_settings);
    let runtime = dlss_fg_runtime(launch, streamline_dir.is_some(), choice, nvidia_arch);
    let mfg = if skip_fg_plugins_4gb {
        None
    } else {
        match resolve_mfg_unlocker(root, &paths.game_dir, launch, runtime) {
            Ok(path) => path,
            // A stale optional DLL path must not block offline preparation, or
            // Play when DLSS frame generation is only kept ready for F10.
            Err(error) if kind == Kind::Play && choice.starts_dlss() => return Err(error),
            Err(_) => None,
        }
    };
    if let Some(ref path) = mfg {
        child.env("VICECRY_MFG_UNLOCKER", path);
        if write && kind == Kind::Play {
            mark_mfg_menu_seen(root);
        }
    } else if runtime == DlssFg::Int8 && !pure_native_off(&saved_settings) && !skip_fg_plugins_4gb {
        child.env("VICECRY_DLSS_INT8_FG", "1");
    }
    // With Auto and Ultrawide the game fills the display at its own size and
    // applies uw-options.ini. A requested size would replace both.
    let output = if launch.resolution != DEFAULT {
        Some(launch.resolution.as_str())
    } else if crate::hardware::ultrawide_display(launch.ultrawide, display).is_some() {
        None
    } else {
        let size = crate::hardware::default_resolution(&launch.console, display);
        (size != crate::hardware::default_resolution(&launch.console, None)).then_some(size)
    };
    if let Some(output) = output {
        let resolution = SETTINGS.iter().find(|def| def.key == "resolution").unwrap();
        child.env(resolution.env.unwrap(), output);
    }
    // The INT8 proxy and Unlocker both hook NGX. Never load them together,
    // including when the user selected INT8 upscaling with Ada 3x/4x.
    // Also skip on <= 4.5 GiB cards when frame_generation=off so Streamline stays off.
    if launch.dlss_int8 != "off"
        && mfg.is_none()
        && !pure_native_off(&saved_settings)
        && !skip_fg_plugins_4gb
    {
        let dir = resolve_runtime_dir(root, &paths.game_dir, "dlss-int8", "dlssg_sm86.dll")
            .unwrap_or_else(|| root.join("dlss-int8"));
        child
            .env("VICECRY_DLSS_INT8", &launch.dlss_int8)
            .env("VICECRY_DLSS_INT8_DIR", dir);
    }
    // Build 8/9: keep frame_generation=off explicit on <= 4.5 GiB cards when FG is off.
    if skip_fg_plugins_4gb {
        if ctx.inherited("VICECRY_FRAME_GENERATION").is_none() {
            child.env("VICECRY_FRAME_GENERATION", "off");
        }
    }
    // Build 8: use fast CNN DLSS preset E on <= 4.5 GiB GPUs unless user chose another preset.
    if small_budget
        && launch.dlss_preset == DEFAULT
        && ctx.inherited("VICECRY_DLSS_PRESET").is_none()
        && std::env::var_os("VICECRY_DLSS_PRESET").is_none()
    {
        child.env("VICECRY_DLSS_PRESET", "E");
    }
    // Keep Kind::Play and Kind::Shaders in sync so the warm manifest matches.
    // Build 6: re-enable VICECRY_RT=hardware on <= 4.5 GiB GPUs because
    // VICECRY_RT=off binds an empty TLAS — interior screen-probe GI rays
    // (ScreenProbes_TraceRays_BVH) then miss every wall/ceiling/floor and
    // return bright blue-white sky radiance + stippled wall noise. RT memory
    // is tightly capped below via VICECRY_RT_POSITIONS_MB=128 + compaction.
    let effective_rt = match ctx.inherited("VICECRY_RT").and_then(|v| v.to_str()) {
        Some(v) if v.trim().eq_ignore_ascii_case("hardware") => "hardware",
        Some(v) if v.trim().eq_ignore_ascii_case("off") => "off",
        _ if launch.rt == "off" => "off",
        _ => LAUNCH_RT,
    };
    child
        .env("VICECRY_RT", effective_rt)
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
    // `VICECRY_SDL` (`0` keeps SDL3.dll unloaded, for triage of a pad crash) is
    // set by hand and never set or cleared here, as with `VICECRY_SDL_PATH`:
    // managing it would clear it before every launch.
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

    if launch.subrender_workers == 0 {
        child.env_remove("VICECRY_SUBRENDER_WORKERS");
    } else {
        child.env("VICECRY_SUBRENDER_WORKERS", launch.subrender_workers.to_string());
    }
    child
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
    if kind == Kind::Play && launch.rain_fix {
        child.env("VICECRY_RAIN_FIX", "1");
    } else {
        child.env_remove("VICECRY_RAIN_FIX");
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

    if kind == Kind::Shaders {
        return Ok(child);
    }
    // ViceCry 4 GB ultra-low VRAM & FPS package: hand-set env vars always win.
    if small_budget {
        // Build 10: 8x anisotropy cap (zero VRAM cost, razor-sharp angled
        // surfaces) + automatic soft negative mip bias when upscaling.
        if std::env::var_os("VICECRY_ANISO_CAP").is_none() {
            child.env("VICECRY_ANISO_CAP", "8");
        }
        if launch.mip_bias.is_none()
            && ctx.inherited("VICECRY_MIP_BIAS").is_none()
            && std::env::var_os("VICECRY_MIP_BIAS").is_none()
        {
            child.env("VICECRY_MIP_BIAS", "auto-soft");
        }
        // Shrink D3D12MA texture heap blocks (16 MiB), card buffer heaps
        // (32 MiB), indirect cap (4 MiB), and RT positions pool (96 MiB;
        // Build 9 p50=55, max=98) to target <= 3.5 GB VRAM while keeping
        // hardware RT ON for clean interiors.
        for (key, val) in [
            ("VICECRY_TEX_BLOCK_MB", "16"),
            ("VICECRY_CARD_HEAP_MB", "32"),
            ("VICECRY_GEOMETRY_CHUNK_MB", "1"),
            ("VICECRY_IDLE_INDIRECT_CAP_MB", "4"),
            ("VICECRY_POOL_PACK", "1"),
            ("VICECRY_COPY_SLAB_BUDGET", "1"),
            ("VICECRY_RT_POSITIONS_MB", "96"),
            ("VICECRY_RT_FAST_TRACE", "0"),
            ("VICECRY_RT_COMPACT_PREBUILT", "1"),
            ("VICECRY_RT_COMPACT_SEGREGATE", "1"),
            ("VICECRY_RT_TRANSIENT_POOL", "1"),
            ("VICECRY_RT_COMPACT_MOST", "256"),
        ] {
            if std::env::var_os(key).is_none() {
                child.env(key, val);
            }
        }
        if launch.kept_mips_mb.is_none() && std::env::var_os("VICECRY_KEPT_MIPS_MB").is_none() {
            child.env("VICECRY_KEPT_MIPS_MB", "8");
        }
        // The host-RAM floor keeps Windows out of the pagefile during
        // crowded scenes: new optional host copies wait when free system
        // RAM dips under it. A hand-set value wins (not a managed key).
        // Build 7: explicitly disable DRED on <= 4.5 GiB systems unless the
        // user passed VICECRY_D3D12_DRED by hand in the environment.
        if ctx.inherited("VICECRY_D3D12_DRED").is_none() {
            child.env("VICECRY_D3D12_DRED", "0");
        }
        if std::env::var_os("VICECRY_HOST_RAM_FLOOR_MB").is_none() {
            child.env("VICECRY_HOST_RAM_FLOOR_MB", "768");
        }
        // The Smooth-16 audio package: time-critical XMA decoder threads in
        // the Pro Audio role, with 120 ms of decoded PCM ahead per voice, so
        // sounds and dialogues ride out the frame-cost spikes of crowded
        // scenes without clicks or dropped blocks. Hand-set values win.
        if std::env::var_os("VICECRY_AUDIO_PRIORITY").is_none() {
            child.env("VICECRY_AUDIO_PRIORITY", "1");
        }
        if std::env::var_os("VICECRY_AUDIO_BUFFER_MS").is_none() {
            child.env("VICECRY_AUDIO_BUFFER_MS", "120");
        }
        // The Smooth-16 crowd governor: when a crowded scene still outruns
        // the 16 FPS pace, ambient crowd and traffic density yield in steps
        // until the pace holds, and return when headroom does. A hand-set
        // 0 turns it off; the core also runs it without this hint.
        if std::env::var_os("VICECRY_ADAPTIVE_CROWD").is_none() {
            child.env("VICECRY_ADAPTIVE_CROWD", "1");
        }
        // Stability-package pacing and churn switches (all safe and
        // quality-neutral; hand-set values win). VICECRY_RECORD_PRIORITY
        // stays opt-in because boosting title recording threads can contend
        // with deferred list replay and submit workers on CPU-bound systems.
        for key in [
            "VICECRY_ADAPTIVE_MIP_LIMITS",
            "VICECRY_UPLOAD_TAILS",
            "VICECRY_STRIPED_SWEEP",
            "VICECRY_TEXTURE_AT_CACHE",
        ] {
            if std::env::var_os(key).is_none() {
                child.env(key, "1");
            }
        }
    }
    ctx.play(&mut child, config);
    child.args(["--console", &launch.console]);
    for (flag, value) in [
        ("--stream-budget", launch.stream_budget),
        ("--card-budget", launch.card_budget),
    ] {
        if let Some(value) = value {
            child.arg(flag).arg(value.to_string());
        }
    }
    child.arg("--");
    if launch.skip_intro {
        child.arg("-skipToIIS");
    }
    Ok(child)
}

#[cfg(all(windows, test))]
mod sdl_switch_tests {
    use super::*;

    /// `VICECRY_SDL=0` rules SDL out of a pad crash from the user's own
    /// environment: no input mode sets or removes it, and the launcher does
    /// not clear it as one of its own.
    #[test]
    fn vicecry_sdl_triage_switch_passes_through_every_input_mode() {
        const KEY: &str = "VICECRY_SDL";
        assert!(!is_managed_vicecry_env(KEY), "{KEY} must reach the game when set by hand");
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("launcher");
        let game = temp.path().join("game");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join(GAME_EXE), b"exe").unwrap();
        let mut config = Config {
            paths: config::Paths {
                game_dir: game,
                vicecry_exe: root.join("vicecry.exe"),
                data_dir: temp.path().join("data"),
                cache_dir: temp.path().join("cache"),
                ..Default::default()
            },
            ..Default::default()
        };
        for mode in [PlayStationInput::Auto, PlayStationInput::Native, PlayStationInput::Sdl] {
            config.launch.ds_input = mode;
            for kind in [Kind::Play, Kind::Shaders] {
                let child = prepare_command(&config, &root, kind).unwrap();
                assert!(
                    !child.get_envs().any(|(key, _)| key.eq_ignore_ascii_case(KEY)),
                    "{KEY} named by the launch in {mode:?} for {kind:?}"
                );
            }
        }
    }
}
