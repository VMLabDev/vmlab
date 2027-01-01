# Records from the microphone for some seconds into a WAV file, as a service would.
#     hear.ps1 <seconds> <file>
$ErrorActionPreference = "Stop"
$seconds, $file = $args
Add-Type -Namespace Win -Name Mci -MemberDefinition @'
[DllImport("winmm", CharSet = CharSet.Unicode)]
public static extern int mciSendString(string command, System.Text.StringBuilder answer, int size, System.IntPtr window);
'@
foreach ($command in "open new type waveaudio alias mic",
        "set mic bitspersample 16 channels 2 samplespersec 48000 alignment 4 bytespersec 192000",
        "record mic", "", "stop mic", "save mic `"$file`"", "close mic") {
    if (-not $command) { Start-Sleep $seconds; continue }
    $code = [Win.Mci]::mciSendString($command, $null, 0, [IntPtr]::Zero)
    if ($code) { throw "$command gives $code" }
}
