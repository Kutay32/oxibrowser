# Validate an isolated -RestoreSession benchmark after all processes have closed.
# Use a fresh output directory so late Crashpad dumps cannot be missed or misattributed.
param(
    [Parameter(Mandatory)][string]$OutDir,
    [ValidateRange(1,100)][int]$Runs = 4,
    [int[]]$TabCounts = @(50,100)
)
$ErrorActionPreference = 'Stop'
$report = Get-Content -LiteralPath (Join-Path $OutDir 'bench.json') -Raw | ConvertFrom-Json
if ($report.mode -ne 'restore_session' -or !$TabCounts.Count) { throw 'Expected a restore-session benchmark.' }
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
        $events = Get-Content -LiteralPath $logs[0].FullName -Raw
        if (!$events -or $events -notmatch 'view-created ' -or $events -notmatch 'view-page-ready ' -or
            $null -eq $row.uia_tabs_ready_ms -or $null -eq $row.page_ready_ms) {
            $errorsFound.Add("$key readiness not confirmed")
        }
        if ($events -match 'view-process-failed |view-recovered ' -or
            $row.lifecycle.webview_process_failed_count -gt 0 -or $row.lifecycle.webview_recovered_count -gt 0 -or
            @($row.samples | Where-Object { $_.webview2_crash_dumps -gt 0 }).Count) {
            $errorsFound.Add("$key WebView2 failure or recovery")
        }
    }
}
$dumps = @(Get-ChildItem -LiteralPath $OutDir -Recurse -File -Filter '*.dmp')
if ($dumps.Count) { $errorsFound.Add("$($dumps.Count) dump(s) found after shutdown") }
if ($errorsFound.Count) { throw ($errorsFound -join [Environment]::NewLine) }
Write-Output "WebView2 restore verified for $($TabCounts -join ', ') tabs x $Runs runs."
