param(
    [string]$ExePath = (Join-Path $PSScriptRoot '../target/release/oxibrowser.exe'),
    [int[]]$TabCounts = @(1,3,5,10),
    [ValidateRange(1,100)][int]$Runs = 5,
    [string]$OutDir = (Join-Path $env:TEMP ('oxibrowser-bench-' + [guid]::NewGuid().ToString('N')))
)
$ErrorActionPreference = 'Stop'
$ExePath = (Resolve-Path -LiteralPath $ExePath).Path
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class WBench {
    [StructLayout(LayoutKind.Sequential)] public struct Point {public int X,Y;}
    [DllImport("user32.dll")] static extern bool ScreenToClient(IntPtr hwnd,ref Point point);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr key, IntPtr data);
    public static void NewTab(IntPtr hwnd, int x, int y) {
        var p = new Point { X = x, Y = y };
        if (!ScreenToClient(hwnd,ref p)) throw new Exception("No window");
        var pos = (IntPtr)((p.Y << 16) | (p.X & 0xffff));
        foreach(uint m in new uint[]{0x200,0x201,0x202})
            if (!PostMessage(hwnd,m,(IntPtr)(m == 0x201 ? 1 : 0),pos)) throw new Exception("New tab click failed");
    }
}
"@
function Get-TreeMemoryMb([int]$rootPid) {
    $all = Get-CimInstance -Query 'SELECT ProcessId, ParentProcessId, Name, WorkingSetSize FROM Win32_Process'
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


function Wait-TabCount([int]$expected) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $count = 0
    do {
        if ($proc.HasExited) { throw 'Browser closed during tab check' }
        $bar = $root.FindFirst([System.Windows.Automation.TreeScope]::Children,$barFilter)
        if ($bar) {
            $count = $bar.FindAll([System.Windows.Automation.TreeScope]::Children,$tabFilter).Count
            if ($count -eq $expected) { return $count }
            if ($count -gt $expected) { break }
        }
        Start-Sleep -Milliseconds 80
    } while ($watch.ElapsedMilliseconds -lt 7000)
    throw "Expected $expected tabs, UI Automation found $count"
}
function Get-Median($values) {
    $values = @($values | Sort-Object)
    $mid = [int][math]::Floor($values.Count / 2)
    if ($values.Count % 2) { return $values[$mid] }
    return ($values[$mid-1]+$values[$mid])/2
}
$control = [System.Windows.Automation.AutomationElement]::ControlTypeProperty
$barFilter = [System.Windows.Automation.PropertyCondition]::new($control,[System.Windows.Automation.ControlType]::Tab)
$tabFilter = [System.Windows.Automation.PropertyCondition]::new($control,[System.Windows.Automation.ControlType]::TabItem)
$newFilter = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,'Yeni Sekme')
$oldProfile = $env:OXIBROWSER_PROFILE_DIR
$oldOffline = $env:OXIBROWSER_OFFLINE
$rows = @()
$counts = @($TabCounts | Sort-Object -Unique)
if (!$counts.Count -or $counts[0] -lt 1) { throw 'Positive tab counts required' }
try {
    $env:OXIBROWSER_OFFLINE = '1'
    foreach ($n in 1..$Runs) {
        $proc = $null
        $env:OXIBROWSER_PROFILE_DIR = Join-Path $OutDir ('profile-' + [guid]::NewGuid().ToString('N'))
        try {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $proc = Start-Process -FilePath $ExePath -WindowStyle Hidden -PassThru
            do {
                $proc.Refresh()
                if ($proc.HasExited) { throw 'Browser exited before opening a window' }
                $hwnd = $proc.MainWindowHandle
                if ($hwnd -ne [IntPtr]::Zero -and $proc.MainWindowTitle -match 'OxiBrowser') { break }
                Start-Sleep -Milliseconds 15
            } while ($sw.ElapsedMilliseconds -lt 15000)
            if ($hwnd -eq [IntPtr]::Zero -or $proc.MainWindowTitle -notmatch 'OxiBrowser') { throw 'Window timeout' }
            $ready = $sw.ElapsedMilliseconds
            Start-Sleep -Milliseconds 2600
            $proc.Refresh()
            $hwnd = $proc.MainWindowHandle
            $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
            $tabs = Wait-TabCount 1
            $samples = @()
            foreach ($target in $counts) {
                while ($tabs -lt $target) {
                    $button = $root.FindFirst([System.Windows.Automation.TreeScope]::Children,$newFilter)
                    $rect = $button.Current.BoundingRectangle
                    [WBench]::NewTab($hwnd,($rect.X+$rect.Width/2),($rect.Y+$rect.Height/2))
                    $tabs = Wait-TabCount ($tabs + 1)
                }
                Start-Sleep -Milliseconds 1200
                $actual = Wait-TabCount $target
                $mem = Get-TreeMemoryMb $proc.Id
                if (!$mem.shell_mb -or !$mem.webview2_procs) { throw 'Missing browser or WebView2 process' }
                $samples += [pscustomobject]@{tabs=$actual; shell_mb=$mem.shell_mb; webview2_mb=$mem.webview2_mb; webview2_procs=$mem.webview2_procs; total_mb=$mem.total_mb}
            }
            $rows += [pscustomobject]@{run=$n; window_ready_ms=$ready; samples=$samples}
            $rows[-1] | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $OutDir "run-$n.json")
        } finally {
            if ($proc -and !$proc.HasExited) {
                [void]$proc.CloseMainWindow()
                if (!$proc.WaitForExit(5000)) { $proc.Kill(); Write-Warning 'Window failed to close' }
            }
        }
    }
    $medians = foreach ($count in $counts) {
        $group = @($rows.samples | Where-Object tabs -eq $count)
        [pscustomobject]@{tabs=$count; shell_mb=Get-Median $group.shell_mb; webview2_mb=Get-Median $group.webview2_mb; total_mb=Get-Median $group.total_mb}
    }
    $result = [pscustomobject]@{exe=$ExePath; runs=$rows; median_window_ms=Get-Median $rows.window_ready_ms; medians=$medians}
    $result | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $OutDir 'bench.json')
    $result | Select-Object median_window_ms,medians | ConvertTo-Json -Depth 4
} finally {
    $env:OXIBROWSER_PROFILE_DIR = $oldProfile
    $env:OXIBROWSER_OFFLINE = $oldOffline
}
