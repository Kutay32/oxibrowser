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
    [ValidateRange(0,600000)][int]$WakeSettleMs = 1200,
    [switch]$RestoreSession,
    [ValidateRange(0,200000)][int]$HistoryCount = 10000,
    [ValidateRange(0,100000)][int]$BookmarkCount = 2000,
    [ValidateRange(-1,600000)][int]$IdleCpuWindowMs = -1,
    [ValidateRange(-1,10000)][int]$ActiveTabIndex = -1,
    [ValidateRange(1000,120000)][int]$WindowTimeoutMs = 30000,
    [ValidateRange(1000,120000)][int]$TabVerifyTimeoutMs = 15000,
    [ValidateRange(1,30)][int]$MemoryResampleAttempts = 6,
    [ValidateRange(50,2000)][int]$MemoryResampleDelayMs = 200
)

$ErrorActionPreference = 'Stop'
$ExePath = (Resolve-Path -LiteralPath $ExePath).Path
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$OutDir = [System.IO.Path]::GetFullPath((Resolve-Path -LiteralPath $OutDir).Path)
$outDirPrefix = $OutDir.TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase

function Write-JsonFile([string]$path, $data, [int]$depth = 10) {
    $json = $data | ConvertTo-Json -Depth $depth
    [System.IO.File]::WriteAllText($path, $json, $utf8NoBom)
}

function Save-EnvState([string[]]$names) {
    $state = @{}
    foreach ($varName in $names) {
        $itemPath = "Env:$varName"
        if (Test-Path -LiteralPath $itemPath) {
            $state[$varName] = [pscustomobject]@{
                Exists = $true
                Value = (Get-Item -LiteralPath $itemPath).Value
            }
        } else {
            $state[$varName] = [pscustomobject]@{
                Exists = $false
                Value = $null
            }
        }
    }
    return $state
}

function Restore-EnvState($state) {
    foreach ($varName in $state.Keys) {
        $itemPath = "Env:$varName"
        $entry = $state[$varName]
        if ($entry.Exists) {
            Set-Item -LiteralPath $itemPath -Value $entry.Value
        } elseif (Test-Path -LiteralPath $itemPath) {
            Remove-Item -LiteralPath $itemPath
        }
    }
}

function Set-ProcessEnvValue([string]$name, $savedEntry) {
    $itemPath = "Env:$name"
    if ($savedEntry.Exists) {
        Set-Item -LiteralPath $itemPath -Value $savedEntry.Value
    } elseif (Test-Path -LiteralPath $itemPath) {
        Remove-Item -LiteralPath $itemPath
    }
}

