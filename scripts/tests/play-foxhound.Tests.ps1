$scripts = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

Describe 'play-foxhound.ps1 -More' {
    It 'unsets, overrides, and retains inherited switches as requested' {
        $fixture = Join-Path $TestDrive 'foxhound'
        $scriptDir = Join-Path $fixture 'scripts'
        $bin = Join-Path $fixture 'target\release'
        $homeDir = Join-Path $fixture 'home'
        New-Item -ItemType Directory -Force $scriptDir, $homeDir, (Join-Path $bin 'D3D12') | Out-Null
        Copy-Item (Join-Path $scripts 'play-foxhound.ps1'), (Join-Path $scripts 'preload-window.ps1') -Destination $scriptDir
        $game = Join-Path $fixture 'game.exe'
        $fake = Join-Path $bin 'vicecry.exe'
        Set-Content $game 'placeholder' -Encoding ASCII
        Set-Content (Join-Path $bin 'D3D12\D3D12Core.dll') 'placeholder' -Encoding ASCII
        Add-Type -OutputType ConsoleApplication -OutputAssembly $fake -TypeDefinition @'
using System;
public static class FoxhoundProbe {
    public static void Main(string[] args) {
        Console.WriteLine("args: " + string.Join(" ", args));
        foreach (string name in new[] { "VICTORY_PRELOAD_FILES", "VICTORY_PRELOAD_JOBS", "VICTORY_UAV_POOL_MB", "VICTORY_HOME", "VICTORY_MENU_FILE", "VICTORY_MNK_BINDINGS" })
            Console.WriteLine(name + "=" + (Environment.GetEnvironmentVariable(name) ?? "<unset>"));
    }
}
'@
        $inherited = @{
            LOCALAPPDATA = (Join-Path $fixture 'local')
            VICTORY_HOME = $homeDir
            VICTORY_PRELOAD_FILES = '1'
            VICTORY_PRELOAD_JOBS = '2'
            VICTORY_UAV_POOL_MB = '64'
            VICTORY_CLEAR_SHADERS = '0'
            GTA6_ADA_MFG = '0'
        }
        $saved = @{}
        try {
            foreach ($name in $inherited.Keys) {
                $saved[$name] = [Environment]::GetEnvironmentVariable($name)
                [Environment]::SetEnvironmentVariable($name, $inherited[$name])
            }
            $launcher = Join-Path $scriptDir 'play-foxhound.ps1'
            $output = & powershell -NoProfile -ExecutionPolicy Bypass -File $launcher -Exe $game -NoMenu -Dlss off -WarmUsed -More 'VICTORY_PRELOAD_FILES=,VICTORY_UAV_POOL_MB=32'
            $LASTEXITCODE | Should Be 0
            ($output -join "`n") | Should Match '(?m)^VICTORY_PRELOAD_FILES=<unset>$'
            ($output -join "`n") | Should Match '(?m)^VICTORY_PRELOAD_JOBS=2$'
            ($output -join "`n") | Should Match '(?m)^VICTORY_UAV_POOL_MB=32$'
            ($output -join "`n") | Should Match '(?m)^args: warm --used --jobs 2$'

            Set-Content (Join-Path $homeDir 'victory-settings.txt') 'VICTORY_UAV_POOL_MB=48' -Encoding ASCII
            $defaultMenu = Join-Path $fixture 'victory-settings.txt'
            Set-Content $defaultMenu 'VICTORY_UAV_POOL_MB=32' -Encoding ASCII
            $output = & powershell -NoProfile -ExecutionPolicy Bypass -File $launcher -Exe $game -Dlss off -WarmUsed -More 'VICTORY_HOME='
            $LASTEXITCODE | Should Be 0
            ($output -join "`n") | Should Match '(?m)^VICTORY_HOME=<unset>$'
            ($output -join "`n") | Should Match ('(?m)^VICTORY_MENU_FILE=' + [regex]::Escape($defaultMenu) + '$')
            ($output -join "`n") | Should Match '(?m)^VICTORY_UAV_POOL_MB=32$'

            $bindings = Join-Path $homeDir 'bindings.ini'
            Set-Content $bindings 'placeholder' -Encoding ASCII
            Push-Location -LiteralPath $homeDir
            try {
                $output = & powershell -NoProfile -ExecutionPolicy Bypass -File $launcher -Exe $game -Dlss off -WarmUsed -More 'VICTORY_HOME=home,VICTORY_MNK=1'
                $LASTEXITCODE | Should Be 0
            } finally { Pop-Location }
            ($output -join "`n") | Should Match ('(?m)^VICTORY_HOME=' + [regex]::Escape($homeDir) + '$')
            ($output -join "`n") | Should Match ('(?m)^VICTORY_MENU_FILE=' + [regex]::Escape((Join-Path $homeDir 'victory-settings.txt')) + '$')
            ($output -join "`n") | Should Match ('(?m)^VICTORY_MNK_BINDINGS=' + [regex]::Escape($bindings) + '$')
            ($output -join "`n") | Should Match '(?m)^VICTORY_UAV_POOL_MB=48$'
        } finally {
            foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
        }
    }
}
