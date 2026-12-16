$ErrorActionPreference = 'Stop'
$program = 'windows-program'
$arguments = 'fixed-check'
$sid = 'test-principal'
$description = 'test-owner'
$action = [pscustomobject]@{ Type=0; Path=$program; Arguments=$arguments }
$trigger = [pscustomobject]@{ Type=9; UserId=$sid; Delay='PT15S' }
$actions = [pscustomobject]@{ Count=1; Row=$action }
$triggers = [pscustomobject]@{ Count=1; Row=$trigger }
foreach ($collection in @($actions, $triggers)) {
    $collection | Add-Member -MemberType ScriptMethod -Name Item -Value { param($i) if ($i -ne 1) { throw 'invalid index' }; return $this.Row }
}
$definition = [pscustomobject]@{
    RegistrationInfo = [pscustomobject]@{ Description=$description }
    Principal = [pscustomobject]@{ UserId=$sid; LogonType=3; RunLevel=1 }
    Actions = $actions
    Triggers = $triggers
    Settings = [pscustomobject]@{ MultipleInstances=2 }
}
Test-ContinuityTask $definition
$definition.Actions.Row.Arguments = 'different'
Test-ContinuityTask $definition
$definition.Actions.Row.Arguments = $arguments
$definition.RegistrationInfo.Description = 'different'
Test-ContinuityTask $definition
$definition.RegistrationInfo.Description = $description
$definition.Triggers.Count = 2
Test-ContinuityTask $definition
