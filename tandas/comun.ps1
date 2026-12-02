# Shared helpers for batch queues (tanda-*.ps1). Dot-sourced, not run on its own; settings in config.ps1 and
# config.local.ps1. Every batch goes through scripts\run-bench.ps1: it starts each variant, runs the plan with
# the mod (teleports, clock held), closes the game with SC_CLOSE (never kills it), and writes summary.md /
# summary.csv under %LOCALAPPDATA%\victory\probe\runs\bench-<time>-<plan>\.
# To stop a queue between batches: create the file <$Out>\STOP (the running batch finishes first).
$ErrorActionPreference = 'Continue'
. (Join-Path $PSScriptRoot 'config.ps1')
$Here = $PSScriptRoot
$Bench = Join-Path (Split-Path $Here) 'scripts\run-bench.ps1'
$PlanNoche = Join-Path $Plans 'plan-noche.txt'
$PlanVram = Join-Path $Plans 'plan-vram.txt'
$PlanCorto = Join-Path $Plans 'plan-corto.txt'
$StopFile = Join-Path $Out 'STOP'
$null = New-Item -ItemType Directory -Force (Join-Path $Out 'logs')

# An exe as a variant names it: a full path, else in the game folder, else beside the default exe.
function Resolve-BatchExe([string]$name) {
    if (Split-Path $name -IsAbsolute) { return $name }
    $inGame = Join-Path $Game $name
    if ((Test-Path $inGame) -or $name -eq $Exe) { return $inGame }
    Join-Path (Split-Path (Resolve-BatchExe $Exe)) $name
}
$ExePath = Resolve-BatchExe $Exe

# The running game: any victory*.exe (a layer's preload or warm-up child counts too).
function Get-GameProcess { @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'victory*' }) }

function Start-Log([string]$name) {
    $script:LogFile = Join-Path $Out ("logs\{0}-{1}.log" -f $name, (Get-Date -Format 'yyyyMMdd-HHmm'))
    $script:OutPrefix = $script:LogFile -replace '\.log$', ''
    Note "$name start (log $script:LogFile)"
}

function Note([string]$m) {
    $l = "$(Get-Date -Format 'HH:mm:ss') $m"
    Add-Content -Path $script:LogFile -Value $l -Encoding UTF8
    Write-Host $l
}

# Refuses to start with the game open; warns about other load (a browser, OBS or a build skews the numbers).
function Test-Ready {
    # (Names here must not be those of the settings: PowerShell's names ignore case, so a $game would be $Game.)
    $running = Get-GameProcess
    if ($running.Count) { Note "ABORT: the game is running ($($running[0].ProcessName)); close it first"; return $false }
    foreach ($f in @($Bench, (Join-Path $Game 'game_scarlett_master.exe')) + @($EnvFile | Where-Object { $_ })) {
        if (-not (Test-Path $f)) { Note "ABORT: missing $f (settings: tandas\config.local.ps1)"; return $false }
    }
    # No skipping of Bink movies in measurements: VICTORY_SKIP_BINK=1 froze the game when a movie came up in play.
    # A menu.cfg that asks the mod for it stops the queue.
    $menuCfg = Join-Path $env:LOCALAPPDATA 'victory\probe\menu.cfg'
    if ((Test-Path $menuCfg) -and (Select-String -Path $menuCfg -Pattern '^\s*skip_intro\s*=\s*1' -Quiet)) {
        Note "ABORT: $menuCfg has skip_intro = 1; set it to 0 for measurements"; return $false
    }
    $busy = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -in 'chrome', 'firefox', 'msedge', 'opera', 'brave', 'obs64', 'cargo', 'rustc' }).ProcessName | Sort-Object -Unique
    if ($busy) { Note "WARNING other load running: $($busy -join ', ')" }
    if (Test-Path $StopFile) { Remove-Item $StopFile -Force }
    return $true
}

