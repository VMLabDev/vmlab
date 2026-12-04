# Install the Red Hat IVSHMEM driver alone, for the window device of the apps
# console (hv/docs/plans/apps-console/DESIGN.md, H8). No IddCx part, no
# test certificate and no Test Mode: the driver is the Red Hat-signed one,
# which loads with Secure Boot off (D9). Run as SYSTEM through the agent by
# `vmlab machine install-window-driver`. A second run changes nothing.
#
# -Stage is the template build's run, from the bootstrap ISO's install.cmd:
# the package goes into the driver store, so a clone's window device binds
# to it with no install at run time. A build machine may have no window
# device and may run a Windows older than 11, and a package in the store
# loads nothing, so -Stage refuses none of these: it stages with no device
# and with Secure Boot on, and leaves an older Windows alone, exit 0.
param([switch]$Stage)
$ErrorActionPreference = 'Stop'
$build = [Environment]::OSVersion.Version.Build
if (-not [Environment]::Is64BitOperatingSystem -or $build -lt 20348) {
    if ($Stage) {
        Write-Output 'vmlab-ivshmem: skipped'
        Write-Output "The IVSHMEM driver needs x64 Windows 11 or Windows Server 2022 (build 20348 or later); this guest is build $build, so it is not staged."
        exit 0
    }
    throw "The IVSHMEM driver needs x64 Windows 11 or Windows Server 2022 (build 20348 or later); this guest is build $build. No changes were made."
}
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'An elevated agent or Administrator session is required. No changes were made.'
}
$secureBoot = $false
try { $secureBoot = [bool](Confirm-SecureBootUEFI) } catch { $secureBoot = $false }
if ($secureBoot -and -not $Stage) {
    throw 'Secure Boot is on, and the Red Hat IVSHMEM driver does not load with it. Set secure_boot = false on the machine. No changes were made.'
}
$pci = @(Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'PCI\VEN_1AF4&DEV_1110*' })
if ($pci.Count -eq 0 -and -not $Stage) { throw 'The machine has no IVSHMEM PCI device. No changes were made.' }

function Test-Bound {
    foreach ($device in $pci) {
        $service = Get-PnpDeviceProperty -InstanceId $device.InstanceId -KeyName DEVPKEY_Device_Service
        $now = Get-PnpDevice -InstanceId $device.InstanceId
        if ($service.Data -ne 'IVSHMEM' -or $now.Status -ne 'OK') { return $false }
    }
    return $true
}

if ($pci.Count -gt 0 -and (Test-Bound)) {
    Write-Output "The IVSHMEM driver is already installed on $($pci.Count) device(s). No changes were made."
    exit 0
}
foreach ($file in @('ivshmem\ivshmem.inf', 'ivshmem\ivshmem.cat', 'ivshmem\ivshmem.sys')) {
    if (-not (Test-Path (Join-Path $PSScriptRoot $file))) { throw "Package file missing: $file. No changes were made." }
}
$upstream = Get-AuthenticodeSignature (Join-Path $PSScriptRoot 'ivshmem\ivshmem.cat')
if ($upstream.Status -ne 'Valid' -or $upstream.SignerCertificate.Thumbprint -ne '66ED6843B0F6DC9B636C6814E53A26983EF32B4E') {
    throw 'The IVSHMEM catalog does not have the pinned Red Hat publisher signature. No changes were made.'
}
# PnP requires explicit publisher trust for unattended installation, even with a valid chain.
$publishers = New-Object Security.Cryptography.X509Certificates.X509Store('TrustedPublisher', 'LocalMachine')
$publishers.Open([Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
try { $publishers.Add($upstream.SignerCertificate) } finally { $publishers.Close() }
& pnputil.exe /add-driver (Join-Path $PSScriptRoot 'ivshmem\ivshmem.inf') /install
$pnputil = $LASTEXITCODE
if ($pnputil -notin @(0, 259, 3010)) { throw "IVSHMEM installation failed: $pnputil" }
if ($pci.Count -eq 0) {
    # -Stage only: the driver store holds the package, and PnP binds it
    # when a clone's window device appears.
    Write-Output 'The IVSHMEM driver is staged in the driver store; no IVSHMEM device is present yet.'
    exit 0
}
if (-not (Test-Bound)) {
    throw 'An IVSHMEM PCI device did not bind to the IVSHMEM driver, or did not start. Inspect the Kernel-PnP configuration log.'
}
Write-Output "The IVSHMEM driver is installed on $($pci.Count) device(s)."
if ($pnputil -eq 3010) { Write-Output 'Reboot required.' }