function New-IsolatedProfileDir([string]$namePrefix) {
    $candidate = [System.IO.Path]::GetFullPath((Join-Path $OutDir ($namePrefix + '-' + [guid]::NewGuid().ToString('N'))))
    if (!$candidate.StartsWith($outDirPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Isolated profile path escaped OutDir: $candidate"
    }
    New-Item -ItemType Directory -Path $candidate -Force | Out-Null
    $webviewDir = [System.IO.Path]::GetFullPath((Join-Path $candidate 'webview2-data'))
    if (!$webviewDir.StartsWith($outDirPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Isolated WebView2 data path escaped OutDir: $webviewDir"
    }
    New-Item -ItemType Directory -Path $webviewDir -Force | Out-Null
    return [pscustomobject]@{
        ProfileDir = $candidate
        WebView2DataDir = $webviewDir
    }
}

function Resolve-ExpectedActiveTabIndex([int]$tabCount, [int]$requestedIndex) {
    if ($requestedIndex -ge 0) {
        if ($requestedIndex -ge $tabCount) {
            throw "ActiveTabIndex ($requestedIndex) must be less than tab count ($tabCount)"
        }
        return $requestedIndex
    }
    if ($tabCount -le 1) { return 0 }
    return [int][Math]::Floor($tabCount / 2)
}

function Write-SyntheticProfileJson(
    [string]$profileDir,
    [int]$tabCount,
    [int]$expectedActiveIndex,
    [int]$historyCount,
    [int]$bookmarkCount
) {
    $profilePath = [System.IO.Path]::GetFullPath((Join-Path $profileDir 'profile.json'))
    if (!$profilePath.StartsWith($outDirPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Synthetic profile.json path escaped OutDir: $profilePath"
    }
    $unixEpoch = [DateTime]::new(1970, 1, 1, 0, 0, 0, [DateTimeKind]::Utc)
    $baseTs = [int64][Math]::Floor(([DateTime]::UtcNow - $unixEpoch).TotalSeconds)
    if ($baseTs -lt 1000000) { $baseTs = 1700000000L }

    $estimatedCapacity = 4096 + ($bookmarkCount * 110) + ($historyCount * 115) + ($tabCount * 280)
    $sb = [System.Text.StringBuilder]::new($estimatedCapacity)

    [void]$sb.Append('{"tab_groups":[],')
    [void]$sb.Append('"settings":{"restore_session":true,"home_url":"about:welcome","memory_saver_enabled":true,"tab_sleep_minutes":15,"adblock_ubol_enabled":true,"vertical_tabs":false,"show_bookmarks_bar":false},')

    [void]$sb.Append('"bookmarks":[')
    for ($i = 1; $i -le $bookmarkCount; $i++) {
        if ($i -gt 1) { [void]$sb.Append(',') }
        $createdAt = [Math]::Max(1L, ($baseTs - [int64]($bookmarkCount - $i)))
        [void]$sb.Append('{"title":"Bench Bookmark ').Append($i)
        [void]$sb.Append('","url":"https://bookmark-').Append($i)
        [void]$sb.Append('.invalid/item/').Append($i)
        [void]$sb.Append('","created_at":').Append($createdAt).Append('}')
    }
    [void]$sb.Append('],')

    [void]$sb.Append('"history":[')
    for ($i = 1; $i -le $historyCount; $i++) {
        if ($i -gt 1) { [void]$sb.Append(',') }
        $visitedAt = [Math]::Max(1L, ($baseTs - [int64]($historyCount - $i)))
        [void]$sb.Append('{"title":"Bench History ').Append($i)
        [void]$sb.Append('","url":"https://history-').Append($i)
        [void]$sb.Append('.invalid/page/').Append($i)
        [void]$sb.Append('","visited_at":').Append($visitedAt).Append('}')
    }
    [void]$sb.Append('],')

    [void]$sb.Append('"downloads":[],"passwords":[],"cookies":[],"extensions":[],')

    [void]$sb.Append('"session_tabs":[')
    for ($i = 1; $i -le $tabCount; $i++) {
        if ($i -gt 1) { [void]$sb.Append(',') }
        $url = "data:text/html;charset=utf-8,%3Ctitle%3EBench%20Tab%20$i%3C%2Ftitle%3E%3Cbody%3EBench%20Tab%20$i%3C%2Fbody%3E"
        [void]$sb.Append('{"id":').Append($i)
        [void]$sb.Append(',"title":"Bench Tab ').Append($i)
        [void]$sb.Append('","url":"').Append($url)
        [void]$sb.Append('","history":["').Append($url)
        [void]$sb.Append('"],"history_pos":0,"zoom_percent":100,"incognito":false,"pinned":false,"group_id":null}')
    }
    [void]$sb.Append('],"active_tab":').Append($expectedActiveIndex).Append('}')

    [System.IO.File]::WriteAllText($profilePath, $sb.ToString(), $utf8NoBom)
    return $profilePath
}

function Invoke-NewTabButton {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($proc.HasExited) { throw 'Browser closed while clicking New Tab' }
        $button = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $newFilter)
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
    $all = Get-CimInstance -Query 'SELECT ProcessId, ParentProcessId, Name, WorkingSetSize, PrivatePageCount, CreationDate FROM Win32_Process'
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
            if ($childrenByParent.ContainsKey($cur)) {
                foreach ($childPid in $childrenByParent[$cur]) {
                    if ($byId.ContainsKey($childPid)) {
                        $childRow = $byId[$childPid]
                        if (
                            $null -eq $row.CreationDate -or
                            $null -eq $childRow.CreationDate -or
                            $childRow.CreationDate -ge $row.CreationDate.AddSeconds(-1)
                        ) {
                            if ($seen.Add($childPid)) {
                                $queue.Enqueue($childPid)
                            }
                        }
                    }
                }
            }
        }
    }
    $otherCount = [Math]::Max(0, $treeCount - 1 - $wvCount)
    $shellFound = [bool]$byId.ContainsKey($rootPid)
    return [pscustomobject]@{
        shell_found = $shellFound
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

function Get-WebView2CrashDumpCount([string]$webviewDataDir) {
    if ([string]::IsNullOrEmpty($webviewDataDir)) {
        return 0
    }
    $crashReportsDir = Join-Path $webviewDataDir 'EBWebView\Crashpad\reports'
    if (!(Test-Path -LiteralPath $crashReportsDir)) {
        return 0
    }
    $dumps = @(Get-ChildItem -LiteralPath $crashReportsDir -Filter '*.dmp' -File -ErrorAction SilentlyContinue)
    return $dumps.Count
}

function Measure-TreeMemorySample(
    [int]$rootPid,
    [string]$webviewDataDir,
    $targetProc,
    [int]$maxAttempts = 6,
    [int]$delayMs = 200,
    [string]$contextLabel = ''
) {
    $attempts = [Math]::Max(1, $maxAttempts)
    $mem = $null
    for ($attempt = 1; $attempt -le $attempts; $attempt++) {
        if ($null -ne $targetProc) {
            $targetProc.Refresh()
            if ($targetProc.HasExited) { throw 'Browser exited during memory sampling' }
        }
        $mem = Get-TreeMemoryMb $rootPid
        if (!$mem.shell_found -or $mem.shell_mb -le 0) { throw 'Missing browser process' }
        if ($mem.webview2_procs -gt 0) {
            $crashDumpCount = Get-WebView2CrashDumpCount $webviewDataDir
            return [pscustomobject]@{
                shell_found = $true
                shell_mb = $mem.shell_mb
                shell_private_mb = $mem.shell_private_mb
                webview2_mb = $mem.webview2_mb
                webview2_private_mb = $mem.webview2_private_mb
                webview2_procs = $mem.webview2_procs
                other_procs = $mem.other_procs
                other_mb = $mem.other_mb
                other_private_mb = $mem.other_private_mb
                tree_procs = $mem.tree_procs
                observed_tree_procs = $mem.tree_procs
                total_mb = $mem.total_mb
                total_private_mb = $mem.total_private_mb
                webview2_attributed = $true
                webview2_missing_reason = $null
                webview2_crash_dumps = $crashDumpCount
                webview2_resample_attempts = $attempt
            }
        }
        if ($attempt -lt $attempts) {
            Start-Sleep -Milliseconds $delayMs
        }
    }

    $crashDumpCount = Get-WebView2CrashDumpCount $webviewDataDir
    $missingReason = if ($crashDumpCount -gt 0) { 'webview2_crash_dump_detected' } else { 'no_attributed_webview2_process' }
    $ctx = if ([string]::IsNullOrEmpty($contextLabel)) { '' } else { " [$contextLabel]" }
    Write-Warning "Missing attributed WebView2 process for PID $rootPid$ctx after $attempts attempts (reason=$missingReason, crash_dumps=$crashDumpCount); recording null WebView2/total metrics."

    return [pscustomobject]@{
        shell_found = $true
        shell_mb = $mem.shell_mb
        shell_private_mb = $mem.shell_private_mb
        webview2_mb = $null
        webview2_private_mb = $null
        webview2_procs = $null
        other_procs = $mem.other_procs
        other_mb = $mem.other_mb
        other_private_mb = $mem.other_private_mb
        tree_procs = $null
        observed_tree_procs = $mem.tree_procs
        total_mb = $null
        total_private_mb = $null
        webview2_attributed = $false
        webview2_missing_reason = $missingReason
        webview2_crash_dumps = $crashDumpCount
        webview2_resample_attempts = $attempts
    }
}

function Measure-IdleMainCpuDelta($targetProc, [int]$windowMs) {
    if ($windowMs -le 0) {
        return $null
    }
    $targetProc.Refresh()
    if ($targetProc.HasExited) { throw 'Browser exited before idle CPU measurement' }
    $cpuStartMs = $targetProc.TotalProcessorTime.TotalMilliseconds
    Start-Sleep -Milliseconds $windowMs
    $targetProc.Refresh()
    if ($targetProc.HasExited) { throw 'Browser exited during idle CPU measurement' }
    $cpuEndMs = $targetProc.TotalProcessorTime.TotalMilliseconds
    return [Math]::Round(($cpuEndMs - $cpuStartMs), 3)
}

function Read-LifecycleTrace([string]$tracePath) {
    $lines = [System.Collections.Generic.List[string]]::new()
    if ([string]::IsNullOrEmpty($tracePath) -or !(Test-Path -LiteralPath $tracePath)) {
        return @()
    }
    $fs = [System.IO.File]::Open(
        $tracePath,
        [System.IO.FileMode]::Open,
        [System.IO.FileAccess]::Read,
        [System.IO.FileShare]::ReadWrite
    )
    try {
        $reader = [System.IO.StreamReader]::new($fs, [System.Text.Encoding]::UTF8, $true)
        try {
            while ($null -ne ($line = $reader.ReadLine())) {
                $lines.Add($line)
            }
        } finally {
            $reader.Dispose()
        }
    } finally {
        $fs.Dispose()
    }
    return @($lines.ToArray())
}

function Parse-TraceKvUInt64([string]$line, [string]$key) {
    $pattern = "(?:^|\s)$([regex]::Escape($key))=(\d+)(?:\s|$)"
    if ($line -match $pattern) {
        [long]$parsed = 0L
        if ([long]::TryParse(
            $Matches[1],
            [System.Globalization.NumberStyles]::None,
            [System.Globalization.CultureInfo]::InvariantCulture,
            [ref]$parsed
        )) {
            return $parsed
        }
    }
    return $null
}

function Get-LifecycleSummary([string]$tracePath) {
    $events = [System.Collections.Generic.List[string]]::new()
    $createdIds = [System.Collections.Generic.List[long]]::new()
    $sleptIds = [System.Collections.Generic.List[long]]::new()
    $failedIds = [System.Collections.Generic.List[long]]::new()
    $failedKinds = [System.Collections.Generic.List[string]]::new()
    $recoveredIds = [System.Collections.Generic.List[long]]::new()
    $createdEvents = [System.Collections.Generic.List[object]]::new()
    $pageReadyEvents = [System.Collections.Generic.List[object]]::new()
    $lastCreatedByTab = @{}
    $rawLines = @(Read-LifecycleTrace $tracePath)
    foreach ($line in $rawLines) {
        if ($line -match 'view-(created|slept) id=(\d+)') {
            $events.Add($line)
            $kind = $Matches[1]
            $tabId = [long]$Matches[2]
            if ($kind -eq 'created') {
                $createdIds.Add($tabId)
                $entry = [pscustomobject]@{
                    tab_id = $tabId
                    inst = Parse-TraceKvUInt64 $line 'inst'
                    env_gen = Parse-TraceKvUInt64 $line 'env_gen'
                    elapsed_ms = Parse-TraceKvUInt64 $line 'elapsed_ms'
                    is_recovery = $false
                }
                $createdEvents.Add($entry)
                $lastCreatedByTab[$tabId] = $entry
            } elseif ($kind -eq 'slept') {
                $sleptIds.Add($tabId)
                if ($lastCreatedByTab.ContainsKey($tabId)) {
                    $lastCreatedByTab.Remove($tabId)
                }
            }
        } elseif ($line -match 'view-page-ready id=(\d+)') {
            $tabId = [long]$Matches[1]
            $pageReadyEvents.Add([pscustomobject]@{
                tab_id = $tabId
                inst = Parse-TraceKvUInt64 $line 'inst'
                env_gen = Parse-TraceKvUInt64 $line 'env_gen'
                elapsed_ms = Parse-TraceKvUInt64 $line 'elapsed_ms'
            })
        } elseif ($line -match 'view-process-failed id=(\d+)(?:\s+kind=([^\s]+))?') {
            $events.Add($line)
            $failedTabId = [long]$Matches[1]
            $failedIds.Add($failedTabId)
            if ($lastCreatedByTab.ContainsKey($failedTabId)) {
                $lastCreatedByTab.Remove($failedTabId)
            }
            if ($Matches.ContainsKey(2) -and ![string]::IsNullOrEmpty($Matches[2])) {
                $failedKinds.Add([string]$Matches[2])
            } else {
                $failedKinds.Add('unknown')
            }
        } elseif ($line -match 'view-recovered id=(\d+)') {
            $events.Add($line)
            $recoveredTabId = [long]$Matches[1]
            $recoveredIds.Add($recoveredTabId)
            if ($lastCreatedByTab.ContainsKey($recoveredTabId)) {
                $lastCreatedByTab[$recoveredTabId].is_recovery = $true
                $lastCreatedByTab.Remove($recoveredTabId)
            }
        }
    }
    return [pscustomobject]@{
        webview_created_count = $createdIds.Count
        webview_created_ids = @($createdIds.ToArray())
        webview_slept_count = $sleptIds.Count
        webview_slept_ids = @($sleptIds.ToArray())
        webview_process_failed_count = $failedIds.Count
        webview_process_failed_ids = @($failedIds.ToArray())
        webview_process_failed_kinds = @($failedKinds.ToArray())
        webview_recovered_count = $recoveredIds.Count
        webview_recovered_ids = @($recoveredIds.ToArray())
        first_webview_created_detected = ($createdIds.Count -gt 0)
        created_events = @($createdEvents.ToArray())
        page_ready_events = @($pageReadyEvents.ToArray())
        events = @($events.ToArray())
    }
}

function Resolve-StartupTimings($lifecycleRaw, $expectedTabId = $null) {
    $nullResult = [pscustomobject]@{
        webview_created_ms = $null
        page_ready_ms = $null
    }
    if ($null -eq $lifecycleRaw -or $null -eq $lifecycleRaw.created_events) {
        return $nullResult
    }
    $firstCreated = $null
    foreach ($ev in @($lifecycleRaw.created_events)) {
        if ($null -eq $ev) { continue }
        if ($null -ne $expectedTabId -and $ev.tab_id -ne [long]$expectedTabId) {
            continue
        }
        $firstCreated = $ev
        break
    }
    if ($null -eq $firstCreated) {
        return $nullResult
    }
    if (
        $firstCreated.is_recovery -or
        $null -eq $firstCreated.env_gen -or
        $firstCreated.env_gen -ne 0L -or
        $null -eq $firstCreated.inst -or
        $null -eq $firstCreated.elapsed_ms
    ) {
        return $nullResult
    }
    $pageReadyMs = $null
    if ($null -ne $lifecycleRaw.page_ready_events) {
        foreach ($pr in @($lifecycleRaw.page_ready_events)) {
            if ($null -eq $pr) { continue }
            if (
                $pr.tab_id -eq $firstCreated.tab_id -and
                $null -ne $pr.inst -and
                $pr.inst -eq $firstCreated.inst -and
                $null -ne $pr.env_gen -and
                $pr.env_gen -eq 0L -and
                $null -ne $pr.elapsed_ms
            ) {
                $pageReadyMs = [long]$pr.elapsed_ms
                break
            }
        }
    }
    return [pscustomobject]@{
        webview_created_ms = [long]$firstCreated.elapsed_ms
        page_ready_ms = $pageReadyMs
    }
}

function ConvertTo-PublicLifecycle($lifecycleRaw) {
    return [pscustomobject]@{
        webview_created_count = $lifecycleRaw.webview_created_count
        webview_created_ids = @($lifecycleRaw.webview_created_ids)
        webview_slept_count = $lifecycleRaw.webview_slept_count
        webview_slept_ids = @($lifecycleRaw.webview_slept_ids)
        webview_process_failed_count = $lifecycleRaw.webview_process_failed_count
        webview_process_failed_ids = @($lifecycleRaw.webview_process_failed_ids)
        webview_process_failed_kinds = @($lifecycleRaw.webview_process_failed_kinds)
        webview_recovered_count = $lifecycleRaw.webview_recovered_count
        webview_recovered_ids = @($lifecycleRaw.webview_recovered_ids)
        first_webview_created_detected = $lifecycleRaw.first_webview_created_detected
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
        $bar = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $barFilter)
        if ($bar) {
            $count = $bar.FindAll([System.Windows.Automation.TreeScope]::Children, $tabFilter).Count
            if ($count -eq $expected) { return $count }
            if ($count -gt $expected) { break }
        }
        Start-Sleep -Milliseconds 80
    } while ($watch.ElapsedMilliseconds -lt 7000)
    throw "Expected $expected tabs, UI Automation found $count"
}

function Wait-VerifiedRestoreTabs(
    $targetProc,
    [Diagnostics.Stopwatch]$launchWatch,
    [int]$expectedCount,
    [int]$expectedActiveIndex,
    [string]$expectedActiveName,
    [int]$timeoutMs,
    [string]$phaseLabel
) {
    $verifyWatch = [Diagnostics.Stopwatch]::StartNew()
    $lastCount = -1
    $lastSelectedIndices = @()
    $lastSelectedName = $null
    $lastError = $null
    do {
        $targetProc.Refresh()
        if ($targetProc.HasExited) {
            throw "Browser exited during restore tab verification ($phaseLabel)"
        }
        try {
            $windowHandle = $targetProc.MainWindowHandle
            if ($windowHandle -ne [IntPtr]::Zero) {
                $curRoot = [System.Windows.Automation.AutomationElement]::FromHandle($windowHandle)
                $bar = $curRoot.FindFirst([System.Windows.Automation.TreeScope]::Children, $barFilter)
                if ($bar) {
                    $items = $bar.FindAll([System.Windows.Automation.TreeScope]::Children, $tabFilter)
                    $itemCount = $items.Count
                    $lastCount = $itemCount
                    $selectedIndices = [System.Collections.Generic.List[int]]::new()
                    $selectedName = $null
                    for ($i = 0; $i -lt $itemCount; $i++) {
                        $item = $items.Item($i)
                        $selPattern = $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
                        if ($selPattern.Current.IsSelected) {
                            $selectedIndices.Add($i)
                            $selectedName = $item.Current.Name
                        }
                    }
                    $lastSelectedIndices = @($selectedIndices.ToArray())
                    $lastSelectedName = $selectedName
                    if (
                        $itemCount -eq $expectedCount -and
                        $selectedIndices.Count -eq 1 -and
                        $selectedIndices[0] -eq $expectedActiveIndex -and
                        $selectedName -eq $expectedActiveName
                    ) {
                        return [pscustomobject]@{
                            Root = $curRoot
                            TabCount = $itemCount
                            ActiveIndex = $selectedIndices[0]
                            ActiveName = $selectedName
                            ElapsedFromLaunchMs = $launchWatch.ElapsedMilliseconds
                        }
                    }
                }
            }
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            $lastError = $_.Exception.Message
        } catch [System.InvalidOperationException] {
            $lastError = $_.Exception.Message
        } catch [System.Runtime.InteropServices.COMException] {
            $lastError = $_.Exception.Message
        }
        Start-Sleep -Milliseconds 40
    } while ($verifyWatch.ElapsedMilliseconds -lt $timeoutMs)

    $detail = "lastCount=$lastCount, selectedCount=$($lastSelectedIndices.Count), selectedIndices=[$($lastSelectedIndices -join ',')], selectedName='$lastSelectedName'"
    if ($lastError) { $detail += ", lastError='$lastError'" }
    throw "Restore tab verification timed out after ${timeoutMs}ms ($phaseLabel): expected $expectedCount tabs with active index $expectedActiveIndex ('$expectedActiveName'); $detail"
}

function Get-IdleSamples(
    [int]$rootPid,
    [int[]]$waitList,
    [string]$webviewDataDir,
    $targetProc,
    [int]$maxAttempts = 1,
    [int]$delayMs = 200,
    [string]$contextLabel = ''
) {
    $idleSamples = @()
    $prevWait = 0
    foreach ($waitMs in $waitList) {
        $deltaWait = $waitMs - $prevWait
        if ($deltaWait -gt 0) {
            Start-Sleep -Milliseconds $deltaWait
        }
        $prevWait = $waitMs
        $idleMem = Measure-TreeMemorySample $rootPid $webviewDataDir $targetProc $maxAttempts $delayMs "$contextLabel wait_ms=$waitMs"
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
            observed_tree_procs = $idleMem.observed_tree_procs
            total_mb = $idleMem.total_mb
            total_private_mb = $idleMem.total_private_mb
            webview2_attributed = $idleMem.webview2_attributed
            webview2_missing_reason = $idleMem.webview2_missing_reason
            webview2_crash_dumps = $idleMem.webview2_crash_dumps
            webview2_resample_attempts = $idleMem.webview2_resample_attempts
        }
    }
    return @($idleSamples)
}

