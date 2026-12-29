param(
    [string]$ExePath = (Join-Path $PSScriptRoot '../target/release/oxibrowser.exe'),
    [int[]]$TabCounts = @(1,3,5,10),
    [ValidateRange(1,100)][int]$Runs = 5,
    [string]$OutDir = (Join-Path $env:TEMP ('oxibrowser-bench-' + [guid]::NewGuid().ToString('N'))),
    [ValidateRange(0,600000)][int]$StartupSettleMs = 2600,
    [ValidateRange(0,600000)][int]$SettleMs = 1200,
    [int[]]$IdleWaitMs = @(),
    [switch]$MeasureWake,
    [ValidateRange(0,600000)][int]$WakeIdleMs = 0,
    [ValidateRange(0,600000)][int]$WakeSettleMs = 1200
)
$ErrorActionPreference = 'Stop'
$ExePath = (Resolve-Path -LiteralPath $ExePath).Path
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
function Invoke-NewTabButton {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($proc.HasExited) { throw 'Browser closed while clicking New Tab' }
        $button = $root.FindFirst([System.Windows.Automation.TreeScope]::Children,$newFilter)
        if ($button) {
            try {
                $pattern = $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
                $pattern.Invoke()
                return
            } catch [System.Windows.Automation.ElementNotAvailableException] {
                # AccessKit may refresh the node between FindFirst and Invoke.
            }
        }
        Start-Sleep -Milliseconds 40
    } while ($watch.ElapsedMilliseconds -lt 5000)
    throw 'New tab button InvokePattern unavailable'
}
function Get-TreeMemoryMb([int]$rootPid) {
    $all = Get-CimInstance -Query 'SELECT ProcessId, ParentProcessId, Name, WorkingSetSize, PrivatePageCount FROM Win32_Process'
    $byId = [System.Collections.Generic.Dictionary[int, object]]::new()
    $childrenByParent = [System.Collections.Generic.Dictionary[int, System.Collections.Generic.List[int]]]::new()
    foreach ($item in $all) {
        $procId = [int]$item.ProcessId
        $parentId = [int]$item.ParentProcessId
        $byId[$procId] = $item
        if (!$childrenByParent.ContainsKey($parentId)) {
            $childrenByParent[$parentId] = [System.Collections.Generic.List[int]]::new()
        }
        $childrenByParent[$parentId].Add($procId)
    }
    $queue = [System.Collections.Generic.Queue[int]]::new()
    $seen = [System.Collections.Generic.HashSet[int]]::new()
    $queue.Enqueue($rootPid)
    [void]$seen.Add($rootPid)
    $shellBytes = 0L
    $shellPrivBytes = 0L
    $wvBytes = 0L
    $wvPrivBytes = 0L
    $otherBytes = 0L
    $otherPrivBytes = 0L
    $wvCount = 0
    $treeCount = 0
    while ($queue.Count -gt 0) {
        $cur = $queue.Dequeue()
        if ($byId.ContainsKey($cur)) {
            $row = $byId[$cur]
            $treeCount++
            $ws = if ($null -ne $row.WorkingSetSize) { [long]$row.WorkingSetSize } else { 0L }
            $priv = if ($null -ne $row.PrivatePageCount) { [long]$row.PrivatePageCount } else { 0L }
            if ($cur -eq $rootPid) {
                $shellBytes += $ws
                $shellPrivBytes += $priv
            } elseif ($row.Name -like '*webview2*') {
                $wvBytes += $ws
                $wvPrivBytes += $priv
                $wvCount++
            } else {
                $otherBytes += $ws
                $otherPrivBytes += $priv
            }
        }
        if ($childrenByParent.ContainsKey($cur)) {
            foreach ($childPid in $childrenByParent[$cur]) {
                if ($seen.Add($childPid)) {
                    $queue.Enqueue($childPid)
                }
            }
        }
    }
    $otherCount = [Math]::Max(0, $treeCount - 1 - $wvCount)
    return [pscustomobject]@{
        shell_mb = [Math]::Round($shellBytes / 1MB, 2)
        shell_private_mb = [Math]::Round($shellPrivBytes / 1MB, 2)
        webview2_mb = [Math]::Round($wvBytes / 1MB, 2)
        webview2_private_mb = [Math]::Round($wvPrivBytes / 1MB, 2)
        webview2_procs = $wvCount
        other_procs = $otherCount
        other_mb = [Math]::Round($otherBytes / 1MB, 2)
        other_private_mb = [Math]::Round($otherPrivBytes / 1MB, 2)
        tree_procs = $treeCount
        # Per-process working sets can include the same shared pages.
        total_mb = [Math]::Round(($shellBytes + $wvBytes + $otherBytes) / 1MB, 2)
        total_private_mb = [Math]::Round(($shellPrivBytes + $wvPrivBytes + $otherPrivBytes) / 1MB, 2)
    }
}

