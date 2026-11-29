# install-ivshmem.ps1: install the Red Hat IVSHMEM driver alone, from the
# directory of this script (ivshmem.inf, .cat, .sys), as H8 of the design will:
# the pinned Red Hat signer check of guest/vdisplay-windows/install.ps1, and no
# Test Mode check, because nothing here is test-signed. Run it as SYSTEM or an
# administrator. It prints the binding and the Secure Boot and Test Mode state.
$ErrorActionPreference = 'Stop'
$pci = Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'PCI\VEN_1AF4&DEV_1110*' }
if (-not $pci) { throw 'No IVSHMEM PCI device (1af4:1110) is present.' }
$catalog = Join-Path $PSScriptRoot 'ivshmem.cat'
$upstream = Get-AuthenticodeSignature $catalog
if ($upstream.Status -ne 'Valid' -or $upstream.SignerCertificate.Thumbprint -ne '66ED6843B0F6DC9B636C6814E53A26983EF32B4E') {
    throw "The IVSHMEM catalog does not have the pinned Red Hat signature: $($upstream.Status)"
}
$publishers = New-Object Security.Cryptography.X509Certificates.X509Store('TrustedPublisher', 'LocalMachine')
$publishers.Open([Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
try { $publishers.Add($upstream.SignerCertificate) } finally { $publishers.Close() }
& pnputil.exe /add-driver (Join-Path $PSScriptRoot 'ivshmem.inf') /install
if ($LASTEXITCODE -notin @(0, 259, 3010)) { throw "IVSHMEM installation failed: $LASTEXITCODE" }
foreach ($device in $pci) {
    $service = (Get-PnpDeviceProperty -InstanceId $device.InstanceId -KeyName DEVPKEY_Device_Service).Data
    $state = (Get-PnpDevice -InstanceId $device.InstanceId).Status
    Write-Output "device $($device.InstanceId): service=$service status=$state"
}
$secure = try { Confirm-SecureBootUEFI } catch { "unknown ($_)" }
$boot = (& bcdedit.exe /enum '{current}') -join ' '
Write-Output "secure boot: $secure"
Write-Output ("test signing: " + [bool]($boot -match 'testsigning\s+Yes'))
Write-Output ("windows: " + (Get-CimInstance Win32_OperatingSystem).Version)
