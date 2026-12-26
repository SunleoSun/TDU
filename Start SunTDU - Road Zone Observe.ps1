$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$gameDir = Join-Path $root 'game'
$gameExe = Join-Path $gameDir 'TestDriveUnlimited.exe'
$proxySource = Join-Path $root 'target\i686-pc-windows-msvc\debug\suntdu_d3d9_probe.dll'
$proxyTarget = Join-Path $gameDir 'd3d9.dll'
$expectedExe = '1408778de813902587ad83438bce52a606f8895c5d74478762ad1c9cf92d5a96'
$logName = "suntdu-road-zone-observe-$(Get-Date -Format yyyyMMdd-HHmmss)-$PID.log"
$runtimeLog = Join-Path ([IO.Path]::GetTempPath()) $logName
$proxyLog = Join-Path ([IO.Path]::GetTempPath()) ($logName -replace '\.log$', '-proxy.log')

function Assert-IdleGame {
    if (Get-Process -Name TestDriveUnlimited -ErrorAction SilentlyContinue) {
        throw 'Close the existing Test Drive Unlimited normally before starting this diagnostic. No process was stopped.'
    }
}
Assert-IdleGame
if (Test-Path -LiteralPath $proxyTarget) {
    throw 'Refusing to overwrite an existing game\d3d9.dll.'
}
if ((Get-FileHash -LiteralPath $gameExe -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedExe) {
    throw 'Unsupported TestDriveUnlimited.exe: this diagnostic requires the verified local retail 1.66A executable.'
}
foreach ($flag in @('SUNTDU_ROAD_DETAIL_PROOF', 'SUNTDU_RETAIL_WORLD_VIEWER',
    'SUNTDU_RETAIL_CAMERA_CONTROL', 'SUNTDU_D3D9_ALLOC_PROBE', 'SUNTDU_D3D9_UPLOAD_PROBE',
    'SUNTDU_D3D9_BIND_PROBE', 'SUNTDU_BACKBUFFER_WIDTH', 'SUNTDU_BACKBUFFER_HEIGHT')) {
    if (-not [string]::IsNullOrEmpty([Environment]::GetEnvironmentVariable($flag, 'Process'))) {
        throw "Conflicting environment variable: $flag. Run the independent road observer without other diagnostic modes."
    }
}
if ((Test-Path -LiteralPath $runtimeLog) -or (Test-Path -LiteralPath $proxyLog)) {
    throw "Refusing to overwrite an existing diagnostic log: $runtimeLog or $proxyLog"
}

$previousObserve = [Environment]::GetEnvironmentVariable('SUNTDU_ROAD_ZONE_OBSERVE', 'Process')
$previousLog = [Environment]::GetEnvironmentVariable('SUNTDU_ROAD_ZONE_LOG_NAME', 'Process')
$ownedProxy = $false
$proxyHash = $null
$game = $null

Push-Location -LiteralPath $root
try {
    & cargo build --offline --target i686-pc-windows-msvc -p suntdu-d3d9-probe
    if ($LASTEXITCODE -ne 0) { throw 'SunTDU x86 proxy build failed.' }
    Assert-IdleGame
    if (Test-Path -LiteralPath $proxyTarget) { throw 'An existing proxy appeared during the build; not overwritten.' }
    $proxyHash = (Get-FileHash -LiteralPath $proxySource -Algorithm SHA256).Hash
    # The false argument gives an exclusive, no-overwrite copy. We own the
    # destination only after a successful Copy, never an unexpected file.
    [IO.File]::Copy($proxySource, $proxyTarget, $false)
    $ownedProxy = $true
    if ((Get-FileHash -LiteralPath $proxyTarget -Algorithm SHA256).Hash -ne $proxyHash) {
        throw 'Temporary proxy readback differs from the build.'
    }
    Assert-IdleGame
    [Environment]::SetEnvironmentVariable('SUNTDU_ROAD_ZONE_OBSERVE', '1', 'Process')
    [Environment]::SetEnvironmentVariable('SUNTDU_ROAD_ZONE_LOG_NAME', $logName, 'Process')
    Write-Host 'LOG ONLY: roads are intentionally unchanged. Enter the world, drive/view a few roads, then close normally.'
    Write-Host "Runtime log: $runtimeLog"
    Write-Host "Proxy log: $proxyLog"
    # Same verified game executable and -w startup argument as the normal Windows
    # 11 launcher, without that launcher's unconditional Stop-Process.
    $game = Start-Process -FilePath $gameExe -ArgumentList '-w' -WorkingDirectory $gameDir -PassThru
    $game.WaitForExit()
    if ($game.ExitCode -ne 0) { throw "Game exited with code $($game.ExitCode); never interpret this as a successful proof." }
}
finally {
    [Environment]::SetEnvironmentVariable('SUNTDU_ROAD_ZONE_OBSERVE', $previousObserve, 'Process')
    [Environment]::SetEnvironmentVariable('SUNTDU_ROAD_ZONE_LOG_NAME', $previousLog, 'Process')
    if ($ownedProxy -and (Test-Path -LiteralPath $proxyTarget)) {
        if (Get-Process -Name TestDriveUnlimited -ErrorAction SilentlyContinue) {
            Write-Warning 'A TDU process is still running. The temporary proxy was preserved; close TDU normally before removing it.'
        } else {
            for ($attempt = 0; $attempt -lt 20 -and (Test-Path -LiteralPath $proxyTarget); $attempt++) {
                try {
                    if ((Get-FileHash -LiteralPath $proxyTarget -Algorithm SHA256).Hash -ne $proxyHash) {
                        Write-Warning 'The proxy changed after copy. It was preserved instead of deleting an unverified file.'
                        break
                    }
                    Remove-Item -LiteralPath $proxyTarget -ErrorAction Stop
                } catch {
                    Start-Sleep -Milliseconds 100
                }
            }
            if (Test-Path -LiteralPath $proxyTarget) {
                Write-Warning 'The temporary proxy could not be safely removed. It remains in game\d3d9.dll.'
            }
        }
    } elseif (-not $ownedProxy -and (Test-Path -LiteralPath $proxyTarget)) {
        Write-Warning 'A proxy exists but this launcher has not verified ownership. It was left untouched.'
    }
    Pop-Location
    if (Test-Path -LiteralPath $runtimeLog) {
        Write-Host "Observation log saved: $runtimeLog"
    } else {
        Write-Warning "No fresh observation log was created: $runtimeLog"
    }
    if (Test-Path -LiteralPath $proxyLog) { Write-Host "Proxy log saved: $proxyLog" }
    if ($ownedProxy -and (Test-Path -LiteralPath $proxyTarget)) {
        throw 'The temporary proxy could not be safely removed. It remains in game\d3d9.dll.'
    }
}