function Select-TabForWake([int]$tabIndex) {
    $bar = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $barFilter)
    if (!$bar) { throw 'Tab strip unavailable for wake measurement' }
    $items = $bar.FindAll([System.Windows.Automation.TreeScope]::Children, $tabFilter)
    if ($items.Count -le $tabIndex) { throw "Tab index $tabIndex out of range ($($items.Count))" }
    $target = $items.Item($tabIndex)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $invoked = $false
    try {
        $invokePattern = $target.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
        $invokePattern.Invoke()
        $invoked = $true
    } catch [System.Windows.Automation.ElementNotAvailableException] {
    } catch [System.InvalidOperationException] {
    }
    if (!$invoked) {
        try {
            $selPattern = $target.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
            $selPattern.Select()
            $invoked = $true
        } catch [System.Windows.Automation.ElementNotAvailableException] {
        } catch [System.InvalidOperationException] {
        }
    }
    if (!$invoked) {
        $target.SetFocus()
    }
    do {
        if ($proc.HasExited) { throw 'Browser closed during wake measurement' }
        try {
            $selPattern = $target.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
            if ($selPattern.Current.IsSelected) { return $sw.ElapsedMilliseconds }
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            $bar = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $barFilter)
            if ($bar) {
                $items = $bar.FindAll([System.Windows.Automation.TreeScope]::Children, $tabFilter)
                if ($items.Count -gt $tabIndex) { $target = $items.Item($tabIndex) }
            }
        } catch [System.InvalidOperationException] {
            # Only report a switch when the selection is actually observed.
            $bar = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $barFilter)
            if ($bar) {
                $items = $bar.FindAll([System.Windows.Automation.TreeScope]::Children, $tabFilter)
                if ($items.Count -gt $tabIndex) { $target = $items.Item($tabIndex) }
            }
        }
        Start-Sleep -Milliseconds 20
    } while ($sw.ElapsedMilliseconds -lt 7000)
    throw "Timed out waiting for tab $tabIndex selection during wake measurement"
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
$oldLog = $env:RUST_LOG
$rows = @()
$counts = @($TabCounts | Sort-Object -Unique)
if (!$counts.Count -or $counts[0] -lt 1) { throw 'Positive tab counts required' }
$idleWaits = @($IdleWaitMs | Sort-Object -Unique)
if ($idleWaits.Count -and $idleWaits[0] -lt 0) { throw 'IdleWaitMs values must be non-negative' }
try {
    $env:OXIBROWSER_OFFLINE = '1'
    foreach ($n in 1..$Runs) {
        $proc = $null
        $env:OXIBROWSER_PROFILE_DIR = Join-Path $OutDir ('profile-' + [guid]::NewGuid().ToString('N'))
        try {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $options = @{}
            if ($MeasureWake) {
                $env:RUST_LOG = 'oxibrowser_bench=debug'
                $trace = Join-Path $OutDir ("lifecycle-$n-" + [guid]::NewGuid().ToString('N') + '.log')
                $options.RedirectStandardError = $trace
            }
            $proc = Start-Process -FilePath $ExePath -WindowStyle Hidden -PassThru @options
            do {
                $proc.Refresh()
                if ($proc.HasExited) { throw 'Browser exited before opening a window' }
                $hwnd = $proc.MainWindowHandle
                if ($hwnd -ne [IntPtr]::Zero -and $proc.MainWindowTitle -match 'OxiBrowser') { break }
                Start-Sleep -Milliseconds 15
            } while ($sw.ElapsedMilliseconds -lt 15000)
            if ($hwnd -eq [IntPtr]::Zero -or $proc.MainWindowTitle -notmatch 'OxiBrowser') { throw 'Window timeout' }
            $ready = $sw.ElapsedMilliseconds
            if ($StartupSettleMs -gt 0) {
                Start-Sleep -Milliseconds $StartupSettleMs
            }
            $proc.Refresh()
            $hwnd = $proc.MainWindowHandle
            $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
            $tabs = Wait-TabCount 1
            $samples = @()
            foreach ($target in $counts) {
                while ($tabs -lt $target) {
                    Invoke-NewTabButton
                    $tabs = Wait-TabCount ($tabs + 1)
                }
                if ($SettleMs -gt 0) {
                    Start-Sleep -Milliseconds $SettleMs
                }
                $actual = Wait-TabCount $target
                $mem = Get-TreeMemoryMb $proc.Id
                if (!$mem.shell_mb -or !$mem.webview2_procs) { throw 'Missing browser or WebView2 process' }
                $idleSamples = @()
                $prevWait = 0
                foreach ($waitMs in $idleWaits) {
                    $deltaWait = $waitMs - $prevWait
                    if ($deltaWait -gt 0) {
                        Start-Sleep -Milliseconds $deltaWait
                    }
                    $prevWait = $waitMs
                    $idleMem = Get-TreeMemoryMb $proc.Id
                    $idleSamples += [pscustomobject]@{
                        wait_ms = $waitMs
                        shell_mb = $idleMem.shell_mb
                        shell_private_mb = $idleMem.shell_private_mb
                        webview2_mb = $idleMem.webview2_mb
                        webview2_private_mb = $idleMem.webview2_private_mb
                        webview2_procs = $idleMem.webview2_procs
                        other_procs = $idleMem.other_procs
                        other_mb = $idleMem.other_mb
                        other_private_mb = $idleMem.other_private_mb
                        tree_procs = $idleMem.tree_procs
                        total_mb = $idleMem.total_mb
                        total_private_mb = $idleMem.total_private_mb
                    }
                }
                $samples += [pscustomobject]@{
                    tabs = $actual
                    shell_mb = $mem.shell_mb
                    shell_private_mb = $mem.shell_private_mb
                    webview2_mb = $mem.webview2_mb
                    webview2_private_mb = $mem.webview2_private_mb
                    webview2_procs = $mem.webview2_procs
                    other_procs = $mem.other_procs
                    other_mb = $mem.other_mb
                    other_private_mb = $mem.other_private_mb
                    tree_procs = $mem.tree_procs
                    total_mb = $mem.total_mb
                    total_private_mb = $mem.total_private_mb
                    idle_samples = $idleSamples
                }
            }
            $wake = $null
            if ($MeasureWake) {
                if ($tabs -lt 2) {
                    Write-Warning 'MeasureWake requires at least 2 tabs; skipping wake measurement'
                } else {
                    if ($WakeIdleMs -gt 0) {
                        Start-Sleep -Milliseconds $WakeIdleMs
                    }
                    $beforeWake = Get-TreeMemoryMb $proc.Id
                    $switchMs = Select-TabForWake 0
                    if ($WakeSettleMs -gt 0) {
                        Start-Sleep -Milliseconds $WakeSettleMs
                    }
                    $afterWake = Get-TreeMemoryMb $proc.Id
                    # The first created tab is selected again. A renderer may be reused.
                    $events = @(Get-Content -LiteralPath $trace | Where-Object { $_ -match 'view-(created|slept) id=\d+' })
                    $woke = $null
                    if ($events.Count -and $events[0] -match 'view-created id=(\d+)') {
                        $firstId = $Matches[1]
                        $woke = ($events -join "`n") -match "(?s)view-slept id=$firstId\b.*view-created id=$firstId\b"
                    }
                    $wake = [pscustomobject]@{
                        tab_index = 0
                        wait_ms = $WakeIdleMs
                        switch_ms = $switchMs
                        selection_ms = $switchMs
                        before = $beforeWake
                        after = $afterWake
                        delta_mb = [Math]::Round($afterWake.total_mb - $beforeWake.total_mb, 2)
                        delta_private_mb = [Math]::Round($afterWake.total_private_mb - $beforeWake.total_private_mb, 2)
                        delta_webview2_procs = $afterWake.webview2_procs - $beforeWake.webview2_procs
                        wake_detected = $woke
                        renderer_count_increased = ($afterWake.webview2_procs -gt $beforeWake.webview2_procs)
                    }
                }
            }
            $rows += [pscustomobject]@{run=$n; window_ready_ms=$ready; samples=$samples; wake=$wake}
            $rows[-1] | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $OutDir "run-$n.json")
        } finally {
            if ($proc -and !$proc.HasExited) {
                [void]$proc.CloseMainWindow()
                if (!$proc.WaitForExit(5000)) { $proc.Kill(); Write-Warning 'Window failed to close' }
            }
        }
    }
    $medians = foreach ($count in $counts) {
        $group = @($rows.samples | Where-Object tabs -eq $count)
        [pscustomobject]@{
            tabs = $count
            shell_mb = Get-Median $group.shell_mb
            shell_private_mb = Get-Median $group.shell_private_mb
            webview2_mb = Get-Median $group.webview2_mb
            webview2_private_mb = Get-Median $group.webview2_private_mb
            webview2_procs = Get-Median $group.webview2_procs
            tree_procs = Get-Median $group.tree_procs
            total_mb = Get-Median $group.total_mb
            total_private_mb = Get-Median $group.total_private_mb
        }
    }
    $idleMedians = @()
    if ($idleWaits.Count) {
        $idleMedians = foreach ($count in $counts) {
            $group = @($rows.samples | Where-Object tabs -eq $count)
            foreach ($waitMs in $idleWaits) {
                $ig = @($group | ForEach-Object { $_.idle_samples } | Where-Object wait_ms -eq $waitMs)
                if ($ig.Count) {
                    [pscustomobject]@{
                        tabs = $count
                        wait_ms = $waitMs
                        shell_mb = Get-Median $ig.shell_mb
                        shell_private_mb = Get-Median $ig.shell_private_mb
                        webview2_mb = Get-Median $ig.webview2_mb
                        webview2_private_mb = Get-Median $ig.webview2_private_mb
                        webview2_procs = Get-Median $ig.webview2_procs
                        tree_procs = Get-Median $ig.tree_procs
                        total_mb = Get-Median $ig.total_mb
                        total_private_mb = Get-Median $ig.total_private_mb
                    }
                }
            }
        }
    }
    $wakeMedian = $null
    $wakeRows = @($rows | Where-Object { $null -ne $_.wake } | ForEach-Object { $_.wake })
    if ($wakeRows.Count) {
        $wakeMedian = [pscustomobject]@{
            runs = $wakeRows.Count
            wait_ms = $WakeIdleMs
            switch_ms = Get-Median $wakeRows.switch_ms
            delta_mb = Get-Median $wakeRows.delta_mb
            delta_private_mb = Get-Median $wakeRows.delta_private_mb
            delta_webview2_procs = Get-Median $wakeRows.delta_webview2_procs
        }
    }
    $result = [pscustomobject]@{
        exe = $ExePath
        runs = $rows
        median_window_ms = Get-Median $rows.window_ready_ms
        medians = $medians
        idle_medians = $idleMedians
        wake_median = $wakeMedian
    }
    $result | ConvertTo-Json -Depth 7 | Set-Content -LiteralPath (Join-Path $OutDir 'bench.json')
    $summary = [pscustomobject]@{
        median_window_ms = $result.median_window_ms
        medians = $medians
    }
    if ($idleMedians.Count) { $summary | Add-Member -NotePropertyName idle_medians -NotePropertyValue $idleMedians }
    if ($null -ne $wakeMedian) { $summary | Add-Member -NotePropertyName wake_median -NotePropertyValue $wakeMedian }
    $summary | ConvertTo-Json -Depth 5
} finally {
    $env:OXIBROWSER_PROFILE_DIR = $oldProfile
    $env:OXIBROWSER_OFFLINE = $oldOffline
    $env:RUST_LOG = $oldLog
}
