# Run as the interactive Windows user with an existing SSH key and known host.
param(
    [Parameter(Mandatory)][string]$SshHost,
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'AIPP\SyncRecovery'),
    [switch]$Schedule
)
$ErrorActionPreference = 'Stop'
if ($SshHost -notmatch '^[\w.]+@[\w.-]+$') {throw 'Expected user@host'}
$Root = [IO.Path]::GetFullPath($Root)
if (-not (Test-Path -LiteralPath $Root)) {
    [void][IO.Directory]::CreateDirectory($Root)
    $acl = [System.Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true,$false)
    $me = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl.AddAccessRule([System.Security.AccessControl.FileSystemAccessRule]::new($me,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))
    Set-Acl -LiteralPath $Root -AclObject $acl
}
$item = Get-Item -LiteralPath $Root
if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {throw 'Use a private local directory'}
$acl = Get-Acl -LiteralPath $Root
if (-not $acl.AreAccessRulesProtected -or $acl.Access.Count -ne 1 -or
    $acl.Access[0].IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value) {
    throw 'Expected a private directory owned by the current user'
}
$python = (Get-Command python.exe -CommandType Application | Select-Object -First 1).Source
foreach ($name in @('offsite.py','check_member_storage.py')) {
    $source = Join-Path $PSScriptRoot $name
    $target = Join-Path $Root $name
    if ((Test-Path -LiteralPath $target) -and ((Get-Item -LiteralPath $target).Attributes -band [IO.FileAttributes]::ReparsePoint)) {throw 'Unexpected link'}
    Copy-Item -LiteralPath $source -Destination $target
}
$program = Join-Path $Root 'offsite.py'
$folder = Join-Path $Root 'archives'
if (-not $Schedule) {
    & $python -E -B $program backup --folder $folder --host $SshHost
    exit $LASTEXITCODE
}
if (-not (Test-Path -LiteralPath (Join-Path $folder 'recovery.dpapi'))) {throw 'Run a manual backup first'}
$principal = New-ScheduledTaskPrincipal -UserId ([System.Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Hours 3) -RestartCount 2 -RestartInterval (New-TimeSpan -Minutes 30)
$hiddenPython = Join-Path (Split-Path $python -Parent) 'pythonw.exe'
if (-not (Test-Path -LiteralPath $hiddenPython)) {throw 'Missing pythonw.exe'}
$action = New-ScheduledTaskAction -Execute $hiddenPython -Argument ('-E -B "{0}" backup --folder "{1}" --host {2}' -f $program,$folder,$SshHost)
$trigger = New-ScheduledTaskTrigger -Daily -At '03:15'
$task = 'AIPP-Sync-Offsite'
if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) {throw 'Task already exists, inspect it before changing'}
Register-ScheduledTask -TaskName $task -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Description 'Pull and verify encrypted AIPP server snapshots; keep seven per service.' | Select-Object TaskName,State
