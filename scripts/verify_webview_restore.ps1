# Validate an isolated -RestoreSession benchmark after all processes have closed.
# Use a fresh output directory so late Crashpad dumps cannot be missed or misattributed.
param(
    [Parameter(Mandatory)][string]$OutDir,
    [ValidateRange(1,100)][int]$Runs = 4,
    [int[]]$TabCounts = @(50,100)
)
$ErrorActionPreference = 'Stop'
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path
$report = Get-Content -LiteralPath (Join-Path $OutDir 'bench.json') -Raw | ConvertFrom-Json
if ($report.mode -ne 'restore_session' -or !$TabCounts.Count) { throw 'Expected a restore-session benchmark.' }
$expected = $TabCounts.Count * $Runs
if (@($TabCounts | Sort-Object -Unique).Count -ne $TabCounts.Count -or
    @($report.runs).Count -ne $expected -or
    @(Get-ChildItem -LiteralPath $OutDir -File -Filter 'lifecycle-restore-*.log').Count -ne $expected) {
    throw 'Use a fresh directory with exactly the requested runs.'
}
$profiles = @{}
$errorsFound = [System.Collections.Generic.List[string]]::new()
foreach ($tabs in $TabCounts) {
    for ($run = 1; $run -le $Runs; $run++) {
        $key = "n$tabs-r$run"
        $rows = @($report.runs | Where-Object { $_.tabs -eq $tabs -and $_.run -eq $run })
        $logs = @(Get-ChildItem -LiteralPath $OutDir -File -Filter "lifecycle-restore-$key-*.log")
        if ($rows.Count -ne 1 -or $logs.Count -ne 1) {
            $errorsFound.Add("$key missing or duplicate record")
            continue
        }
        $row = $rows[0]
        $profile = Get-Item -LiteralPath $row.profile_dir
        if (!$profile.PSIsContainer -or $profile.Parent.FullName -ne $OutDir -or
            ($profile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $profiles.ContainsKey($profile.FullName)) {
            throw "Invalid or reused profile for $key"
        }
        $profiles[$profile.FullName] = $true
        if (!$row.lifecycle.first_webview_created_detected -or $null -eq $row.webview_created_ms -or
            !$row.samples -or $row.lifecycle.webview_process_failed_count -ne 0 -or
            $row.lifecycle.webview_recovered_count -ne 0) {
            $errorsFound.Add("$key incomplete or failed lifecycle")
        }
        $measurements = @($row.samples)
        foreach ($sample in $row.samples) {
            if ($sample.idle_samples) { $measurements += @($sample.idle_samples) }
        }
        if ($null -ne $row.wake) { $measurements += @($row.wake.before, $row.wake.after) }
        foreach ($measurement in $measurements) {
            if ($measurement.webview2_attributed -ne $true -or $measurement.webview2_procs -lt 1 -or
                $measurement.webview2_crash_dumps -ne 0) {
                $errorsFound.Add("$key missing WebView2 process or dump detected")
            }
        }
        $events = Get-Content -LiteralPath $logs[0].FullName -Raw
        if (!$events -or $events -notmatch 'view-created ' -or $events -notmatch 'view-page-ready ' -or
            $null -eq $row.uia_tabs_ready_ms -or $null -eq $row.page_ready_ms) {
            $errorsFound.Add("$key readiness not confirmed")
        }
        if ($events -match 'view-process-failed |view-recovered ') {
            $errorsFound.Add("$key WebView2 failure or recovery")
        }
    }
}
$running = Get-CimInstance Win32_Process -Filter "Name='oxibrowser.exe' OR Name='msedgewebview2.exe'" |
    Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf($OutDir, [StringComparison]::OrdinalIgnoreCase) -ge 0 }
if ($running) { throw 'Benchmark processes still running. Check again after shutdown.' }
$dumps = @(Get-ChildItem -LiteralPath $OutDir -Recurse -File -Filter '*.dmp')
if ($dumps.Count) { $errorsFound.Add("$($dumps.Count) dump(s) found after shutdown") }
if ($errorsFound.Count) { throw ($errorsFound -join [Environment]::NewLine) }
Write-Output "WebView2 restore verified for $($TabCounts -join ', ') tabs x $Runs runs."
