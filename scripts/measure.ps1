<#
.SYNOPSIS
    Measures Oxward's memory and CPU use over a fixed window and prints a summary table.

.DESCRIPTION
    Oxward's selling point is low RAM, so this script makes the measurement repeatable.

    Unless -NoBuild is given, it runs "cargo build --release" in the repo root and stops
    if the build fails. It then starts target/release/oxward.exe with stdout and stderr
    redirected to log files in $env:TEMP (oxward-measure.out.log and oxward-measure.err.log),
    waits about 2 seconds for startup, and samples the process with Get-Process every
    -Interval seconds for -Seconds seconds (working set, private working set, private
    memory, total CPU time). "Private WS" is what Task Manager shows as "Memory"; the full
    working set also counts shared Windows DLL pages.

    At the end it prints peak and average working set, peak private memory, average CPU %,
    the sample count, the Oxward version and today's date, ready to paste into the README.
    If Oxward exits early, it reports that, shows the tail of both logs and exits non-zero.
    The process it started is always stopped by its process id. No other process is touched.

    Two scenarios to measure, and label each README result with the one it came from:

    1. League closed. Make sure the League client is not running, then run the script.
       Oxward sits waiting for the client. This is the idle baseline.

    2. League open in the lobby. Start the League client, log in and get to the lobby
       (not champ select). Then run the script. This measures Oxward while the League
       client is running and it is connected to it.

    Use a longer window for the lobby case so the average is meaningful (for example
    -Seconds 300).

.PARAMETER Seconds
    How long to sample, in seconds. Default 60.

.PARAMETER Interval
    Seconds between samples. Default 1.

.PARAMETER NoBuild
    Skip "cargo build --release" and measure the existing target/release/oxward.exe.

.PARAMETER Arguments
    One string of arguments for oxward.exe, for example to measure the window on a
    replayed champ select instead of the waiting screen. Relative paths are resolved
    from the repo root. With an absolute path, write -Arguments:"..." (with the
    colon): otherwise pwsh -File reads "--replay C:..." as a parameter name.

.EXAMPLE
    pwsh -NoProfile -File scripts/measure.ps1

    League closed: builds the release binary and samples for 60 seconds at 1 second intervals.

.EXAMPLE
    pwsh -NoProfile -File scripts/measure.ps1 -Seconds 300 -Interval 2 -NoBuild

    League open in the lobby: samples for 5 minutes every 2 seconds, using the binary already built.

.EXAMPLE
    pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo"

    The window on a replayed ARAM champ select with demo player data; League can stay closed.

.EXAMPLE
    pwsh -NoProfile -File scripts/measure.ps1 -Seconds 8

    Quick smoke test of the script itself.
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 86400)]
    [int]$Seconds = 60,

    [ValidateRange(0.1, 3600)]
    [double]$Interval = 1,

    [switch]$NoBuild,

    [string]$Arguments = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot       = Split-Path -Parent $PSScriptRoot
$exePath        = Join-Path $repoRoot 'target/release/oxward.exe'
$outLog         = Join-Path $env:TEMP 'oxward-measure.out.log'
$errLog         = Join-Path $env:TEMP 'oxward-measure.err.log'
$startupSeconds = 2

function Show-LogTail {
    foreach ($log in @($outLog, $errLog)) {
        Write-Host "--- last lines of $log ---"
        if (Test-Path -LiteralPath $log) {
            Get-Content -LiteralPath $log -Tail 20 | ForEach-Object { Write-Host "  $_" }
        }
        else {
            Write-Host '  (no log file)'
        }
    }
}

function Get-OxwardVersion {
    foreach ($file in @((Join-Path $repoRoot 'crates/oxward/Cargo.toml'), (Join-Path $repoRoot 'Cargo.toml'))) {
        if (Test-Path -LiteralPath $file) {
            $match = Select-String -LiteralPath $file -Pattern '^\s*version\s*=\s*"([^"]+)"' | Select-Object -First 1
            if ($match) {
                return $match.Matches[0].Groups[1].Value
            }
        }
    }
    return 'unknown'
}

$proc     = $null
$exitCode = 0

