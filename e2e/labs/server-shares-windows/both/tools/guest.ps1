# What the scenario `server_shares_windows` runs in the Windows guest. The share
# is C:\both, and \\10.82.0.1\both by its own name.
param([string]$what, [string]$path = '')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
# Only with this prefix does Windows take a path of any length.
$long = '\\?\UNC\10.82.0.1\both'

function Want($condition, [string]$text) { if (-not $condition) { throw $text } }
function Refused([scriptblock]$action, [string]$text) {
  try { & $action } catch { return }
  throw "$text was not refused"
}
function Open([string]$file, [string]$mode, [string]$access, [string]$share) {
  # Without a buffer, so that each read asks the server.
  [IO.FileStream]::new($file, [IO.FileMode]$mode, [IO.FileAccess]$access, [IO.FileShare]$share, 1)
}
function ReadAll($stream) {
  [void]$stream.Seek(0, 'Begin')
  $bytes = [byte[]]::new(4096)
  [Text.Encoding]::UTF8.GetString($bytes, 0, $stream.Read($bytes, 0, 4096))
}
function Sum([string]$file) { (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLower() }

switch ($what) {
  # Each file of a folder, as a program finds it: its name, and what it says, or that it cannot be opened.
  'list' {
    $found = @{}
    foreach ($file in [IO.Directory]::GetFiles("$long\$path")) {
      $text = try { [IO.File]::ReadAllText($file) } catch { 'refused' }
      $found[[IO.Path]::GetFileName($file)] = $text
    }
    ConvertTo-Json -Compress $found
  }

  'names' {
    $at = "$long\names"
    [IO.File]::WriteAllText("$at\Mixed.TXT", 'mixed')
    Want ([IO.File]::ReadAllText("$at\mIXED.txt") -eq 'mixed') 'another case finds no file'
    [IO.File]::Move("$at\Mixed.TXT", "$at\mixed.txt")
    [IO.File]::WriteAllText("$at\$('n' * 251).txt", 'long')
    Refused { [IO.File]::WriteAllText("$at\$('n' * 256).txt", 'x') } 'a name with 260 letters'
    $deep = $at
    1..4 | ForEach-Object { $deep += '\' + "$_" * 100; [void][IO.Directory]::CreateDirectory($deep) }
    [IO.File]::WriteAllText("$deep\deep.txt", 'deep')
    Want ([IO.File]::ReadAllText("$deep\deep.txt") -eq 'deep') 'a path of over 400 letters'
    [IO.File]::WriteAllText("$at\$([char]0xDC)n$([char]0xEF)c$([char]0x20AC).txt", 'unicode')
    foreach ($name in 'a?b', 'a*b', 'a<b', 'a|b', 'a"b', 'a:b') {
      Refused { [IO.File]::WriteAllText("$at\$name", 'x') } "the name $name"
    }
  }

  'times' {
    $file = 'C:\both\times\guest'
    [IO.File]::WriteAllText($file, 'x')
    [IO.File]::SetLastWriteTimeUtc($file, [DateTime]::new(631168707067890123, 'Utc'))
    [IO.File]::Copy($file, 'C:\both\times\copy')
    [IO.File]::GetLastWriteTimeUtc('C:\both\times\client').Ticks
  }

  # A second program, that holds a file until it is told to stop.
  'hold' {
    $stream = Open "$path" 'Open' 'ReadWrite' 'ReadWrite'
    $stream.Lock(100, 50)
    $only = Open "$path.only" 'OpenOrCreate' 'ReadWrite' 'None'
    [IO.File]::WriteAllText('C:\holding', '')
    while (-not (Test-Path C:\stop-holding)) { Start-Sleep -Milliseconds 100 }
  }

  'locks' {
    $file = 'C:\both\locks\file'
    [IO.File]::WriteAllBytes($file, [byte[]]::new(1000))
    Remove-Item C:\holding, C:\stop-holding -ErrorAction SilentlyContinue
    $words = '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath, 'hold', $file
    $other = Start-Process powershell.exe $words -PassThru -WindowStyle Hidden
    try {
      while (-not (Test-Path C:\holding)) {
        Want (-not $other.HasExited) 'the second program has ended'
        Start-Sleep -Milliseconds 100
      }
      $stream = Open $file 'Open' 'ReadWrite' 'ReadWrite'
      $bytes = [byte[]]::new(10)
      Refused { $stream.Lock(120, 10) } 'a lock on locked bytes'
      Refused { [void]$stream.Seek(120, 'Begin'); [void]$stream.Read($bytes, 0, 10) } 'a read of locked bytes'
      Refused { [void]$stream.Seek(120, 'Begin'); $stream.Write($bytes, 0, 10) } 'a write to locked bytes'
      $stream.Lock(200, 10)
      $stream.Unlock(200, 10)
      [void]$stream.Seek(0, 'Begin')
      $stream.Write($bytes, 0, 10)
      $stream.Close()
      Refused { Open "$file.only" 'Open' 'Read' 'ReadWrite' } 'a file that another program has for itself'
      Refused { [IO.File]::Delete($file) } 'the end of an open file'
    } finally {
      [IO.File]::WriteAllText('C:\stop-holding', '')
      $other.WaitForExit()
    }
    $stream = Open $file 'Open' 'ReadWrite' 'None'
    $stream.Lock(100, 50)
    $stream.Close()
    [IO.File]::Delete($file)
  }

  # Notes each content that it sees: of the file that it holds open all the time, and by its name.
  'watch' {
    Remove-Item C:\watched -ErrorAction SilentlyContinue
    $stream = Open $path 'Open' 'Read' 'ReadWrite, Delete'
    $held = $named = ''
    while (-not (Test-Path C:\stop-watching)) {
      $now = ReadAll $stream
      if ($now -ne $held) { $held = $now; [IO.File]::AppendAllText('C:\watched', "held $now`n") }
      try { $now = [IO.File]::ReadAllText($path) } catch { $now = 'gone' }
      if ($now -ne $named) { $named = $now; [IO.File]::AppendAllText('C:\watched', "named $now`n") }
      Start-Sleep -Milliseconds 100
    }
  }

  # Writes files in three ways, and notes the sum of each one that ended without an error. Only the
  # third asks for a flush. Windows tells no program that the end of a file at `CloseHandle` failed.
  'writer' {
    $random = [Random]::new()
    $bytes = [byte[]]::new(300000)
    Remove-Item C:\stop, C:\done, C:\failed -ErrorAction SilentlyContinue
    [void][IO.Directory]::CreateDirectory('C:\both\many')
    for ($n = 1; -not (Test-Path C:\stop); $n++) {
      $random.NextBytes($bytes)
      [IO.File]::WriteAllBytes('C:\part', $bytes)
      $sum = Sum 'C:\part'
      $began = [Diagnostics.Stopwatch]::StartNew()
      try {
        if ($n % 3 -eq 0) { [IO.File]::Copy('C:\part', "C:\both\many\$n") }
        else {
          $stream = [IO.File]::Create("C:\both\many\$n")
          try {
            $stream.Write($bytes, 0, $bytes.Length)
            if ($n % 3 -eq 1) { $stream.Flush($true) }
          } finally { $stream.Dispose() }
        }
        [IO.File]::AppendAllText('C:\done', "$n $sum $($began.ElapsedMilliseconds)`n")
      } catch {
        [IO.File]::AppendAllText('C:\failed', "$n $($began.ElapsedMilliseconds) $($_.Exception.Message -replace "\s+", " ")`n")
        Start-Sleep -Seconds 1
      }
    }
  }

  # How long each kind of access takes, and how it ends. The last one is what Explorer does.
  'access' {
    foreach ($name in 'list', 'read', 'write', 'explorer') {
      $began = [Diagnostics.Stopwatch]::StartNew()
      $end = 'ok'
      try {
        switch ($name) {
          'list' { [void][IO.Directory]::GetFiles('C:\both') }
          'read' { [void][IO.File]::ReadAllText('C:\both\note.txt') }
          'write' { [IO.File]::WriteAllText('C:\both\late', 'x') }
          'explorer' {
            $folder = (New-Object -ComObject Shell.Application).NameSpace('\\10.82.0.1\both')
            if (-not $folder -or $folder.Items().Count -eq 0) { $end = 'nothing to show' }
          }
        }
      } catch { $end = $_.Exception.GetBaseException().Message -replace "\s+", " " }
      "$name $([int]$began.Elapsed.TotalSeconds) $end"
    }
  }

  # Reads in a folder that changes its place with a link, and connects to a share below another one.
  'swapped' {
    $counts = @{ file = @(0, 0); list = @(0, 0); share = @(0, 0) }
    $began = [Diagnostics.Stopwatch]::StartNew()
    while ($began.Elapsed.TotalSeconds -lt 60) {
      foreach ($name in 'file', 'list', 'share') {
        $got = ''
        try {
          switch ($name) {
            'file' { $got = [IO.File]::ReadAllText('C:\both\free\note.txt') }
            'list' { $got = [IO.Directory]::GetFiles('C:\both\free\kit') -join ' ' }
            'share' {
              cmd.exe /c 'net use S: /delete /y >nul 2>&1 & net use S: \\10.82.0.1\kit >nul 2>&1'
              $got = [IO.File]::ReadAllText('S:\part.txt')
            }
          }
          $counts[$name][0]++
        } catch { $counts[$name][1]++ }
        if ($got -match 'secret') { throw "$name shows a file of the server" }
      }
    }
    ConvertTo-Json -Compress $counts
  }

  default { throw "what is $what" }
}
