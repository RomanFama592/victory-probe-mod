# Keeps a copy of every game log, because the game keeps only its ten newest (apps/victory/src/play.rs `log_file`;
# a night of 2026-12-01 lost most of them). Copies to -Archive:
#   - each victory-*.log in %LOCALAPPDATA%\victory\logs that is new or grew;
#   - crashes.log (VIctory\data\<id>\crashes.log) as crashes-<id>.log, and the mod's mod-log.txt, when they changed.
# Asked by the user (2026-12-01): save the log after every run, read it later. Cheap, safe to call any time.
#   -WaitFor <pid>: wait for that process to end first (jugar.ps1 starts it hidden beside a play session).
param([int]$WaitFor = 0, [string]$Archive = (Join-Path $env:LOCALAPPDATA 'victory\probe\tandas\logs-juego'))
$ErrorActionPreference = 'SilentlyContinue'
if ($WaitFor) { Wait-Process -Id $WaitFor; Start-Sleep 3 }
$archive = $Archive
$null = New-Item -ItemType Directory -Force $archive
function Copy-IfChanged([IO.FileInfo]$f, [string]$name) {
    $to = Join-Path $archive $name
    if (-not (Test-Path $to) -or (Get-Item $to).Length -ne $f.Length) { Copy-Item $f.FullName $to -Force }
}
Get-ChildItem (Join-Path $env:LOCALAPPDATA 'victory\logs') -Filter 'victory-*.log' | ForEach-Object { Copy-IfChanged $_ $_.Name }
Get-ChildItem (Join-Path $env:LOCALAPPDATA 'VIctory\data') -Filter 'crashes.log' -Recurse -Depth 1 | ForEach-Object { Copy-IfChanged $_ "crashes-$($_.Directory.Name).log" }
$mod = Get-Item (Join-Path $env:LOCALAPPDATA 'victory\probe\mod-log.txt')
if ($mod) { Copy-IfChanged $mod 'mod-log.txt' }
