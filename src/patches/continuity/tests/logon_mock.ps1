# Stand-in objects only. No SCM, task scheduler or real log access.
$ErrorActionPreference = 'Stop'
$script:events = [Collections.Generic.List[string]]::new()
$script:states = [Collections.Queue]::new()
function Get-ContinuityServices {
    $items = @{}
    foreach ($name in @('micont_service','dist_service')) {
        $s = [pscustomobject]@{ Name = $name; ProcessId = 42; State = 'Running' }
        $s | Add-Member -MemberType ScriptMethod -Name Get -Value { }
        $s | Add-Member -MemberType ScriptMethod -Name InvokeMethod -Value {
            param($method, $params)
            $script:events.Add($method + ' ' + $this.Name)
            $this.State = if ($method -eq 'StopService') { 'Stopped' } else { 'Running' }
            return 0
        }
        $items[$name] = $s
    }
    return $items
}
function Wait-ContinuityState($s, $expected) {
    if ($s.State -ne $expected) { throw 'wrong final state' }
}
function Get-ContinuityOrder($services) { return @('micont_service', 'dist_service') }
function Test-ContinuityTimeout($servicePid) { return $script:states.Dequeue() }

$script:states.Enqueue($false)
$script:states.Enqueue($true)
$script:states.Enqueue($false)
$script:states.Enqueue($true)
$script:states.Enqueue($true)
Invoke-ContinuityCheck
Invoke-ContinuityCheck
if ($script:events.Count -ne 0) { throw 'temporary failure caused a restart' }
Invoke-ContinuityCheck
$script:events -join ','
