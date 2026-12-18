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

    To watch spikes over time (a hand test where the window is dragged or resized), add
    -Csv <file>: every sample is then also appended to that file, one line each, so the
    timestamps can be lined up with oxward.log (release builds log to
    %LOCALAPPDATA%\Oxward\oxward.log, in UTC). Sample fast with -Interval 0.25. The WMI
    query behind "private working set" takes about 150 ms, so add -NoPrivateWs for fast
    sampling; its CSV column is then left empty.

    Environment variables set in the calling shell reach oxward.exe (Start-Process passes
    them on), for example RUST_LOG=oxward=info,oxward_ui=debug for the resize log.

.PARAMETER Seconds
    How long to sample, in seconds. Default 60.

.PARAMETER Interval
    Seconds between samples, fractions allowed (0.1 to 3600; 0.25 samples four times a
    second). Default 1.

.PARAMETER NoBuild
    Skip "cargo build --release" and measure the existing target/release/oxward.exe.

.PARAMETER Csv
    Append every sample to this file as a CSV line, after a header row (written only when
    the file is new or empty, so one file can collect several runs). Columns:
    elapsed_s (since sampling began, 2 decimals), utc (ISO 8601, milliseconds),
    working_set_mb, private_mb (PrivateMemorySize64), peak_private_mb
    (PeakPagedMemorySize64, the peak commit the OS tracked itself, so it also catches
    spikes between two samples), private_ws_mb (Task Manager's Memory; empty with
    -NoPrivateWs) and cpu_s (total CPU time). Numbers use "." as the decimal separator
    whatever the system language. A relative path is relative to the current directory.

.PARAMETER NoPrivateWs
    Skip the WMI query for the private working set (about 150 ms a sample), so that fast
    intervals hold. The Private WS column of the CSV is left empty and the summary says
    n/a.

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

.EXAMPLE
    pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv baseline.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"

    A hand test: the replay window sampled four times a second into baseline.csv, while
    you resize the window with the mouse.
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 86400)]
    [int]$Seconds = 60,

    [ValidateRange(0.1, 3600)]
    [double]$Interval = 1,

    [switch]$NoBuild,

    [string]$Arguments = '',

    [string]$Csv = '',

    [switch]$NoPrivateWs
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

# Numbers in the CSV always use "." as the decimal separator, whatever the system language.
function Format-Invariant([double]$Value, [string]$Format) {
    return $Value.ToString($Format, [System.Globalization.CultureInfo]::InvariantCulture)
}

$csvHeader = 'elapsed_s,utc,working_set_mb,private_mb,peak_private_mb,private_ws_mb,cpu_s'

$proc      = $null
$csvWriter = $null
$exitCode  = 0