function Measure-WakeEvent(
    [int]$rootPid,
    [string]$tracePath,
    [int]$targetTabIndex = 0,
    [string]$webviewDataDir = '',
    $targetProc = $null,
    [int]$maxAttempts = 6,
    [int]$delayMs = 200,
    [string]$contextLabel = ''
) {
    if ($WakeIdleMs -gt 0) {
        Start-Sleep -Milliseconds $WakeIdleMs
    }
    $beforeWake = Measure-TreeMemorySample $rootPid $webviewDataDir $targetProc $maxAttempts $delayMs "$contextLabel wake-before"
    $switchMs = Select-TabForWake $targetTabIndex
    if ($WakeSettleMs -gt 0) {
        Start-Sleep -Milliseconds $WakeSettleMs
    }
    $afterWake = Measure-TreeMemorySample $rootPid $webviewDataDir $targetProc $maxAttempts $delayMs "$contextLabel wake-after"
    $lifecycle = Get-LifecycleSummary $tracePath
    $events = @($lifecycle.events)
    $eventsText = $events -join "`n"
    $woke = $null
    if ($RestoreSession) {
        if ($events.Count) {
            $targetTabId = $targetTabIndex + 1
            $woke = [bool]($eventsText -match "(?s)view-slept id=$targetTabId\b.*view-created id=$targetTabId\b")
        }
    } elseif ($events.Count -and $events[0] -match 'view-created id=(\d+)') {
        if ($targetTabIndex -eq 0) {
            $firstId = $Matches[1]
            $woke = [bool]($eventsText -match "(?s)view-slept id=$firstId\b.*view-created id=$firstId\b")
        }
    }
    $canDiffTotal = ($null -ne $beforeWake.total_mb -and $null -ne $afterWake.total_mb)
    $deltaMb = if ($canDiffTotal) { [Math]::Round($afterWake.total_mb - $beforeWake.total_mb, 2) } else { $null }
    $deltaPrivateMb = if ($canDiffTotal -and $null -ne $beforeWake.total_private_mb -and $null -ne $afterWake.total_private_mb) {
        [Math]::Round($afterWake.total_private_mb - $beforeWake.total_private_mb, 2)
    } else {
        $null
    }
    $deltaWvProcs = if ($canDiffTotal -and $null -ne $beforeWake.webview2_procs -and $null -ne $afterWake.webview2_procs) {
        $afterWake.webview2_procs - $beforeWake.webview2_procs
    } else {
        $null
    }
    $rendererIncreased = if ($null -ne $deltaWvProcs) { ($deltaWvProcs -gt 0) } else { $null }
    $wakeObj = [pscustomobject]@{
        tab_index = $targetTabIndex
        wait_ms = $WakeIdleMs
        switch_ms = $switchMs
        selection_ms = $switchMs
        uia_selection_ms = $switchMs
        before = $beforeWake
        after = $afterWake
        delta_mb = $deltaMb
        delta_private_mb = $deltaPrivateMb
        delta_webview2_procs = $deltaWvProcs
        wake_detected = $woke
        renderer_count_increased = $rendererIncreased
        lifecycle = ConvertTo-PublicLifecycle $lifecycle
    }
    if ($RestoreSession) {
        $targetViewCreated = [bool]($eventsText -match "view-created id=$($targetTabIndex + 1)\b")
        $wakeObj | Add-Member -NotePropertyName target_view_created_detected -NotePropertyValue $targetViewCreated
    }
    return $wakeObj
}