try {
    if (-not $NoBuild) {
        Write-Host "Building release binary: cargo build --release (in $repoRoot)"
        Push-Location $repoRoot
        try {
            & cargo build --release
            if ($LASTEXITCODE -ne 0) {
                throw "cargo build --release failed (exit code $LASTEXITCODE)."
            }
        }
        finally {
            Pop-Location
        }
    }

    if (-not (Test-Path -LiteralPath $exePath)) {
        throw "Binary not found: $exePath. Run without -NoBuild to build it first."
    }

    Write-Host "Starting $exePath"
    Write-Host "  stdout log: $outLog"
    Write-Host "  stderr log: $errLog"

    $startArgs = @{
        FilePath               = $exePath
        PassThru               = $true
        NoNewWindow            = $true
        WorkingDirectory       = $repoRoot
        RedirectStandardOutput = $outLog
        RedirectStandardError  = $errLog
    }
    if ($Arguments) {
        Write-Host "  arguments: $Arguments"
        $startArgs.ArgumentList = $Arguments
    }
    $proc = Start-Process @startArgs

    Start-Sleep -Seconds $startupSeconds

    if ($null -eq (Get-Process -Id $proc.Id -ErrorAction SilentlyContinue)) {
        $proc.WaitForExit(1000) | Out-Null
        throw "oxward.exe exited during startup (exit code $($proc.ExitCode))."
    }

    $samples    = [System.Collections.Generic.List[object]]::new()
    $clock      = [System.Diagnostics.Stopwatch]::StartNew()
    $intervalMs = [int][math]::Round($Interval * 1000)
    $exitedEarly = $false
    $cim        = New-CimSession

    while ($true) {
        $sampleStart = $clock.Elapsed.TotalMilliseconds
        $p = Get-Process -Id $proc.Id -ErrorAction SilentlyContinue
        if ($null -eq $p) {
            $exitedEarly = $true
            break
        }

        $samples.Add([pscustomobject]@{
            T    = $clock.Elapsed.TotalSeconds
            WS   = $p.WorkingSet64
            Priv = $p.PrivateMemorySize64
            CPU  = $p.TotalProcessorTime.TotalSeconds
            # Task Manager's "Memory" column. Read through WMI, whose class and
            # property names are not translated on non-English Windows.
            PWS  = (Get-CimInstance -CimSession $cim Win32_PerfRawData_PerfProc_Process -Filter "IDProcess = $($proc.Id)").WorkingSetPrivate
        })

        $elapsed = $clock.Elapsed.TotalSeconds
        Write-Progress -Activity 'Measuring oxward' `
            -Status ('{0:N0}/{1} s, {2} samples, working set {3:N1} MB' -f $elapsed, $Seconds, $samples.Count, ($p.WorkingSet64 / 1MB)) `
            -PercentComplete ([math]::Min(100, $elapsed / $Seconds * 100))

        if ($elapsed -ge $Seconds) {
            break
        }
        # The WMI query takes ~150 ms; keep the interval steady anyway.
        $spent = $clock.Elapsed.TotalMilliseconds - $sampleStart
        Start-Sleep -Milliseconds ([math]::Max(0, [int]($intervalMs - $spent)))
    }

    Write-Progress -Activity 'Measuring oxward' -Completed

    if ($exitedEarly) {
        $proc.WaitForExit(1000) | Out-Null
        Write-Host "oxward.exe exited early after $($samples.Count) sample(s) (exit code $($proc.ExitCode))." -ForegroundColor Red
        Show-LogTail
        throw 'oxward.exe exited before the measurement window ended.'
    }

    $n         = $samples.Count
    $peakWS    = ($samples | Measure-Object -Property WS -Maximum).Maximum
    $avgWS     = ($samples | Measure-Object -Property WS -Average).Average
    $peakPriv  = ($samples | Measure-Object -Property Priv -Maximum).Maximum
    $peakPWS   = ($samples | Measure-Object -Property PWS -Maximum).Maximum
    $cores     = [Environment]::ProcessorCount
    $wall      = $samples[$n - 1].T - $samples[0].T
    $cpuDelta  = $samples[$n - 1].CPU - $samples[0].CPU
    $cpuText   = 'n/a (fewer than 2 samples)'
    if ($wall -gt 0) {
        $cpuText = ('{0:N2}' -f ($cpuDelta / $wall / $cores * 100))
    }

    $rows = @(
        [pscustomobject]@{ Metric = 'Date';                    Value = (Get-Date -Format 'yyyy-MM-dd') }
        [pscustomobject]@{ Metric = 'Oxward version';          Value = (Get-OxwardVersion) }
        [pscustomobject]@{ Metric = 'Arguments';               Value = $(if ($Arguments) { $Arguments } else { '(none)' }) }
        [pscustomobject]@{ Metric = 'Window (s)';              Value = ('{0:N1}' -f $wall) }
        [pscustomobject]@{ Metric = 'Samples';                 Value = $n }
        [pscustomobject]@{ Metric = 'Logical processors';      Value = $cores }
        [pscustomobject]@{ Metric = 'Peak private WS (MB)';    Value = ('{0:N1}' -f ($peakPWS / 1MB)) }
        [pscustomobject]@{ Metric = 'Peak working set (MB)';   Value = ('{0:N1}' -f ($peakWS / 1MB)) }
        [pscustomobject]@{ Metric = 'Avg working set (MB)';    Value = ('{0:N1}' -f ($avgWS / 1MB)) }
        [pscustomobject]@{ Metric = 'Peak private mem (MB)';   Value = ('{0:N1}' -f ($peakPriv / 1MB)) }
        [pscustomobject]@{ Metric = 'Avg CPU (%)';             Value = $cpuText }
    )

    Write-Host ''
    Write-Host 'Oxward measurement (copy into README):'
    $rows | Format-Table -AutoSize | Out-Host
}
catch {
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    $exitCode = 1
}
finally {
    if ((Test-Path variable:cim) -and $null -ne $cim) {
        Remove-CimSession $cim -ErrorAction SilentlyContinue
    }
    if ($null -ne $proc) {
        Stop-Process -Id $proc.Id -ErrorAction SilentlyContinue
    }
}

exit $exitCode
