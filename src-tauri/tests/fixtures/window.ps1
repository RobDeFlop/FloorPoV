# Synthetic target only. The magenta window is a separate, overlapping top-level window.
param([string]$Folder, [switch]$Motion, [switch]$Stamp, [int]$Seconds = 100)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing,System.Windows.Forms -TypeDefinition @'
using System;
using System.Windows.Forms;
using System.Drawing;
using System.Diagnostics;
public sealed class FrameTarget : Form {
    [System.Runtime.InteropServices.DllImport("kernel32.dll")]
    private static extern void GetSystemTimePreciseAsFileTime(out long utc);
    private Stopwatch clock = Stopwatch.StartNew();
    public bool Stamp;
    private bool minimized;
    private int generation;
    protected override void OnResize(EventArgs e) {
        bool now = WindowState == FormWindowState.Minimized;
        if (minimized && !now) ++generation;
        minimized = now;
        base.OnResize(e);
    }
    public FrameTarget() {
        DoubleBuffered = true;
        FormBorderStyle = FormBorderStyle.None;
        StartPosition = FormStartPosition.Manual;
        Bounds = new Rectangle(64, 64, 640, 360);
        Text = "FloorPoV synthetic " + Process.GetCurrentProcess().Id;
    }
    protected override void OnPaint(PaintEventArgs e) {
        long tick = clock.ElapsedMilliseconds;
        int id = (tick % 2000 < 400) ? 0 : (int)(tick / 7) % 4095 + 1;
        e.Graphics.Clear(Color.ForestGreen);
        long utc;
        GetSystemTimePreciseAsFileTime(out utc);
        // FILETIME is in 100 ns units. The flash lasts 300 ms of each two seconds.
        if (utc % 20000000 < 3000000)
            e.Graphics.FillRectangle(Brushes.White, 0, 0, Width / 8, Height);
        for (int bit = 0; bit < 12; ++bit) {
            e.Graphics.FillRectangle((id & (1 << bit)) != 0 ? Brushes.White : Brushes.Black,
                (bit + 2) * Width / 16, 0, Width / 16, Height);
        }
        e.Graphics.DrawString(id.ToString(), Font, Brushes.White, 4, 4);
        if (Stamp) {
            // Same paint and UTC reading as the flash, even during a static ID.
            int stamp = generation << 11 | (int)(utc % 20000000 / 10000);
            for (int bit = 0; bit < 16; ++bit) {
                e.Graphics.FillRectangle((stamp & (1 << bit)) != 0 ? Brushes.White : Brushes.Black,
                    bit * Width / 16, Height * 9 / 16, Width / 16, Height / 3);
            }
        }
    }
}
'@
$target = [FrameTarget]::new()
$target.Stamp = $Stamp.IsPresent
$target.Show()
if ($Motion -and !$Stamp) {
    $overlay = [Windows.Forms.Form]::new()
    $overlay.FormBorderStyle = 'None'
    $overlay.StartPosition = 'Manual'
    $overlay.Bounds = [Drawing.Rectangle]::new(220, 110, 260, 240)
    $overlay.BackColor = [Drawing.Color]::Magenta
    $overlay.Show()
}
[IO.File]::WriteAllText((Join-Path $Folder 'target'), $target.Handle.ToInt64().ToString())
$timer = [Diagnostics.Stopwatch]::StartNew()
while ($timer.Elapsed.TotalSeconds -lt $Seconds -and !$target.IsDisposed) {
    [Windows.Forms.Application]::DoEvents()
    if ($Motion) { $target.Refresh() }
    [Threading.Thread]::Sleep(2)
}
