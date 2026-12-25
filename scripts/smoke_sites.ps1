param(
    [string]$ExePath = (Join-Path $PSScriptRoot '../target/release/oxibrowser.exe'),
    [string]$OutDir = (Join-Path $env:TEMP ('oxibrowser-smoke-' + [guid]::NewGuid().ToString('N'))),
    [string[]]$Sites = @(
        'https://tr.wikipedia.org/wiki/Rust_(programlama_dili)',
        'https://one.one.one.one/help/',
        'https://www.google.com/',
        'https://www.youtube.com/',
        'https://github.com/'
    ),
    [hashtable]$Markers = @{
        'tr.wikipedia.org' = 'programlama dili'
        '1.1.1.1' = 'Connected to 1.1.1.1'
        'one.one.one.one' = 'Connected to 1.1.1.1|Using DNS over HTTPS|Debug Information'
        'www.google.com' = 'Google Search|Google.?da Ara|Kendimi Şanslı'
        'www.youtube.com' = 'Shorts|Subscriptions|Abonelikler'
        'github.com' = 'Sign up|Sign in|Developer platform'
        'example.com' = 'documentation examples'
    },
    [ValidateRange(1,120)][int]$TimeoutSeconds = 20
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
$ExePath = (Resolve-Path -LiteralPath $ExePath).Path
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$oldProfile = $env:OXIBROWSER_PROFILE_DIR
$oldOffline = $env:OXIBROWSER_OFFLINE
$rows = @()
$scope = [System.Windows.Automation.TreeScope]::Descendants
$type = [System.Windows.Automation.AutomationElement]::ControlTypeProperty
$documentFilter = [System.Windows.Automation.PropertyCondition]::new($type,[System.Windows.Automation.ControlType]::Document)
$cache = [System.Windows.Automation.CacheRequest]::new()
$cache.Add([System.Windows.Automation.AutomationElement]::NameProperty)
try {
    # Disable background extension installation in every clean test profile.
    $env:OXIBROWSER_OFFLINE = '1'
    foreach ($site in $Sites) {
        $proc = $null
        $env:OXIBROWSER_PROFILE_DIR = Join-Path $OutDir ('profile-' + [guid]::NewGuid().ToString('N'))
        $status = 'timeout'
        $observed = $null
        $watch = [Diagnostics.Stopwatch]::StartNew()
        try {
            $expected = [uri]$site
            if ($expected.Scheme -notin 'http','https' -or $site -match '[\s"]') { throw 'Invalid test URL' }
            $marker = $Markers[$expected.Host]
            if ([string]::IsNullOrWhiteSpace($marker)) { throw 'Missing content marker' }
            $proc = Start-Process -FilePath $ExePath -ArgumentList $site -WindowStyle Hidden -PassThru
            do {
                Start-Sleep -Milliseconds 300
                $proc.Refresh()
                if ($proc.HasExited) { throw 'Browser exited' }
                if (!$proc.MainWindowHandle.ToInt64()) { continue }
                try {
                    $root = [System.Windows.Automation.AutomationElement]::FromHandle($proc.MainWindowHandle)
                    $document = $root.FindFirst($scope,$documentFilter)
                    if (!$document) { continue }
                    $urlPattern = $null
                    if (!$document.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$urlPattern)) {
                        $status = 'unverified-url'
                        continue
                    }
                    $address = $urlPattern.Current.Value
                    $observed = ($address -split '[?#]')[0]
                    if ($observed -match '^(chrome|edge)-error:') { $status = 'error-page'; break }
                    $actual = $null
                    if (![uri]::TryCreate($address,[UriKind]::Absolute,[ref]$actual) -or
                        $actual.Scheme -ne $expected.Scheme -or $actual.Authority -ne $expected.Authority -or
                        $actual.AbsolutePath.TrimEnd('/') -cne $expected.AbsolutePath.TrimEnd('/')) {
                        $status = 'wrong-page'
                        continue
                    }
                    $status = 'unverified-content'
                    $cache.Push()
                    try { $content = $document.FindAll($scope,[System.Windows.Automation.Condition]::TrueCondition) }
                    finally { $cache.Pop() }
                    foreach ($item in $content) {
                        $label = $item.Cached.Name
                        if ($label -match 'ERR_[A-Z_]+|site can.t be reached|siteye ulaşılamıyor|connection is not private') {
                            $status = 'error-page'
                            break
                        }
                        if ($label -match $marker) { $status = 'passed' }
                    }
                    if ($status -in 'passed','error-page') { break }
                } catch [System.Windows.Automation.ElementNotAvailableException] { continue }
            } while ($watch.Elapsed.TotalSeconds -lt $TimeoutSeconds)
            if ($watch.Elapsed.TotalSeconds -ge $TimeoutSeconds -and $status -eq 'passed') { $status = 'timeout' }
        } catch {
            $status = $_.Exception.Message
        } finally {
            if ($proc -and !$proc.HasExited) {
                [void]$proc.CloseMainWindow()
                if (!$proc.WaitForExit(5000)) { $proc.Kill(); if ($status -eq 'passed') { $status = 'failed-to-close' } }
            }
        }
        $rows += [pscustomobject]@{url=$site; observed=$observed; ok=($status -eq 'passed'); status=$status; elapsed_ms=$watch.ElapsedMilliseconds}
        $rows[-1] | ConvertTo-Json -Compress
    }
} finally {
    $env:OXIBROWSER_PROFILE_DIR = $oldProfile
    $env:OXIBROWSER_OFFLINE = $oldOffline
    ConvertTo-Json -InputObject $rows -Depth 4 | Set-Content -LiteralPath (Join-Path $OutDir 'smoke_report.json')
}
if (!$rows.Count -or ($rows | Where-Object { !$_.ok })) { exit 1 }
