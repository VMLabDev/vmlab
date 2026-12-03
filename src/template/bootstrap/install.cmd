@echo off
rem vmlab guest bootstrap: install the vmlab-agent service from the VMLAB
rem ISO. Run by autounattend FirstLogonCommands during a template build
rem (elevated Administrator). The install path is deliberately space-free:
rem `binPath=` rides as one unquoted token, the form verified live.
rem A 5.x (2000/XP/2003) or 4.x (NT4) kernel has no virtio-serial and gets
rem the legacy agent on COM1 instead (PRD §7.4).
ver | find "Version 5." >nul && goto legacy
ver | find "Version 4." >nul && goto legacy
rem The ISO carries the agent for the template's arch under windows\<arch>;
rem the native cmd's PROCESSOR_ARCHITECTURE says which (x86 or AMD64).
set VMLAB_ARCH=x86_64
if /i "%PROCESSOR_ARCHITECTURE%"=="x86" set VMLAB_ARCH=x86
set "VMLAB_MEDIA=%~dp0"
set VMLAB_DIR=C:\ProgramData\vmlab
if not exist "%VMLAB_DIR%" mkdir "%VMLAB_DIR%"
rem The service runs as LocalSystem, and a directory made under
rem C:\ProgramData inherits a list that lets every local account create
rem files in it: a DLL dropped beside the agent would load into the service.
rem Give the directory to Administrators and set the whole list: nothing
rem inherited, full control for SYSTEM (S-1-5-18) and Administrators
rem (S-1-5-32-544), read and execute for Users (S-1-5-32-545). The binary
rem copied in next inherits it. `vmlab machine repair-agent` sets the same.
icacls "%VMLAB_DIR%" /setowner *S-1-5-32-544 /q
if errorlevel 1 exit /b 1
icacls "%VMLAB_DIR%" /inheritance:r /grant:r *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F *S-1-5-32-545:(OI)(CI)RX /q
if errorlevel 1 exit /b 1
rem Complete the report in the protected directory before starting the agent
rem that reads it. Start the agent even on failure so the host gets the log.
call :install >"%VMLAB_DIR%\install-report.log" 2>&1
set "VMLAB_INSTALL_EXIT=%errorlevel%"
>>"%VMLAB_DIR%\install-report.log" echo vmlab-install-exit=%VMLAB_INSTALL_EXIT%
sc start vmlab-agent
exit /b %VMLAB_INSTALL_EXIT%
:install
copy /y "%VMLAB_MEDIA%windows\%VMLAB_ARCH%\vmlab-agent.exe" "%VMLAB_DIR%\vmlab-agent.exe"
if errorlevel 1 exit /b 1
rem `sc create` fails when the service exists (rebuilds); reconfigure then.
sc create vmlab-agent binPath= C:\ProgramData\vmlab\vmlab-agent.exe start= auto
if errorlevel 1 sc config vmlab-agent binPath= C:\ProgramData\vmlab\vmlab-agent.exe start= auto
sc failure vmlab-agent reset= 86400 actions= restart/5000/restart/5000/restart/5000
rem QEMU's RTC holds UTC; Windows reads it as local time without this, and
rem is then wrong by its UTC offset at every cold boot (PRD 7.3). The agent
rem ensures the same value at each start.
reg add "HKLM\SYSTEM\CurrentControlSet\Control\TimeZoneInformation" /v RealTimeIsUniversal /t REG_DWORD /d 1 /f
if /i "%VMLAB_ARCH%"=="x86" (
  echo vmlab-ivshmem: skipped
  echo The IVSHMEM driver requires x64 Windows.
  exit /b 0
)
rem Windows 6.x can lack PowerShell or ship a version that cannot parse the script.
ver | find "Version 6." >nul && (
  echo vmlab-ivshmem: skipped
  echo The IVSHMEM driver requires Windows 11 or Windows Server 2022 or later.
  exit /b 0
)
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%VMLAB_MEDIA%windows\ivshmem\install-ivshmem.ps1" -Stage
exit /b %errorlevel%
:legacy
call "%~dp0install-nt.cmd"
exit /b %errorlevel%