function Get-Percentile($values, [double]$percentile) {
    $filtered = [System.Collections.Generic.List[double]]::new()
    if ($null -ne $values) {
        foreach ($v in @($values)) {
            if ($null -ne $v) {
                $filtered.Add([double]$v)
            }
        }
    }
    $count = $filtered.Count
    if ($count -eq 0) { return $null }
    $sorted = @($filtered.ToArray() | Sort-Object)
    if ($count -eq 1) { return [double]$sorted[0] }
    $rank = ($percentile / 100.0) * ($count - 1)
    $lower = [int][Math]::Floor($rank)
    $upper = [int][Math]::Ceiling($rank)
    if ($lower -eq $upper) { return [double]$sorted[$lower] }
    $weight = $rank - $lower
    return [double]$sorted[$lower] + ($weight * ([double]$sorted[$upper] - [double]$sorted[$lower]))
}

function Get-Median($values) {
    $val = Get-Percentile $values 50
    if ($null -eq $val) { return $null }
    return [Math]::Round($val, 3)
}

function Get-MetricStats($values) {
    $filtered = [System.Collections.Generic.List[double]]::new()
    if ($null -ne $values) {
        foreach ($v in @($values)) {
            if ($null -ne $v) {
                $filtered.Add([double]$v)
            }
        }
    }
    $count = $filtered.Count
    if ($count -eq 0) {
        return [pscustomobject]@{
            count = 0
            p50 = $null
            p95 = $null
            raw = @()
        }
    }
    $raw = $filtered.ToArray()
    return [pscustomobject]@{
        count = $count
        p50 = [Math]::Round((Get-Percentile $raw 50), 3)
        p95 = [Math]::Round((Get-Percentile $raw 95), 3)
        raw = @($raw)
    }
}