try {
    # Opened first, so a bad path fails before a long build. The file is shared for reading,
    # so it can be watched with Get-Content -Wait while the test runs.
    if ($Csv) {
        $csvPath = $PSCmdlet.GetUnresolvedProviderPathFromPSPath($Csv)
        $csvDir  = Split-Path -Parent $csvPath
        if ($csvDir -and -not (Test-Path -LiteralPath $csvDir)) {
            New-Item -ItemType Directory -Path $csvDir | Out-Null
        }
        $csvHasHeader = (Test-Path -LiteralPath $csvPath) -and ((Get-Item -LiteralPath $csvPath).Length -gt 0)
        $csvStream = [System.IO.FileStream]::new($csvPath, [System.IO.FileMode]::Append,
            [System.IO.FileAccess]::Write, [System.IO.FileShare]::ReadWrite)
        $csvWriter = [System.IO.StreamWriter]::new($csvStream, [System.Text.UTF8Encoding]::new($false))
        $csvWriter.AutoFlush = $true
        if (-not $csvHasHeader) {
            $csvWriter.WriteLine($csvHeader)
        }
        Write-Host "Writing every sample to $csvPath"
    }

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
    $cim        = $null
    if (-not $NoPrivateWs) {
        $cim = New-CimSession
    }

    while ($true) {
        $sampleStart = $clock.Elapsed.TotalMilliseconds
        $p = Get-Process -Id $proc.Id -ErrorAction SilentlyContinue
        if ($null -eq $p) {
            $exitedEarly = $true
            break
        }

        $sample = [pscustomobject]@{
            T        = $clock.Elapsed.TotalSeconds
            Utc      = [DateTime]::UtcNow
            WS       = $p.WorkingSet64
            Priv     = $p.PrivateMemorySize64
            # The peak the OS tracked itself, so it catches spikes between two samples.
            PeakPriv = $p.PeakPagedMemorySize64
            CPU      = $p.TotalProcessorTime.TotalSeconds
            PWS      = $null
        }
        if (-not $NoPrivateWs) {
            # Task Manager's "Memory" column. Read through WMI, whose class and
            # property names are not translated on non-English Windows.
            $sample.PWS = (Get-CimInstance -CimSession $cim Win32_PerfRawData_PerfProc_Process -Filter "IDProcess = $($proc.Id)").WorkingSetPrivate
        }
        $samples.Add($sample)

        if ($null -ne $csvWriter) {
            $pwsField = ''
            if ($null -ne $sample.PWS) {
                $pwsField = Format-Invariant ($sample.PWS / 1MB) 'F1'
            }
            $csvWriter.WriteLine(@(
                (Format-Invariant $sample.T 'F2')
                $sample.Utc.ToString('yyyy-MM-ddTHH:mm:ss.fffZ', [System.Globalization.CultureInfo]::InvariantCulture)
                (Format-Invariant ($sample.WS / 1MB) 'F1')
                (Format-Invariant ($sample.Priv / 1MB) 'F1')
                (Format-Invariant ($sample.PeakPriv / 1MB) 'F1')
                $pwsField
                (Format-Invariant $sample.CPU 'F2')
            ) -join ',')
        }

        $elapsed = $clock.Elapsed.TotalSeconds
        Write-Progress -Activity 'Measuring oxward' `
            -Status ('{0:N0}/{1} s, {2} samples, working set {3:N1} MB' -f $elapsed, $Seconds, $samples.Count, ($p.WorkingSet64 / 1MB)) `
            -PercentComplete ([math]::Min(100, $elapsed / $Seconds * 100))

        if ($elapsed -ge $Seconds) {
            break
        }
        # The WMI query (unless -NoPrivateWs) takes ~150 ms; keep the interval steady anyway.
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
    $peakOsPriv = ($samples | Measure-Object -Property PeakPriv -Maximum).Maximum
    $peakPWSText = 'n/a (-NoPrivateWs)'
    if (-not $NoPrivateWs) {
        $peakPWSText = ('{0:N1}' -f ((($samples | Measure-Object -Property PWS -Maximum).Maximum) / 1MB))
    }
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
        [pscustomobject]@{ Metric = 'Peak private WS (MB)';    Value = $peakPWSText }
        [pscustomobject]@{ Metric = 'Peak working set (MB)';   Value = ('{0:N1}' -f ($peakWS / 1MB)) }
        [pscustomobject]@{ Metric = 'Avg working set (MB)';    Value = ('{0:N1}' -f ($avgWS / 1MB)) }
        [pscustomobject]@{ Metric = 'Peak private mem (MB)';   Value = ('{0:N1}' -f ($peakPriv / 1MB)) }
        [pscustomobject]@{ Metric = 'Peak private bytes, OS (MB)'; Value = ('{0:N1}' -f ($peakOsPriv / 1MB)) }
        [pscustomobject]@{ Metric = 'Avg CPU (%)';             Value = $cpuText }
    )
    if ($Csv) {
        $rows += [pscustomobject]@{ Metric = 'CSV';              Value = $csvPath }
    }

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
    if ($null -ne $csvWriter) {
        $csvWriter.Dispose()
    }
    if ($null -ne $proc) {
        Stop-Process -Id $proc.Id -ErrorAction SilentlyContinue
    }
}

exit $exitCode
