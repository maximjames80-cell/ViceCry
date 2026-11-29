<div align="center">

# ViceCry

**Native x86-64 Xbox Series X|S Compatibility Layer for Windows — the 4 GB VRAM Edition**

*Developed by **vortexalbania** & **VortexAI***

[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078d4?style=for-the-badge)](https://github.com/vortexalbania/ViceCry)
[![GPU](https://img.shields.io/badge/Targets-4%20GB%20VRAM%20cards-16a34a?style=for-the-badge)](#the-4-gb-vram-edition)
[![License](https://img.shields.io/badge/License-GPL--3.0--or--later-orange?style=for-the-badge)](LICENSE)

</div>

---

**ViceCry** runs a supported Xbox Series X|S title's **own x86-64 executable natively on Windows** — no CPU emulation. It maps the title image into the host process, translates Xbox D3D12.X calls to PC DirectX 12, recompiles RDNA2 (GFX10) shaders to PC DXIL on the fly, and layers NVIDIA DLSS Super Resolution, DLSS / FSR 3 Frame Generation, native 1:1 mouse/keyboard and DualSense support, an in-game **F1 settings menu** and a live **F3 telemetry panel** on top.

ViceCry is a fork of **VIctory-MA** (by [MahanYTT](https://github.com/MahanYTT)), which forked **VIctory-NVIDIA** ([trustno1-coder](https://github.com/trustno1-coder)), built on **foxhound** ([readmet3xt-lab](https://github.com/readmet3xt-lab)) and **VIctory** ([Marvisak](https://github.com/Marvisak)). ViceCry's focus is **low-VRAM hardware**: the whole memory layer is re-tuned for cards with **4 GB of video memory or less**, where the upstream defaults (measured on 8-24 GB cards) fill the card to the point of device removals and `E_OUTOFMEMORY` pipeline blacklists. See [The 4 GB VRAM edition](#the-4-gb-vram-edition).

> **The build command** (Windows 10/11, PowerShell, repository root — see [Building From Source](#building-from-source)):
>
> ```powershell
> cargo build --release --locked -p vicecry
> ```
>
> → the fully functional executable is **`target\release\vicecry.exe`**. On a machine that has never built ViceCry, run the one-time setup first (`copy victory.example.toml victory.toml`, `.\Get-NVIDIA-DLSS.cmd` on NVIDIA cards, `.\Get-D3D12.cmd` on Windows 10).

> **Asset & Legal Policy:** This repository and its releases contain **no game files, executables, shaders, or assets**, and no proprietary NVIDIA or AMD SDK binaries. You must supply your own legally obtained dump of the supported Xbox Series build (`v1.0.2.1`). This project is not affiliated with or endorsed by the title's developer/publisher, Microsoft, NVIDIA, or AMD. See [docs/asset-policy.md](docs/asset-policy.md).

---

## Table of Contents

- [The 4 GB VRAM edition](#the-4-gb-vram-edition)
- [Quick Start](#quick-start)
- [In-Game Controls & Menus](#in-game-controls--menus)
- [Building From Source](#building-from-source)
- [Documentation](#documentation)
- [Compatibility Notes](#compatibility-notes)
- [Credits & License](#credits--license)

---

## The 4 GB VRAM edition

Upstream's card-memory decisions were measured on 8-24 GB cards. On a 4 GB card the old texture line (90 % of the budget) left nothing for the desktop compositor, the driver's hidden pools, and the allocations that have no room test — the run ends in a device removal or an out-of-memory pipeline failure. ViceCry adds an automatic **low-VRAM profile** (`crates/victory-gpu/src/smallcard.rs`):

| What | Big cards (upstream) | 4 GB card (ViceCry profile) |
| --- | --- | --- |
| Texture queue line (`resource::line_for`) | 90 % of budget | **82-87.5 %** (budget − 512 MiB, floor 82 %) |
| Frame-gen reserve, FG live (`resource::fg_line_for`) | 1,792 MiB | **768 MiB** (line capped at 80 %) |
| Frame-gen reserve, FG off | 1,280 MiB | **384 MiB** (capped at 88 %) |
| Whole-card limit with FG (`resource::whole_card_budget`) | 92 % of budget | **86 %** |
| Face-upload headroom | 256 MiB | **128 MiB** |
| Render-target reserve (`VICTORY_CARD_ROOM_FOR_TARGETS_MB`) | 2.5-3 GiB, 20 s settle | **768 MiB, 8 s settle** (the laptop RTX 3050 session's sizes) |
| Idle sweep interval (`VICTORY_SWEEP_EVERY_MS`) | 15 s | **5 s** (idle card memory released sooner) |
| Slot eviction under pressure (`VICTORY_SLOT_EVICT`) | off | **on**: past 75 % of the budget, idle texture copies give their VRAM back and their content waits in the PC's memory until a draw needs them (cap 384 MB a sweep; the card, the PC's memory and the disk take turns) |
| DLSS default scene scale (`VICTORY_DLSS_MODE`) | quality | **ultra performance** (the smallest 640x360 scene — smaller render targets, less GPU work per frame) |

How it works:

- **Detection is automatic.** At startup ViceCry asks DXGI for the memory of the card it would run on (the one the monitor is on, else the largest). **4 GB or less → the profile is on.** `VICTORY_VRAM_BUDGET_MB` counts too, so a big card capped to 3 GB is treated as small.
- **Every default keeps its switch.** The profile only picks defaults; an explicit `VICTORY_*` value decides as before. `VICTORY_SMALL_CARD=1` forces the profile on any card, `VICTORY_SMALL_CARD=0` turns it off, unset is auto. The F1 menu shows it as **LOW VRAM PROFILE**.
- **A run on a small card says so**, in the console (`low vram ...`) and in the on-screen start notice.
- **The exe itself starts a small card the safe way.** On 4 GB or less the launcher defaults are the low-VRAM ones: the **Series S** console profile, **DLSS ULTRA PERFORMANCE** (the smallest 640x360 scene, where DLSS runs — the strongest frame-rate lever there is), frame generation off, a 60 fps cap, and 84 % of the budget for the texture queue. No launcher script, no environment to set: `vicecry.exe` beside `game_scarlett_master.exe`, double-clicked, does all of this. Every one keeps its switch (F1 menu, command line, `--set`); F1 → SERIES S PICTURE → 540/720 raises the scene when the frame rate allows, and `VICTORY_SMALL_CARD=0` turns the profile off.

### Recommended settings on a 4 GB card

1. **Series S console profile** (the launcher default on a 4 GB card; `--series-s`, or CONSOLE → SERIES S in F1): the title renders its Series S scene (1280x720) instead of the Series X's 2560x1440, and with DLSS ULTRA PERFORMANCE (also a small-card default) the scene DLSS upscales from is 640x360 — smaller still. This is the single biggest saver — the scene's render targets are memory the layer cannot sweep away, and every pixel is GPU work.
2. **DLSS ULTRA PERFORMANCE** with DLSS installed (`vicecry get-dlss`), or leave DLSS off on non-NVIDIA cards. When the frame rate allows it, F1 → SERIES S PICTURE → 540 (PERFORMANCE) or 720 (QUALITY) buys sharpness back.
3. **Frame generation off.** FG makes its own swap-chain buffers (hundreds of MiB); on 4 GB the low-VRAM reserve caps what the texture queue may use instead, but the sum is still tight.
4. **Ray tracing off** (it is off by default; `F1 → RAY TRACING` stays slow and unstable on this renderer base).
5. If a laptop splits memory, set `VICTORY_VRAM_BUDGET_MB=3072` so the layer plans around what the card really has.

### The scene after the intro is black, or under 1 fps

Two causes are documented, told apart in the log ([docs/windows-memory.md](docs/windows-memory.md)):

1. **Host pipelines still being made** (a start whose preload has not finished): the log reports hundreds of draws a frame *dropped for want of one*, picture black with subtitles; the geometry draws a few minutes in, when the pending count reaches 0. The preload of the first start has the pipelines made **before the game runs**, and it now runs on every start until it has finished once — a preload stopped early is taken up where it stopped, so the game never plays on a half-made cache.
2. **The texture queue without room**: pipeline count 0, but the texture queue waits for card memory and geometry draws untextured or black. The low-VRAM profile already keeps the render-target reserve small on a 4 GB card (768 MB with the 8 s settle).

### Freezes during play

A freeze that lasts seconds and lets go again is the PC running out of memory to give, not the card: while it runs the game commits about 48 GB, and when Windows runs low it cuts the game's working set at once (measured 15 GB → 2 GB) and the game then reads its memory back from the page file at a fraction of speed for a minute or more. What the start does about it:

- **A working-set minimum by default**: on a PC with at least 12 GB of RAM the start keeps a quarter of it (at most 8 GB, `VICTORY_KEEP_RAM_GB`) locked in RAM for the game, so Windows pages other programs out before it pages the game. `--set VICTORY_KEEP_RAM_GB=0` turns it off, `setx VICTORY_KEEP_RAM_GB 16` raises it for every start.
- **The memory warning now covers the managed page file**: where Windows manages the page file's size (its maximum is then unknown) a PC under 40 GB of RAM is told to set an explicit page-file size — a page file that cannot grow fast or large enough is exactly the freeze above.
- **The preload finishes before the game plays** (see the black-screen section above): freezes in the first minutes of a fresh install are pipelines being made while you play; the preload takes them away, and resumes after any stop until it has finished once.
- **Slot eviction keeps the card out of the driver's shared-memory paging** (the 4 GB profile's newest default): when the card passes 75 % of its budget, the layer lets idle texture copies go itself — hundreds of MB a sweep, in sweeps every 5 s — so the card never lands at 97 % and leaves the paging to the driver, which is what stalls whole seconds at once (`VICTORY_SLOT_EVICT=0` turns it off, `VICTORY_SLOT_EVICT_PERCENT`/`_LOW_PERCENT`/`_MB` re-tune it). The log's `slot eviction since the last line` says what moved.

And the honest part: after all of this, a 4 GB card still renders the world scene itself slowly — measured about **2.3 frames a second** on a laptop RTX 3050 at the old default scene (5,060 draws, 272 ms of GPU work a frame). The 640x360 default scene is the strongest lever left; the preload removes the black wait and the disk stalls; neither raises what the card itself can draw. **F3** shows where a frame's time goes.

---

## Quick Start

### Requirements
- **OS**: Windows 10 (1909+ with Agility SDK) or Windows 11 (x64)
- **CPU**: x86-64 with AVX2
- **RAM**: 16 GB minimum for a small card (32 GB on big cards — see [docs/windows-memory.md](docs/windows-memory.md))
- **GPU**: DirectX 12 **Shader Model 6.6** + mesh shaders (`D3D12_OPTIONS7`) — NVIDIA RTX 20 series or newer for DLSS; the **4 GB profile** targets cards like GTX 1650/1660 laptops, RTX 3050 4 GB, RX 6500 XT (no DLSS: the title's own upscaling runs)
- **Storage**: SSD + your own dump of the supported Xbox Series build (`v1.0.2.1`, containing `game_scarlett_master.exe`)

### Run with prebuilt `vicecry.exe` (no build required)
1. Download `vicecry.exe` from the releases.
2. Place `vicecry.exe` beside `game_scarlett_master.exe` in your game dump folder.
3. Double-click `vicecry.exe` (if Windows SmartScreen warns on an unsigned binary: **More info → Run anyway**).
4. On the first start of a new build the **preload** runs before gameplay: every file of the title is read once (Windows' file cache holds them), every shader is translated and every pipeline built (cached under `%LOCALAPPDATA%\victory`). It runs on every start **until it has finished once**; stopped (close the window), the next start goes on from where it was, and the game starts on its cache only once the preload has finished.

### The exe alone on a 4 GB card
Nothing else to run: on a card of 4 GB or less (or with `VICTORY_SMALL_CARD=1`) `vicecry.exe` starts with the low-VRAM defaults itself — the Series S profile, DLSS ULTRA PERFORMANCE (the 640x360 scene), frame generation off, a 60 fps cap — while every F1 choice, command-line option and `--set` still decides over them. `VICTORY_GAME_DIR` is not needed; the title is found beside the program.

### One preload, then straight into the game
The first start of a new build preloads everything the game reads **before it starts**:

- **every file of the title** — textures, models, audio; Windows' file cache then serves them from RAM instead of the disk, so the areas the game streams first no longer come off a cold disk;
- **every shader**, translated ahead of time; and
- **every pipeline** the game made in earlier runs, built ahead of time and stored where the start loads them from.

What it does is shown as it goes — a line of progress at least every few seconds, from the file warm-up's `warmed X of Y files ... on N readers` (the files are read by several readers at once, `VICTORY_WARM_FILES_THREADS` decides the count: a solid-state disk several times its single-reader speed) to the pipelines' `made X of Y pipelines ... ~Z s to go`. Expect minutes — the disk for the files, the CPU above all for the shaders. Stopped (close the window), the next start goes on from where it was, and the game starts on a cache only once the preload has finished; a build update or a new graphics driver needs a new preload.

To run it by hand, or again:

```powershell
.\vicecry.exe preload              # files, shaders, pipelines
.\vicecry.exe warm-files           # only the files
.\vicecry.exe warm-files --all     # read everything again, also what did not change
```

Nothing of the title is copied or stored ([docs/asset-policy.md](docs/asset-policy.md)): the warm reads, and the cache keeps only each file's path, size and modification time (`%LOCALAPPDATA%\victory\cache\files\warm-files.txt`).

### Moving cache & save storage to another drive
Settings, saves, shader caches, logs, and fetched SDKs default to `%LOCALAPPDATA%\victory`. To move them:

```powershell
setx VICTORY_HOME "E:\ViceCry Data"
```

Open a new PowerShell window and run `.\vicecry.exe config` to confirm the active `cache_dir` and `data_dir`. `VICTORY_CACHE_DIR` and `VICTORY_DATA_DIR` override `[paths]` in `victory.toml`, which in turn override `VICTORY_HOME`.

### Picking a specific GPU (multi-GPU systems)

```powershell
$env:VICTORY_ADAPTER = '1650'
.\vicecry.exe
```

Matches the first hardware adapter containing the string (case-insensitive).

---

## In-Game Controls & Menus

| Key | Action |
| --- | --- |
| **F1** | Settings menu (DLSS, Frame Gen, FPS cap, console profile, **LOW VRAM PROFILE**, Gray Shadow Lift, controls, save export/import, key bindings). Lines marked `LIVE` apply immediately; **SAVE AND RESTART NOW** cleanly relaunches. |
| **F3** | Live telemetry overlay (FPS, FG FPS, frame times, draws, GPU/CPU busy %, RAM/VRAM). |
| **F8** | Vehicle camera auto-center bypass. |
| **F9** | Mouse cursor capture. |
| **`[` / `]`** | Mouse sensitivity −/+ 15 %. |
| **Alt + Enter** | Borderless fullscreen. |

Mouse/keyboard bindings, DualSense/HID pads and controller navigation work as upstream documents them ([docs/troubleshooting.md](docs/troubleshooting.md), `bindings.ini`).

---

## Building From Source

Install [Rust](https://rustup.rs) (toolchain pinned in `rust-toolchain.toml`) and [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**, then in PowerShell:

```powershell
git clone https://github.com/vortexalbania/ViceCry
cd ViceCry
copy victory.example.toml victory.toml      # set game_dir to your dump folder (outside this repo)
.\Get-NVIDIA-DLSS.cmd                       # once: NVIDIA Streamline/DLSS (~70 MB)
.\Get-D3D12.cmd                             # once, Windows 10 only: D3D12 Agility SDK (~22 MB)
cargo build --release --locked -p vicecry
```

Then run `target\release\vicecry.exe` beside `game_scarlett_master.exe`, or `scripts\play-nvidia.ps1 -Exe 'D:\Games\MyDump\game_scarlett_master.exe' -SeriesS -Dlss performance`.

---

## Documentation

| Guide | Topic |
| --- | --- |
| [docs/windows-memory.md](docs/windows-memory.md) | Commit budget, pagefile, **4 GB VRAM tuning**, 8 GB VRAM / 32 GB RAM tuning |
| [docs/architecture.md](docs/architecture.md) | Loader, HLE, D3D12.X GPU layer, GFX10→DXIL shader pipeline |
| [docs/dlss.md](docs/dlss.md) | Streamline, DLSS Super Resolution, Frame Generation, env switches |
| [docs/troubleshooting.md](docs/troubleshooting.md) | Startup, driver, black-screen and runtime fixes |
| [docs/rig-launcher.md](docs/rig-launcher.md) | the rig check and log summarizer (`scripts\play-rig.ps1`) |
| [docs/findings.md](docs/findings.md) | Measured frame-time and optimization history (upstream) |
| [docs/asset-policy.md](docs/asset-policy.md) | Strict zero-game-asset repository policy |

---

## Compatibility Notes

- **The `VICTORY_*` switch namespace is kept.** ViceCry keeps every upstream environment switch and the `%LOCALAPPDATA%\victory` data layout (settings, saves, shader caches, logs), so an existing VIctory-MA install keeps working under ViceCry with no re-setup.
- **Internal crate names** (`victory-core`, `victory-gpu`, ...) are kept as upstream named them: they are the identity upstream merges and issue logs use, and renaming them would churn every file for no user-visible change. The program users run is `vicecry.exe`.
- **One-time shader cache rebuild.** The translator fingerprint covers `Cargo.lock`, and this fork changes it once (the binary package rename). The first start of ViceCry recompiles shaders the old VIctory-MA cache already had; after that it caches as usual.
- **Upstream-kept caveats**: heavy cutscenes can hitch while streaming pipelines; heat-haze and face-relocation passes stay left out (`VICTORY_LEAVE_OUT`).

---

## Credits & License

ViceCry stands on the work of the VIctory community; upstream git history and authorship are preserved by the GPL:

- **[MahanYTT](https://github.com/MahanYTT)** — VIctory-MA: lock-free refresh sifting, budget-aware FG VRAM headroom, dynamic descriptor reclamation, OOM pipeline recovery, CalVer automation.
- **[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)** — DLSS SR, DLSS/FSR frame generation, F1 menu, F3 overlay, SDK fetchers, 300+ measured runs.
- **[readmet3xt-lab/foxhound](https://github.com/readmet3xt-lab/foxhound)** — the high-performance renderer base.
- **[Marvisak/VIctory](https://github.com/Marvisak/VIctory)** — the original compatibility layer (loader, console HLE, D3D12.X backend, RDNA2→DXIL translator).
- The community forks and contributors upstream credits list (fxceless, codec-d, DexNom, avatarmanz, Belobug, skornuta, saifzetoney-ui, DueTonight, mikan123pro) — see upstream READMEs in [docs/](docs/).
- **vortexalbania** & **VortexAI** — the ViceCry fork: the low-VRAM (4 GB) memory profile, the small-card detection and F1/launcher integration, the 4 GB edition packaging.

**ViceCry is licensed under GPL-3.0-or-later**, matching VIctory, foxhound, VIctory-NVIDIA and VIctory-MA. See [LICENSE](LICENSE). The single non-covered binary table file (`crates/victory-formats/src/bcpack-tables.bin`) is documented in [docs/asset-policy.md](docs/asset-policy.md).
