param(
    [Parameter(Mandatory = $true)][int]$RootProcessId,
    [Parameter(Mandatory = $true)][string]$OutputPath,
    [ValidateRange(200, 10000)][int]$IntervalMs = 1200
)

$ErrorActionPreference = 'Stop'
$parentDir = Split-Path -Parent $OutputPath
if ($parentDir -and -not (Test-Path -LiteralPath $parentDir)) {
    New-Item -ItemType Directory -Path $parentDir -Force | Out-Null
}
$clock = [System.Diagnostics.Stopwatch]::Frequency
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

$rootProc = $null
try {
    $rootProc = Get-CimInstance Win32_Process -Filter "ProcessId=$RootProcessId" -Property ProcessId,CreationDate -ErrorAction Stop
} catch {
    exit 0
}
if (-not $rootProc -or -not $rootProc.CreationDate) {
    exit 0
}
$rootCreationFt = [long]$rootProc.CreationDate.ToUniversalTime().ToFileTimeUtc()

while (Get-Process -Id $RootProcessId -ErrorAction SilentlyContinue) {
    $started = [System.Diagnostics.Stopwatch]::GetTimestamp() / $clock
    $sampleFileTimeUtc = [long][System.DateTime]::UtcNow.ToFileTimeUtc()
    $candidates = @()
    try {
        $candidates = @(Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,Name,CreationDate,KernelModeTime,UserModeTime,WorkingSetSize,PrivatePageCount -ErrorAction Stop)
    } catch {
        break
    }

    $byPid = @{}
    $ctimeByPid = @{}
    foreach ($p in $candidates) {
        $procPid = [int]$p.ProcessId
        $byPid[$procPid] = $p
        if ($p.CreationDate) {
            $ctimeByPid[$procPid] = [long]$p.CreationDate.ToUniversalTime().ToFileTimeUtc()
        }
    }
    if (-not $byPid.ContainsKey($RootProcessId) -or $ctimeByPid[$RootProcessId] -ne $rootCreationFt) {
        break
    }

    $owned = [System.Collections.Generic.HashSet[int]]::new()
    $null = $owned.Add($RootProcessId)
    do {
        $added = $false
        foreach ($p in $candidates) {
            $childPid = [int]$p.ProcessId
            $parentPid = [int]$p.ParentProcessId
            if ($owned.Contains($childPid) -or -not $owned.Contains($parentPid)) { continue }
            $childCt = $ctimeByPid[$childPid]
            $parentCt = $ctimeByPid[$parentPid]
            if ($null -ne $childCt -and $null -ne $parentCt -and $childCt -lt $parentCt) { continue }
            $null = $owned.Add($childPid)
            $added = $true
        }
    } while ($added)

    $processes = @(foreach ($p in $candidates) {
        $procPid = [int]$p.ProcessId
        if (-not $owned.Contains($procPid)) { continue }
        [ordered]@{
            pid           = $procPid
            name          = $p.Name
            parent        = [int]$p.ParentProcessId
            creation_time = $ctimeByPid[$procPid]
            cpu_100ns     = [long]$p.KernelModeTime + [long]$p.UserModeTime
            working_bytes = [long]$p.WorkingSetSize
            private_bytes = [long]$p.PrivatePageCount
        }
    })

    $gpu = $null
    $gpuError = $null
    try {
        $engines = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -ErrorAction Stop)
        $gpu = @($engines | Where-Object {
            $_.Name -match '^pid_(\d+)_' -and $owned.Contains([int]$Matches[1])
        } | ForEach-Object {
            [ordered]@{
                engine  = $_.Name
                percent = [double]$_.UtilizationPercentage
            }
        })
    } catch {
        $gpuError = $_.Exception.Message
    }

    $sample = [ordered]@{
        t            = $started
        filetime_utc = $sampleFileTimeUtc
        processes    = $processes
        gpu          = $gpu
        gpu_error    = $gpuError
        cpu_logical  = [int]$env:NUMBER_OF_PROCESSORS
    }
    $line = ($sample | ConvertTo-Json -Depth 6 -Compress) + "`n"
    [System.IO.File]::AppendAllText($OutputPath, $line, $utf8NoBom)

    $elapsedMs = 1000 * ([System.Diagnostics.Stopwatch]::GetTimestamp() / $clock - $started)
    $remaining = $IntervalMs - $elapsedMs
    if ($remaining -gt 0) {
        Start-Sleep -Milliseconds ([int]$remaining)
    }
}
