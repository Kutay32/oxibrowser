param(
    [string]$ExePath = "E:\oxibrowser\target\release\oxibrowser.exe",
    [int[]]$TabCounts = @(1, 3, 5)
)

$ErrorActionPreference = "Stop"

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class WBench {
    public delegate bool EWP(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public InputUnion u; }
    [StructLayout(LayoutKind.Explicit)]
    public struct InputUnion {
        [FieldOffset(0)] public MOUSEINPUT mi;
        [FieldOffset(0)] public KEYBDINPUT ki;
    }
    [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags, time; public UIntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public UIntPtr dwExtraInfo; }

    [DllImport("user32.dll")] public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EWP f, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);

    public static IntPtr Find(uint tp) {
        IntPtr b = IntPtr.Zero; long ba = 0;
        EnumWindows((h,l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == tp && IsWindowVisible(h)) {
                RECT r;
                if (GetWindowRect(h, out r)) {
                    long a = (long)(r.Right - r.Left) * (r.Bottom - r.Top);
                    if (a > 40000 && a > ba) { ba = a; b = h; }
                }
            }
            return true;
        }, IntPtr.Zero);
        return b;
    }

    public static void CtrlT() {
        INPUT[] seq = new INPUT[4];
        seq[0].type = 1; seq[0].u.ki.wVk = 0x11;
        seq[1].type = 1; seq[1].u.ki.wVk = 0x54;
        seq[2].type = 1; seq[2].u.ki.wVk = 0x54; seq[2].u.ki.dwFlags = 2;
        seq[3].type = 1; seq[3].u.ki.wVk = 0x11; seq[3].u.ki.dwFlags = 2;
        SendInput(4, seq, Marshal.SizeOf(typeof(INPUT)));
    }
}
"@

function Get-TreeMemoryMb([int]$rootPid) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, WorkingSetSize
    $queue = [System.Collections.Generic.Queue[int]]::new()
    $seen = [System.Collections.Generic.HashSet[int]]::new()
    $queue.Enqueue($rootPid)
    [void]$seen.Add($rootPid)
    $shellBytes = 0L
    $wvBytes = 0L
    $wvCount = 0
    while ($queue.Count -gt 0) {
        $cur = $queue.Dequeue()
        $row = $all | Where-Object { $_.ProcessId -eq $cur }
        if ($row) {
            if ($cur -eq $rootPid) {
                $shellBytes += [long]$row.WorkingSetSize
            } elseif ($row.Name -like "*webview2*") {
                $wvBytes += [long]$row.WorkingSetSize
                $wvCount++
            }
        }
        foreach ($child in ($all | Where-Object { $_.ParentProcessId -eq $cur })) {
            if ($seen.Add([int]$child.ProcessId)) {
                $queue.Enqueue([int]$child.ProcessId)
            }
        }
    }
    return [pscustomobject]@{
        shell_mb = [Math]::Round($shellBytes / 1MB, 2)
        webview2_mb = [Math]::Round($wvBytes / 1MB, 2)
        webview2_procs = $wvCount
        total_mb = [Math]::Round(($shellBytes + $wvBytes) / 1MB, 2)
    }
}

$profile = Join-Path $env:TEMP ("oxibrowser-bench-" + [System.Diagnostics.Process]::GetCurrentProcess().Id)
New-Item -ItemType Directory -Force -Path $profile | Out-Null
$env:OXIBROWSER_PROFILE_DIR = $profile
$env:OXIBROWSER_OFFLINE = "1"
$proc = $null
$samples = @()

try {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process -FilePath $ExePath -PassThru
    $h = [IntPtr]::Zero
    while ($sw.ElapsedMilliseconds -lt 15000) {
        if ($proc.HasExited) { throw "Exited prematurely: $($proc.ExitCode)" }
        $h = [WBench]::Find([uint32]$proc.Id)
        if ($h -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 50
    }
    $windowReadyMs = $sw.ElapsedMilliseconds
    Start-Sleep -Milliseconds 2500

    $currentTabs = 1
    foreach ($target in ($TabCounts | Sort-Object)) {
        while ($currentTabs -lt $target) {
            [WBench]::SetForegroundWindow($h) | Out-Null
            Start-Sleep -Milliseconds 120
            [WBench]::CtrlT()
            $currentTabs++
            Start-Sleep -Milliseconds 650
        }
        Start-Sleep -Milliseconds 1200
        $mem = Get-TreeMemoryMb -rootPid $proc.Id
        $samples += [pscustomobject]@{
            tabs = $currentTabs
            shell_mb = $mem.shell_mb
            webview2_mb = $mem.webview2_mb
            webview2_procs = $mem.webview2_procs
            total_mb = $mem.total_mb
            mb_per_tab = [Math]::Round($mem.total_mb / [Math]::Max(1, $currentTabs), 2)
        }
    }

    [pscustomobject]@{
        exe = $ExePath
        window_ready_ms = $windowReadyMs
        samples = $samples
    } | ConvertTo-Json -Depth 5
} finally {
    if ($proc -and -not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $profile -Recurse -Force -ErrorAction SilentlyContinue
}
