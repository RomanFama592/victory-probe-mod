# Screenshots of the game in pairs while a batch runs: a photo, another -Gap s later, then -Every s and again
# (asked by the user 2026-11-30: pairs 1 s apart every 10 s), for judging the picture and not only the numbers.
# Only once the plan runs in the world (a probe runs\<time>-<plan> folder newer than the game process). Each goes to
#   <-Out>\<bench folder>\<variant>-<rep>\<UTC hhmmss>-a.jpg and -b.jpg   (1280 wide, JPEG 85)
# so analizar-fotos.ps1 can match it with the plan's stretches in mod-log.txt and compare each pair (1 s apart, the
# player standing still: what changes is flicker, jumping shadows, textures coming and going). PrintWindow,
# below-normal priority: a capture costs the game a few ms, the same for every variant.
#   started and stopped by comun.ps1 (Invoke-Batch); by hand: fotos.ps1 -Every 10 -Gap 1
param([int]$Every = 10, [int]$Gap = 1, [string]$Out = (Join-Path $env:LOCALAPPDATA 'victory\probe\tandas\fotos'))
$ErrorActionPreference = 'Continue'
[System.Diagnostics.Process]::GetCurrentProcess().PriorityClass = 'BelowNormal'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class FotoWin {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Ri, B; }
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
}
'@
$probe = Join-Path $env:LOCALAPPDATA 'victory\probe\runs'
$jpeg = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' }
$ep = New-Object System.Drawing.Imaging.EncoderParameters 1
$ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter ([System.Drawing.Imaging.Encoder]::Quality), 85L

function Save-Foto($g, [string]$dir, [string]$tag) {
    try {
        $r = New-Object FotoWin+R
        [FotoWin]::GetClientRect($g.MainWindowHandle, [ref]$r) | Out-Null
        if ($r.Ri -le 0 -or $r.B -le 0) { return }
        $b = New-Object System.Drawing.Bitmap $r.Ri, $r.B
        $gr = [System.Drawing.Graphics]::FromImage($b); $dc = $gr.GetHdc()
        [FotoWin]::PrintWindow($g.MainWindowHandle, $dc, 3) | Out-Null
        $gr.ReleaseHdc($dc); $gr.Dispose()
        $w = 1280; $h = [int]($b.Height * $w / $b.Width)
        $s = New-Object System.Drawing.Bitmap $w, $h
        $g2 = [System.Drawing.Graphics]::FromImage($s); $g2.InterpolationMode = 'HighQualityBicubic'
        $g2.DrawImage($b, 0, 0, $w, $h); $g2.Dispose(); $b.Dispose()
        $s.Save((Join-Path $dir ('{0:HHmmss}-{1}.jpg' -f (Get-Date).ToUniversalTime(), $tag)), $jpeg, $ep); $s.Dispose()
    } catch { }
}

while ($true) {
    $t0 = Get-Date
    $g = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'victory*' -and $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if ($g) {
        $inWorld = Get-ChildItem $probe -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike 'bench-*' -and $_.CreationTime -gt $g.StartTime } | Select-Object -First 1
        $bench = Get-ChildItem $probe -Directory -Filter 'bench-*' -ErrorAction SilentlyContinue | Sort-Object CreationTime | Select-Object -Last 1
        $key = if ($bench) { Get-ChildItem $bench.FullName -Filter 'keys-*.txt' | Sort-Object LastWriteTime | Select-Object -Last 1 }
        if ($inWorld -and $key) {
            $dir = Join-Path $Out (Join-Path $bench.Name ($key.BaseName -replace '^keys-', ''))
            New-Item -ItemType Directory -Force $dir | Out-Null
            Save-Foto $g $dir 'a'
            Start-Sleep -Seconds $Gap
            Save-Foto $g $dir 'b'
        }
    }
    $left = ($Every + $Gap) * 1000 - ((Get-Date) - $t0).TotalMilliseconds
    if ($left -gt 0) { Start-Sleep -Milliseconds ([int]$left) }
}
