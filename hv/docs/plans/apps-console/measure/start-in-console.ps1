# start-in-console.ps1 -Name <task> -Path <file.cmd> [-User spike]: start a
# command file in the console session, as the user logged on there, through a
# scheduled task with an interactive principal (no password). Run as SYSTEM.
param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][string]$Path, [string]$User = 'spike')
$ErrorActionPreference = 'Stop'
$action = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument "/c `"$Path`""
$principal = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Hours 1)
Register-ScheduledTask -TaskName $Name -Action $action -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $Name
