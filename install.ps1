# install.ps1 - install vmlab on Windows 11, in WSL 2.
#
#   irm https://vmlab.io/install.ps1 | iex
#   & ([scriptblock]::Create((irm https://vmlab.io/install.ps1))) -Pre
#
# It turns WSL 2 on, makes a distribution of its own with the name vmlab, runs
# install.sh in it, and puts a command vmlab on Windows that runs vmlab in WSL.
# The rules with their codes are in docs/plans/windows-install/DESIGN.md.
#
# The same line goes on after a restart of Windows, a break or a fault: each
# step looks at Windows and WSL and is done only when it is missing.
#
# Options:
#   -Pre                  take the newest pre-release. vmlab has only these for now
#   -Version <X>          take version X
#   -Distribution <name>  use this distribution of yours and make none
#   -Yes                  make the new distribution without a question. It answers
#                         no other question
#
# The result is in $LASTEXITCODE: 0 good, 1 something is left to do, 3 vmlab
# cannot run on this computer, 3010 Windows must restart first.
#
# Plain ASCII, and one function that the last line calls: a download that was
# cut off does nothing. It never ends the window of the user.

param(
    [switch]$Pre,
    [string]$Version = '',
    [string]$Distribution = '',
    [switch]$Yes
)

function Install-Vmlab {
    param([switch]$Pre, [string]$Version = '', [string]$Distribution = '', [switch]$Yes)

    $site = 'https://vmlab.io'
    $repo = 'VMLabDev/vmlab'
    $releases = "https://github.com/$repo/releases/download"

    # T2: what does not come from vmlab is pinned. The cosign is the one of
    # scripts/install-cosign.sh, which the merge check compares.
    $wslVersion = '3.0.5'
    $wslOldest = [version]'2.7'
    $wslUrl = 'https://github.com/microsoft/WSL/releases/download/3.0.5/wsl.3.0.5.0.x64.msi'
    $wslSha = '2313efc5873e3f8552f42e77f950fabd913c0289078fa89d2100f3421a525eaa'
    $ubuntuUrl = 'https://releases.ubuntu.com/noble/ubuntu-24.04.5-wsl-amd64.wsl'
    $ubuntuSha = 'bb415d824822c4b878125729af451a5d18fb13d1cf5cbed9a7393ad64ac6039e'
    $cosignUrl = 'https://github.com/sigstore/cosign/releases/download/v2.6.1/cosign-linux-amd64'
    $cosignSha = '064954c5d8c7e3b28188eee5b1727b31c411550bc5fefd41aa672d3c761d103a'

    # D3: what vmlab needs of Ubuntu 24.04. The first line is for vmlab-hv and
    # its window, the others are the tools that install.sh lists.
    $packages = 'libpulse0 libpipewire-0.3-0t64 libxkbcommon-x11-0 libegl1 libopengl0 libgbm1 libepoxy0 libdrm2 libvulkan1 liblzma5 ' +
        'qemu-utils xorriso mtools dosfstools swtpm samba tesseract-ocr squashfs-tools virtiofsd seabios virt-viewer ' +
        'ca-certificates curl'

    $ownName = 'vmlab'
    $roomNeeded = 15GB
    $lxss = 'Software\Microsoft\Windows\CurrentVersion\Lxss'
    $state = @{ Code = 0; Text = ''; Agreed = [bool]$Yes; Left = @(); Wsl = '' }

    # -- Texts and questions ------------------------------------------------
    function Say([string]$text = '') { Write-Host $text }
    function Step([string]$text) { Write-Host ''; Write-Host "==> $text" }

    # Ends the work with a text. The catch at the end prints it.
    function Stop-Install([int]$code, [string]$text) {
        $state.Code = $code
        $state.Text = $text
        throw 'vmlab-stop'
    }

    function Test-Terminal {
        try { return [Environment]::UserInteractive -and -not [Console]::IsInputRedirected } catch { return $false }
    }

    # I8: yes only when somebody types it. Without a terminal, no.
    function Ask([string]$question) {
        if (-not (Test-Terminal)) { return $false }
        Say
        try { $answer = Read-Host "$question [y/N]" } catch { return $false }
        return "$answer".Trim() -match '^(y|yes)$'
    }

    # The line that the user runs again, with the same options.
    function Get-Line {
        $words = @()
        if ($Pre) { $words += '-Pre' }
        if ($Version) { $words += "-Version $Version" }
        if ($Distribution) { $words += "-Distribution '$($Distribution -replace "'", "''")'" }
        if ($Yes) { $words += '-Yes' }
        if ($words.Count -eq 0) { return "irm $site/install.ps1 | iex" }
        return "& ([scriptblock]::Create((irm $site/install.ps1))) $($words -join ' ')"
    }

    # -- Programs -----------------------------------------------------------
    # Runs a program by its full path and gives its exit code and its output.
    # -Show leaves the output on the console. Windows PowerShell 5.1 damages
    # words with a quote in them, so none of ours has one.
    function Invoke-Program([string]$path, [string[]]$words, [string]$text = '', [switch]$Show, [int]$seconds = 120, [string]$folder = '') {
        $start = New-Object Diagnostics.ProcessStartInfo
        $start.FileName = $path
        $start.Arguments = @($words | ForEach-Object { if ($_ -match '\s|^$') { '"' + $_ + '"' } else { $_ } }) -join ' '
        $start.UseShellExecute = $false
        $start.RedirectStandardInput = $true
        $start.EnvironmentVariables['WSL_UTF8'] = '1'
        if ($folder) { $start.WorkingDirectory = $folder }
        if (-not $Show) {
            $start.RedirectStandardOutput = $true
            $start.RedirectStandardError = $true
            $start.StandardOutputEncoding = New-Object Text.UTF8Encoding $false
            $start.StandardErrorEncoding = New-Object Text.UTF8Encoding $false
        }
        $process = [Diagnostics.Process]::Start($start)
        try {
            if (-not $Show) {
                $out = $process.StandardOutput.ReadToEndAsync()
                $err = $process.StandardError.ReadToEndAsync()
            }
            $bytes = [Text.Encoding]::ASCII.GetBytes($text)
            try {
                $process.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
                $process.StandardInput.BaseStream.Close()
            } catch [IO.IOException] { }  # It has ended without reading.
            if (-not $process.WaitForExit($seconds * 1000)) {
                $process.Kill()
                return @{ Code = -2; Text = "no answer in $seconds seconds"; Out = '' }
            }
            $said = ''
            $all = ''
            if (-not $Show) {
                $said = $out.Result
                $all = "$said$($err.Result)".Trim()
            }
            return @{ Code = $process.ExitCode; Text = $all; Out = $said }
        } finally {
            # Ctrl-C comes here too.
            if (-not $process.HasExited) { try { $process.Kill() } catch { } }
            $process.Dispose()
        }
    }

    function Invoke-Wsl([string[]]$words, [int]$seconds = 120) {
        $result = Invoke-Program $state.Wsl $words -seconds $seconds
        if ($result.Text -match 'ERROR_ACCESS_DISABLED_BY_POLICY') { Stop-Install 3 (Get-PolicyText) }
        return $result
    }

    # Runs a script of sh in a distribution. It goes in as input, so no shell of
    # Windows reads it. All of it is read before it starts, and its programs get
    # no input. Windows can put a mark of three bytes before the input, which
    # the first line takes.
    function Invoke-Linux([string]$id, [string]$user, [string]$script, [switch]$Show, [int]$seconds = 120) {
        $words = @('--distribution-id', $id)
        if ($user) { $words += @('--user', $user) }
        $words += @('--cd', '/', '--exec', '/bin/sh', '-s')
        $text = ": 2>/dev/null`nmain() {`n$script`n}`nmain </dev/null`n" -replace "`r", ''
        $result = Invoke-Program $state.Wsl $words $text -Show:$Show -seconds $seconds
        if ($result.Text -match 'ERROR_ACCESS_DISABLED_BY_POLICY') { Stop-Install 3 (Get-PolicyText) }
        return $result
    }

    # -- Downloads ----------------------------------------------------------
    function Get-Status($failure) {
        try { return [int]$failure.Exception.Response.StatusCode } catch { return 0 }
    }

    function Get-BlockedText([string]$url, $failure) {
        return "The download failed: $url`n$($failure.Exception.Message)`nA proxy or a firewall can be the reason. Then the one who runs the network can allow the address."
    }

    # PowerShell 5.1 loses a connection at times. Without an answer of the other
    # side it tries again.
    function Invoke-Web([hashtable]$words) {
        for ($i = 1; ; $i++) {
            try { return Invoke-WebRequest @words -UseBasicParsing } catch {
                if ($i -eq 3 -or (Get-Status $_) -ne 0) { throw }
                Start-Sleep -Seconds 2
            }
        }
    }

    # The text at an address, or nothing when there is none.
    function Get-Web([string]$url) {
        try { $answer = Invoke-Web @{ Uri = $url } } catch {
            if ((Get-Status $_) -eq 404) { return $null }
            Stop-Install 3 (Get-BlockedText $url $_)
        }
        if ($answer.Content -is [byte[]]) { return [Text.Encoding]::ASCII.GetString($answer.Content) }
        return [string]$answer.Content
    }

    function Get-Sha([string]$path) { return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() }

    # A pinned file. One that is there already and is right is used.
    function Get-Pinned([string]$url, [string]$sha, [string]$size) {
        $folder = Join-Path ([IO.Path]::GetTempPath()) 'vmlab-install'
        New-Item -ItemType Directory -Force -Path $folder | Out-Null
        $path = Join-Path $folder ($url -split '/')[-1]
        if ((Test-Path -LiteralPath $path) -and (Get-Sha $path) -eq $sha) { return $path }
        Say "Downloading $url ($size)"
        try {
            Invoke-Web @{ Uri = $url; OutFile = "$path.part" } | Out-Null
        } catch {
            Remove-Item -LiteralPath "$path.part" -Force -ErrorAction SilentlyContinue
            Stop-Install 3 (Get-BlockedText $url $_)
        }
        $found = Get-Sha "$path.part"
        if ($found -ne $sha) {
            Remove-Item -LiteralPath "$path.part" -Force
            Stop-Install 1 "The file from $url is not the expected one, so it was deleted.`nExpected SHA-256: $sha`nFound:            $found"
        }
        Move-Item -LiteralPath "$path.part" -Destination $path -Force
        return $path
    }

    # -- The version (I2, T5) -----------------------------------------------
    function Get-PreText { return "`nTo take the newest pre-release, add -Pre:`n`n    & ([scriptblock]::Create((irm $site/install.ps1))) -Pre" }

    function Get-Version {
        if ($Version) {
            $found = $Version -replace '^v', ''
        } elseif ($Pre) {
            $list = Get-Web "https://api.github.com/repos/$repo/releases"
            $found = [string](@($list | ConvertFrom-Json | ForEach-Object { $_ })[0].tag_name) -replace '^v', ''
        } else {
            $list = Get-Web "https://api.github.com/repos/$repo/releases/latest"
            if (-not $list) { Stop-Install 1 "There is no full release of vmlab yet. Nothing was changed.$(Get-PreText)" }
            $found = [string]($list | ConvertFrom-Json).tag_name -replace '^v', ''
        }
        if ($found -notmatch '^[0-9][0-9A-Za-z.-]*$') { Stop-Install 1 "This is no version of vmlab: '$found'. Nothing was changed." }
        return $found
    }

    # Whether the list of a release has what this script needs.
    function Test-List([string]$list, [string]$version) {
        $names = @($list -split "`n" | ForEach-Object { ($_.Trim() -split '\s+')[1] })
        return ($names -contains "vmlab-system-$version.tar.gz") -and ($names -contains "vmlab-windows-$version-x86_64.exe")
    }

    function Assert-Release([string]$number) {
        $list = Get-Web "$releases/v$number/SHA256SUMS"
        if (-not $Version -and -not $Pre -and -not ($list -and (Test-List $list $number))) {
            Stop-Install 1 "The newest full release is vmlab $number, and it cannot be installed on Windows with this script. Nothing was changed.$(Get-PreText)"
        }
        if (-not $list) { Stop-Install 1 "There is no release $number of vmlab. Nothing was changed. All of them: https://github.com/$repo/releases" }
        if (-not (Test-List $list $number)) {
            Stop-Install 1 "vmlab $number cannot be installed on Windows with this script yet. Nothing was changed.`nIn WSL you can install it with install.sh:`n`n    curl -fsSL $site/install.sh | sh -s -- --version $number"
        }
    }

    # -- The computer (I3, I4, section 9) -----------------------------------
    function Get-PolicyText { return 'WSL is turned off on this computer by a policy. Ask your administrator to allow it.' }

    function Get-Registry([string]$path, [string]$name) {
        try { return (Get-ItemProperty -LiteralPath $path -Name $name -ErrorAction Stop).$name } catch { return $null }
    }

    function Get-Room { return (New-Object IO.DriveInfo ([IO.Path]::GetPathRoot($env:LOCALAPPDATA))).AvailableFreeSpace }

    function Get-Facts {
        $facts = @{}
        $facts.Build = [int](Get-Registry 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' 'CurrentBuildNumber')
        # X2: the variable of this process says AMD64 in an x64 PowerShell on Arm.
        # The one of the computer and the processor itself do not.
        $processor = Get-CimInstance Win32_Processor -ErrorAction SilentlyContinue | Select-Object -First 1
        $facts.Processor = [string](Get-Registry 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' 'PROCESSOR_ARCHITECTURE')
        if ($processor -and $processor.Architecture -eq 12) { $facts.Processor = 'ARM64' }
        $facts.Is64 = [Environment]::Is64BitProcess
        $computer = Get-CimInstance Win32_ComputerSystem -ErrorAction SilentlyContinue
        $facts.Hypervisor = [bool]($computer -and $computer.HypervisorPresent)
        $facts.Extensions = -not $processor -or [bool]$processor.VMMonitorModeExtensions
        $facts.Firmware = -not $processor -or [bool]$processor.VirtualizationFirmwareEnabled
        $facts.AllowWsl = Get-Registry 'HKLM:\SOFTWARE\Policies\WSL' 'AllowWSL'
        $facts.AllowNested = Get-Registry 'HKLM:\SOFTWARE\Policies\WSL' 'AllowNestedVirtualization'
        $facts.Room = Get-Room
        $facts.NeedsRoom = $false
        $me = [Security.Principal.WindowsIdentity]::GetCurrent()
        $facts.User = $me.User.Value
        $facts.Administrator = (New-Object Security.Principal.WindowsPrincipal $me).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
        # I6: whose desktop this is. Without one (a service), nobody is asked.
        $facts.Desktop = ''
        try {
            $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
            $shell = Get-CimInstance Win32_Process -Filter "Name='explorer.exe' AND SessionId=$session" | Select-Object -First 1
            if ($shell) { $facts.Desktop = [string](Invoke-CimMethod -InputObject $shell -MethodName GetOwnerSid).Sid }
        } catch { }
        return $facts
    }

    # Each reason why vmlab cannot be installed here, from the facts alone.
    function Get-Problems($facts) {
        $problems = @()
        if ($facts.Processor -ne 'AMD64') {
            $arm = if ($facts.Processor -like 'ARM*') { ' This computer has an Arm processor.' } else { '' }
            $problems += "vmlab runs only on x86_64 processors.$arm"
        } elseif (-not $facts.Is64) {
            $problems += 'This is the 32-bit PowerShell. Open the one with the name Windows PowerShell, without (x86), and run the line there.'
        }
        if ($facts.Build -lt 22000) {
            $problems += 'vmlab needs Windows 11. WSL on Windows 10 has no nested virtualization, so no machine of vmlab can start there.'
        }
        if ($facts.AllowWsl -eq 0 -and $null -ne $facts.AllowWsl) { $problems += Get-PolicyText }
        if ($facts.AllowNested -eq 0 -and $null -ne $facts.AllowNested) { $problems += Get-NestedPolicyText }
        # With a hypervisor Windows reports both as missing.
        if (-not $facts.Hypervisor) {
            if (-not $facts.Extensions) {
                $problems += 'This processor has no virtualization, or the virtual machine that this Windows runs in hides it. WSL 2 and vmlab need it.'
            } elseif (-not $facts.Firmware) {
                $problems += Get-FirmwareText
            }
        }
        if ($facts.NeedsRoom -and $facts.Room -lt $roomNeeded) {
            $problems += Get-RoomText $facts.Room
        }
        if ($facts.User -eq 'S-1-5-18') {
            $problems += 'This script runs as the system account. WSL belongs to one user, so run it as the user who will use vmlab.'
        } elseif ($facts.Desktop -and $facts.Desktop -ne $facts.User) {
            $problems += 'This PowerShell runs as another account than the user at this screen, and WSL would belong to that account. Open PowerShell without "Run as administrator". The script asks for the rights when it needs them.'
        }
        return $problems
    }

    function Get-RoomText([long]$room) { return "The distribution of vmlab needs $($roomNeeded / 1GB) GB of free room on the drive of your profile. There are $([math]::Floor($room / 1GB)) GB." }
    function Get-NestedPolicyText { return 'A policy of this computer turns nested virtualization off in WSL (AllowNestedVirtualization). vmlab cannot run machines without it. Ask your administrator to allow it.' }
    function Get-FirmwareText { return 'Virtualization is turned off in the firmware (BIOS or UEFI) of this computer. Turn it on there: it has a name such as Intel VT-x, AMD-V or SVM Mode.' }

    # X5: why WSL has no /dev/kvm.
    function Get-KvmText($facts, [bool]$isOff) {
        if ($isOff) { return 'The file .wslconfig in your profile turns nested virtualization off (nestedVirtualization=false).' }
        if ($facts.AllowNested -eq 0 -and $null -ne $facts.AllowNested) { return Get-NestedPolicyText }
        if (-not $facts.Hypervisor -and -not $facts.Firmware) { return Get-FirmwareText }
        return 'This processor, or the virtual machine that this Windows runs in, gives WSL no nested virtualization. vmlab cannot run x86 machines or containers here.'
    }

    # -- WSL (I5 to I7) -----------------------------------------------------
    # The package of Microsoft. The wsl.exe that Windows itself brings is not it.
    function Get-Package {
        $folder = Get-Registry "HKLM:\$lxss\MSI" 'InstallLocation'
        if ($folder) {
            $path = Join-Path $folder 'wsl.exe'
            if (Test-Path -LiteralPath $path) {
                $info = (Get-Item -LiteralPath $path).VersionInfo
                return @{ Path = $path; Version = [version]"$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)" }
            }
        }
        return $null
    }

    # The services that Windows has only after the feature is on and it has
    # restarted, as WSL itself asks.
    function Test-Feature([int]$build) {
        $services = @('HNS', 'vmcompute')
        if ($build -ge 22621) { $services += 'vfpext' }
        foreach ($name in $services) {
            if (-not (Test-Path -LiteralPath "HKLM:\SYSTEM\CurrentControlSet\Services\$name")) { return $false }
        }
        return (Test-Switched) -ne $false
    }

    # Whether the feature is on, and nothing when Windows does not say it: a user
    # without a desktop, as over SSH, may not ask.
    function Test-Switched {
        try { $feature = Get-CimInstance Win32_OptionalFeature -Filter "Name='VirtualMachinePlatform'" -ErrorAction Stop } catch { return $null }
        return [bool]($feature -and $feature.InstallState -eq 1)
    }

    # What needs an administrator, in one piece. The package is checked again in
    # a folder that only an administrator can write, because a program of the
    # user can change the other one in between.
    function Get-AdministratorScript([string]$package) {
        $text = @'
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$package = '@PACKAGE@'
if ($package) {
    $folder = Join-Path $env:ProgramFiles ('vmlab-setup-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $folder | Out-Null
    try {
        $msi = Join-Path $folder 'wsl.msi'
        Copy-Item -LiteralPath $package -Destination $msi
        $signature = Get-AuthenticodeSignature -LiteralPath $msi
        if ((Get-FileHash -LiteralPath $msi -Algorithm SHA256).Hash -ne '@SHA@' -or $signature.Status -ne 'Valid' -or
            $signature.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)') { exit 20001 }
        Write-Host 'Installing WSL. This takes one or two minutes.'
        $until = (Get-Date).AddMinutes(10)
        do {
            $run = Start-Process -FilePath "$env:SystemRoot\System32\msiexec.exe" -ArgumentList "/i `"$msi`" /qn /norestart" -Wait -PassThru
            if ($run.ExitCode -ne 1618) { break }
            Write-Host 'Another installation runs. Waiting for it.'
            Start-Sleep -Seconds 10
        } while ((Get-Date) -lt $until)
        if (@(0, 1641, 3010) -notcontains $run.ExitCode) { exit $run.ExitCode }
    } finally { Remove-Item -LiteralPath $folder -Recurse -Force }
}
Write-Host 'Turning WSL on in Windows.'
& "$env:ProgramFiles\WSL\wsl.exe" --install --no-distribution
if (@(0, 3010) -notcontains $LASTEXITCODE) { exit 20002 }
exit 0
'@
        return $text.Replace('@PACKAGE@', ($package -replace "'", "''")).Replace('@SHA@', $wslSha)
    }

    function Get-RightsText {
        return "WSL is not installed, and only an administrator can install it. Nothing was changed. An administrator can run:`n`n" +
            "    msiexec /i $wslUrl`n    & `"`$env:ProgramFiles\WSL\wsl.exe`" --install --no-distribution`n`nAfter that, and a restart of Windows, run this again:`n`n    $(Get-Line)"
    }

    function Invoke-Administrator([string]$script, [bool]$isAdministrator) {
        $program = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
        $code = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes(($script -replace "`r", '')))
        $words = "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $code"
        if ($isAdministrator) { return (Start-Process -FilePath $program -ArgumentList $words -Wait -PassThru -NoNewWindow).ExitCode }
        if (-not (Test-Terminal)) { Stop-Install 3 (Get-RightsText) }
        Say 'Windows now asks for the rights of an administrator, for WSL.'
        try {
            return (Start-Process -FilePath $program -ArgumentList $words -Verb RunAs -Wait -PassThru).ExitCode
        } catch { Stop-Install 3 (Get-RightsText) }
    }

    function Stop-ForRestart {
        Stop-Install 3010 "Windows must restart to turn WSL on. This script does not restart it.`nSave your work, restart Windows, and then run the same line again:`n`n    $(Get-Line)"
    }

    function Get-Running {
        $result = Invoke-Wsl @('--list', '--running', '--quiet')
        if ($result.Code -ne 0) { return @() }
        return @($result.Out -split "`r?`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    }

    function Get-RunningText {
        $running = Get-Running
        if ($running.Count -eq 0) { return 'No distribution runs now.' }
        return "These run now: $($running -join ', ')."
    }

    function Install-Wsl($facts) {
        $package = Get-Package
        $isNew = $package -and $package.Version -ge $wslOldest
        if ($isNew) {
            if (Test-Feature $facts.Build) { $state.Wsl = $package.Path; return }
            if (Test-Switched) { Stop-ForRestart }
        }
        Step 'WSL 2'
        $msi = ''
        if (-not $isNew) {
            if ($package -or (Get-Distributions).Count -gt 0) {
                # An older WSL with distributions of the user: theirs to decide.
                $state.Wsl = if ($package) { $package.Path } else { "$env:SystemRoot\System32\wsl.exe" }
                $found = if ($package) { "WSL $($package.Version) is older than $wslOldest." } else { 'The WSL of this computer is an old one that came with Windows.' }
                if (-not (Ask "$found vmlab needs a newer one. Install WSL $wslVersion of Microsoft over it?`nYour distributions stay. All of them stop for it, with everything that runs in them. $(Get-RunningText)")) {
                    Stop-Install 1 "$found vmlab needs a newer one. Nothing was changed.`nLeft to do: update WSL with 'wsl --update', then run this again:`n`n    $(Get-Line)"
                }
            } else {
                Confirm-New
            }
            $msi = Get-Pinned $wslUrl $wslSha '351 MB'
        } else {
            Confirm-New
        }
        $code = Invoke-Administrator (Get-AdministratorScript $msi) $facts.Administrator
        switch ($code) {
            0 { }
            20001 { Stop-Install 1 'The package of WSL changed after its download, or it has no good signature of Microsoft. It was not installed.' }
            20002 { Stop-Install 1 'WSL is installed, but Windows did not turn its feature on. Look at the Windows feature "Virtual Machine Platform".' }
            1618 { Stop-Install 1 "Another installation runs on this computer. When it is done, run this again:`n`n    $(Get-Line)" }
            1625 { Stop-Install 3 'A policy of this computer forbids the installation of WSL. Ask your administrator.' }
            default { Stop-Install 1 "The installation of WSL ended with the error $code of Windows." }
        }
        if ($msi) { Remove-Item -LiteralPath $msi -Force -ErrorAction SilentlyContinue }
        $package = Get-Package
        if (-not $package) { Stop-Install 1 'The package of WSL was installed, but WSL is not there.' }
        if (-not (Test-Feature $facts.Build)) { Stop-ForRestart }
        $state.Wsl = $package.Path
    }

    # -- .wslconfig (I10) ---------------------------------------------------
    # Looks for nestedVirtualization=false as WSL reads the file: sections, '#',
    # names without regard to case, and the first line of a name counts. Gives
    # the bytes with this one value changed, or nothing when it is not off.
    function Get-NestedOn([byte[]]$bytes) {
        $start = 0
        $wide = 1
        $encoding = [Text.Encoding]::GetEncoding(28591)  # One letter for each byte.
        if ($bytes.Length -ge 2 -and $bytes[0] -eq 0xFF -and $bytes[1] -eq 0xFE) { $start = 2; $wide = 2; $encoding = [Text.Encoding]::Unicode }
        elseif ($bytes.Length -ge 2 -and $bytes[0] -eq 0xFE -and $bytes[1] -eq 0xFF) { $start = 2; $wide = 2; $encoding = [Text.Encoding]::BigEndianUnicode }
        elseif ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) { $start = 3 }
        $text = $encoding.GetString($bytes, $start, $bytes.Length - $start)
        $section = ''
        foreach ($line in [regex]::Matches($text, '[^\r\n]+')) {
            if ($line.Value -match '^[ \t]*\[([A-Za-z][A-Za-z0-9]*)\][ \t]*(#.*)?$') { $section = $Matches[1]; continue }
            if ($section -ne 'wsl2') { continue }
            $entry = [regex]::Match($line.Value, '^[ \t]*nestedVirtualization[ \t]*=[ \t]*"?([^"#\r\n]*?)"?[ \t]*(#.*)?$', 'IgnoreCase')
            if (-not $entry.Success) { continue }
            $value = $entry.Groups[1]
            if (@('false', '0') -notcontains $value.Value) { return $null }
            $from = $start + ($line.Index + $value.Index) * $wide
            $to = $from + $value.Length * $wide
            $new = New-Object IO.MemoryStream
            $new.Write($bytes, 0, $from)
            $on = $encoding.GetBytes('true')
            $new.Write($on, 0, $on.Length)
            $new.Write($bytes, $to, $bytes.Length - $to)
            return , $new.ToArray()
        }
        return $null
    }

    function Test-NestedOff {
        $path = Join-Path $env:USERPROFILE '.wslconfig'
        if (-not (Test-Path -LiteralPath $path)) { return $false }
        return $null -ne (Get-NestedOn ([IO.File]::ReadAllBytes($path)))
    }

    function Repair-WslConfig {
        $path = Join-Path $env:USERPROFILE '.wslconfig'
        if (Test-NestedOff) {
            Step 'Nested virtualization'
            $text = "$path turns nested virtualization off (nestedVirtualization=false), and vmlab cannot run machines without it."
            if (-not (Ask "$text`nThe file works for all your distributions. Change this one line to true? A copy of the file stays beside it.")) {
                Stop-Install 1 "$text`nNothing was changed in it. Left to do:`n  1. In $path, below [wsl2]: nestedVirtualization=true`n  2. Run: wsl --shutdown   (it stops all your distributions)`n  3. Run this again:`n`n    $(Get-Line)"
            }
            $copy = "$path.vmlab-$((Get-Date).ToString('yyyyMMdd-HHmmss'))"
            $bytes = [IO.File]::ReadAllBytes($path)
            [IO.File]::WriteAllBytes($copy, $bytes)
            [IO.File]::WriteAllBytes($path, (Get-NestedOn $bytes))
            Say "Changed. The old file is $copy"
            # WSL reads the file only when its machine starts.
            if (Get-Process -Name vmmemWSL, vmmem -ErrorAction SilentlyContinue) {
                if (-not (Ask "WSL reads the file only after 'wsl --shutdown'. This stops all your distributions, with everything that runs in them. $(Get-RunningText)`nRun it now?")) {
                    Stop-Install 1 "The file is changed, and WSL does not use it yet. Left to do:`n  1. Save your work in WSL and run: wsl --shutdown`n  2. Run this again:`n`n    $(Get-Line)"
                }
                Invoke-Wsl @('--shutdown') | Out-Null
            }
        }
    }

    # -- Distributions (section 7) ------------------------------------------
    function Get-Distributions {
        $found = @()
        foreach ($key in @(Get-ChildItem -LiteralPath "HKCU:\$lxss" -ErrorAction SilentlyContinue)) {
            if ($key.PSChildName -notmatch '^\{[0-9a-fA-F-]{36}\}$') { continue }
            $found += @{
                Id = $key.PSChildName
                Name = [string]$key.GetValue('DistributionName')
                Folder = ([string]$key.GetValue('BasePath')) -replace '^\\\\\?\\', ''
                Installed = $key.GetValue('State') -eq 1
                IsWsl2 = ([int]$key.GetValue('Flags') -band 8) -ne 0
            }
        }
        return , $found
    }

    function Get-Folder { return Join-Path $env:LOCALAPPDATA 'Programs\vmlab' }

    function Read-Line([string]$name) {
        $path = Join-Path (Get-Folder) $name
        if (Test-Path -LiteralPath $path) { return ([string](Get-Content -LiteralPath $path -TotalCount 1 -Encoding UTF8)).Trim() }
        return ''
    }

    # In one step, so that a break leaves the old file or the new one.
    function Write-Line([string]$name, [string]$text) {
        New-Item -ItemType Directory -Force -Path (Get-Folder) | Out-Null
        $path = Join-Path (Get-Folder) $name
        [IO.File]::WriteAllText("$path.new", "$text`n", (New-Object Text.UTF8Encoding $false))
        Move-Item -LiteralPath "$path.new" -Destination $path -Force
    }

    # What is in a distribution. It starts for this.
    function Get-Inside($distribution) {
        $inside = @{}
        if (-not $distribution.IsWsl2) { return $inside }
        $result = Invoke-Linux $distribution.Id '' -seconds 300 -script @'
echo "processor=$(uname -m)"
echo "user=$(id -un)"
echo "uid=$(id -u)"
echo "groups= $(id -nG) "
if [ -d /run/systemd/system ]; then echo systemd=yes; fi
if [ -c /dev/kvm ]; then echo kvm=yes; fi
if [ -r /etc/vmlab-windows ]; then echo "mark=$(head -n 1 /etc/vmlab-windows)"; fi
for path in /usr/local/bin/vmlab "$HOME/.local/bin/vmlab"; do
  if [ -x "$path" ]; then echo "vmlab=$path"; break; fi
done
echo end=yes
'@
        foreach ($line in $result.Out -split "`r?`n") {
            $at = $line.IndexOf('=')
            if ($at -gt 0) { $inside[$line.Substring(0, $at)] = $line.Substring($at + 1) }
        }
        $inside.Said = $result.Text
        return $inside
    }

    # D6: the script made it, and it is no copy of that one.
    function Test-Mark($distribution, $inside) { return [bool]$inside.mark -and $inside.mark -eq $distribution.Id }

    # I8: one question for all that is new.
    function Confirm-New {
        if ($state.Agreed) { return }
        $state.Agreed = Ask ("vmlab runs in WSL 2. This installs, when it is missing:`n" +
            "  - WSL 2 of Microsoft. For this Windows asks for an administrator, and it must restart one time.`n" +
            "  - a distribution of its own with the name $ownName, Ubuntu 24.04. It takes about 4 GB. Yours stay as they are.`n" +
            "  - the command vmlab for PowerShell and cmd.`nGo on?")
        if (-not $state.Agreed) {
            Stop-Install 1 "Nothing was changed. Left to do: what the question above lists.`nRun this again and answer yes. Without a terminal, -Yes answers this question."
        }
    }

    # F1 of the review: the folder of a distribution that is being made is written
    # down before WSL makes it. Its name is random, so the distribution in this
    # folder is ours, also when the script ended before the mark of D6.
    function Get-Unfinished {
        $folder = Read-Line 'unfinished'
        if ($folder -notmatch '\\wsl\\vmlab-[0-9a-f-]{36}$') { return $null }
        $found = @((Get-Distributions) | Where-Object { $_.Folder -eq $folder })
        # An import that lost its script comes to its end or goes away.
        for ($i = 0; $i -lt 60 -and $found.Count -gt 0 -and -not $found[0].Installed; $i++) {
            Start-Sleep -Seconds 1
            $found = @((Get-Distributions) | Where-Object { $_.Folder -eq $folder })
        }
        return @{ Folder = $folder; Distribution = $(if ($found.Count -gt 0) { $found[0] } else { $null }) }
    }

    # Only for one that the script began and did not finish.
    function Remove-Unfinished($unfinished) {
        if ($unfinished.Distribution) {
            $result = Invoke-Wsl @('--unregister', $unfinished.Distribution.Name) -seconds 300
            if ($result.Code -ne 0) { Stop-Install 1 "WSL did not remove the unfinished distribution $($unfinished.Distribution.Name):`n$($result.Text)" }
        }
        if (Test-Path -LiteralPath $unfinished.Folder) { Remove-Item -LiteralPath $unfinished.Folder -Recurse -Force }
        Remove-Item -LiteralPath (Join-Path (Get-Folder) 'unfinished') -Force
        # Nothing of ours is left when this was a first install.
        if (@(Get-ChildItem -LiteralPath (Get-Folder) -Force).Count -eq 0) { Remove-Item -LiteralPath (Get-Folder) -Force }
    }

    function New-Distribution {
        Confirm-New
        $room = Get-Room
        if ($room -lt $roomNeeded) { Stop-Install 3 "$(Get-RoomText $room)`nNo distribution was made." }
        Step "The distribution $ownName"
        $image = Get-Pinned $ubuntuUrl $ubuntuSha '371 MB'
        $folder = Join-Path $env:LOCALAPPDATA "wsl\vmlab-$([guid]::NewGuid())"
        Write-Line 'unfinished' $folder
        Say 'WSL makes the distribution. This takes about one minute.'
        $result = Invoke-Wsl @('--install', '--from-file', $image, '--name', $ownName, '--location', $folder, '--no-launch') -seconds 1800
        $unfinished = Get-Unfinished
        if ($result.Code -ne 0 -or -not $unfinished.Distribution -or -not $unfinished.Distribution.Installed) {
            Remove-Unfinished $unfinished
            if ($result.Text -match 'HCS_E_SERVICE_NOT_AVAILABLE') { Stop-ForRestart }
            if ($result.Text -match 'HCS_E_HYPERV_NOT_INSTALLED') {
                Stop-Install 3 "WSL cannot start a machine. $(Get-FirmwareText)`nWSL said:`n$($result.Text)"
            }
            Stop-Install 1 "WSL did not make the distribution. Nothing of it is left. WSL said:`n$($result.Text)"
        }
        Remove-Item -LiteralPath $image -Force -ErrorAction SilentlyContinue
        # step: imported
        return $unfinished.Distribution
    }

    function Assert-Named {
        if (-not $Distribution) { return }
        $names = @((Get-Distributions) | ForEach-Object { $_.Name })
        if ($names -contains $Distribution) { return }
        Stop-Install 1 "There is no distribution $Distribution. Nothing was changed. Yours are: $(if ($names.Count -gt 0) { $names -join ', ' } else { 'none' })"
    }

    # Gives the distribution with what is in it: Own when the script made it, and
    # Fresh when it is not finished.
    function Select-Distribution {
        $all = Get-Distributions
        $unfinished = Get-Unfinished
        $named = Read-Line 'distribution'

        if ($Distribution) {
            $found = @($all | Where-Object { $_.Name -eq $Distribution })
            if (-not ($unfinished -and $unfinished.Distribution -and $unfinished.Distribution.Id -eq $found[0].Id)) {
                return Use-Distribution $found[0] $named
            }
        }
        if ($unfinished) {
            if ($unfinished.Distribution -and $unfinished.Distribution.Installed) {
                Say "Going on with the distribution $($unfinished.Distribution.Name) that an earlier run began."
                $inside = Get-Inside $unfinished.Distribution
                return @{ At = $unfinished.Distribution; Inside = $inside; Own = $true; Fresh = $true }
            }
            Remove-Unfinished $unfinished
            $all = Get-Distributions
        }
        $found = @($all | Where-Object { $_.Id -eq $named })
        if ($found.Count -gt 0) { return Use-Distribution $found[0] $named }

        $found = @($all | Where-Object { $_.Name -eq $ownName })
        if ($found.Count -gt 0) {
            $inside = Get-Inside $found[0]
            if (Test-Mark $found[0] $inside) { return @{ At = $found[0]; Inside = $inside; Own = $true; Fresh = $false } }
            $Distribution = $ownName  # For Get-Line.
            Stop-Install 1 "There is a distribution with the name $ownName already, and this script did not make it. Nothing was changed.`nTo use that one, run:`n`n    $(Get-Line)"
        }

        # D8: a vmlab in a distribution of the user.
        foreach ($one in $all) {
            if (-not $one.IsWsl2 -or -not $one.Installed -or $one.Name -match '^(docker-desktop|podman-|rancher-desktop)') { continue }
            $inside = Get-Inside $one
            if ($inside.vmlab -and (Confirm-Upgrade $one $inside)) { return Use-Distribution $one $one.Id $inside }
        }
        $new = New-Distribution
        return @{ At = $new; Inside = (Get-Inside $new); Own = $true; Fresh = $true }
    }

    function Confirm-Upgrade($one, $inside) {
        return Ask ("Your distribution $($one.Name) has a vmlab already ($($inside.vmlab)). Upgrade that one to vmlab $($release)?`n" +
            "This makes no copy of the distribution. For a copy, say no and run first: wsl --export `"$($one.Name)`" `"$env:USERPROFILE\$($one.Name).tar`"`n" +
            'With no, the next question is about a new distribution.')
    }

    # D7: one that exists. What is missing in it is for the user to change.
    function Use-Distribution($one, [string]$known, $inside = $null) {
        if (-not $inside) { $inside = Get-Inside $one }
        $lacks = @()
        if (-not $one.IsWsl2) { $lacks += "It is a distribution of WSL 1. Change it with: wsl --set-version `"$($one.Name)`" 2" }
        elseif (-not $inside.end) { $lacks += "It does not start: $($inside.Said)" }
        else {
            if ($inside.processor -ne 'x86_64') { $lacks += "It is for the processor $($inside.processor) and not for x86_64." }
            if (-not $inside.systemd) { $lacks += "systemd does not run in it. In its file /etc/wsl.conf:`n      [boot]`n      systemd=true" }
            if ($inside.uid -eq '0') { $lacks += "Its default user is root. Make a normal user, and in its file /etc/wsl.conf:`n      [user]`n      default=<name of the user>" }
        }
        if ($lacks.Count -gt 0) {
            $after = if ($one.IsWsl2) { "`nAfter a change in /etc/wsl.conf: wsl --terminate `"$($one.Name)`"" } else { '' }
            Stop-Install 3 "vmlab cannot use the distribution $($one.Name) as it is. Nothing was changed.`n  - $($lacks -join "`n  - ")$after"
        }
        $own = Test-Mark $one $inside
        if (-not $own -and $inside.vmlab -and $known -ne $one.Id -and -not (Confirm-Upgrade $one $inside)) {
            Stop-Install 1 "Nothing was changed. Left to do: the upgrade of the vmlab in $($one.Name)."
        }
        return @{ At = $one; Inside = $inside; Own = $own; Fresh = $false }
    }

    # D4: the letters that Linux allows.
    function Get-LinuxName([string]$name) {
        $name = $name.ToLowerInvariant() -creplace '[^a-z0-9_-]', '' -creplace '^[^a-z_]+', ''
        if ($name.Length -gt 32) { $name = $name.Substring(0, 32) }
        if ($name) { return $name }
        return 'vmlab'
    }

    # -- The work of root in the distribution (D3, D4, D6, T3, T4) ----------
    function Get-RootScript([hashtable]$values) {
        $text = @'
set -eu
umask 022
export LC_ALL=C DEBIAN_FRONTEND=noninteractive
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
fail() { printf 'error: %s\n' "$1" >&2; exit 1; }
SETUP=/usr/local/lib/vmlab-setup
# What apt and install.sh say goes to a file. apt says "error" of the masked
# services, and install.sh tells the user to restart the computer for the group,
# which the restart of the distribution does here.
LOG=/var/log/vmlab-windows.log
failed() { tail -n 30 "$LOG" >&2; fail "$1 All of it is in $LOG."; }

missing=""
if command -v dpkg-query >/dev/null; then
  for name in $PACKAGES; do
    [ "$(dpkg-query -W -f '${db:Status-Status}' "$name" 2>/dev/null)" = installed ] || missing="$missing $name"
  done
fi

if [ "$OWN" = yes ]; then
  printf '%s\n' "$ID" > /etc/vmlab-windows
  # step: mark
  if [ -n "$missing" ]; then
    echo "Installing the packages that vmlab needs. This takes some minutes."
    # vmlab starts smbd itself. The services of the package would only open ports.
    systemctl mask smbd.service nmbd.service winbind.service samba-ad-dc.service >> "$LOG" 2>&1 ||
      failed "systemctl did not mask the services of samba."
    # After a break in the middle.
    dpkg --configure -a >> "$LOG" 2>&1 || failed "dpkg could not finish an earlier installation."
    # The first start of Ubuntu updates its list too, and only one can.
    tries=0
    until apt-get -q -o DPkg::Lock::Timeout=300 update >> "$LOG" 2>&1; do
      tries=$((tries + 1))
      [ "$tries" -lt 12 ] || failed "apt-get update does not work. Without a connection to archive.ubuntu.com the packages cannot be installed."
      sleep 5
    done
    apt-get -q -y -o DPkg::Lock::Timeout=300 install --no-install-recommends $missing >> "$LOG" 2>&1 ||
      failed "apt-get did not install the packages."
  fi
  # step: packages
elif [ -n "$missing" ]; then
  printf 'This distribution does not have all packages that vmlab can use. To install them, run in it:\n  sudo apt-get install -y%s\n' "$missing"
fi

if [ "$FRESH" = yes ]; then
  # A name that Ubuntu has for itself is not for a person.
  uid="$(id -u "$ACCOUNT" 2>/dev/null || true)"
  if [ -n "$uid" ]; then
    [ "$uid" -ge 1000 ] && [ "$uid" -lt 60000 ] || ACCOUNT=vmlab
  elif getent group "$ACCOUNT" >/dev/null; then
    ACCOUNT=vmlab
  fi
  if ! id -u "$ACCOUNT" >/dev/null 2>&1; then
    useradd --create-home --shell /bin/bash --groups adm,cdrom,sudo,dip,plugdev "$ACCOUNT"
  fi
  # Windows gives root to this user anyway, so a password would protect nothing.
  printf '%s ALL=(ALL) NOPASSWD: ALL\n' "$ACCOUNT" > /etc/sudoers.d/.vmlab-windows
  chmod 0440 /etc/sudoers.d/.vmlab-windows
  visudo -cqf /etc/sudoers.d/.vmlab-windows
  mv -T /etc/sudoers.d/.vmlab-windows /etc/sudoers.d/vmlab-windows
  printf '[boot]\nsystemd=true\n\n[user]\ndefault=%s\n' "$ACCOUNT" > /etc/wsl.conf.vmlab
  mv -T /etc/wsl.conf.vmlab /etc/wsl.conf
  # Without it WSL starts no session for the user when systemd needs more than
  # 10 seconds, and vmlab does not start.
  loginctl enable-linger "$ACCOUNT" || { mkdir -p /var/lib/systemd/linger; : > "/var/lib/systemd/linger/$ACCOUNT"; }
  # step: account
fi

command -v curl >/dev/null || fail "curl is missing in this distribution"
command -v sha256sum >/dev/null || fail "sha256sum is missing in this distribution"
get() { curl -fsSL --retry 3 -o "$2" "$1" || fail "the download failed: $1. A proxy or a firewall can be the reason."; }

mkdir -p "$SETUP"
is_cosign() { printf '%s  %s\n' "$COSIGN_SHA" "$1" | sha256sum --check --quiet >/dev/null 2>&1; }
if ! is_cosign "$SETUP/cosign"; then
  echo "Downloading cosign, which checks the signature of vmlab (148 MB)"
  get "$COSIGN_URL" "$SETUP/.cosign"
  is_cosign "$SETUP/.cosign" || { rm -f "$SETUP/.cosign"; fail "cosign from $COSIGN_URL is not the expected file, so it was deleted"; }
  chmod 0755 "$SETUP/.cosign"
  mv -fT "$SETUP/.cosign" "$SETUP/cosign"
fi
# step: cosign

rm -rf /usr/local/lib/vmlab-setup/command-??????
work="$(mktemp -d "$SETUP/command-XXXXXX")"
chmod 0755 "$work"
cd "$work"
get "$SITE/install.sh" install.sh
export PATH="$SETUP:$PATH" VMLAB_RELEASE_BASE_URL="$RELEASES"
set -- --user "$ACCOUNT"
[ "$OWN" = no ] || set -- "$@" --skip-checks
echo "Downloading and installing vmlab $VERSION. This takes some minutes."
sh install.sh --version "$VERSION" --no-fastpath "$@" >> "$LOG" || failed "install.sh did not install vmlab."
# step: vmlab
sh install.sh --version "$VERSION" --fetch "$COMMAND" >> "$LOG" || failed "install.sh did not fetch the command for Windows."
rm -f install.sh
'@
        $lines = @()
        foreach ($name in $values.Keys | Sort-Object) {
            $value = [string]$values[$name]
            if ($value -notmatch '^[\x20-\x7e]*$' -or $value.Contains("'")) { throw "the value of $name cannot be handed to Linux: $value" }
            $lines += "$name='$value'"
        }
        return ($lines -join "`n") + "`n" + $text
    }

    function Install-Inside($target, [string]$version) {
        Step "vmlab $version in the distribution $($target.At.Name)"
        $account = if ($target.Fresh) { Get-LinuxName $env:USERNAME } else { $target.Inside.user }
        $script = Get-RootScript @{
            OWN = $(if ($target.Own) { 'yes' } else { 'no' }); FRESH = $(if ($target.Fresh) { 'yes' } else { 'no' })
            ID = $target.At.Id; ACCOUNT = $account; VERSION = $version; PACKAGES = $packages
            SITE = $site; RELEASES = $releases; COMMAND = "vmlab-windows-$version-x86_64.exe"
            COSIGN_URL = $cosignUrl; COSIGN_SHA = $cosignSha
        }
        $result = Invoke-Linux $target.At.Id 'root' $script -Show -seconds 7200
        if ($result.Code -ne 0) {
            Stop-Install 1 "The work in the distribution $($target.At.Name) did not come to its end. The reason is above.`nRun this again, and it goes on from there:`n`n    $(Get-Line)"
        }
        # I9
        Say
        Say 'The eBPF fast path does not run on WSL 2. vmlab uses its own network, which needs no rights.'
        # step: inside
        $isMember = $target.Inside.groups -match ' vmlab '
        if ($target.Fresh) {
            # The user, its groups and systemd are in use after the next start.
            $result = Invoke-Wsl @('--terminate', $target.At.Name)
            if ($result.Code -ne 0) { Stop-Install 1 "WSL did not stop the distribution $($target.At.Name):`n$($result.Text)" }
        } elseif (-not $isMember) {
            if (Ask "The user $account is new in the group vmlab. The distribution $($target.At.Name) must start again for that. It stops with everything that runs in it. Now?") {
                Invoke-Wsl @('--terminate', $target.At.Name) | Out-Null
            } else {
                $state.Left += "Save your work in $($target.At.Name) and run: wsl --terminate `"$($target.At.Name)`"   (the group vmlab of $account works only after that)"
            }
        }
        $target.Inside = Get-Inside $target.At
        if ($target.Fresh) {
            if (-not $target.Inside.end -or $target.Inside.uid -eq '0' -or -not $target.Inside.systemd) {
                Stop-Install 1 "The distribution $($target.At.Name) did not start as it should (user: $($target.Inside.user), systemd: $($target.Inside.systemd)).`n$($target.Inside.Said)"
            }
            Remove-Item -LiteralPath (Join-Path (Get-Folder) 'unfinished') -Force
        }
        # step: finished
    }

    # -- The command on Windows (T4, C5, U4) --------------------------------
    function Add-ToPath([string]$path, [string]$folder) {
        foreach ($one in $path -split ';') {
            if ([Environment]::ExpandEnvironmentVariables($one).Trim().TrimEnd('\') -eq $folder) { return $path }
        }
        if (-not $path.Trim()) { return $folder }
        return $path.TrimEnd(';') + ';' + $folder
    }

    function Install-Command($target) {
        Step 'The command vmlab on Windows'
        $folder = Get-Folder
        $exe = Join-Path $folder 'vmlab.exe'
        $result = Invoke-Linux $target.At.Id 'root' 'sha256sum /usr/local/lib/vmlab-setup/command-??????/vmlab-windows-*.exe'
        if ($result.Code -ne 0 -or $result.Out.Trim() -notmatch '^([0-9a-f]{64})  (/[A-Za-z0-9./_-]+)$') {
            Stop-Install 1 "The command was not found in the distribution:`n$($result.Text)"
        }
        $sha = $Matches[1]
        $from = "\\wsl.localhost\$($target.At.Name)" + $Matches[2].Replace('/', '\')
        New-Item -ItemType Directory -Force -Path $folder | Out-Null
        # Of an update while a command ran.
        Remove-Item -LiteralPath "$exe.old" -Force -ErrorAction SilentlyContinue
        if (-not (Test-Path -LiteralPath $exe) -or (Get-Sha $exe) -ne $sha) {
            Copy-Item -LiteralPath $from -Destination "$exe.new" -Force
            if ((Get-Sha "$exe.new") -ne $sha) {
                Remove-Item -LiteralPath "$exe.new" -Force
                Stop-Install 1 'The command changed on its way from WSL to Windows, so it was deleted.'
            }
            if (Test-Path -LiteralPath $exe) { Move-Item -LiteralPath $exe -Destination "$exe.old" -Force }
            Move-Item -LiteralPath "$exe.new" -Destination $exe
        }
        Write-Line 'distribution' $target.At.Id
        Invoke-Linux $target.At.Id 'root' 'rm -rf /usr/local/lib/vmlab-setup/command-??????' | Out-Null
        # step: command

        # What the user has in it stays as it is, also names such as %JAVA_HOME%.
        $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
        try {
            $old = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
            $new = Add-ToPath $old $folder
            if ($new -cne $old) {
                $kind = if ($key.GetValueNames() -contains 'Path') { $key.GetValueKind('Path') } else { 'ExpandString' }
                $key.SetValue('Path', $new, $kind)
                # Tells the programs that run about it. The name is of no variable.
                [Environment]::SetEnvironmentVariable('VMLAB_INSTALL_DONE', $null, 'User')
            }
        } finally { $key.Close() }
        $env:Path = Add-ToPath $env:Path $folder
        # step: path
    }

    # X6: Windows itself says whether it starts the command.
    function Test-Command {
        $exe = Join-Path (Get-Folder) 'vmlab.exe'
        try { Invoke-Program $exe @('--version') -folder (Get-Folder) | Out-Null } catch [ComponentModel.Win32Exception] { return $false }
        catch { if ($_.Exception.InnerException -is [ComponentModel.Win32Exception]) { return $false }; throw }
        return $true
    }

    function Get-BlockedCommandText([string]$name) {
        return "Windows does not start vmlab.exe, because it has no signature (Smart App Control, or a policy of this computer).`nvmlab itself is installed. Use it like this:`n`n    wsl -d $name --exec vmlab <words>"
    }

    # -- /dev/kvm (I4, X5) --------------------------------------------------
    function Assert-Kvm($target, $facts) {
        if ($target.Inside.kvm) { return }
        $after = 'Nothing was changed in the distribution.'
        if ($target.Fresh) {
            Remove-Unfinished (Get-Unfinished)
            $after = "The distribution $($target.At.Name) that this script made was removed again. WSL itself stays."
        }
        Stop-Install 3 "There is no /dev/kvm in WSL, and vmlab cannot run machines without it.`n$(Get-KvmText $facts (Test-NestedOff))`n$after"
    }

    # -- The end check (I11) ------------------------------------------------
    function Test-End($target, [bool]$isStarted) {
        Step 'The last check'
        $isGood = $true
        $result = Invoke-Linux $target.At.Id '' 'if exec 3<>/dev/kvm; then echo open; fi'
        if ($result.Out.Trim() -eq 'open') { Say 'ok: /dev/kvm opens' } else { Say "missing: /dev/kvm does not open: $($result.Text)"; $isGood = $false }
        if ($isStarted) {
            $result = Invoke-Program (Join-Path (Get-Folder) 'vmlab.exe') @('doctor') -folder (Get-Folder) -seconds 180
        } else {
            $result = Invoke-Wsl @('--distribution-id', $target.At.Id, '--cd', '/', '--exec', '/usr/local/bin/vmlab', 'doctor') -seconds 180
        }
        Say $result.Text
        if ($result.Code -ne 0) { $isGood = $false }
        return $isGood
    }

    function Show-End($target, [string]$version, [bool]$isStarted) {
        $name = $target.At.Name
        Say
        Say "vmlab $version is installed."
        Say "  In WSL:       the distribution $name$(if ($target.Own) { ', which this script made' })"
        Say "  The command:  $(Join-Path (Get-Folder) 'vmlab.exe'), in your PATH"
        Say "  Your labs:    put them in the home of WSL. Explorer and editors open it as"
        Say "                \\wsl.localhost\$name\home\$($target.Inside.user)"
        if ($isStarted) {
            Say
            Say 'The first command to try:  vmlab --help'
            Say 'A PowerShell or cmd window that was open before finds it after it is opened again.'
        }
    }

    # -- The order ----------------------------------------------------------
    $lock = $null
    $isLocked = $false
    try {
        # X3. Nothing else works in this mode, so it comes first.
        if ($ExecutionContext.SessionState.LanguageMode -ne 'FullLanguage') {
            $state.Code = 3
            $state.Text = 'A policy of this computer limits PowerShell, and this script cannot run. Ask your administrator. What it needs: WSL 2, and the program vmlab.exe in your profile.'
            throw 'vmlab-stop'
        }
        $ErrorActionPreference = 'Stop'
        # Its bar makes a large download many times slower in PowerShell 5.1.
        $ProgressPreference = 'SilentlyContinue'
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $lock = New-Object Threading.Mutex $false, 'Local\vmlab-install'
        try { $isLocked = $lock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $isLocked = $true }
        if (-not $isLocked) { Stop-Install 1 'This script runs already in another window. Wait for it.' }

        $release = Get-Version
        Assert-Release $release
        Say "vmlab $release for Windows"
        $facts = Get-Facts
        $facts.NeedsRoom = (Get-Distributions).Count -eq 0
        $problems = @(Get-Problems $facts)
        if ($problems.Count -gt 0) { Stop-Install 3 "vmlab cannot be installed here. Nothing was changed.`n  - $($problems -join "`n  - ")" }

        Assert-Named

        Install-Wsl $facts
        # step: wsl
        Repair-WslConfig
        $target = Select-Distribution
        Assert-Kvm $target $facts
        Install-Inside $target $release
        Install-Command $target
        $isStarted = Test-Command
        $isGood = Test-End $target $isStarted
        Show-End $target $release $isStarted
        if (-not $isStarted) { $state.Code = 1; $state.Text = Get-BlockedCommandText $target.At.Name }
        elseif (-not $isGood) { $state.Code = 1; $state.Text = 'The last check found something that is missing. What is installed stays. The lines above say what to do.' }
        if ($state.Left.Count -gt 0) { $state.Code = 1; $state.Text = "$($state.Text)`nLeft to do:`n  - $($state.Left -join "`n  - ")".Trim() }
    } catch {
        if ($_.Exception.Message -ne 'vmlab-stop') {
            $state.Code = 1
            $state.Text = "This did not work: $($_.Exception.Message)`n(line $($_.InvocationInfo.ScriptLineNumber) of the script)`nRun this again, and it goes on from there:`n`n    $(Get-Line)"
        }
    } finally {
        if ($isLocked) { $lock.ReleaseMutex() }
        if ($lock) { $lock.Dispose() }
    }
    if ($state.Text) {
        Write-Host ''
        Write-Host $state.Text -ForegroundColor Yellow
    }
    $global:LASTEXITCODE = $state.Code
}

# As a file it gives its result to the caller, which 'exit' does only there: in
# a line of PowerShell it would close the window.
Install-Vmlab -Pre:$Pre -Version $Version -Distribution $Distribution -Yes:$Yes; if ($MyInvocation.MyCommand.Name -eq 'install.ps1') { exit $LASTEXITCODE }
