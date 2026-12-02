# Judges the picture of a batch from fotos.ps1's screenshots (asked by the user 2026-11-30: which change makes the
# picture better or worse, not only faster). For a bench folder:
#   1. each photo goes to the plan stretch it was taken in (mod-log.txt "plan: segment N "<place>" from .. to ..");
#   2. per photo, on a 160x90 copy without the top 22 % (the F3 / F2 panels):
#        dark  = % of near-black pixels (luma < 10): black textures and holes
#        diff  = mean luma change between the two photos of a pair (fotos.ps1: 1 s apart, the player standing
#                still): shadows that jump, flicker, textures that come and go
#   3. fotos\<bench>\metricas.csv (one row a photo) and resumen.md (medians per variant and place);
#   4. fotos\<bench>\hoja-<place>.jpg: one row per variant, 2 photos of the stretch side by side (640x360), to look at.
#   analizar-fotos.ps1 [-Bench bench-20261130-...]   (default: the newest folder in fotos\)
param([string]$Bench = '', [string]$Fotos = (Join-Path $env:LOCALAPPDATA 'victory\probe\tandas\fotos'))
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
if (-not $Bench) { $Bench = (Get-ChildItem $Fotos -Directory | Sort-Object CreationTime | Select-Object -Last 1).Name }
$root = Join-Path $Fotos $Bench
$modLog = Join-Path $env:LOCALAPPDATA 'victory\probe\mod-log.txt'
$segs = foreach ($l in Get-Content $modLog -Encoding UTF8) {
    if ($l -match '^plan: segment \d+ "([^"]+)" from (\S+) to (\S+)') {
        [pscustomobject]@{ Label = $Matches[1]; From = [datetime]::Parse($Matches[2]).ToUniversalTime(); To = [datetime]::Parse($Matches[3]).ToUniversalTime() }
    }
}
function Get-Small([string]$path) {
    $b = [System.Drawing.Bitmap]::FromFile($path)
    $s = New-Object System.Drawing.Bitmap 160, 90
    $g = [System.Drawing.Graphics]::FromImage($s); $g.InterpolationMode = 'Bilinear'
    $g.DrawImage($b, 0, 0, 160, 90); $g.Dispose(); $b.Dispose()
    $luma = New-Object 'double[]' (160 * 70)
    $i = 0
    for ($y = 20; $y -lt 90; $y++) { for ($x = 0; $x -lt 160; $x++) { $c = $s.GetPixel($x, $y); $luma[$i++] = 0.2126 * $c.R + 0.7152 * $c.G + 0.0722 * $c.B } }
    $s.Dispose()
    , $luma
}
$rows = New-Object System.Collections.Generic.List[object]
foreach ($run in Get-ChildItem $root -Directory | Sort-Object Name) {
    $variant = $run.Name -replace '-\d+$', ''; $rep = [int]($run.Name -replace '^.*-', '')
    $prev = $null; $prevLabel = ''; $prevName = ''
    foreach ($p in Get-ChildItem $run.FullName -Filter *.jpg | Sort-Object LastWriteTimeUtc) {
        $t = $p.LastWriteTimeUtc
        $seg = $segs | Where-Object { $t -ge $_.From -and $t -le $_.To } | Select-Object -Last 1
        $label = if ($seg) { $seg.Label } else { 'moving' }
        $l = Get-Small $p.FullName
        $dark = 100.0 * @($l | Where-Object { $_ -lt 10 }).Count / $l.Count
        $diff = ''
        # The change within a pair (fotos.ps1: -a then -b 1 s later, same stretch): flicker, jumping shadows.
        if ($prev -and $label -eq $prevLabel -and $label -ne 'moving' -and $p.BaseName -like '*-b' -and $prevName -like '*-a' -and ($t - $prevTime).TotalSeconds -le 3) {
            $sum = 0.0; for ($k = 0; $k -lt $l.Count; $k++) { $sum += [math]::Abs($l[$k] - $prev[$k]) }
            $diff = [math]::Round($sum / $l.Count, 2)
        }
        $rows.Add([pscustomobject]@{ Variant = $variant; Rep = $rep; Label = $label; Time = $t.ToString('HH:mm:ss'); Dark = [math]::Round($dark, 2); Diff = $diff; File = $p.FullName })
        $prev = $l; $prevLabel = $label; $prevName = $p.BaseName; $prevTime = $t
    }
}
$rows | Export-Csv (Join-Path $root 'metricas.csv') -NoTypeInformation -Encoding UTF8
function Median($xs) { $s = @($xs | Sort-Object); if (-not $s.Count) { return '' }; $m = [int][math]::Floor($s.Count / 2); if ($s.Count % 2) { $s[$m] } else { ($s[$m - 1] + $s[$m]) / 2 } }
$labels = @($rows | Where-Object { $_.Label -ne 'moving' -and $_.Label -ne 'inicio' } | Select-Object -ExpandProperty Label -Unique)
$variants = @($rows | Select-Object -ExpandProperty Variant -Unique)
$md = @("# Fotos: $Bench", '', "dark = % de pixeles casi negros (texturas negras, huecos); diff = cambio medio entre las dos fotos de cada par (1 s) (sombras que saltan, parpadeo). Medianas; sin el 22 % de arriba (paneles).", '')
$md += '| variante | ' + (($labels | ForEach-Object { "$_ dark | $_ diff" }) -join ' | ') + ' | fotos |'
$md += '|---|' + (($labels | ForEach-Object { '---|---' }) -join '|') + '|---|'
foreach ($v in $variants) {
    $cells = foreach ($lb in $labels) {
        $r = @($rows | Where-Object { $_.Variant -eq $v -and $_.Label -eq $lb })
        "{0} | {1}" -f (Median ($r | ForEach-Object { $_.Dark })), (Median ($r | Where-Object { $_.Diff -ne '' } | ForEach-Object { [double]$_.Diff }))
    }
    $md += "| $v | " + ($cells -join ' | ') + " | $(@($rows | Where-Object Variant -eq $v).Count) |"
}
$md | Set-Content (Join-Path $root 'resumen.md') -Encoding UTF8
# Contact sheets: per place, a row per variant, 4 photos of its first run that has the stretch.
$tw = 640; $th = 360; $pad = 150; $cols = 2
foreach ($lb in $labels) {
    $sheet = New-Object System.Drawing.Bitmap ($pad + $cols * $tw), ([math]::Max(1, $variants.Count) * $th)
    $g = [System.Drawing.Graphics]::FromImage($sheet); $g.Clear([System.Drawing.Color]::Black)
    $font = New-Object System.Drawing.Font 'Segoe UI', 13, ([System.Drawing.FontStyle]::Bold)
    $row = 0
    foreach ($v in $variants) {
        $g.DrawString($v, $font, [System.Drawing.Brushes]::White, 6, $row * $th + 160)
        $r = @($rows | Where-Object { $_.Variant -eq $v -and $_.Label -eq $lb -and $_.File -notlike '*-b.jpg' } | Sort-Object Rep, Time)
        $firstRep = ($r | Select-Object -First 1).Rep
        $r = @($r | Where-Object Rep -eq $firstRep)
        for ($c = 0; $c -lt [math]::Min($cols, $r.Count); $c++) {
            $pick = $r[[int][math]::Floor($c * $r.Count / [math]::Min($cols, $r.Count))]
            $img = [System.Drawing.Image]::FromFile($pick.File)
            $g.DrawImage($img, $pad + $c * $tw, $row * $th, $tw, $th); $img.Dispose()
        }
        $row++
    }
    $g.Dispose()
    $sheet.Save((Join-Path $root "hoja-$lb.jpg"), [System.Drawing.Imaging.ImageFormat]::Jpeg); $sheet.Dispose()
}
"analizadas $($rows.Count) fotos de $($variants.Count) variantes; $root\resumen.md y hoja-*.jpg"
