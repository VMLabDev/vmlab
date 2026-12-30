# Plays tones without a break, and marks moments in sound and picture: the
# Windows half of labs/record-sound-lab/guest/tone.py.
#
# It waits for a file `request.txt` beside it: "<seconds> <seconds between
# marks> <result file>", plays that tone, and writes "done" or the error into
# the result file. It stays, because Windows can take minutes to start a
# program from outside of the desktop.
#
# The tone is 440 Hz. A mark is 0.3 s of 1000 Hz, and the screen is white while
# the sound card plays it. The tone is one buffer, so this program can make no
# break in it.
$ErrorActionPreference = "Stop"
$request = Join-Path $PSScriptRoot request.txt
try {
    Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

public static class Tone {
    const int Rate = 48000;
    const int Mark = Rate * 3 / 10;
    // The desktop shows a new picture one refresh of 60 Hz later. As a video
    // player does, the program gives it that much ahead of the sound.
    const int Refresh = Rate / 60;

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    struct Format { public ushort Tag, Channels; public uint Rate, Bytes; public ushort Align, Bits, Extra; }
    [StructLayout(LayoutKind.Sequential)]
    struct Header { public IntPtr Data; public uint Length, Recorded; public IntPtr User; public uint Flags, Loops; public IntPtr Next, Reserved; }
    // MMTIME: the type, and the longest member of its union.
    [StructLayout(LayoutKind.Sequential)]
    struct Time { public uint Type, Value, More; }

    [DllImport("winmm")] static extern int waveOutOpen(out IntPtr wave, uint device, ref Format format, IntPtr callback, IntPtr data, uint flags);
    [DllImport("winmm")] static extern int waveOutPrepareHeader(IntPtr wave, IntPtr header, int size);
    [DllImport("winmm")] static extern int waveOutUnprepareHeader(IntPtr wave, IntPtr header, int size);
    [DllImport("winmm")] static extern int waveOutWrite(IntPtr wave, IntPtr header, int size);
    [DllImport("winmm")] static extern int waveOutGetPosition(IntPtr wave, ref Time time, int size);
    [DllImport("winmm")] static extern int waveOutClose(IntPtr wave);
    [DllImport("winmm")] static extern int timeBeginPeriod(uint ms);

    static void Check(int code, string what) { if (code != 0) throw new Exception(what + ": MMSYSERR " + code); }

    static bool InMark(long frame, int seconds, int every) {
        for (long at = 1; at < seconds; at += every)
            if (frame >= at * Rate && frame < at * Rate + Mark) return true;
        return false;
    }

    public static void Play(int seconds, int every) {
        var pcm = new short[seconds * Rate * 2];
        double phase = 0;
        for (int i = 0; i < seconds * Rate; i++) {
            phase += 2 * Math.PI * (InMark(i, seconds, every) ? 1000 : 440) / Rate;
            pcm[2 * i] = pcm[2 * i + 1] = (short)(12000 * Math.Sin(phase));
        }
        var screen = new Form { FormBorderStyle = FormBorderStyle.None, BackColor = Color.Black, TopMost = true,
                                StartPosition = FormStartPosition.Manual, Bounds = Screen.PrimaryScreen.Bounds };
        screen.Show();
        Cursor.Hide();
        for (int i = 0; i < 50; i++) { Application.DoEvents(); Thread.Sleep(10); }
        timeBeginPeriod(1);
        var format = new Format { Tag = 1, Channels = 2, Rate = Rate, Bytes = Rate * 4, Align = 4, Bits = 16 };
        IntPtr wave;
        Check(waveOutOpen(out wave, 0xffffffff, ref format, IntPtr.Zero, IntPtr.Zero, 0), "waveOutOpen");
        var data = GCHandle.Alloc(pcm, GCHandleType.Pinned);
        int size = Marshal.SizeOf(typeof(Header));
        IntPtr header = Marshal.AllocHGlobal(size);
        Marshal.StructureToPtr(new Header { Data = data.AddrOfPinnedObject(), Length = (uint)pcm.Length * 2 }, header, false);
        Check(waveOutPrepareHeader(wave, header, size), "waveOutPrepareHeader");
        Check(waveOutWrite(wave, header, size), "waveOutWrite");
        bool white = false;
        // WHDR_DONE
        while ((((Header)Marshal.PtrToStructure(header, typeof(Header))).Flags & 1) == 0) {
            // TIME_SAMPLES: the frame that the card plays now.
            var time = new Time { Type = 2 };
            Check(waveOutGetPosition(wave, ref time, Marshal.SizeOf(typeof(Time))), "waveOutGetPosition");
            long frame = time.Type == 2 ? time.Value : time.Value / 4;
            if (InMark(frame + Refresh, seconds, every) != white) {
                white = !white;
                screen.BackColor = white ? Color.White : Color.Black;
                screen.Refresh();
            }
            Application.DoEvents();
            Thread.Sleep(1);
        }
        waveOutUnprepareHeader(wave, header, size);
        waveOutClose(wave);
        screen.Close();
    }
}
'@
    "done" | Set-Content -Encoding ascii (Join-Path $PSScriptRoot ready.txt)
} catch {
    "failed: $_" | Set-Content -Encoding ascii (Join-Path $PSScriptRoot ready.txt)
    exit 1
}
while ($true) {
    Start-Sleep -Milliseconds 200
    if (-not (Test-Path $request)) { continue }
    $seconds, $every, $result = (Get-Content $request).Trim() -split " "
    Remove-Item $request
    try {
        [Tone]::Play([int]$seconds, [int]$every)
        $said = "done"
    } catch {
        $said = "failed: $_"
    }
    $said | Set-Content -Encoding ascii (Join-Path $PSScriptRoot $result)
}
