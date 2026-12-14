$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot 'drivers\balloon'

# Stage the signed package even when the build VM has no balloon device.
pnputil.exe /add-driver "$source\balloon.inf" /install
# 259 means no matching device needs this driver. Verify staging below.
if ($LASTEXITCODE -notin 0, 259, 3010) {
    throw "pnputil failed for balloon.inf ($LASTEXITCODE)"
}
if (!(Get-WindowsDriver -Online | Where-Object { (Split-Path $_.OriginalFileName -Leaf) -eq 'balloon.inf' })) {
    throw 'balloon.inf is missing from the driver store'
}

# The guest tools MSI may already have registered the service. Its executable
# must survive ejection of the setup ISO. No running device is required yet.
if (!(Get-Service -Name BalloonService -ErrorAction SilentlyContinue)) {
    $exe = Join-Path $env:SystemRoot 'System32\blnsvr.exe'
    Copy-Item "$source\blnsvr.exe" $exe -Force
    & $exe -i
}
Set-Service -Name BalloonService -StartupType Automatic
$service = Get-CimInstance Win32_Service -Filter "Name='BalloonService'"
if ($service.StartMode -ne 'Auto' -or $service.PathName -notmatch '\\blnsvr\.exe"?(\s|$)') {
    throw 'BalloonService must start blnsvr.exe automatically'
}
Write-Output 'Balloon driver staged and blnsvr registered for automatic start'
