# Troubleshooting

The questions asked most often in the issues, with the answers given there.
Before opening a new issue, update to the
[latest release](https://github.com/MahanYTT/ViceCry/releases/latest)
and look for your error below. Many crashes reported on older releases are
already fixed.

## Before you report a problem

Attach **both** logs from the run that went wrong. Without them we can only
guess. Paste `%LOCALAPPDATA%` into the address bar of File Explorer to get
there.

- **The play log**, in `%LOCALAPPDATA%\victory\logs\`: the newest
  `victory-nvidia-play-<date>-<time>-<number>.log`. The window shows its path
  on the `Log: ...` line at the start.
- **The crash log**: `%LOCALAPPDATA%\VIctory\data\7952987A\crashes.log`, and
  the newest `victory-<date>-<time>-<number>.crash.log` in
  `%LOCALAPPDATA%\VIctory\data\7952987A\temp\` if there is one from that run.

Also say:

- which release you used (or which commit, if you built it yourself);
- your GPU, driver version, RAM, and Windows version (10 or 11, and its build);
- when it happens: right at the start, at the menu, while loading, or in play
  (and where).

Attach the log files themselves: a screenshot of the last lines is not enough.
Never attach anything from the game's folder.

If your crash is already reported (same error, or the same `+0x...` address
in `crashes.log`), add your logs to that issue rather than opening a new one.

## Crashes at start

### `0x887E0003`, "The D3D12 SDK version configuration of the host exe is invalid"

Often seen with `D3D12SerializeVersionedRootSignature` in the log. Windows
refused to start Direct3D 12 because `vicecry.exe` asked for a version of
Microsoft's Direct3D 12 runtime that was not there.

- **Update to v2026.11.27.6 or later.** Earlier releases always asked for
  version 1.614 (the fixes in .4 and .5 did not take effect). From .6 on, the
  exe asks for the version that is actually there: that of the `D3D12` folder
  beside it, or Windows' own.
- A `D3D12` folder from a repack or another guide (1.618, 1.620) is fine with
  .6 or later.

### Crash at `+0xb5a5f8` on Windows 10

Windows 10's own Direct3D 12 stops at shader model 6.5 and refuses some of
the game's shaders, which need 6.6. `vicecry.exe` uses Microsoft's newer
runtime (the D3D12 Agility SDK, `D3D12Core.dll`, about 22 MB from nuget.org)
in a `D3D12` folder beside it.

- With v2026.11.27.6 or later, the first start on Windows 10 offers to fetch
  it.
- To fetch it by hand, open a command prompt in the folder with `vicecry.exe`
  (type `cmd` in File Explorer's address bar there) and run
  `vicecry.exe get-d3d12`.

Windows 11 uses its own runtime and needs nothing.

### "Failed to allocate upload buffer" right after the loading screen

The full line is `D3D12 XDXR Error: Failed to allocate upload buffer`. Fixed
in v2026.11.27.4: the exe now reserves the memory range the game's ray
tracing needs as soon as it starts. Update to the latest release.

### GTX 10 or GTX 16 series card

The log shows `mesh shader support mesh=false`, or a bindless compute shader
refused with `E_INVALIDARG`. These cards can't run the game: it draws with mesh
shaders and bindless resources that they lack. No setting changes that. An RTX
20 series card or newer is needed.

### AMD and Intel Arc cards

This fork is built and tested on NVIDIA cards only. On AMD and Intel GPUs it
may crash where an NVIDIA card doesn't, often inside the GPU driver. Reports
with logs are still welcome.

### The game closes after about 20 seconds on the first start

That is on purpose. The first start of each new version runs the game for
about 20 seconds to warm up, says so at the top of the picture, and restarts
it. If it closes and doesn't come back, start `vicecry.exe` again by hand: the
second start goes straight in.

### Microsoft Defender reports `vicecry.exe` as a trojan

A false positive: `vicecry.exe` isn't signed, and it loads and patches the
game's exe in memory, which looks like what malware does. To be sure your copy
is the released one, compare its SHA-256 with the one listed on the release
page:

```
certutil -hashfile vicecry.exe SHA256
```

You can also build it yourself from the source (see the [README](../README.md)).

## Controls

### The game doesn't react to the mouse

Press **F1**, set **MOUSE CAPTURE** to **ON**, then save. The game gets the
mouse after that.

### The controller doesn't work

The game reads Xbox-style (XInput) controllers. A PlayStation or other
controller needs Steam Input or DS4Windows to show up as one. If an Xbox
controller doesn't work, open an issue with the play log.

### Stuck at the account picker

Press **Enter** on the keyboard (or **A** on an Xbox controller). It picks the
offline local user, and the game carries on.

## DLSS and frame generation

### Frame generation doesn't turn on

- **On an RTX 40 or 50:** DLSS frame generation needs Windows' **Hardware-accelerated
  GPU scheduling**. The log then says
  `DLSS Frame Generation is not supported here: OS hardware scheduling disabled`.
  Turn it on in Settings > System > Display > Graphics > Change default
  graphics settings, then restart the PC.
- **On an RTX 20 or 30:** NVIDIA doesn't offer DLSS frame generation on these
  cards, so AMD FSR 3 frame generation (2x at most) is used instead. It needs
  AMD's FidelityFX files: run `vicecry.exe get-fsr`.
- Frames are only generated while the game's window has the focus, and about
  a second passes after a change before they come.

### I pressed N when asked to download NVIDIA's or AMD's files

`vicecry.exe` remembers the answer and doesn't ask again. To get the files:

- run `vicecry.exe get-dlss` (NVIDIA's DLSS and frame generation files) or
  `vicecry.exe get-fsr` (AMD's FSR 3 files) from a command prompt in the
  folder with `vicecry.exe`;
- or delete the `declined` file in `%LOCALAPPDATA%\victory\nvidia-sdk\` or
  `%LOCALAPPDATA%\victory\amd-fidelityfx\`, and start again to be asked once
  more.

### `NGX evaluate feature failed 0xbad00005`

When this repeats every frame, DLSS is refusing its inputs. Update the NVIDIA
driver and try the latest release. Say in the issue whether the problem is
still there with DLSS off (F1 menu).

## Picture and speed

### "1440p output error"

The 1440p setting patches the game for a 1440p output. It only works with the
unmodified retail `game_scarlett_master.exe` of v1.0.2.1. Copying a file
doesn't change it, but some repacks ship a modified exe. Use the original exe
from your own copy of the game.

### Black areas, freezes or low-resolution textures on an 8 GB card

The log shows textures over the card's budget. Try the Series S profile (F1,
**CONSOLE**, **SERIES S (FASTER)**) and DLSS. Without NVIDIA's files (see
`vicecry.exe get-dlss` above), the game renders at full resolution with no
upscaling.

### Faces or objects missing on the first loads

These are shaders not built yet. They appear once the shader cache has them.
To build them up front, choose **PRELOAD SHADERS** in the F1 menu (it
restarts the game).

### Black picture with subtitles after the intro, and under 1 fps

Two causes are documented, told apart in the log
([docs/windows-memory.md](windows-memory.md), *On a 4 GB card*):

1. **Host pipelines still being made.** The log reports hundreds of draws a frame
   *dropped for want of one* and a pipeline count pending above 0. The
   picture stays black with subtitles; the geometry draws a few minutes in,
   when the count reaches 0. This resolves itself, and the preload of the first
   start has the pipelines made before the game runs at all. The preload runs
   on every start until it has finished once: stopped early (the window
   closed), the next start takes it up where it stopped, so the game never
   plays on a half-made cache.
2. **The texture queue without room.** The log's pipeline count is 0 but the
   texture queue waits for card memory; geometry draws untextured or black.
   The low-VRAM profile already keeps the render-target reserve small on a
   4 GB card (768 MB with the 8 s settle); `VICTORY_CARD_ROOM_FOR_TARGETS_MB`
   raises it only where you know why.

After both are settled, a 4 GB card still renders the world scene itself
slowly: measured about 2.3 frames a second on a laptop RTX 3050 (5,060 draws,
272 ms of GPU work a frame). The preload removes the black wait and the disk
stalls; it does not raise what the card itself can draw. **F3** shows where a
frame's time goes.

### Freezes during play

A freeze of seconds that lets go again is the PC running out of memory to give,
not the card: while it runs the game commits about 48 GB, and when Windows runs
low it cuts the game's working set at once (measured 15 GB to 2 GB) and the
game then reads its memory back from the page file at a fraction of speed for a
minute or more. What a start does about it:

- A quarter of the RAM (at most 8 GB) is kept in RAM for the game
  (`VICTORY_KEEP_RAM_GB`, set by the start where the PC has at least 12 GB of
  it), so Windows pages other programs out before it pages the game.
  `--set VICTORY_KEEP_RAM_GB=0` turns it off; `setx VICTORY_KEEP_RAM_GB 16`
  raises it for every start.
- Where Windows manages the page file's size (its most is then unknown), a PC
  under 40 GB of RAM is told at the start to set an explicit page-file size:
  a page file that cannot grow fast or large enough is the freeze above.
- Freezes in the first minutes of a fresh install are pipelines being made
  while you play; the preload takes them away, and it goes on after any stop
  until it has finished once (see the black picture above).

After that, what is left is the card's own draw rate (above).

### Stutters when the game streams an area for the first time

Windows reads the title's files from the disk the first time it needs them.
`vicecry.exe warm-files` reads every file of the title once, and of the cache,
so Windows' file cache holds them and the game streams from RAM instead: the
first start of a new build does this by itself before the game runs
(`vicecry preload`, the files before the shaders). Stopped, it goes on where
it was; a later warm reads again only what changed (`--all` reads everything
again). Nothing of the title is copied or stored: the cache keeps only each
file's path, size and modification time.

### Wrong lighting, neon-green or wrong colours, HUD size

These are known, and rendering is what's being worked on. No setting fixes
them yet. Watch the release notes.

### Memory grows during play and the frame rate drops

Fixed in v2026.11.27.4 (PR #58). Update to the latest release.

### C: drive full

Set `VICTORY_HOME` to another folder once, in a command prompt:

```
setx VICTORY_HOME D:\victory
```

Then start `vicecry.exe` from a new window. Settings, saves, caches, logs and
downloads go to that folder instead of `%LOCALAPPDATA%\victory`. To keep what
you have, move that folder's contents there first.

## Lines in the log that are normal

- `HTTP connection blocked destination=submit.backtrace.io:443`: the game's
  crash reporter is kept offline on purpose. It isn't a cause of crashes.
- `first-chance` exceptions: the game may catch and recover from them. The
  last lines of the log show what actually stopped the run.
- A couple of hundred shaders the translator doesn't handle yet, listed during
  the preload: the preload still finishes, and the game runs without them.
- `slot=0x1c8` "pipeline creation method not implemented": seen in runs that
  work fine too.

## Not supported

- **Linux** (Wine or Proton): not supported, and not planned for this fork
  right now.
- **GTX 10 and 16 series cards**: see above.
