# MiPCM Patch: fixed logon check. No package, file path or command is supplied by the task caller.
$ErrorActionPreference = 'Stop'
[void][Reflection.Assembly]::Load('System.ServiceProcess, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b03f5f7f11d50a3a')
$names = @('micont_service', 'dist_service', 'DistributedService', 'handoff_service')

function Get-ContinuityServices {
    $query = 'SELECT * FROM Win32_Service WHERE Name=''micont_service'' OR Name=''dist_service'' OR Name=''DistributedService'' OR Name=''handoff_service'''
    $items = @{}
    $searcher = [System.Management.ManagementObjectSearcher]::new($query)
    try {
        foreach ($item in $searcher.Get()) {
            if ($names -contains $item.Name) { $items[$item.Name] = $item }
        }
    } finally { $searcher.Dispose() }
    return $items
}

function Test-ContinuitySignal([string]$text) {
    $state = 'unknown'
    foreach ($line in $text.Split([char]10)) {
        if ($line.Contains('MiAccountBase::OnAccountLogin')) { $state = 'healthy'; continue }
        if ($line.Contains('MiAccountBase::OnAccountLogout')) { $state = 'logout'; continue }
        if ($state -eq 'logout') { continue }
        if ($line.Contains('SetAdvertisingConfig') -and $line -cmatch 'set account_id=\s*0+(?:[\s,;\]\)]|$)') {
            $state = 'stuck'
        } elseif ($line.Contains('SetAdvertisingConfig') -and $line -cmatch 'set account_id=\s*[0-9]') {
            $state = 'healthy'
        } elseif ($state -ne 'healthy' -and (
            ($line.Contains('RefreshAccountRegion') -and $line.Contains('get account region timeout')) -or
            ($line.Contains('UserInfo::GetRegionCode') -and $line.Contains('can not get user token')) -or
            $line.Contains('this_account_id=[0000]'))) {
            $state = 'stuck'
        }
    }
    return $state -eq 'stuck'
}

function Test-ContinuityTimeout([uint32]$servicePid) {
    if (!$servicePid) { return $false }
    $dir = [IO.Path]::Combine([Environment]::GetFolderPath('CommonApplicationData'), 'MI\Lyra\Log')
    if (![IO.Directory]::Exists($dir)) { return $false }
    $tag = '_{0:D6}_' -f $servicePid
    $latest = $null
    foreach ($file in [IO.DirectoryInfo]::new($dir).EnumerateFiles('micont_service_micont_*.log')) {
        if (!$file.Name.Contains($tag) -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
        if (!$latest -or $file.LastWriteTimeUtc -gt $latest.LastWriteTimeUtc -or
            ($file.LastWriteTimeUtc -eq $latest.LastWriteTimeUtc -and $file.Name -gt $latest.Name)) { $latest = $file }
    }
    if (!$latest -or $latest.Length -gt 16MB -or $latest.LastWriteTimeUtc -lt [Diagnostics.Process]::GetProcessById($servicePid).StartTime.ToUniversalTime()) { return $false }
    $stream = [IO.File]::Open($latest.FullName, 'Open', 'Read', 'ReadWrite, Delete')
    try {
        $bytes = [byte[]]::new($latest.Length)
        if ($stream.Read($bytes, 0, $bytes.Length) -ne $bytes.Length -or $stream.Length -ne $bytes.Length) { return $false }
        return Test-ContinuitySignal ([Text.UTF8Encoding]::new($false, $true).GetString($bytes))
    } finally { $stream.Dispose() }
}

function Get-ContinuityOrder($services) {
    $left = @()
    foreach ($name in $names) {
        $s = $services[$name]
        if (!$s -or $s.State -eq 'Stopped') { continue }
        if ($s.State -ne 'Running' -or $s.StartMode -ne 'Auto' -or !$s.DelayedAutoStart) { return }
        $left += $name
    }
    if ($left -notcontains 'micont_service') { return }
    $order = @()
    while ($left.Count) {
        $ready = $null
        foreach ($name in $left) {
            $controller = [System.ServiceProcess.ServiceController]::new($name)
            try {
                $blocked = $false
                foreach ($dep in $controller.ServicesDependedOn) {
                    if ($dep.Status -ne 'Running') { return }
                    if ($left -contains $dep.ServiceName) { $blocked = $true }
                }
                if (!$blocked) { $ready = $name; break }
            } finally { $controller.Dispose() }
        }
        if (!$ready) { return }
        $order += $ready
        $left = @($left -ne $ready)
    }
    return $order
}

function Wait-ContinuityState($service, $state) {
    $until = [DateTime]::UtcNow.AddSeconds(15)
    do {
        $service.Get()
        if ($service.State -eq $state) { return }
        [Threading.Thread]::Sleep(200)
    } while ([DateTime]::UtcNow -lt $until)
    throw 'Continuity service transition timed out'
}

function Invoke-ContinuityCheck {
    $first = Get-ContinuityServices
    $servicePid = $first['micont_service'].ProcessId
    if (!(Test-ContinuityTimeout $servicePid)) { return }
    [Threading.Thread]::Sleep(2000)
    $services = Get-ContinuityServices
    if ($servicePid -ne $services['micont_service'].ProcessId -or !(Test-ContinuityTimeout $servicePid)) { return }
    $order = @(Get-ContinuityOrder $services)
    $stopped = @()
    try {
        for ($i = $order.Count - 1; $i -ge 0; $i--) {
            $service = $services[$order[$i]]
            $service.Get()
            if ($service.State -ne 'Running' -or $service.ProcessId -ne $first[$order[$i]].ProcessId) { return }
            if ($service.InvokeMethod('StopService', [object[]]@()) -ne 0) { throw 'Could not stop continuity service' }
            $stopped = @($service) + $stopped
            Wait-ContinuityState $service 'Stopped'
        }
    } finally {
        $failed = $false
        foreach ($service in $stopped) {
            try {
                $service.Get()
                if ($service.State -eq 'Stop Pending') { Wait-ContinuityState $service 'Stopped' }
                if ($service.State -eq 'Stopped') {
                    if ($service.InvokeMethod('StartService', [object[]]@()) -ne 0) { throw 'Could not start continuity service' }
                    Wait-ContinuityState $service 'Running'
                }
            } catch { $failed = $true }
        }
        if ($failed) { throw 'Could not restore all continuity services' }
    }
}

# Task entry
$lock = [Threading.Mutex]::new($false, 'Global\MiPCM_ContinuityMaintenance_v3')
try {
    try { $held = $lock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $held = $true }
    if ($held) {
        try { Invoke-ContinuityCheck } finally { $lock.ReleaseMutex() }
    }
} finally { $lock.Dispose() }
