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
  - [Recommended settings on a 4 GB card](#recommended-settings-on-a-4-gb-card)
  - [The VRAM Budget — a cap the game plans around, without losing the picture](#the-vram-budget--a-cap-the-game-plans-around-without-losing-the-picture)
- [Quick Start](#quick-start)
  - [Prepare Shaders — the launcher's warm-up, in three modes](#prepare-shaders--the-launchers-warm-up-in-three-modes)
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
| Texture queue line (`resource::line_for`) | 90 % of budget | **62 %** (launcher default; the layer's own floor is 82 %) |
| Frame-gen reserve, FG live (`resource::fg_line_for`) | 1,792 MiB | **768 MiB** (line capped at 80 %) |
| Frame-gen reserve, FG off | 1,280 MiB | **384 MiB** (capped at 88 %) |
| Whole-card limit with FG (`resource::whole_card_budget`) | 92 % of budget | **86 %** |
| Face-upload headroom | 256 MiB | **128 MiB** |
| Render-target reserve (`VICTORY_CARD_ROOM_FOR_TARGETS_MB`) | 2.5-3 GiB, 20 s settle | **768 MiB, 8 s settle** (the laptop RTX 3050 session's sizes) |
| Idle sweep interval (`VICTORY_SWEEP_EVERY_MS`) | 15 s | **2 s** (idle card memory released sooner) |
| Slot eviction under pressure (`VICTORY_SLOT_EVICT`) | off | **on**: past 62 % of the budget, idle texture copies give their VRAM back and their content waits in the PC's memory until a draw needs them (up to 640 MB a sweep; the card, the PC's memory and the disk take turns) |
| CPU-filled windows in VRAM (`VICTORY_WINDOWS_BAR_MB`) | none | **1/8 of the card** (was up to 4 GiB on small-shared hosts — the biggest single VRAM eater on the laptop RTX 3050 Ti; the rest lives in the PC's shared memory, where it belongs) |
| Ray-tracing arenas in VRAM (`VICTORY_MEMORY_CARD_MB`) | 4 GiB | **1/8 of the card, at least 256 MiB** (the rest spills to the PC's memory automatically) |
| Fault-page budget (`VICTORY_RT_FAULT_MB`) | 1,024 MiB | **256 MiB** |
| Submission send buffers (`VICTORY_SEND_BAR`) | in the PC's memory | **in the PC's memory** (the small shared budget no longer moves them into VRAM) |
| Texture pass per frame (`VICTORY_FRAME_TEXTURE_MS`) | the whole frame | **300 ms a frame** — one frame's world streaming can never hold the window for seconds again |
| Texture refreshes (`VICTORY_TEXTURE_NO_WAIT`) | wait for title memory to hold still | **never wait** — a texture arrives a frame later instead of a frame sitting out seconds |
| DLSS default scene scale (`VICTORY_DLSS_MODE`) | quality | **ultra performance** (the smallest 640x360 scene — smaller render targets, less GPU work per frame) |

How it works:

- **Detection is automatic.** At startup ViceCry asks DXGI for the memory of the card it would run on (the one the monitor is on, else the largest). **4 GB or less → the profile is on.** `VICTORY_VRAM_BUDGET_MB` counts too, so a big card capped to 3 GB is treated as small.
- **Every default keeps its switch.** The profile only picks defaults; an explicit `VICTORY_*` value decides as before. `VICTORY_SMALL_CARD=1` forces the profile on any card, `VICTORY_SMALL_CARD=0` turns it off, unset is auto. The F1 menu shows it as **LOW VRAM PROFILE**.
- **A run on a small card says so**, in the console (`low vram ...`) and in the on-screen start notice.
- **The exe itself starts a small card the safe way.** On 4 GB or less the launcher defaults are the low-VRAM ones: the **Series S** console profile, **DLSS ULTRA PERFORMANCE** (the smallest 640x360 scene, where DLSS runs — the strongest frame-rate lever there is), frame generation off, a 60 fps cap, and 62 % of the budget for the texture queue — the rest of the card stays free for the render targets, DLSS's scratch and the driver, while the textures that do not fit wait in the PC's memory and are made again on the card when a draw needs them. No launcher script, no environment to set: `vicecry.exe` beside `game_scarlett_master.exe`, double-clicked, does all of this. Every one keeps its switch (F1 menu, command line, `--set`); F1 → SERIES S PICTURE → 540/720 raises the scene when the frame rate allows, and `VICTORY_SMALL_CARD=0` turns the profile off.

### Recommended settings on a 4 GB card

1. **Series S console profile** (the launcher default on a 4 GB card; `--series-s`, or CONSOLE → SERIES S in F1): the title renders its Series S scene (1280x720) instead of the Series X's 2560x1440, and with DLSS ULTRA PERFORMANCE (also a small-card default) the scene DLSS upscales from is 640x360 — smaller still. This is the single biggest saver — the scene's render targets are memory the layer cannot sweep away, and every pixel is GPU work.
2. **DLSS ULTRA PERFORMANCE** with DLSS installed (`vicecry get-dlss`), or leave DLSS off on non-NVIDIA cards. When the frame rate allows it, F1 → SERIES S PICTURE → 540 (PERFORMANCE) or 720 (QUALITY) buys sharpness back.
3. **Frame generation off.** FG makes its own swap-chain buffers (hundreds of MiB); on 4 GB the low-VRAM reserve caps what the texture queue may use instead, but the sum is still tight.
4. **Ray tracing off** (it is off by default; `F1 → RAY TRACING` stays slow and unstable on this renderer base).
5. If a laptop splits memory, set the **VRAM Budget** in the launcher (Settings → Quality & World) or `VICTORY_VRAM_BUDGET_MB=3072`, so the layer plans around what the card really has.

### The VRAM Budget — a cap the game plans around, without losing the picture

The launcher's **VRAM Budget** (Settings → Quality & World) names the most of the card's memory a run may take: pick a preset or drag the slider, **3 GB at the lowest** — below that the texture residency, the render targets and the frame-generation reserve no longer fit in any useful shape, so nothing lower is offered. **Auto** (the default) uses the card's own memory. The value reaches the layer as `vicecry run --card-budget` (`VICTORY_VRAM_BUDGET_MB` inside it), and it shapes every card-memory decision: the texture queue's line, the render-target reserve, the frame-generation reserve, the eviction sweep's lines and the low-VRAM profile's own threshold (a 4 GB card capped to 3 GB is treated as small, as before). A cap above the card's own memory is harmless — the layer takes the smaller of the two.

A budgeted run keeps its quality. Where the budget is tight the launcher adds the **stability package** (budgets of 4 GB and below), all of it quality-neutral:

- **Adaptive texture-job limits, matched DirectStorage priority, upload-tail reuse and striped sweeps** — the memory churn is smoother, not smaller;
- **Texture-at-cache and early-depth recovery** — fewer per-frame surprises;
- **`VICECRY_ANISO=8`** — an 8x *minimum* anisotropic sample count on the samplers the title already makes anisotropic. At the budget's smaller scene every texture is minified further than the console's 1080p ever was, and the title's own sample counts no longer cover the chain: ground detail, decals and fence lines shimmer and flicker as the camera moves. Point, bilinear and comparison samplers are untouched, a higher title value stays, and a hand-set `VICECRY_ANISO` wins over the launcher's.
- **`VICECRY_MIP_BIAS=auto-soft` by default** — the engine's own default for any budgeted run (set the switch to change it): the smaller scene samples its mip chain at the display's rate, which is what shimmers; the soft bound (`log2(render/display)`, NVIDIA's Programming-Guide formula without its extra step) calms it without visibly softening near textures, and it goes back to nothing wherever the upscaler is off.
- **`VICECRY_HOST_RAM_FLOOR_MB=512`** — when free system RAM dips under the floor, new *optional* host copies wait, keeping Windows out of the pagefile during crowded scenes.
- **A wider eviction band** — where a budget names a tighter card on purpose, the eviction sweep carries the card further below its high line before it stops (62 % → 46 % of the budget instead of 52 %), so a busy scene's texture churn comes in fewer, larger waves instead of crossing and recrossing the line every few frames — fewer waves, less popping.

Everything here is memory- and presentation-side; texture detail, lighting, shadows, crowd and traffic density are never touched.

### The scene after the intro is black, or under 1 fps

Two causes are documented, told apart in the log ([docs/windows-memory.md](docs/windows-memory.md)):

1. **Host pipelines still being made** (a start whose preload has not finished): the log reports hundreds of draws a frame *dropped for want of one*, picture black with subtitles; the geometry draws a few minutes in, when the pending count reaches 0. The preload of the first start has the pipelines made **before the game runs**, and it now runs on every start until it has finished once — a preload stopped early is taken up where it stopped, so the game never plays on a half-made cache.
2. **The texture queue without room**: pipeline count 0, but the texture queue waits for card memory and geometry draws untextured or black. The low-VRAM profile already keeps the render-target reserve small on a 4 GB card (768 MB with the 8 s settle).

### Freezes during play

A freeze that lasts seconds and lets go again is the PC running out of memory to give, not the card: while it runs the game commits about 48 GB, and when Windows runs low it cuts the game's working set at once (measured 15 GB → 2 GB) and the game then reads its memory back from the page file at a fraction of speed for a minute or more. What the start does about it:

- **A working-set minimum by default**: on a PC with at least 12 GB of RAM the start keeps a quarter of it (at most 8 GB, `VICTORY_KEEP_RAM_GB`) locked in RAM for the game, so Windows pages other programs out before it pages the game. `--set VICTORY_KEEP_RAM_GB=0` turns it off, `setx VICTORY_KEEP_RAM_GB 16` raises it for every start.
- **The memory warning now covers the managed page file**: where Windows manages the page file's size (its maximum is then unknown) a PC under 40 GB of RAM is told to set an explicit page-file size — a page file that cannot grow fast or large enough is exactly the freeze above.
- **The preload finishes before the game plays** (see the black-screen section above): freezes in the first minutes of a fresh install are pipelines being made while you play; the preload takes them away, and resumes after any stop until it has finished once.
- **Slot eviction keeps the card out of the driver's shared-memory paging** (the 4 GB profile's newest default): when the card passes 62 % of its budget, the layer lets idle texture copies go itself — hundreds of MB a sweep, in sweeps every 2 s — so the card never lands at 97 % and leaves the paging to the driver, which is what stalls whole seconds at once (`VICTORY_SLOT_EVICT=0` turns it off, `VICTORY_SLOT_EVICT_PERCENT`/`_LOW_PERCENT`/`_MB` re-tune it). The log's `slot eviction since the last line` says what moved.
- **The memory ladder is explicit on a small card**: hot texture copies on the card, idle ones in the PC's memory, cold ones back on the disk; CPU-filled windows and ray-tracing arenas take an eighth of the card each at most and the rest of them lives in the PC's shared memory or spills there automatically; the pages shaders fault on are held to 256 MiB. What a frame streams in is bounded to 300 ms of work a frame, so the window keeps answering and the driver's watchdog never sees a stuck GPU.

And the honest part: after all of this, a 4 GB card still renders the world scene itself slowly — measured about **2.3 frames a second** on a laptop RTX 3050 at the old default scene (5,060 draws, 272 ms of GPU work a frame). The 640x360 default scene is the strongest lever left; the preload removes the black wait and the disk stalls; neither raises what the card itself can draw. **F3** shows where a frame's time goes.

### The memory tiers

On a small card the layer now walks an explicit ladder *before* the card's memory runs out, on top of the sweep's own 62 % line (`crates/victory-gpu/src/tier.rs`; measured on a laptop RTX 3050 Ti whose frame froze at 5,128 ms with the picture gone to noise while the card was full):

- **Tier 1 — shared** (past 65 % of the budget): texture copies idle for 2 s give their VRAM back early, down to the memory the PC shares with the card (the title's own copy of the texture lives there); a draw that shows one again makes it again from there, as always.
- **Tier 2 — the PC's memory** (past 80 %, or the card over its budget): copies idle for 1 s go down, and the frame's streaming pass is held to what a pressured PC would allow.
- **Tier 3 — the page file** (what is left to commit critically short, or past 90 %): the working set is trimmed, at most once a minute — what nothing touches again Windows pages out to the page file on the SSD by itself, and faults it back when it is wanted.

Going up is never forced: a copy comes back by the draw that needs it. Where the ladder is, the log says every second (`memory tiers: ...` next to the slot eviction's line, and a `memory tiers: ... -> ...` line at every move). `VICTORY_TIER=0` turns the tiers off, `=1..=3` holds one; by default they are on for a small card and off for the rest.

Three refinements of the same ladder, from the run that died on `0x8007000E` with characters finally on screen (frame generation 4x + DLSS Performance, 2026-11-30):

- **The ladder watches the shared memory too.** The copies tiers 1-2 let go down are *committed* in the PC's memory shared with the card, whose budget is half the RAM — and the ladder never looked at it: that run sat at 5,968 of 6,483 MiB shared (92 %) while the ladder judged only the card. Now shared past 85 % puts the ladder at tier 2 and past 92 % at tier 3, even while the card has room.
- **Frame generation starts the ladder sooner, and the emergency shed goes deeper.** With frame generation on the card every tier line comes six points sooner (its chains of intermediates ask for card memory of their own), and while the ladder is in its emergency the shed lines drop from 55/45/40 % to 50/40/30 % of the budget, so the room is really made.
- **A commit that drains without failing is an alarm now.** The emergency used to arm only when an allocation was actually refused — nothing failed on that run until the very end, so commit slid silently from 5 GiB to 983 MiB. Now a compile put off for the commit floor, and a pipeline the driver refuses with `0x8007000E`, arm the same ten-second shed (and the 4x → 2x frame-generation step-down) before anything has to fail.

**And the wall itself is survivable now.** A host command list or allocator whose `Reset` finds no memory no longer ends the run: the layer declares the emergency, sheds everything sheddable (spare copy sources, spare scratch, read-backs, send spares, old library entries, idle copies — not the title's memory, not live work), trims the working set, and tries the reset again for up to eight tries a fifth of a second apart. A reset asks a few MB of the driver's own memory; the shed frees hundreds of MB, so the run that died there goes on. The same walk-back covers a prelude (a host list for state copies) that finds no memory. Only a reset that is still refused after all of that ends the run as before, and the log names every step (`a host command reset found no memory: the ladder sheds while it is tried again`, then `... went through after the shed; the run goes on`).

**And when an allocation is refused for want of memory all the same** (`0x8007000E`, the wall a 16 GB PC reaches when the title has committed its ~17 GB), the ladder stops asking politely: for ten seconds after the first refusal the card sheds what it kept — copies a draw showed within the idle window go with a quarter of a second of it, at up to 768 MB a sweep, and frame generation past 2x steps down to 2x on a small card until the memory clears. Every refused allocation asks the sweep to run at once instead of waiting for its second, and the flood of `no shared buffer` warnings is held to one line each 500 ms (`held_back` counts the rest), so the log keeps telling the run's story instead of one site's. Before this, a run could sit over its budget for minutes with nothing moving down — every texture was touched within the idle window at 0.2-2 fps — and end on 2,260 refused buffers.

### The game output log

Every start writes a second file beside the run log: `game-output-<date>-<time>-<pid>.log` under `%LOCALAPPDATA%\victory\logs` (the ten newest are kept; the console prints its path as `Game output: ...`). It records **what the game itself prints** (its debug output) and **every warning and error the layer raises** — a refused upload, a device failure, a pipeline that could not be made — plus panics and crashes with the game's last lines. When a freeze or a crash happens, that file is the one to read first: it is the run's story without the hundreds of other lines the full log carries.

### Auto resolution — the picture cuts until the frames hold

The run that ended in `host GPU device removed (0x887A0006)` after six minutes (2026-11-30, the RTX 3050 Ti log) tells the whole story in one line each: the card went from 64 % to **over its budget (3,530 of 3,370 MB)** in the fifteen seconds the world streamed in, frames stretched from 16 ms to 5-19 s of driver paging, and Windows' two-second GPU timeout ended the run. ViceCry now answers that shape of run with an **auto resolution controller** (`crates/victory-gpu/src/host/autores.rs`), on by default on a 4 GB card:

- **Frame generation is shed first** when the frames fall under `VICTORY_FG_FLOOR` (6): its chains of intermediates live at the picture's size, and at 0.2 fps a generated frame interpolates between pictures half a second apart — cost without a picture. It comes back on its own at the full picture once the frames have been over twice the floor for a while.
- **Then the picture itself is cut**, one step at a time — 100 → 83 → 75 → 62 → 50 % of what the title presents (on a 1920x1080 picture: 1600x900, 1440x810, 1200x675, 960x540; both rounded to eights), and one soft memory flush per step. The title keeps drawing its scene exactly as it asked; what it presents is sampled into the smaller swap chain and the window stretches it. Every cut frees swap-chain, DLSS-output and interface memory on the card, where the thrash lived.
- **A card past 95 % of its budget skips the queue** and sheds at once — the multi-second stall that ends a run in a device removal starts there, not at the frame rate.
- **Going back up is slow on purpose** (15 s above the target, picture first, frame generation last): a step given back and taken in the same streaming minute is the churn the memory tiers exist to avoid.
- The F1 frame-rate line and the window title carry the state (`FPS: 14.9 RES 75% FG OFF`), and every change says why in the log.

`VICTORY_AUTO_RES=0` turns it off (it is only ever on for a small card by default); `VICTORY_AUTO_RES_FPS` (15), `VICTORY_AUTO_RES_MIN_PCT` (50), `VICTORY_AUTO_RES_CARD_PCT` (95) and `VICTORY_FG_FLOOR` (6) shape it.

**And frame generation is capped at 2x on a small card from the start now** (`VICTORY_FG_HIGH=1` decides otherwise): the run above asked for 6x, was demoted to 2x only *after* the emergency began, and died anyway — the 4x-6x chains of intermediates ask for more card memory than a 4 GB card has to give before any ladder can answer.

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

### Prepare Shaders — the launcher's warm-up, in three modes
The launcher's **Prepare shaders only** / **Prepare & play** buttons run `vicecry.exe prepare-shaders` before a start: every shader container found in the title's folder is translated into the cache, and the pipelines the chosen mode asks for are requested from the driver, so the first run finds them there instead of compiling them while the title waits for a frame. The progress (`PROGRESS done/total`) and the summary (`prepared done/total shaders (N cached, M newly translated, K pipelines, S skipped)`) appear in the launcher's log and progress bar.

| Mode | What it does beyond translating |
| --- | --- |
| **Fast** | Nothing: translation only; the run compiles every pipeline itself. |
| **Balanced** | Compute pipelines always, plus graphics pipelines of shaders earlier runs drew (from the pipeline book's `known-shaders.bin`). |
| **Full** (default) | A host pipeline for every translated shader. |

A pipeline the driver refuses is reported in the log and still compiles during play; a mesh refusal counts as a device gap, not a failure. Run it by hand with:

```powershell
.\vicecry.exe prepare-shaders                      # fast (translation only)
.\vicecry.exe prepare-shaders --prepare-mode balanced
.\vicecry.exe prepare-shaders --pipelines          # full
```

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
