# VICECRY on Linux (experimental)

The Linux desktop launcher runs natively with Python and Tk. It starts the Windows runtime with [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) and Proton, or with a configured Wine prefix. The scripts launch the command-line runtime directly. They do not require WebView2 or the Windows installer. Direct3D 12 runs through [vkd3d-proton](https://github.com/HansKristian-Work/vkd3d-proton). Skip the Windows Agility SDK download on Linux.

You need an x86-64-v3 CPU with AVX2, a current 64-bit Vulkan driver, a supported GPU and your own game files. Check `vulkaninfo --summary` for the hardware GPU before troubleshooting VICECRY. A software renderer is unsuitable. The community reported gameplay on NVIDIA with GE-Proton 11-17 in [#204](https://github.com/maximjames80-cell/ViceCry/pull/204). That report covers an earlier build. Other drivers, GPUs and releases need testing.

## Optional native launcher preview

The normal entry, `vicecry-launcher`, still opens Tk. In candidate archives, run `./vicecry-launcher-native` from the extracted directory to try the shared desktop app. It requires a graphical session, WebKitGTK 4.1 and GTK 3 (Ubuntu packages `libwebkit2gtk-4.1-0` and `libgtk-3-0`), desktop fonts and `xdg-utils` or a working desktop portal. Keep Bash, coreutils, grep, curl, cabextract and your chosen runner installed. Use the terminal commands below if the window cannot open. Install updates manually into a new folder. Do not copy prefixes, caches or settings into the install directory.

## Desktop quick start

1. Install Python 3.10 or newer with Tk, Bash, coreutils, curl, cabextract, [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) and a recent [GE-Proton](https://github.com/GloriousEggroll/proton-ge-custom) or Proton Experimental. On Ubuntu, the Tk package is `python3-tk`. Wayland desktops need a working XWayland session for X11 builds of Tk. See below for plain Wine.
2. Download `vicecry-linux-x86_64.tar.gz` and `SHA256SUMS.txt` from the same release. Check the archive against its SHA-256 entry. Extract in a new, writable directory on a Linux filesystem apart from your game files.

```bash
sha256sum vicecry-linux-x86_64.tar.gz
# Compare with the published checksum before extracting.
tar -xzf vicecry-linux-x86_64.tar.gz
cd vicecry
./vicecry-launcher
```

3. Choose your **Game folder**. Select the folder containing the executable, or its parent if the game is in a `game/` subdirectory. Start with **Proton**, **Series S** and frame generation **Off**. Automatic discovery prefers the newest GE-Proton 11-16 or later, then Proton Experimental, then older GE releases. To override it, select the folder containing `proton` on **Setup**.
4. Choose **Check setup**. If you need the shader compiler, review the Microsoft Windows SDK license and choose **Setup → Install shader compiler**. The launcher asks before downloading anything from Microsoft and verifies the cabinet and DLL before installation. Run **Check setup** again. This checks files and paths only.
5. Choose **Prepare shaders** before your first session. **Full** checks all available pipelines up front. **Balanced** checks compute and previously used graphics pipelines. **Fast** only translates shaders. Check **Log** for skips or failures. The first run can take a while as umu initializes the prefix and downloads its Steam runtime.
6. Choose **Play**. Close the game normally before exiting the launcher. A successful setup check or shader pass cannot guarantee gameplay stability. If something goes wrong, use **Log → Save log** to export the last 1,500 lines. Review personal paths before sharing.

The launcher saves choices in `$XDG_CONFIG_HOME/vicecry/launcher.json` (usually `~/.config/vicecry/launcher.json`). **Inherit** preserves environment variables and in-game settings. Explicit graphics overrides pin the corresponding F10 settings until you switch back to **Inherit**. Use separate prefix directories for each runner. Blank paths use the defaults below. An exported `WINEPREFIX` applies only to the runner selected by `VICECRY_RUNNER` in the shell (Proton by default).

**Compatibility** remains experimental. For example, [#1107](https://github.com/maximjames80-cell/ViceCry/issues/1107) reported gameplay on a Radeon RX 6700 XT with GE-Proton 11-17 on v0.7.0, along with facial animation problems and a later crash. The Linux launcher does not include the Windows launcher's updater, mod manager or optional runtime downloads. To update, extract the new package separately, retain your prefix, saves and cache, then repeat the checks.

## Terminal quick start with Proton

1. Use the extracted Linux package above or download `vicecry-win64.zip` and `SHA256SUMS.txt` from the same release. Compare `sha256sum vicecry-win64.zip` with the ZIP entry. Extract into a new, writable folder on a Linux filesystem, separate from the game. Open a terminal there.
2. Install Bash, coreutils, curl, cabextract and umu-launcher through your distribution or trusted upstream packages. Install a recent [GE-Proton](https://github.com/GloriousEggroll/proton-ge-custom) or Proton Experimental. The scripts look in common Steam locations. To pick a specific install, set `PROTONPATH` to its directory, for example `export PROTONPATH="$HOME/.local/share/Steam/steamapps/common/Proton - Experimental"`.
3. Review the Microsoft Windows SDK license for your use. To download its x64 shader compiler from Microsoft, run the first command below. It verifies the SHA-256 of both the cabinet and DLL, then places `d3dcompiler_47.dll` beside `vicecry.exe`. It leaves existing files and links alone. Skip this step if the same verified compiler is already installed in your prefix.
4. Run the checks and substitute your game path below. The folder can contain `game_scarlett_master.exe` directly or in a `game/` subfolder. An explicit executable path also works.

```bash
bash linux/setup.sh --install-compiler
bash linux/setup.sh --check
bash linux/run.sh --config
bash linux/run.sh --dry-run "/path/to/title" -- --console series-s
bash linux/run.sh --prepare full "/path/to/title"
VICECRY_FRAME_GENERATION=off bash linux/run.sh "/path/to/title" -- --console series-s
```

**Only the last command starts gameplay.** Substitute `balanced` or `fast` for `full` to change preparation mode. Preparation uses the same prefix and cache as gameplay. `setup.sh --check` checks local files and tools. `run.sh --print-env "/path/to/title"` previews the command. Both avoid starting a runner or creating state. `--config` starts the runtime to show paths. The first Proton invocation may initialize the prefix and let umu provision its Steam runtime. `--dry-run` loads the supplied image and binds imports without passing `--execute`. Use only trusted files and mods. Neither check confirms rendering.

## Existing Wine installation

Use a dedicated, initialized 64-bit prefix with the standard `Z:` mapping to `/`. Configure x64 **vkd3d-proton** (`d3d12.dll`, `d3d12core.dll`) and **[DXVK](https://github.com/doitsujin/dxvk)** (`dxgi.dll`) in the prefix's `drive_c/windows/system32`, or put the three trusted x64 DLLs next to `vicecry.exe`. Wine's built-ins alone are insufficient. Do not mix the same prefix between plain Wine and Proton.

```bash
export VICECRY_RUNNER=wine
export WINEPREFIX="$HOME/.local/share/vicecry/wine"
# If needed, select an executable with export WINE=/absolute/path/to/wine
```

Then use the same setup and run commands above. The wrapper requests native D3D12 and DXGI for Wine and the native shader compiler for either runner. No prefix DLLs are overwritten by the wrapper.

## Graphics and optional libraries

Neither portable archive includes the optional GPU runtimes. Auto uses DLSS where available, then FSR, then the game's own upscaler. For FSR, use a trusted matching pair of Windows x64 files named `amd_fidelityfx_loader_dx12.dll` and `amd_fidelityfx_upscaler_dx12.dll`. Point to their folder before starting the wrapper.

```bash
export VICECRY_FSR_PATH="$HOME/.local/share/vicecry/fsr"
bash linux/run.sh --print-env "/path/to/title"
```

The preview shows the translated path. Check the runtime log for the actual upscaler. The wrapper also converts absolute Linux paths in `VICECRY_DLSS_PATH`, `VICECRY_STREAMLINE_DIR`, `VICECRY_XESS_PATH`, `VICECRY_SDL_PATH`, `VICECRY_MODS_DIR` and `VICECRY_MNK_BINDINGS`. The last names a file. The others name directories. Windows paths in these variables pass through unchanged.

The graphics driver must expose Shader Model 6.6 and enhanced barriers through vkd3d-proton. Steam Deck and other integrated GPUs are unverified. For a game on removable storage, use its full path under `/run/media/` and confirm the drive is mounted before launching.

## Paths, options and troubleshooting

- Saves default to `$XDG_DATA_HOME/vicecry/data` (usually `~/.local/share/vicecry/data`). The default prefix is a sibling named `proton` or `wine`. Cache defaults to `$XDG_CACHE_HOME/vicecry` (usually `~/.cache/vicecry`). Keep saves, prefix and cache separate and outside the source tree. Back up saves before changing builds or runners.
- Set `VICECRY_LINUX_DATA`, `VICECRY_LINUX_CACHE` and `WINEPREFIX` to absolute Linux directories to override these defaults. The wrapper also accepts absolute Linux paths in `VICECRY_DATA_DIR` and `VICECRY_CACHE_DIR`. It converts paths to Windows syntax before launching. Avoid colons and backslashes in Linux filenames.
- Set `VICECRY_GAME_EXE` to reuse a game path. Put runtime options after `--`. For example, `VICECRY_FRAME_RATE=60 bash linux/run.sh "$VICECRY_GAME_EXE" -- --console series-s`. For runner output, append `>>"$HOME/vicecry.log" 2>&1`.
- Some Proton versions lose VICECRY’s terminal output. Under Proton, `run.sh` prints the path to a separate VICECRY log (normally `~/.cache/vicecry/last-run.log`). Copy it before the next run, including `--config` or shader preparation. Set `VICECRY_LOG_FILE=` to disable it. Wine leaves file logging off by default.
- To choose a log on Proton or Wine, set `VICECRY_LOG_FILE` to an absolute file path in an existing writable directory outside the checkout. Each launch overwrites that file. The wrapper skips Linux paths pointing to symlinks or special files. If the file cannot be opened, logging continues on stderr. Review paths before sharing.
- For missing imports, check the complete archive and the chosen runner's x64 libraries. For shader errors, check the matching `shader-replace/` folder and verified compiler. Use a fresh folder if an existing DLL conflicts. An SDK cabinet warning about extra bytes at the end can occur during extraction. Both hashes must pass.
- If the log says `Load4` is missing on `RWByteAddressBuffer` while compiling `copies of positions`, check which shader compiler Wine loaded. Run `bash linux/setup.sh --check` from the extracted archive. If the compiler is missing, use `bash linux/setup.sh --install-compiler`, then launch through `linux/run.sh`. It requests the native compiler for that launch only. The expected x64 DLL SHA-256 is `3e56c1a0867aa04cbca948b3664fcac5d51275865cd044a45a3fd6ce636ee914`. With hardware ray tracing enabled and supported, look for `host ray tracing: on` in the startup log. See [the Proton report in #3](https://github.com/maximjames80-cell/ViceCry/issues/3).
- For a vkd3d-proton shader translation failure, try the experimental `VICECRY_LOOP_SHAPE=1` on a build that includes [#745](https://github.com/maximjames80-cell/ViceCry/pull/745). This changes shader translation and may rebuild caches. Unset it to restore the default. Include the runner, GPU, driver and terminal output when reporting a problem.

## Build from a source checkout

The source-only `linux/build.sh` cross-compiles the Windows CLI. It requires rustup, [cargo-xwin](https://github.com/rust-cross/cargo-xwin), LLVM (`clang-cl`, `llvm-lib`, `lld-link`) and the Linux [DirectX Shader Compiler](https://github.com/microsoft/DirectXShaderCompiler/releases) on PATH. Set `DXC` to the compiler executable if needed. On Ubuntu 22.04, DXC v1.8.2505.1 works with the system glibc. Review cargo-xwin's Microsoft license terms before building. It may download SDK and CRT files on first use.

```bash
bash linux/build.sh --check-deps
bash linux/build.sh
```

The dependency check reports the required Rust toolchain and target if missing. The executable goes to `target/x86_64-pc-windows-msvc/release/vicecry.exe`. Keep the same `CARGO_TARGET_DIR` if you override the Cargo output path. The build always puts compiled shaders in `target/shader-replace/`. Run the same setup and launch commands from the checkout root. Run `bash linux/tests/launcher.sh` for offline wrapper tests.

Run `python3 -B linux/launcher.py` from the source root for the desktop UI. Test it with `xvfb-run -a python3 -B -m unittest discover -s linux/tests`.

### Building the candidate

Use a clean checkout of the release commit on x86-64 Ubuntu 22.04 with the pinned Rust toolchain, Node 24, pnpm 11.21.0 and the native dependencies listed in `.github/workflows/linux.yml`. Run `bash linux/build-native.sh`. It builds the shared frontend and the native release executable, and prints the build ID, path and SHA-256. To match an existing Windows build, set `VICECRY_BUILD_ID` to that build’s ID before running the script.

Transfer the binary and independently recorded digest from a trusted build to the Windows release host. Never source release binaries from untrusted pull request artifacts. Run `scripts/build-release.ps1 -WithLinux -LinuxLauncher <file> -LinuxLauncherSha256 <digest> -BuildId <id>` on the same clean commit. With `-SkipBuild` the executable IDs must still match. The packager checks ELF architecture, embedded commit and version, build identity and SHA-256 before publishing the archive locally. The Windows ZIP and installer contain no candidate. For an existing portable build, `python3 -B linux/package.py /path/to/vicecry-win64 /path/to/vicecry-linux-x86_64.tar.gz` still produces a Tk-only archive.

Thanks to [HadesX23](https://github.com/maximjames80-cell/ViceCry/pull/1103) for the GE-Proton selection improvements and [XiRIseven](https://github.com/maximjames80-cell/ViceCry/pull/204) for the Proton launch flow, compiler source, Opus cross-build fixes and NVIDIA testing, [LarpCity](https://github.com/larpcity/larp) for the original Linux scripts, portastorta for independent build testing and theolindqvistcode for the Wine GPU and shader investigations ([#745](https://github.com/maximjames80-cell/ViceCry/pull/745), [#746](https://github.com/maximjames80-cell/ViceCry/pull/746)).
