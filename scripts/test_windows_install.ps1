# The parts of install.ps1 that decide, with made-up facts (docs/plans/windows-install/DESIGN.md).
# It installs nothing and needs no WSL:
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\test_windows_install.ps1
#
# Run it in Windows PowerShell 5.1 and in PowerShell 7. scripts/test_windows_install.py runs it
# where PowerShell is installed. The steps themselves are tested in a Windows VM.

$ErrorActionPreference = 'Stop'
$errors = $null
$tokens = $null
$path = Join-Path (Split-Path -Parent $PSScriptRoot) 'install.ps1'
if (-not (Test-Path -LiteralPath $path)) { $path = Join-Path $PSScriptRoot 'install.ps1' }
$tree = [Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
if ($errors) { throw "install.ps1 does not parse: $($errors[0].Message)" }

# The functions inside of Install-Vmlab and its constants, without the order that runs them.
$main = $tree.Find({ $args[0] -is [Management.Automation.Language.FunctionDefinitionAst] -and $args[0].Name -eq 'Install-Vmlab' }, $true)
foreach ($one in $main.Body.EndBlock.Statements) {
    if ($one -is [Management.Automation.Language.TryStatementAst]) { break }
    . ([scriptblock]::Create($one.Extent.Text))
}
$Pre = $false; $Version = ''; $Distribution = ''; $Yes = $false

$script:count = 0
function Same($found, $expected, [string]$what) {
    $script:count++
    if ("$found" -cne "$expected") { throw "${what}: '$found' and not '$expected'" }
}
function Like([string]$found, [string]$pattern, [string]$what) {
    $script:count++
    if ($found -notlike $pattern) { throw "${what}: '$found' is not like '$pattern'" }
}

# -- I3, I4, X1, X2, X4, I6: what is found is said, all of it together
$good = @{
    Build = 26100; Processor = 'AMD64'; Is64 = $true; Hypervisor = $false; Extensions = $true; Firmware = $true
    AllowWsl = $null; AllowNested = $null; Room = 100GB; NeedsRoom = $true
    User = 'S-1-5-21-1-1001'; Administrator = $false; Desktop = 'S-1-5-21-1-1001'
}
function With([hashtable]$changes) {
    $facts = $good.Clone()
    foreach ($name in $changes.Keys) { $facts[$name] = $changes[$name] }
    return @(Get-Problems $facts)
}
Same (With @{}).Count 0 'a good computer'
Same (With @{ Build = 22000 }).Count 0 'the first Windows 11'
Same (With @{ AllowWsl = 1; AllowNested = 1 }).Count 0 'policies that allow it'
Same (With @{ Desktop = '' }).Count 0 'no desktop'
# With a hypervisor Windows reports both as missing.
Same (With @{ Hypervisor = $true; Extensions = $false; Firmware = $false }).Count 0 'WSL runs already'
Same (With @{ Room = 1GB; NeedsRoom = $false }).Count 0 'no new distribution'
foreach ($case in @(
        @(@{ Build = 21999 }, '*needs Windows 11*'), @(@{ Processor = 'ARM64' }, '*has an Arm processor*'),
        @(@{ Processor = 'x86' }, '*only on x86_64*'), @(@{ Is64 = $false }, '*32-bit PowerShell*'),
        @(@{ AllowWsl = 0 }, '*turned off on this computer by a policy*'), @(@{ AllowNested = 0 }, '*AllowNestedVirtualization*'),
        @(@{ Firmware = $false }, '*firmware*'), @(@{ Extensions = $false; Firmware = $false }, '*has no virtualization*'),
        @(@{ Room = 14.9GB }, '*needs 15 GB*There are 14 GB.'), @(@{ Desktop = 'S-1-5-21-1-500' }, '*another account*'),
        @(@{ User = 'S-1-5-18' }, '*system account*'))) {
    $problems = @(With $case[0])
    Same $problems.Count 1 "one problem for $($case[1])"
    Like $problems[0] $case[1] 'the problem'
}
Same (With @{ Build = 19045; Room = 1GB; AllowWsl = 0 }).Count 3 'all that fails together'

# -- X5: the four reasons in their order
Like (Get-KvmText (@{ AllowNested = 0; Hypervisor = $false; Firmware = $false }) $true) '*.wslconfig*' 'the file first'
Like (Get-KvmText (@{ AllowNested = 0; Hypervisor = $false; Firmware = $false }) $false) '*policy*' 'then the policy'
Like (Get-KvmText (@{ AllowNested = $null; Hypervisor = $false; Firmware = $false }) $false) '*firmware*' 'then the firmware'
Like (Get-KvmText (@{ AllowNested = $null; Hypervisor = $true; Firmware = $false }) $false) 'This processor, or the virtual machine*' 'else'

# -- I2: both files must be in the list
$list = "aa  vmlab-system-1.2.3.tar.gz`nbb  vmlab-windows-1.2.3-x86_64.exe`n"
Same (Test-List $list '1.2.3') 'True' 'a release that fits'
Same (Test-List $list '1.2.4') 'False' 'another version'
Same (Test-List "aa  vmlab-system-1.2.3.tar.gz`n" '1.2.3') 'False' 'no command'
Same (Test-List "bb  vmlab-windows-1.2.3-x86_64.exe`r`n" '1.2.3') 'False' 'no install for the machine'

# -- I10: .wslconfig as WSL reads it
function Config([string]$text, $encoding = (New-Object Text.UTF8Encoding $false)) {
    $bytes = [byte[]]($encoding.GetPreamble() + $encoding.GetBytes($text))
    $new = Get-NestedOn $bytes
    if ($null -eq $new) { return '(nothing)' }
    $length = $encoding.GetPreamble().Length
    for ($i = 0; $i -lt $length; $i++) { if ($new[$i] -ne $bytes[$i]) { throw 'the mark at the start changed' } }
    return $encoding.GetString($new, $length, $new.Length - $length)
}
foreach ($same in @('', "[wsl2]`nmemory=4GB", "[wsl2]`nnestedVirtualization=true", "[experimental]`nnestedVirtualization=false",
        "nestedVirtualization=false`n[wsl2]", "[wsl2]`n#nestedVirtualization=false", "[wsl2]`n[other]`nnestedVirtualization=false",
        "[wsl2]`nnestedVirtualization=true`nnestedVirtualization=false", "[wsl2]`nxnestedVirtualization=false")) {
    Same (Config $same) '(nothing)' 'not off'
}
$umlaut = [char]0xFC
foreach ($pair in @(
        @("[wsl2]`nnestedVirtualization=false", "[wsl2]`nnestedVirtualization=true"),
        @("# $umlaut false`r`n[WSL2] # x`r`nmemory=4GB`r`n`tNestedVirtualization = FALSE  # no`r`n[a]`r`n", "# $umlaut false`r`n[WSL2] # x`r`nmemory=4GB`r`n`tNestedVirtualization = true  # no`r`n[a]`r`n"),
        @("[wsl2]`nnestedVirtualization=0`n", "[wsl2]`nnestedVirtualization=true`n"),
        @("[wsl2]`nnestedVirtualization=`"false`"`n", "[wsl2]`nnestedVirtualization=`"true`"`n"),
        @("[a]`nb=c`n[wsl2]`n[not a section`nnestedVirtualization=false`nnestedVirtualization=false", "[a]`nb=c`n[wsl2]`n[not a section`nnestedVirtualization=true`nnestedVirtualization=false"))) {
    foreach ($encoding in @((New-Object Text.UTF8Encoding $false), (New-Object Text.UTF8Encoding $true), [Text.Encoding]::Unicode, [Text.Encoding]::BigEndianUnicode)) {
        Same (Config $pair[0] $encoding) $pair[1] "the one value in $($encoding.WebName)"
    }
}

# -- D4: the name of the user in Linux
foreach ($pair in @(@('Ann', 'ann'), @('Ann Lee', 'annlee'), @('1st-User', 'st-user'), @('a.b_c', 'ab_c'), @("J$($umlaut)rgen", 'jrgen'),
        @([string][char]0x65E5, 'vmlab'), @('-', 'vmlab'), @('123', 'vmlab'), @(('a' * 40), ('a' * 32)))) {
    Same (Get-LinuxName $pair[0]) $pair[1] 'the name'
}

# -- D6: a mark with another id is a copy
$id = '{12345678-1234-1234-1234-123456789abc}'
Same (Test-Mark @{ Id = $id } @{ mark = $id }) 'True' 'the mark'
Same (Test-Mark @{ Id = $id } @{ mark = '{00000000-1234-1234-1234-123456789abc}' }) 'False' 'a copy'
Same (Test-Mark @{ Id = $id } @{}) 'False' 'no mark'

# -- PATH: what the user has in it stays
$folder = 'C:\Users\ann\AppData\Local\Programs\vmlab'
Same (Add-ToPath '' $folder) $folder 'an empty one'
Same (Add-ToPath '%JAVA_HOME%\bin;' $folder) "%JAVA_HOME%\bin;$folder" 'at the end'
Same (Add-ToPath "a;$($folder.ToUpper())\;b" $folder) "a;$($folder.ToUpper())\;b" 'there already'
if ($env:OS -eq 'Windows_NT') {
    $env:VMLAB_TEST_FOLDER = 'C:\Users\ann\AppData\Local'
    Same (Add-ToPath '%VMLAB_TEST_FOLDER%\Programs\vmlab' $folder) '%VMLAB_TEST_FOLDER%\Programs\vmlab' 'there with a variable'
}

# -- The feature of Windows: on, off, and no answer, as over SSH, where the services decide
function Test-Path { return $true }
function Get-CimInstance { return @{ InstallState = 1 } }
Same (Test-Feature 26100) $true 'the feature is on'
function Get-CimInstance { return @{ InstallState = 2 } }
Same (Test-Feature 26100) $false 'the feature is off'
function Get-CimInstance { throw 'Access denied' }
Same (Test-Feature 26100) $true 'no answer about the feature'
Remove-Item function:Test-Path, function:Get-CimInstance

# -- The line to run again has the same options
Same (Get-Line) 'irm https://vmlab.io/install.ps1 | iex' 'without options'
$Pre = $true; $Distribution = "My 'own'"
Same (Get-Line) "& ([scriptblock]::Create((irm https://vmlab.io/install.ps1))) -Pre -Distribution 'My ''own'''" 'with options'

# -- What Linux gets has no quote that ends a value
$values = @{ A = 'x y'; B = '{id}' }
Like (Get-RootScript $values) "A='x y'`nB='{id}'`n*" 'the values'
foreach ($bad in @("a'b", "a`nb", [string]$umlaut)) {
    $said = ''
    try { Get-RootScript @{ A = $bad } | Out-Null } catch { $said = $_.Exception.Message }
    Like $said '*cannot be handed to Linux*' 'a value with a quote'
}
$script = Get-AdministratorScript "C:\it's\wsl.msi"
Like $script "*`$package = 'C:\it''s\wsl.msi'*" 'the path of the package'
[Management.Automation.Language.Parser]::ParseInput($script, [ref]$tokens, [ref]$errors) | Out-Null
Same $errors.Count 0 'the part of the administrator parses'

"ok: $script:count checks in PowerShell $($PSVersionTable.PSVersion)"
