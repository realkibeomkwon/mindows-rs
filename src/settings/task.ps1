param($Mode, $Exe)
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$user = $identity.Name
$arguments = 'url.dll,FileProtocolHandler "' + $Exe + '"'
function Test-Owner($name) {
    if (!$name) { return $false }
    if ($name -eq $identity.User.Value) { return $true }
    return $name -eq $user
}
function Test-Task($d) {
    $a = $d.Actions.Item(1)
    $t = $d.Triggers.Item(1)
    return ($d.Actions.Count -eq 1 -and $a.Type -eq 0 -and $a.Path -eq 'rundll32.exe' -and
        $a.Arguments -eq $arguments -and !$a.WorkingDirectory -and
        $d.Triggers.Count -eq 1 -and $t.Type -eq 9 -and (Test-Owner $t.UserId) -and
        $d.Principal.LogonType -eq 3 -and $d.Principal.RunLevel -eq 0 -and (Test-Owner ([xml]$d.XmlText).Task.Principals.Principal.UserId))
}
$svc = New-Object -ComObject Schedule.Service
$svc.Connect()
$folder = $svc.GetFolder('\')
try { $existing = $folder.GetTask('Mindows') }
catch { if ($_.Exception.HResult -ne -2147024894) { throw } }
if ($existing -and !(Test-Task $existing.Definition)) { exit 2 }
$enabled = $existing -and $existing.Enabled -and $existing.Definition.Triggers.Item(1).Enabled
if ($Mode -eq 'Query') { exit (10 + [int]$enabled) }
if ($Mode -eq 'Remove') {
    if ($existing) { $folder.DeleteTask('Mindows', 0) }
    exit 0
}
if ($Mode -notin @('Enable','Disable')) { exit 2 }
if ($enabled -eq ($Mode -eq 'Enable')) { exit (10 + [int]$enabled) }
if ($enabled) {
    $folder.DeleteTask('Mindows', 0)
} else {
    $task = $svc.NewTask(0)
    $task.Triggers.Create(9).UserId = $user
    $task.Principal.UserId = $user
    $task.Principal.LogonType = 3
    $task.Principal.RunLevel = 0
    $task.Settings.DisallowStartIfOnBatteries = $false
    $task.Settings.StopIfGoingOnBatteries = $false
    $task.Settings.ExecutionTimeLimit = 'PT0S'
    $task.Settings.Priority = 4
    $a = $task.Actions.Create(0)
    $a.Path = 'rundll32.exe'
    $a.Arguments = $arguments
    $flags = if ($existing) { 4 } else { 2 }
    $null = $folder.RegisterTaskDefinition('Mindows', $task, $flags, $null, $null, 3)
}
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if ((Get-ItemPropertyValue $run Mindows -ErrorAction SilentlyContinue) -in @($Exe, ('"' + $Exe + '"'))) {
    Remove-ItemProperty $run Mindows
}
exit (10 + [int](!$enabled))
