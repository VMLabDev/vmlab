# Starts tone.ps1 on the desktop of the login "dev".
$ErrorActionPreference = "Stop"
$action = New-ScheduledTaskAction -Execute powershell.exe `
    -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File $PSScriptRoot\tone.ps1"
$who = New-ScheduledTaskPrincipal -UserId dev -LogonType Interactive
# The default priority of a task is below that of other programs.
$how = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -Priority 4
Register-ScheduledTask -Force -TaskName tone -Action $action -Principal $who -Settings $how | Out-Null
Start-ScheduledTask -TaskName tone
