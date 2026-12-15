# ViceCry first-run setup: builds the runtime and launcher from the source
# installed by ViceCrySetup.exe, copies the executables beside the source,
# creates the game shortcuts and starts the launcher. Run through
# setup-helper.cmd (keeps a console open); -NoLauncher skips the launcher
# build and installs the runtime alone.

[CmdletBinding()]
param([switch]$NoLauncher)

$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $root

function Step([string]$Text) { Write-Host "`n=== $Text ===" -ForegroundColor Cyan }

Write-Host 'ViceCry setup (VortexAI)'
Write-Host "Source: $root"

# --- 1. Rust toolchain ------------------------------------------------------
Step 'Checking the Rust toolchain'
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) {
    $installed = "$env:USERPROFILE\.cargo\bin\cargo.exe"
    if (Test-Path -LiteralPath $installed) {
        $env:Path += ";$env:USERPROFILE\.cargo\bin"
        Write-Host 'Found cargo in %USERPROFILE%\.cargo\bin.'
    } else {
        Write-Warning 'Rust is not installed. ViceCry builds itself, so install Rust 1.98.1 first:'
        Write-Host '  1. Open https://rustup.rs and install the default toolchain (MSVC).'
        Write-Host '  2. Also install "Desktop development with C++" Visual Studio Build Tools if asked.'
        Write-Host '  3. Run this helper again: scripts\setup-helper.cmd'
        Read-Host 'Press Enter to close'
        exit 1
    }
}
Write-Host "cargo: $((Get-Command cargo).Source)"

# rust-toolchain.toml pins 1.98.1; rustup fetches it on the first build.

# --- 2. Runtime (vicecry.exe) ----------------------------------------------
Step 'Building vicecry.exe (release, locked)'
& cargo build --release --locked -p vicecry
if ($LASTEXITCODE -ne 0) {
    Write-Warning 'The runtime build failed. Share the output above when asking for help.'
    Read-Host 'Press Enter to close'
    exit 1
}
$exe = Join-Path $root 'target\x86_64-pc-windows-msvc\release\vicecry.exe'
Copy-Item -LiteralPath $exe -Destination (Join-Path $root 'vicecry.exe') -Force
Write-Host "Installed: $root\vicecry.exe"

# --- 3. Launcher ------------------------------------------------------------
$launcher = $null
if ($NoLauncher) {
    Write-Host 'Skipping the launcher build (-NoLauncher).'
} else {
    Step 'Building vicecry-launcher.exe (needs Node.js + pnpm)'
    $pnpm = Get-Command pnpm -ErrorAction SilentlyContinue
    if (-not $pnpm) {
        $corepack = Get-Command corepack -ErrorAction SilentlyContinue
        if ($corepack) { $pnpm = 'corepack'; Set-Item Env:COREPACK_ENABLE_AUTO_PIN '0' }
    }
    if ($pnpm) {
        $launcherDir = Join-Path $root 'launcher'
        Push-Location -LiteralPath $launcherDir
        try {
            $pnpmArgs = if ($pnpm -eq 'corepack') { @('pnpm') } else { @() }
            & $pnpm @pnpmArgs install --frozen-lockfile
            if ($LASTEXITCODE -eq 0) {
                & $pnpm @pnpmArgs run build
                if ($LASTEXITCODE -eq 0) {
                    & cargo build --release --locked --manifest-path (Join-Path $launcherDir 'src-tauri\Cargo.toml')
                    if ($LASTEXITCODE -eq 0) {
                        $launcher = Join-Path $launcherDir 'src-tauri\target\release\vicecry-launcher.exe'
                        Copy-Item -LiteralPath $launcher -Destination (Join-Path $root 'vicecry-launcher.exe') -Force
                        Write-Host "Installed: $root\vicecry-launcher.exe"
                    }
                }
            }
        } finally { Pop-Location }
        if (-not (Test-Path -LiteralPath (Join-Path $root 'vicecry-launcher.exe'))) {
            Write-Warning 'The launcher build failed. vicecry.exe still works from the command line;'
            Write-Warning 'install Node.js LTS + pnpm (corepack enable) and run scripts\setup-helper.cmd again.'
        }
    } else {
        Write-Warning 'Node.js/pnpm not found: the launcher is skipped. Install Node.js LTS, run "corepack enable", then scripts\setup-helper.cmd again.'
    }
}

# --- 4. Shortcuts -------------------------------------------------------------
Step 'Creating shortcuts'
$target = if (Test-Path -LiteralPath (Join-Path $root 'vicecry-launcher.exe')) {
    Join-Path $root 'vicecry-launcher.exe'
} else {
    Join-Path $root 'vicecry.exe'
}
$shell = New-Object -ComObject WScript.Shell
$desktop = [Environment]::GetFolderPath('Desktop')
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'ViceCry'
New-Item -ItemType Directory -Path $menu -Force | Out-Null
foreach ($place in @($desktop, $menu)) {
    $lnk = $shell.CreateShortcut((Join-Path $place 'ViceCry.lnk'))
    $lnk.TargetPath = $target
    $lnk.WorkingDirectory = $root
    $lnk.Save()
}
$un = $shell.CreateShortcut((Join-Path $menu 'Uninstall ViceCry.lnk'))
$un.TargetPath = Join-Path $root 'Uninstall.exe'
$un.WorkingDirectory = $root
$un.Save()
Write-Host "Shortcut: $target"

# --- 5. Done ------------------------------------------------------------------
Step 'Setup finished'
Write-Host 'Start ViceCry from the Desktop shortcut, pick your game folder under Play,'
Write-Host 'then apply ViceCry Boost and PC Tuning on the Setup page.'
Read-Host 'Press Enter to close'