# One run-bench call. Variants whose exe does not exist are left out (and said so), so a queue still runs when
# one build failed. Returns nothing; the summary line goes to the log.
# $batchExe: the batch's default exe (as a variant names one); '' for the configured $Exe.
# $maxLoad: run-bench's -MaxLoadSec (a new translator's first start preloads the shaders for ~10 min: 900).
# $minVariants: 1 for a single diagnostic run (a profile that writes one file per start).
# (No local name here may be a setting's: PowerShell's names ignore case, and functions see their callers' names.)
function Invoke-Batch([string]$name, [string]$plan, [string[]]$variants, [int]$repeats, [string]$batchExe = '', [string[]]$sets = @(), [int]$maxLoad = 300, [int]$minVariants = 2) {
    if (Test-Path $StopFile) { Note "STOP file found: batch $name not started"; return }
    if (-not $batchExe) { $batchExe = $Exe }
    if (($variants + $sets) -match 'VICTORY_SKIP_BINK') { Note "batch ${name}: refused, a variant sets VICTORY_SKIP_BINK"; return }
    if (-not (Test-Path $plan)) { Note "batch ${name}: no plan $plan"; return }
    $kept = @()
    foreach ($v in $variants) {
        $head = ($v -split '=', 2)[0]
        $vexe = if ($head -like '*@*') { ($head -split '@', 2)[1] } else { $batchExe }
        if (Test-Path (Resolve-BatchExe $vexe)) { $kept += $v } else { Note "batch ${name}: left out $head ($vexe not built)" }
    }
    if ($kept.Count -lt $minVariants) { Note "batch ${name}: fewer than $minVariants variants left, not run"; return }
    $batchPath = Resolve-BatchExe $batchExe
    if (-not (Test-Path $batchPath)) { $batchPath = Resolve-BatchExe ((($kept[0] -split '=', 2)[0] -split '@', 2)[1]) }
    # Test builds keep their shader cache in a folder of their own: a build with another translator deletes the
    # default cache (on one PC that cost the user's next start 10 minutes of shaders). A variant, the batch or the
    # env file that names VICTORY_CACHE_DIR keeps its own.
    $named = ($variants + $sets + $Common) -match 'VICTORY_CACHE_DIR'
    if ($EnvFile -and (Select-String -LiteralPath $EnvFile -Pattern '^\s*VICTORY_CACHE_DIR\s*=' -Quiet)) { $named = $true }
    $cache = @()
    if ($TestCache -and -not $named) { $cache = @("VICTORY_CACHE_DIR=$TestCache") }
    $setList = (@($Common) + $cache + $sets | ForEach-Object { "'$_'" }) -join ','
    $layerArgs = "-Layer $Layer"
    if ($Layer -eq 'run') {
        $layerArgs += " -Console $Console"
        if ($EnvFile) { $layerArgs += " -EnvFile '$EnvFile'" }
    }
    $cmd = "& '$Bench' -Game '$Game' -Plan '$plan' -Exe '$batchPath' $layerArgs -Repeats $repeats -SkipSeconds 3 -MaxLoadSec $maxLoad -Set @($setList) -Variants '$($kept -join ',')'"
    if ($env:TANDAS_DRY -eq '1') { Note "DRY batch ${name}: $cmd"; return }
    Note "batch $name start: $($kept.Count) variants x $repeats, plan $([IO.Path]::GetFileName($plan))"
    $t0 = Get-Date
    # Screenshots in pairs in the world for the whole batch (fotos.ps1; TANDAS_FOTOS=0 leaves them out).
    $fotos = $null
    if ($env:TANDAS_FOTOS -ne '0') {
        $fotos = Start-Process powershell.exe -WindowStyle Hidden -PassThru -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $Here 'fotos.ps1'), '-Every', '10', '-Gap', '1', '-Out', (Join-Path $Out 'fotos')
    }
    # The card and the game's process every 2 s (telemetria.ps1: memory dedicated/shared, engine loads, clocks, power,
    # PCIe traffic, CPU) to <log>-<batch>-tele.csv; TANDAS_TELEMETRIA=0 leaves it out.
    $tele = $null; $teleOut = "{0}-{1}" -f $script:OutPrefix, $name
    if ($env:TANDAS_TELEMETRIA -ne '0') {
        $tele = Start-Process powershell.exe -WindowStyle Hidden -PassThru -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $Here 'telemetria.ps1'), '-Out', $teleOut, '-Archive', (Join-Path $Out 'logs-juego')
        Note "batch ${name}: telemetry $teleOut-tele.csv"
    }
    $benchOut = & powershell -NoProfile -ExecutionPolicy Bypass -Command $cmd 2>&1
    $code = $LASTEXITCODE
    if ($fotos) { Stop-Process -Id $fotos.Id -Force -ErrorAction SilentlyContinue }
    if ($tele) {
        $null = New-Item -ItemType File -Force "$teleOut.stop"
        if (-not $tele.WaitForExit(8000)) { Stop-Process -Id $tele.Id -Force -ErrorAction SilentlyContinue }
    }
    # Every game log of the batch kept aside (`victory play` keeps only ten; telemetria.ps1 also copies them every
    # 30 s). With -Layer run each run's log is in its bench folder already.
    & (Join-Path $Here 'guardar-logs.ps1') -Archive (Join-Path $Out 'logs-juego')
    $benchOut | Out-File -Append -Encoding utf8 ("{0}-{1}.out" -f $script:OutPrefix, $name)
    $sum = ($benchOut | Where-Object { "$_" -match '^summary: (.*)$' } | ForEach-Object { $Matches[1] } | Select-Object -Last 1)
    # A batch that ends on an error can leave the game open, and every later batch would refuse to start:
    # close it the way run-bench does (SC_CLOSE, never killed) and say what the error was.
    if ($code) {
        $err = ($benchOut | Where-Object { "$_" -match 'Exception|: ' } | Select-Object -First 1)
        Note "batch ${name}: error: $err"
        if ((Get-GameProcess).Count) {
            $src = Get-Content $Bench -Raw
            Add-Type -Namespace RunBench -Name Win -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessage(System.IntPtr hWnd, uint msg, System.IntPtr w, System.IntPtr l);' -ErrorAction SilentlyContinue
            foreach ($fn in 'Get-Game', 'Close-Game') {
                $m = [regex]::Match($src, "(?ms)^function $fn.*?^}|^function $fn [^\r\n]*")
                Invoke-Expression ($m.Value -replace '^function ', 'function script:')
            }
            $closed = Close-Game
            Note "batch ${name}: game left open, closed with SC_CLOSE: $closed"
        }
    }
    Note ("batch $name end (exit $code, {0:N0} min): $sum" -f ((Get-Date) - $t0).TotalMinutes)
}
