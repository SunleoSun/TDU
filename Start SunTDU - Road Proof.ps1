$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$gameDir = Join-Path $root 'game'
$gameExe = Join-Path $gameDir 'TestDriveUnlimited.exe'
$proxySource = Join-Path $root 'target\i686-pc-windows-msvc\debug\suntdu_d3d9_probe.dll'
$proxyTarget = Join-Path $gameDir 'd3d9.dll'
$launcher = Join-Path $root 'Start TDU - Windows 11.ps1'
$runtimeLog = Join-Path $env:TEMP 'suntdu-runtime.log'
$expectedExe = '1408778de813902587ad83438bce52a606f8895c5d74478762ad1c9cf92d5a96'

function Assert-IdleGame {
    if (Get-Process -Name TestDriveUnlimited -ErrorAction SilentlyContinue) {
        throw 'Close the existing Test Drive Unlimited normally before starting Road Proof. No process was stopped.'
    }
}
Assert-IdleGame
if (Test-Path -LiteralPath $proxyTarget) {
    throw 'Refusing to overwrite existing game\d3d9.dll. Remove or relocate it first.'
}
if ((Get-FileHash -LiteralPath $gameExe -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedExe) {
    throw 'Unsupported TestDriveUnlimited.exe: Road Proof requires the verified local retail 1.66A executable.'
}
foreach ($flag in @('SUNTDU_ROAD_ZONE_OBSERVE', 'SUNTDU_RETAIL_WORLD_VIEWER',
    'SUNTDU_RETAIL_CAMERA_CONTROL', 'SUNTDU_D3D9_ALLOC_PROBE', 'SUNTDU_D3D9_UPLOAD_PROBE',
    'SUNTDU_D3D9_BIND_PROBE')) {
    if (-not [string]::IsNullOrEmpty([Environment]::GetEnvironmentVariable($flag, 'Process'))) {
        throw "Conflicting environment variable: $flag. Run Road Proof independently."
    }
}
$previous = @{}
foreach ($flag in @('SUNTDU_ROAD_DETAIL_PROOF', 'SUNTDU_BACKBUFFER_WIDTH', 'SUNTDU_BACKBUFFER_HEIGHT')) {
    $previous[$flag] = [Environment]::GetEnvironmentVariable($flag, 'Process')
}
$ownedProxy = $false
$proxyHash = $null
$game = $null
Push-Location -LiteralPath $root
try {
    & cargo build --offline --target i686-pc-windows-msvc -p suntdu-d3d9-probe
    if ($LASTEXITCODE -ne 0) { throw 'Failed to build the SunTDU x86 runtime proxy.' }
    Assert-IdleGame
    if (Test-Path -LiteralPath $proxyTarget) { throw 'An existing proxy appeared during the build; not overwritten.' }
    $proxyHash = (Get-FileHash -LiteralPath $proxySource -Algorithm SHA256).Hash
    [IO.File]::Copy($proxySource, $proxyTarget, $false)
    $ownedProxy = $true
    if ((Get-FileHash -LiteralPath $proxyTarget -Algorithm SHA256).Hash -ne $proxyHash) {
        throw 'Temporary proxy readback differs from the build.'
    }
    Add-Type -AssemblyName System.Windows.Forms
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    [Environment]::SetEnvironmentVariable('SUNTDU_ROAD_DETAIL_PROOF', '1', 'Process')
    [Environment]::SetEnvironmentVariable('SUNTDU_BACKBUFFER_WIDTH', [string]$screen.Width, 'Process')
    [Environment]::SetEnvironmentVariable('SUNTDU_BACKBUFFER_HEIGHT', [string]$screen.Height, 'Process')
    Write-Host "SunTDU render backbuffer: $($screen.Width)x$($screen.Height)"
    Assert-IdleGame
    $game = Start-Process -FilePath $gameExe -ArgumentList '-w' -WorkingDirectory $gameDir -PassThru
    # The normal launcher only decorates this already-owned child. Its default
    # process-restart behavior is not invoked by Road Proof.
    & $launcher -OwnedGame $game
    Write-Host 'SunTDU road proof is active. Enter the world and inspect pavement.'
    Write-Host 'Expected proof texture: orange/blue checkerboard on all resolved ROAD DETAIL variants.'
    Write-Host "Runtime log: $runtimeLog"
    Write-Host 'Close this game normally; the launcher will remove its verified temporary proxy.'
    $game.WaitForExit()
    if ($game.ExitCode -ne 0) { throw "Game exited with code $($game.ExitCode); Road Proof did not complete normally." }
}
finally {
    foreach ($flag in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($flag, $previous[$flag], 'Process')
    }
    if ($ownedProxy -and (Test-Path -LiteralPath $proxyTarget)) {
        if (Get-Process -Name TestDriveUnlimited -ErrorAction SilentlyContinue) {
            Write-Warning 'A TDU process is still running; the temporary proxy was preserved.'
        } else {
            for ($attempt = 0; $attempt -lt 20 -and (Test-Path -LiteralPath $proxyTarget); $attempt++) {
                try {
                    if ((Get-FileHash -LiteralPath $proxyTarget -Algorithm SHA256).Hash -ne $proxyHash) {
                        Write-Warning 'The proxy changed after copy; it was preserved.'
                        break
                    }
                    Remove-Item -LiteralPath $proxyTarget -ErrorAction Stop
                } catch {
                    Start-Sleep -Milliseconds 100
                }
            }
        }
    } elseif (-not $ownedProxy -and (Test-Path -LiteralPath $proxyTarget)) {
        Write-Warning 'A proxy exists but this launcher has not verified ownership; it was left untouched.'
    }
    Pop-Location
    if ($ownedProxy -and (Test-Path -LiteralPath $proxyTarget)) {
        throw 'The temporary proxy could not be safely removed. It remains in game\d3d9.dll.'
    }
}