$control = [System.Windows.Automation.AutomationElement]::ControlTypeProperty
$barFilter = [System.Windows.Automation.PropertyCondition]::new($control, [System.Windows.Automation.ControlType]::Tab)
$tabFilter = [System.Windows.Automation.PropertyCondition]::new($control, [System.Windows.Automation.ControlType]::TabItem)
$newFilter = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, 'Yeni Sekme')

$counts = @($TabCounts | Sort-Object -Unique)
if (!$counts.Count -or $counts[0] -lt 1) { throw 'Positive tab counts required' }
$idleWaits = @($IdleWaitMs | Sort-Object -Unique)
if ($idleWaits.Count -and $idleWaits[0] -lt 0) { throw 'IdleWaitMs values must be non-negative' }

if ($RestoreSession) {
    foreach ($count in $counts) {
        [void](Resolve-ExpectedActiveTabIndex $count $ActiveTabIndex)
    }
}

$effectiveIdleCpuWindowMs = if ($IdleCpuWindowMs -ge 0) {
    $IdleCpuWindowMs
} elseif ($RestoreSession) {
    5000
} else {
    0
}

$mode = if ($RestoreSession) { 'restore_session' } else { 'incremental' }
$startupTimingOrigin = [pscustomobject]@{
    window_ready_ms = 'launcher_stopwatch_from_start_process'
    uia_tabs_ready_ms = 'launcher_stopwatch_from_start_process'
    webview_created_ms = 'in_process_main_monotonic_instant'
    page_ready_ms = 'in_process_main_monotonic_instant'
    notes = 'window_ready_ms and uia_tabs_ready_ms use the external PowerShell Stopwatch started right before Start-Process. webview_created_ms and page_ready_ms share one in-process monotonic Instant::now() origin captured at the start of main(). Values are never clamped or ordered against each other.'
}
$syntheticProfileMeta = [pscustomobject]@{
    enabled = [bool]$RestoreSession
    history_count = if ($RestoreSession) { $HistoryCount } else { 0 }
    bookmark_count = if ($RestoreSession) { $BookmarkCount } else { 0 }
    active_tab_index_mode = if ($RestoreSession) {
        if ($ActiveTabIndex -ge 0) { 'fixed' } else { 'floor_half' }
    } else {
        $null
    }
    requested_active_tab_index = if ($RestoreSession -and $ActiveTabIndex -ge 0) { $ActiveTabIndex } else { $null }
    idle_cpu_window_ms = $effectiveIdleCpuWindowMs
}

$savedEnv = Save-EnvState @('OXIBROWSER_PROFILE_DIR', 'OXIBROWSER_OFFLINE', 'RUST_LOG', 'WEBVIEW2_USER_DATA_FOLDER')
$rows = @()

