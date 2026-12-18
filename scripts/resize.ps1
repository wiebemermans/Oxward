<#
.SYNOPSIS
    Resizes the running Oxward window by script and puts it back, to reproduce the resize memory spike (worst case) without a mouse.

.DESCRIPTION
    While the window is resized, the graphics driver keeps about 1 MB per frame drawn at
    a new size, so private bytes climb to hundreds of MB and are freed some 10 to 26 s
    after the last resize. This is a known limitation; see the backlog item "Memory spike
    while resizing the window" in docs/ROADMAP.md for the numbers and the fix options.
    This script makes the test repeatable. It grows the window of a running Oxward in
    -Steps steps of -StepX by -StepY pixels, -DelayMs apart, with user32 SetWindowPos
    (flags SWP_NOMOVE, SWP_NOZORDER and SWP_NOACTIVATE: the position, the z-order and
    the focus are left alone). Unless -NoShrink is given, it then goes back to the
    original size in the same steps, in reverse. So the size that eframe saves to
    %APPDATA%\Oxward\window.ron ends where it started, and every run starts from the
    same size. If the script is stopped with Ctrl+C in between, it still puts the
    original size back.

    This is a scripted resize, not a mouse drag. Windows' modal size loop and
    WM_SIZING are not involved. Oxward resizes in steps of 16 points when the window is
    dragged with the mouse (winit applies those resize increments only in WM_SIZING),
    and a scripted SetWindowPos resize bypasses them, so this script measures the worst
    case: every size it sets gets its own frames. The memory follows the number of frames
    drawn at a new size, so the default 30 steps out and back (about 3 s) gave 226 to
    249 MB, and a 20 s corner drag by hand 642 MB without the steps and 397 MB with them.

    Which process: -ProcessId, or else the one running oxward process. With none, or with
    more than one (it lists their PIDs), the script stops with a message. A process that
    is not called oxward is refused. It touches only the window of that one process and
    never starts or stops any process, so the process (and the sampler that started it)
    must already be running. It waits up to -WaitSeconds for the window to be visible (a
    window hidden in the tray has none), then -SettleSeconds more, and stops with a
    message if the process exits meanwhile or during the run. A minimized or maximized
    window is refused.

    Sizes are physical pixels of the whole window, frame included, so a bit bigger than
    the inner size that oxward.log reports. The script switches itself to per-monitor
    DPI awareness for the run (and back at the end): otherwise Windows scales every size
    by the screen's scale for a DPI-unaware host such as pwsh.exe, and a step of 6 pixels
    would be 12 at 200 %. It prints the size before, at the largest and after, and the UTC
    time (ISO 8601, milliseconds) of the first step, the largest and the last step,
    in the same form as the utc column of scripts/measure.ps1 -Csv, so the run lines up
    with the CSV and with oxward.log (also UTC). If the window doesn't end at its
    original size (something else resized it, or it can't be that small), it says so and
    exits non-zero.

    Use it next to measure.ps1: measure.ps1 in one terminal (it starts the replay window and
    samples it), resize.ps1 in a second terminal once the window is up:

        pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv target\spike\resize.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"
        pwsh -NoProfile -File scripts/resize.ps1

    The window is up about 2 s after measure.ps1 starts; resize.ps1 then settles for 3 s
    and resizes for about 3 s (60 SetWindowPos calls, on average 48 ms apart on the
    test machine). The rest of the 60 s shows how the memory falls back. Run Oxward with
    RUST_LOG=oxward=info,oxward_ui=debug to get the resize log, and copy oxward.log away
    when the run is over (the next start moves it to oxward.old.log). The log's
    "Resize burst over" line gives the frames and sizes of the run.

.PARAMETER ProcessId
    The id of the oxward process whose window to resize. Default: the one running oxward
    process. Refused when the process is not called oxward.

.PARAMETER Steps
    How many steps to grow in. Going back takes as many again. Default 30.

.PARAMETER StepX
    Pixels of width added per step (0 to 1000). Default 6. -StepX and -StepY can't both be 0.

.PARAMETER StepY
    Pixels of height added per step (0 to 1000). Default 4.

.PARAMETER DelayMs
    Milliseconds to sleep after each step (0 to 60000). Default 30. The real time
    between steps is a little longer: Start-Sleep rounds up and SetWindowPos waits for
    the window.

.PARAMETER NoShrink
    Stay at the largest size instead of going back. The window then keeps that size and
    eframe saves it, so later runs start from it.

.PARAMETER WaitSeconds
    How long to wait for the window to appear (1 to 3600 s). Default 15.

.PARAMETER SettleSeconds
    How long to wait after the window has appeared before the first step (0 to 600 s),
    so that the first frames and the sampler's baseline are done. Default 3.

.EXAMPLE
    pwsh -NoProfile -File scripts/resize.ps1

    Grows the window of the one running oxward by 30 steps of 6 x 4 pixels, 30 ms apart, and
    shrinks it back.

.EXAMPLE
    pwsh -NoProfile -File scripts/resize.ps1 -StepX 12 -StepY 8

    Twice the default step: 30 steps of 12 x 8 pixels (+360 x +240), which is what the
    2026-12-18 smoke test did on the 200 % screen.

.EXAMPLE
    pwsh -NoProfile -File scripts/resize.ps1 -ProcessId 12345 -Steps 60 -DelayMs 15 -NoShrink

    A longer, faster resize of one chosen process, left at the largest size.
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 2147483647)]
    [int]$ProcessId,

    [ValidateRange(1, 10000)]
    [int]$Steps = 30,

    [ValidateRange(0, 1000)]
    [int]$StepX = 6,

    [ValidateRange(0, 1000)]
    [int]$StepY = 4,

    [ValidateRange(0, 60000)]
    [int]$DelayMs = 30,

    [switch]$NoShrink,

    [ValidateRange(1, 3600)]
    [int]$WaitSeconds = 15,

    [ValidateRange(0, 600)]
    [int]$SettleSeconds = 3
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The type is added once per session: a second run, or a dot-sourced one, finds it there.
# The window is found by listing the process's windows, not with Process.MainWindowHandle,
# which can return winit's hidden 16 x 16 "Winit Thread Event Target" window while the
# real one isn't visible yet.
if (-not ('OxwardResize.Native' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

namespace OxwardResize
{
    public static class Native
    {
        [StructLayout(LayoutKind.Sequential)]
        private struct RECT { public int Left, Top, Right, Bottom; }

        private delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);

        [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr lParam);
        [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
        [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr hWnd, uint command);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool SetWindowPos(IntPtr hWnd, IntPtr insertAfter, int x, int y, int cx, int cy, uint flags);
        [DllImport("user32.dll")] private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

        [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr hWnd);
        [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
        [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr hWnd);

        private const uint GW_OWNER = 4;
        // SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
        private const uint FLAGS = 0x2 | 0x4 | 0x10;

        // The largest visible top-level window without an owner that belongs to the process,
        // or zero. The real window is far bigger than winit's helper windows.
        public static IntPtr FindWindow(uint processId)
        {
            IntPtr best = IntPtr.Zero;
            long bestArea = -1;
            EnumWindows(delegate (IntPtr h, IntPtr l)
            {
                uint pid;
                GetWindowThreadProcessId(h, out pid);
                if (pid != processId || !IsWindowVisible(h) || GetWindow(h, GW_OWNER) != IntPtr.Zero) return true;
                int w, hgt;
                if (!GetSize(h, out w, out hgt)) return true;
                long area = (long)w * hgt;
                if (area > bestArea) { bestArea = area; best = h; }
                return true;
            }, IntPtr.Zero);
            return best;
        }

        public static bool GetSize(IntPtr hWnd, out int width, out int height)
        {
            RECT r;
            bool ok = GetWindowRect(hWnd, out r);
            width = r.Right - r.Left;
            height = r.Bottom - r.Top;
            return ok;
        }

        // 0 when it worked, else the Win32 error code.
        public static int Resize(IntPtr hWnd, int width, int height)
        {
            if (SetWindowPos(hWnd, IntPtr.Zero, 0, 0, width, height, FLAGS)) return 0;
            int error = Marshal.GetLastWin32Error();
            return error == 0 ? -1 : error;
        }

        // Switches this thread to per-monitor DPI awareness (V2), so sizes are physical pixels.
        // Returns the previous context to give back to RestoreDpi, or zero (Windows before
        // 10 1703): then the sizes are in whatever scale the host process has.
        public static IntPtr UsePhysicalPixels()
        {
            try { return SetThreadDpiAwarenessContext(new IntPtr(-4)); }
            catch (EntryPointNotFoundException) { return IntPtr.Zero; }
        }

        public static void RestoreDpi(IntPtr previous)
        {
            if (previous == IntPtr.Zero) return;
            try { SetThreadDpiAwarenessContext(previous); }
            catch (EntryPointNotFoundException) { }
        }
    }
}
'@
}

function Format-Utc([DateTime]$Time) {
    return $Time.ToString('yyyy-MM-ddTHH:mm:ss.fffZ', [System.Globalization.CultureInfo]::InvariantCulture)
}

function Get-WindowSize([IntPtr]$Window) {
    $w = 0
    $h = 0
    if (-not [OxwardResize.Native]::GetSize($Window, [ref]$w, [ref]$h)) {
        throw 'The window is gone.'
    }
    return [pscustomobject]@{ Width = $w; Height = $h; Text = "$w x $h px" }
}

$exitCode    = 0
$dpiBefore   = [IntPtr]::Zero
$hwnd        = [IntPtr]::Zero
$proc        = $null
$original    = $null
$needRestore = $false

try {
    if ($StepX -eq 0 -and $StepY -eq 0) {
        throw '-StepX and -StepY cannot both be 0.'
    }

    if ($PSBoundParameters.ContainsKey('ProcessId')) {
        $proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
        if ($null -eq $proc) {
            throw "No process with id $ProcessId is running."
        }
        if ($proc.ProcessName -ne 'oxward') {
            throw "Process $ProcessId is '$($proc.ProcessName)', not oxward. Nothing was touched."
        }
    }
    else {
        $found = @(Get-Process -Name oxward -ErrorAction SilentlyContinue)
        if ($found.Count -eq 0) {
            throw 'No oxward process is running. Start it first (for example with scripts/measure.ps1), or give -ProcessId.'
        }
        if ($found.Count -gt 1) {
            throw "More than one oxward process is running (PIDs $(($found | ForEach-Object { $_.Id }) -join ', ')). Give -ProcessId to choose one."
        }
        $proc = $found[0]
    }

    $dpiBefore = [OxwardResize.Native]::UsePhysicalPixels()

    # Wait for the window.
    $deadline = [DateTime]::UtcNow.AddSeconds($WaitSeconds)
    while ($true) {
        if ($proc.HasExited) {
            throw "oxward (PID $($proc.Id)) exited while waiting for its window."
        }
        $hwnd = [OxwardResize.Native]::FindWindow([uint32]$proc.Id)
        if ($hwnd -ne [IntPtr]::Zero) {
            break
        }
        if ([DateTime]::UtcNow -ge $deadline) {
            throw "No visible window for oxward (PID $($proc.Id)) after $WaitSeconds s. Is it hidden in the tray, or running with --terminal?"
        }
        Start-Sleep -Milliseconds 200
    }
    Write-Host ('oxward PID {0}, window 0x{1:X}' -f $proc.Id, $hwnd.ToInt64())

    if ($SettleSeconds -gt 0) {
        Write-Host "Waiting $SettleSeconds s for the window to settle"
        Start-Sleep -Seconds $SettleSeconds
    }

    if ($proc.HasExited -or -not [OxwardResize.Native]::IsWindow($hwnd)) {
        throw "oxward (PID $($proc.Id)) exited before the first step."
    }
    if ([OxwardResize.Native]::IsIconic($hwnd)) {
        throw 'The window is minimized. Restore it first.'
    }
    if ([OxwardResize.Native]::IsZoomed($hwnd)) {
        throw 'The window is maximized. Restore it first.'
    }

    $original = Get-WindowSize $hwnd
    Write-Host "Before:        $($original.Text)"

    # The sizes to visit: grow to the largest, then back down to the original.
    $sizes = [System.Collections.Generic.List[object]]::new()
    for ($i = 1; $i -le $Steps; $i++) {
        $sizes.Add([pscustomobject]@{ Width = $original.Width + $StepX * $i; Height = $original.Height + $StepY * $i })
    }
    if (-not $NoShrink) {
        for ($i = $Steps - 1; $i -ge 0; $i--) {
            $sizes.Add([pscustomobject]@{ Width = $original.Width + $StepX * $i; Height = $original.Height + $StepY * $i })
        }
    }
    Write-Host "Resizing:      $Steps steps of +$StepX x +$StepY px, $DelayMs ms apart$(if ($NoShrink) { ', staying at the largest' } else { ', then back' })"

    $clock       = [System.Diagnostics.Stopwatch]::StartNew()
    $firstStep   = $null
    $largestAt   = $null
    $lastStep    = $null
    $largestSeen = $null
    $needRestore = -not $NoShrink

    for ($n = 0; $n -lt $sizes.Count; $n++) {
        $at = [DateTime]::UtcNow
        $win32Error = [OxwardResize.Native]::Resize($hwnd, $sizes[$n].Width, $sizes[$n].Height)
        if ($win32Error -ne 0) {
            if ($proc.HasExited) {
                $needRestore = $false
                throw "oxward (PID $($proc.Id)) exited during the run, at step $($n + 1) of $($sizes.Count)."
            }
            throw "SetWindowPos failed at step $($n + 1) of $($sizes.Count) (Win32 error $win32Error)."
        }
        if ($null -eq $firstStep) { $firstStep = $at }
        $lastStep = $at
        if ($n -eq $Steps - 1) { $largestAt = $at }
        Start-Sleep -Milliseconds $DelayMs
        if ($n -eq $Steps - 1) { $largestSeen = Get-WindowSize $hwnd }
    }
    $clock.Stop()
    $needRestore = $false

    $after = Get-WindowSize $hwnd
    Write-Host "Largest:       $($largestSeen.Text)"
    if (-not $NoShrink) {
        Write-Host "After:         $($after.Text)"
    }
    Write-Host "First step:    $(Format-Utc $firstStep)"
    Write-Host "Largest at:    $(Format-Utc $largestAt)"
    Write-Host "Last step:     $(Format-Utc $lastStep)"
    Write-Host ('Took:          {0:N1} s for {1} steps ({2:N0} ms apart on average)' -f $clock.Elapsed.TotalSeconds, $sizes.Count, ($clock.Elapsed.TotalMilliseconds / $sizes.Count))

    if ($NoShrink) {
        Write-Host 'Left at the largest size (-NoShrink); eframe will save it to window.ron.'
    }
    elseif ($after.Width -ne $original.Width -or $after.Height -ne $original.Height) {
        throw "The window ended at $($after.Text), not at its original $($original.Text)."
    }
}
catch {
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    $exitCode = 1
}
finally {
    # After Ctrl+C or an error halfway: put the original size back in one step.
    if ($needRestore -and $null -ne $original -and $null -ne $proc -and -not $proc.HasExited -and [OxwardResize.Native]::IsWindow($hwnd)) {
        [void][OxwardResize.Native]::Resize($hwnd, $original.Width, $original.Height)
        Write-Host "Put the window back at $($original.Text)."
    }
    [OxwardResize.Native]::RestoreDpi($dpiBefore)
}

# "exit" in a dot-sourced script would close the caller's session.
if ($MyInvocation.InvocationName -eq '.') {
    return
}
exit $exitCode
