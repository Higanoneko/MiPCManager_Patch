# Fixed Task Scheduler adapter. All parameters are data supplied by the Rust host.
$ErrorActionPreference = 'Stop'
$taskName = $env:MIPCM_GUARD_TASK
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$description = 'MIPCPlus | Check Xiaomi continuity after sign-in | ' + $env:MIPCM_GUARD_ROOT
$program = $env:MIPCM_GUARD_PROGRAM
$arguments = $env:MIPCM_GUARD_ARGUMENTS

function Test-ContinuityIdentity([string]$id) {
    if ($id -eq $sid) { return $true }
    try { return [Security.Principal.NTAccount]::new($id).Translate([Security.Principal.SecurityIdentifier]).Value -eq $sid }
    catch { return $false }
}

function Test-ContinuityTask($definition) {
    if ($definition.RegistrationInfo.Description -ne $description -or
        $definition.Actions.Count -ne 1 -or $definition.Triggers.Count -ne 1) { return $false }
    $action = $definition.Actions.Item(1)
    $trigger = $definition.Triggers.Item(1)
    return $action.Type -eq 0 -and $action.Path -eq $program -and
        $action.Arguments.Replace([string][char]13, '') -ceq $arguments -and
        $trigger.Type -eq 9 -and $trigger.Delay -eq 'PT15S' -and
        (Test-ContinuityIdentity $trigger.UserId) -and (Test-ContinuityIdentity $definition.Principal.UserId) -and
        $definition.Principal.LogonType -eq 3 -and $definition.Principal.RunLevel -eq 1 -and
        $definition.Settings.MultipleInstances -eq 2
}

$scheduler = [Activator]::CreateInstance([type]::GetTypeFromProgID('Schedule.Service'))
$scheduler.Connect()
$folder = $scheduler.GetFolder('\')
function Get-ContinuityTask([string]$name) {
    try { return $folder.GetTask($name) }
    catch {
        if ($_.Exception.GetBaseException().HResult -ne -2147024894) { throw }
    }
}
$existing = Get-ContinuityTask $taskName
$previous = Get-ContinuityTask $env:MIPCM_GUARD_PREVIOUS
if ($previous) {
    # Keep an existing MiPCM guard until explicitly removed. Never create a second logon task.
    if ($existing) { return 'other' }
    $existing = $previous
    $taskName = $env:MIPCM_GUARD_PREVIOUS
    $description = 'MiPCM Patch 3.0 | Check Xiaomi continuity after sign-in | ' + $env:MIPCM_GUARD_ROOT
}
if ($existing -and !(Test-ContinuityTask $existing.Definition)) { return 'other' }
switch ($env:MIPCM_GUARD_MODE) {
    'query' {
        if (!$existing) { return 'absent' }
        if (!$existing.Enabled -or !$existing.Definition.Triggers.Item(1).Enabled) { return 'other' }
        return 'owned'
    }
    'remove' {
        if (!$existing) { return 'absent' }
        $folder.DeleteTask($taskName, 0)
        return 'removed'
    }
    'create' {
        if ($existing) { return 'owned' }
        $task = $scheduler.NewTask(0)
        $task.RegistrationInfo.Description = $description
        $task.Principal.UserId = $sid
        $task.Principal.LogonType = 3
        $task.Principal.RunLevel = 1
        $task.Settings.MultipleInstances = 2
        $task.Settings.ExecutionTimeLimit = 'PT5M'
        $task.Settings.DisallowStartIfOnBatteries = $false
        $task.Settings.StopIfGoingOnBatteries = $false
        $trigger = $task.Triggers.Create(9)
        $trigger.UserId = $sid
        $trigger.Delay = 'PT15S'
        $action = $task.Actions.Create(0)
        $action.Path = $program
        $action.Arguments = $arguments
        # TASK_CREATE only. A concurrent creator cannot be overwritten.
        $null = $folder.RegisterTaskDefinition($taskName, $task, 2, $sid, $null, 3)
        return 'owned'
    }
    default { throw 'Unknown operation' }
}