try {
    $env:OXIBROWSER_OFFLINE = '1'
    if ($RestoreSession) {
        foreach ($target in $counts) {
            $expectedActiveIndex = Resolve-ExpectedActiveTabIndex $target $ActiveTabIndex
            $expectedActiveName = "Bench Tab $($expectedActiveIndex + 1)"
            foreach ($n in 1..$Runs) {
                $proc = $null
                $isolated = New-IsolatedProfileDir "profile-restore-n$target-r$n"
                [void](Write-SyntheticProfileJson $isolated.ProfileDir $target $expectedActiveIndex $HistoryCount $BookmarkCount)
                $env:OXIBROWSER_PROFILE_DIR = $isolated.ProfileDir
                $env:WEBVIEW2_USER_DATA_FOLDER = $isolated.WebView2DataDir
                $env:RUST_LOG = 'oxibrowser_bench=debug'
                $trace = Join-Path $OutDir ("lifecycle-restore-n$target-r$n-" + [guid]::NewGuid().ToString('N') + '.log')
                try {
                    $sw = [Diagnostics.Stopwatch]::StartNew()
                    $proc = Start-Process -FilePath $ExePath -WindowStyle Hidden -PassThru -RedirectStandardError $trace
                    $hwnd = [IntPtr]::Zero
                    do {
                        $proc.Refresh()
                        if ($proc.HasExited) { throw 'Browser exited before opening a window' }
                        $hwnd = $proc.MainWindowHandle
                        if ($hwnd -ne [IntPtr]::Zero -and $proc.MainWindowTitle -match 'OxiBrowser') { break }
                        Start-Sleep -Milliseconds 15
                    } while ($sw.ElapsedMilliseconds -lt $WindowTimeoutMs)
                    if ($hwnd -eq [IntPtr]::Zero -or $proc.MainWindowTitle -notmatch 'OxiBrowser') {
                        throw "Window timeout after ${WindowTimeoutMs}ms"
                    }
                    $windowReadyMs = $sw.ElapsedMilliseconds

                    $initialVerify = Wait-VerifiedRestoreTabs $proc $sw $target $expectedActiveIndex $expectedActiveName $TabVerifyTimeoutMs 'initial'
                    $uiaTabsReadyMs = $initialVerify.ElapsedFromLaunchMs
                    $root = $initialVerify.Root

                    if ($StartupSettleMs -gt 0) {
                        Start-Sleep -Milliseconds $StartupSettleMs
                    }
                    if ($SettleMs -gt 0) {
                        Start-Sleep -Milliseconds $SettleMs
                    }

                    $postSettleVerify = Wait-VerifiedRestoreTabs $proc $sw $target $expectedActiveIndex $expectedActiveName $TabVerifyTimeoutMs 'post-settle'
                    $root = $postSettleVerify.Root
                    $actual = $postSettleVerify.TabCount

                    $sampleContext = "mode=$mode tabs=$actual run=$n"
                    $mem = Measure-TreeMemorySample $proc.Id $isolated.WebView2DataDir $proc $MemoryResampleAttempts $MemoryResampleDelayMs $sampleContext

                    $idleSamples = @(Get-IdleSamples $proc.Id $idleWaits $isolated.WebView2DataDir $proc 1 $MemoryResampleDelayMs "$sampleContext idle")
                    $idleMainCpuMs = Measure-IdleMainCpuDelta $proc $effectiveIdleCpuWindowMs

                    $lifecycleRaw = Get-LifecycleSummary $trace
                    $lifecycle = ConvertTo-PublicLifecycle $lifecycleRaw
                    $startupTimings = Resolve-StartupTimings $lifecycleRaw ([long]($expectedActiveIndex + 1))

                    $sample = [pscustomobject]@{
                        tabs = $actual
                        active_tab_index = $postSettleVerify.ActiveIndex
                        active_tab_name = $postSettleVerify.ActiveName
                        window_ready_ms = $windowReadyMs
                        uia_tabs_ready_ms = $uiaTabsReadyMs
                        webview_created_ms = $startupTimings.webview_created_ms
                        page_ready_ms = $startupTimings.page_ready_ms
                        shell_mb = $mem.shell_mb
                        shell_private_mb = $mem.shell_private_mb
                        webview2_mb = $mem.webview2_mb
                        webview2_private_mb = $mem.webview2_private_mb
                        webview2_procs = $mem.webview2_procs
                        other_procs = $mem.other_procs
                        other_mb = $mem.other_mb
                        other_private_mb = $mem.other_private_mb
                        tree_procs = $mem.tree_procs
                        observed_tree_procs = $mem.observed_tree_procs
                        total_mb = $mem.total_mb
                        total_private_mb = $mem.total_private_mb
                        webview2_attributed = $mem.webview2_attributed
                        webview2_missing_reason = $mem.webview2_missing_reason
                        webview2_crash_dumps = $mem.webview2_crash_dumps
                        webview2_resample_attempts = $mem.webview2_resample_attempts
                        idle_cpu_window_ms = $effectiveIdleCpuWindowMs
                        idle_main_cpu_ms = $idleMainCpuMs
                        idle_samples = $idleSamples
                    }

                    $wake = $null
                    if ($MeasureWake) {
                        if ($actual -lt 2) {
                            Write-Warning 'MeasureWake requires at least 2 tabs; skipping wake measurement'
                        } else {
                            $wakeTabIndex = if ($expectedActiveIndex -eq 0) { 1 } else { 0 }
                            $wake = Measure-WakeEvent $proc.Id $trace $wakeTabIndex $isolated.WebView2DataDir $proc $MemoryResampleAttempts $MemoryResampleDelayMs $sampleContext
                            $lifecycle = $wake.lifecycle
                        }
                    }

                    $rowObj = [pscustomobject]@{
                        mode = $mode
                        run = $n
                        tabs = $actual
                        active_tab_index = $postSettleVerify.ActiveIndex
                        active_tab_name = $postSettleVerify.ActiveName
                        profile_dir = $isolated.ProfileDir
                        window_ready_ms = $windowReadyMs
                        uia_tabs_ready_ms = $uiaTabsReadyMs
                        webview_created_ms = $startupTimings.webview_created_ms
                        page_ready_ms = $startupTimings.page_ready_ms
                        lifecycle = $lifecycle
                        samples = @($sample)
                        wake = $wake
                    }
                    $rows += $rowObj
                    Write-JsonFile (Join-Path $OutDir "run-restore-n$target-r$n.json") $rowObj 10
                } finally {
                    if ($proc -and !$proc.HasExited) {
                        [void]$proc.CloseMainWindow()
                        if (!$proc.WaitForExit(5000)) { $proc.Kill(); Write-Warning 'Window failed to close' }
                    }
                }
            }
        }
    } else {
        foreach ($n in 1..$Runs) {
            $proc = $null
            $isolated = New-IsolatedProfileDir 'profile'
            $env:OXIBROWSER_PROFILE_DIR = $isolated.ProfileDir
            $env:WEBVIEW2_USER_DATA_FOLDER = $isolated.WebView2DataDir
            $env:RUST_LOG = 'oxibrowser_bench=debug'
            $trace = Join-Path $OutDir ("lifecycle-$n-" + [guid]::NewGuid().ToString('N') + '.log')
            try {
                $sw = [Diagnostics.Stopwatch]::StartNew()
                $proc = Start-Process -FilePath $ExePath -WindowStyle Hidden -PassThru -RedirectStandardError $trace
                $hwnd = [IntPtr]::Zero
                do {
                    $proc.Refresh()
                    if ($proc.HasExited) { throw 'Browser exited before opening a window' }
                    $hwnd = $proc.MainWindowHandle
                    if ($hwnd -ne [IntPtr]::Zero -and $proc.MainWindowTitle -match 'OxiBrowser') { break }
                    Start-Sleep -Milliseconds 15
                } while ($sw.ElapsedMilliseconds -lt $WindowTimeoutMs)
                if ($hwnd -eq [IntPtr]::Zero -or $proc.MainWindowTitle -notmatch 'OxiBrowser') {
                    throw "Window timeout after ${WindowTimeoutMs}ms"
                }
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
                    $sampleContext = "mode=$mode tabs=$actual run=$n"
                    $mem = Measure-TreeMemorySample $proc.Id $isolated.WebView2DataDir $proc $MemoryResampleAttempts $MemoryResampleDelayMs $sampleContext
                    $idleSamples = @(Get-IdleSamples $proc.Id $idleWaits $isolated.WebView2DataDir $proc 1 $MemoryResampleDelayMs "$sampleContext idle")
                    $idleMainCpuMs = Measure-IdleMainCpuDelta $proc $effectiveIdleCpuWindowMs
                    $samples += [pscustomobject]@{
                        tabs = $actual
                        webview_created_ms = $null
                        page_ready_ms = $null
                        shell_mb = $mem.shell_mb
                        shell_private_mb = $mem.shell_private_mb
                        webview2_mb = $mem.webview2_mb
                        webview2_private_mb = $mem.webview2_private_mb
                        webview2_procs = $mem.webview2_procs
                        other_procs = $mem.other_procs
                        other_mb = $mem.other_mb
                        other_private_mb = $mem.other_private_mb
                        tree_procs = $mem.tree_procs
                        observed_tree_procs = $mem.observed_tree_procs
                        total_mb = $mem.total_mb
                        total_private_mb = $mem.total_private_mb
                        webview2_attributed = $mem.webview2_attributed
                        webview2_missing_reason = $mem.webview2_missing_reason
                        webview2_crash_dumps = $mem.webview2_crash_dumps
                        webview2_resample_attempts = $mem.webview2_resample_attempts
                        idle_cpu_window_ms = $effectiveIdleCpuWindowMs
                        idle_main_cpu_ms = $idleMainCpuMs
                        idle_samples = $idleSamples
                    }
                }
                $wake = $null
                $lifecycleRaw = Get-LifecycleSummary $trace
                $lifecycle = ConvertTo-PublicLifecycle $lifecycleRaw
                $startupTimings = Resolve-StartupTimings $lifecycleRaw $null
                foreach ($s in $samples) {
                    if ($s.tabs -eq 1) {
                        $s.webview_created_ms = $startupTimings.webview_created_ms
                        $s.page_ready_ms = $startupTimings.page_ready_ms
                    } else {
                        $s.webview_created_ms = $null
                        $s.page_ready_ms = $null
                    }
                }
                if ($MeasureWake) {
                    if ($tabs -lt 2) {
                        Write-Warning 'MeasureWake requires at least 2 tabs; skipping wake measurement'
                    } else {
                        $wake = Measure-WakeEvent $proc.Id $trace 0 $isolated.WebView2DataDir $proc $MemoryResampleAttempts $MemoryResampleDelayMs "mode=$mode tabs=$tabs run=$n"
                        $lifecycle = $wake.lifecycle
                    }
                }
                $rowObj = [pscustomobject]@{
                    mode = $mode
                    run = $n
                    profile_dir = $isolated.ProfileDir
                    window_ready_ms = $ready
                    webview_created_ms = $startupTimings.webview_created_ms
                    page_ready_ms = $startupTimings.page_ready_ms
                    lifecycle = $lifecycle
                    samples = $samples
                    wake = $wake
                }
                $rows += $rowObj
                Write-JsonFile (Join-Path $OutDir "run-$n.json") $rowObj 10
            } finally {
                if ($proc -and !$proc.HasExited) {
                    [void]$proc.CloseMainWindow()
                    if (!$proc.WaitForExit(5000)) { $proc.Kill(); Write-Warning 'Window failed to close' }
                }
            }
        }
    }

    $medians = @(foreach ($count in $counts) {
        $group = @($rows | ForEach-Object { $_.samples } | Where-Object { $_.tabs -eq $count })
        [pscustomobject]@{
            tabs = $count
            shell_mb = Get-Median @($group | ForEach-Object { $_.shell_mb })
            shell_private_mb = Get-Median @($group | ForEach-Object { $_.shell_private_mb })
            webview2_mb = Get-Median @($group | ForEach-Object { $_.webview2_mb })
            webview2_private_mb = Get-Median @($group | ForEach-Object { $_.webview2_private_mb })
            webview2_procs = Get-Median @($group | ForEach-Object { $_.webview2_procs })
            tree_procs = Get-Median @($group | ForEach-Object { $_.tree_procs })
            total_mb = Get-Median @($group | ForEach-Object { $_.total_mb })
            total_private_mb = Get-Median @($group | ForEach-Object { $_.total_private_mb })
        }
    })

    $stats = @(foreach ($count in $counts) {
        $group = @($rows | ForEach-Object { $_.samples } | Where-Object { $_.tabs -eq $count })
        $attributedCount = @($group | Where-Object { $_.webview2_attributed -eq $true }).Count
        $missingCount = @($group | Where-Object { $_.webview2_attributed -eq $false }).Count
        $crashDumpRuns = 0
        $crashDumpTotal = 0
        foreach ($s in $group) {
            $sampleDumps = 0
            if ($null -ne $s.webview2_crash_dumps) {
                $sampleDumps = [int]$s.webview2_crash_dumps
            }
            if ($null -ne $s.idle_samples) {
                foreach ($is in @($s.idle_samples)) {
                    if ($null -ne $is -and $null -ne $is.webview2_crash_dumps -and [int]$is.webview2_crash_dumps -gt $sampleDumps) {
                        $sampleDumps = [int]$is.webview2_crash_dumps
                    }
                }
            }
            if ($sampleDumps -gt 0) {
                $crashDumpRuns++
            }
            $crashDumpTotal += $sampleDumps
        }
        $lifecycleRows = @(if ($RestoreSession) {
            $rows | Where-Object { $_.tabs -eq $count -and $null -ne $_.lifecycle }
        } else {
            $rows | Where-Object { $null -ne $_.lifecycle }
        })
        $processFailedTotal = 0
        $recoveredTotal = 0
        foreach ($lr in $lifecycleRows) {
            if ($null -ne $lr.lifecycle.webview_process_failed_count) {
                $processFailedTotal += [int]$lr.lifecycle.webview_process_failed_count
            }
            if ($null -ne $lr.lifecycle.webview_recovered_count) {
                $recoveredTotal += [int]$lr.lifecycle.webview_recovered_count
            }
        }
        $stat = [ordered]@{
            tabs = $count
            sample_count = $group.Count
            webview2_attributed_count = $attributedCount
            webview2_missing_count = $missingCount
            webview2_crash_dump_runs = $crashDumpRuns
            webview2_crash_dump_total = $crashDumpTotal
            webview_process_failed_total = $processFailedTotal
            webview_recovered_total = $recoveredTotal
        }
        if ($RestoreSession) {
            $stat.window_ready_ms = Get-MetricStats @($group | ForEach-Object { $_.window_ready_ms })
            $stat.uia_tabs_ready_ms = Get-MetricStats @($group | ForEach-Object { $_.uia_tabs_ready_ms })
        }
        $stat.webview_created_ms = Get-MetricStats @($group | ForEach-Object { $_.webview_created_ms })
        $stat.page_ready_ms = Get-MetricStats @($group | ForEach-Object { $_.page_ready_ms })
        $stat.shell_mb = Get-MetricStats @($group | ForEach-Object { $_.shell_mb })
        $stat.shell_private_mb = Get-MetricStats @($group | ForEach-Object { $_.shell_private_mb })
        $stat.webview2_mb = Get-MetricStats @($group | ForEach-Object { $_.webview2_mb })
        $stat.webview2_private_mb = Get-MetricStats @($group | ForEach-Object { $_.webview2_private_mb })
        $stat.webview2_procs = Get-MetricStats @($group | ForEach-Object { $_.webview2_procs })
        $stat.tree_procs = Get-MetricStats @($group | ForEach-Object { $_.tree_procs })
        $stat.total_mb = Get-MetricStats @($group | ForEach-Object { $_.total_mb })
        $stat.total_private_mb = Get-MetricStats @($group | ForEach-Object { $_.total_private_mb })
        $stat.idle_main_cpu_ms = Get-MetricStats @($group | ForEach-Object { $_.idle_main_cpu_ms })
        [pscustomobject]$stat
    })

    $idleMedians = @()
    if ($idleWaits.Count) {
        $idleMedians = @(foreach ($count in $counts) {
            $group = @($rows | ForEach-Object { $_.samples } | Where-Object { $_.tabs -eq $count })
            foreach ($waitMs in $idleWaits) {
                $ig = @($group | ForEach-Object { $_.idle_samples } | Where-Object { $_.wait_ms -eq $waitMs })
                if ($ig.Count) {
                    [pscustomobject]@{
                        tabs = $count
                        wait_ms = $waitMs
                        shell_mb = Get-Median @($ig | ForEach-Object { $_.shell_mb })
                        shell_private_mb = Get-Median @($ig | ForEach-Object { $_.shell_private_mb })
                        webview2_mb = Get-Median @($ig | ForEach-Object { $_.webview2_mb })
                        webview2_private_mb = Get-Median @($ig | ForEach-Object { $_.webview2_private_mb })
                        webview2_procs = Get-Median @($ig | ForEach-Object { $_.webview2_procs })
                        tree_procs = Get-Median @($ig | ForEach-Object { $_.tree_procs })
                        total_mb = Get-Median @($ig | ForEach-Object { $_.total_mb })
                        total_private_mb = Get-Median @($ig | ForEach-Object { $_.total_private_mb })
                    }
                }
            }
        })
    }

    $wakeMedian = $null
    $wakeStats = $null
    $wakeRows = @($rows | Where-Object { $null -ne $_.wake } | ForEach-Object { $_.wake })
    if ($wakeRows.Count) {
        $wakeMedian = [pscustomobject]@{
            runs = $wakeRows.Count
            wait_ms = $WakeIdleMs
            switch_ms = Get-Median @($wakeRows | ForEach-Object { $_.switch_ms })
            selection_ms = Get-Median @($wakeRows | ForEach-Object { $_.selection_ms })
            uia_selection_ms = Get-Median @($wakeRows | ForEach-Object { $_.uia_selection_ms })
            delta_mb = Get-Median @($wakeRows | ForEach-Object { $_.delta_mb })
            delta_private_mb = Get-Median @($wakeRows | ForEach-Object { $_.delta_private_mb })
            delta_webview2_procs = Get-Median @($wakeRows | ForEach-Object { $_.delta_webview2_procs })
        }
        $wakeStats = [pscustomobject]@{
            sample_count = $wakeRows.Count
            wait_ms = $WakeIdleMs
            switch_ms = Get-MetricStats @($wakeRows | ForEach-Object { $_.switch_ms })
            selection_ms = Get-MetricStats @($wakeRows | ForEach-Object { $_.selection_ms })
            uia_selection_ms = Get-MetricStats @($wakeRows | ForEach-Object { $_.uia_selection_ms })
            delta_mb = Get-MetricStats @($wakeRows | ForEach-Object { $_.delta_mb })
            delta_private_mb = Get-MetricStats @($wakeRows | ForEach-Object { $_.delta_private_mb })
            delta_webview2_procs = Get-MetricStats @($wakeRows | ForEach-Object { $_.delta_webview2_procs })
        }
    }

    $windowReadyValues = @($rows | ForEach-Object { $_.window_ready_ms })
    $windowReadyStats = Get-MetricStats $windowReadyValues

    $result = [pscustomobject]@{
        exe = $ExePath
        mode = $mode
        startup_timing_origin = $startupTimingOrigin
        synthetic_profile = $syntheticProfileMeta
        runs = @($rows)
        median_window_ms = Get-Median $windowReadyValues
        window_ready_stats = $windowReadyStats
        medians = $medians
        stats = $stats
        idle_medians = $idleMedians
        wake_median = $wakeMedian
        wake_stats = $wakeStats
    }
    Write-JsonFile (Join-Path $OutDir 'bench.json') $result 10

    $summary = [pscustomobject]@{
        mode = $mode
        startup_timing_origin = $startupTimingOrigin
        synthetic_profile = $syntheticProfileMeta
        median_window_ms = $result.median_window_ms
        window_ready_stats = $windowReadyStats
        medians = $medians
        stats = $stats
    }
    if ($idleMedians.Count) { $summary | Add-Member -NotePropertyName idle_medians -NotePropertyValue $idleMedians }
    if ($null -ne $wakeMedian) { $summary | Add-Member -NotePropertyName wake_median -NotePropertyValue $wakeMedian }
    if ($null -ne $wakeStats) { $summary | Add-Member -NotePropertyName wake_stats -NotePropertyValue $wakeStats }
    $summary | ConvertTo-Json -Depth 8
} finally {
    Restore-EnvState $savedEnv
}
