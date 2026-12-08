# Runs a victory-probe-mod test plan on several variants of the game, one after another, with nobody at
# the PC, and puts the reports side by side. For each variant and repeat it starts the game with a keys
# file, presses Enter until the world is loaded (Continue), runs the plan with run-plan.ps1, makes sure
# the game is closed cleanly (WM_SYSCOMMAND/SC_CLOSE, as the window's close button does), and keeps the
# plan's report. Then it writes summary.md and summary.csv: per measured stretch, each variant's median
# fps, ms a frame, p95, CPU and GPU ms over its repeats.
#
#   .\run-bench.ps1 -Game D:\game -Plan plans\bench-example.txt
#   .\run-bench.ps1 -Game D:\game -Plan plans\bench-example.txt -Variants 'base','fix@victory-fix.exe' -Repeats 2
#   .\run-bench.ps1 -Game D:\game -Plan my-plan.txt -Variants 'on','off=VICTORY_RESIDENCY_PRIORITY=0'
#   .\run-bench.ps1 -Layer run -Game D:\game -Exe D:\foxhound\target\release\victory.exe -EnvFile examples\foxhound.env `
#       -Plan plans\plan-corto.txt -Variants 'back=VICTORY_WC_NO_BACK=0','noback=VICTORY_WC_NO_BACK=1'
#
# Two kinds of layer (-Layer):
#   play  `victory play <title> <-Options> --set ...` (VIctory and its forks with a `play` command and an F1
#         menu); the layer writes its own log to %LOCALAPPDATA%\victory\logs.
#   run   `victory run <title> --console <-Console> --execute` (foxhound): switches go in as environment
#         variables (VICTORY_GAME_DIR=-Game, then -EnvFile, then -Set, then the variant's; the run gets these
#         VICTORY_* only), and
#         what the layer prints is saved as the run's game log, game-<variant>-<run>.log in the bench folder.
#         Shaders and pipelines are not prepared here: run `victory shaders` / `victory warm` (or one game
#         start) first, else the first run of each scene measures compiling.
#
# A variant is 'name[@exe][=VAR=VALUE;VAR2=VALUE2]': an exe (in the game folder, beside -Exe, or a full
# path) in place of -Exe, and switches. 'default' has neither. `victory play` takes the F1 menu's saved
# settings over its own options and over --set (the console, DLSS, frame generation...): a VICTORY_MENU_*
# entry in a variant is written into the menu's file (%LOCALAPPDATA%\victory\victory-settings.txt) for
# that variant's runs instead, e.g. 's=VICTORY_MENU_CONSOLE=series-s' or 'perf=VICTORY_MENU_DLSS=performance';
# the file is put back as it was after each run and at the end. Repeats go round the variants (A B A B), so
# a drift over time does not land on one of them. Everything goes to
# %LOCALAPPDATA%\victory\probe\runs\bench-<time>-<plan>\ (each plan run keeps its own folder too).
# Needs victory-probe-mod installed in %LOCALAPPDATA%\victory\mods (docs/guide.md).
param(
    [Parameter(Mandatory)][string]$Plan,
    [string]$Game = '',
    [string[]]$Variants = @('default'),
    [ValidateRange(1, 20)][int]$Repeats = 1,
    [string]$Exe = '',
    [ValidateSet('play', 'run')][string]$Layer = 'play',
    # The title's executable in the game folder.
    [string]$Title = 'game_scarlett_master.exe',
    # play: the usual options for `victory play`. run: the console profile.
    [string[]]$Options = @('--res', '1080to1440', '--dlss', 'balanced', '--no-framegen-ready'),
    [string]$Console = 'series-s',
    # run: a file of NAME=VALUE lines (# comments, %VAR% expanded) every variant starts from.
    [string]$EnvFile = '',
    # Switches every variant gets.
    [string[]]$Set = @(),
    [ValidateRange(60, 900)][int]$MaxLoadSec = 300,
    [int]$SkipSeconds = 10
)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$plan = (Resolve-Path $Plan).Path
if (-not $Game) {
    if (Test-Path (Join-Path (Get-Location) 'victory.exe')) { $Game = (Get-Location).Path } else { throw 'give -Game <the folder with the title>' }
}
$title = Join-Path $Game $Title
if (-not $Exe) { $Exe = Join-Path $Game 'victory.exe' }
foreach ($f in $Exe, $title) { if (-not (Test-Path $f)) { throw "no $f" } }
$Exe = (Resolve-Path $Exe).Path
$Variants = @($Variants | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$envBase = @()
if ($EnvFile) {
    $envBase = @(Get-Content -LiteralPath (Resolve-Path $EnvFile).Path | ForEach-Object { $_.Trim() } |
        Where-Object { $_ -and -not $_.StartsWith('#') -and $_.Contains('=') } |
        ForEach-Object { [Environment]::ExpandEnvironmentVariables($_) })
}
# A variant's exe: a full path, else in the game folder, else beside -Exe.
function Resolve-Exe([string]$name) {
    if (-not $name) { return $Exe }
    if (Split-Path $name -IsAbsolute) { return $name }
    $inGame = Join-Path $Game $name
    if (Test-Path $inGame) { return $inGame }
    Join-Path (Split-Path $Exe) $name
}
$probe = Join-Path $env:LOCALAPPDATA 'victory\probe'
$state = Join-Path $probe 'state.txt'
$modLog = Join-Path $probe 'mod-log.txt'
# The menu's file `victory play` reads (apps/victory/src/play.rs): victory-settings.txt in VICTORY_HOME,
# else in %LOCALAPPDATA%\victory.
$menuHome = if ($env:VICTORY_HOME) { $env:VICTORY_HOME } else { Join-Path $env:LOCALAPPDATA 'victory' }
$menuFile = Join-Path $menuHome 'victory-settings.txt'
# Assigned directly: an empty array coming out of an `if` expression would turn into $null.
$menuSaved = $null
if (Test-Path $menuFile) { $menuSaved = [IO.File]::ReadAllBytes($menuFile) }
$out = Join-Path $probe ('runs\bench-{0}-{1}' -f (Get-Date -Format 'yyyyMMdd-HHmmss'), [IO.Path]::GetFileNameWithoutExtension($plan))
$null = New-Item -ItemType Directory -Force $out

Add-Type -Namespace RunBench -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool PostMessage(System.IntPtr hWnd, uint msg, System.IntPtr w, System.IntPtr l);
'@
function Get-Game { @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'victory*' }) }
function Close-Game([int]$waitSec = 90) {
    foreach ($p in Get-Game) {
        $p.Refresh()
        if ($p.MainWindowHandle -ne [IntPtr]::Zero) { [void][RunBench.Win]::PostMessage($p.MainWindowHandle, 0x0112, [IntPtr]0xF060, [IntPtr]::Zero) }
    }
    $until = (Get-Date).AddSeconds($waitSec)
    while ((Get-Game).Count -and (Get-Date) -lt $until) { Start-Sleep 1 }
    # The game is never killed (it may be saving); a game that does not close stops the batch instead.
    -not (Get-Game).Count
}
# A line for the keys file the game reads. The game can hold it open for a moment while it reads it, so a
# write that finds it busy is retried instead of ending the batch (seen once in 60 runs, 2026-11-30).
function Add-Key([string]$keys, [string]$line) {
    for ($i = 0; $i -lt 20; $i++) {
        try { [IO.File]::AppendAllText($keys, $line + [Environment]::NewLine, [Text.Encoding]::ASCII); return }
        catch { Start-Sleep -Milliseconds 150 }
    }
    Write-Host "could not write '$line' to $keys" -ForegroundColor Yellow
}
function Start-Game([string]$keys, [string[]]$sets, [string]$exe, [string]$log) {
    $all = @("VICTORY_KEYS_FILE=$keys") + $Set + @($sets | Where-Object { $_ })
    if ($Layer -eq 'play') {
        $argv = @('play', $title) + $Options
        foreach ($s in $all) { $argv += '--set', $s }
        return Start-Process -FilePath $exe -ArgumentList $argv -WorkingDirectory $Game -PassThru
    }
    # run: the switches as this run's environment (the child takes a copy of ours when it starts), and
    # what the layer prints into $log. Ours is put back right after.
    $saved = @{}
    Get-ChildItem Env:VICTORY_* -ErrorAction SilentlyContinue | ForEach-Object { $saved[$_.Name] = $_.Value; Remove-Item "Env:$($_.Name)" }
    try {
        foreach ($kv in @("VICTORY_GAME_DIR=$Game") + $envBase + $all) {
            $k, $v = $kv -split '=', 2
            Set-Item "Env:$($k.Trim())" $v.Trim()
        }
        $line = "/c `"`"$exe`" run `"$title`" --console $Console --execute > `"$log`" 2>&1`""
        Start-Process -FilePath 'cmd.exe' -ArgumentList $line -WorkingDirectory (Split-Path $exe) -WindowStyle Hidden -PassThru
    } finally {
        Get-ChildItem Env:VICTORY_* -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item "Env:$($_.Name)" }
        foreach ($k in $saved.Keys) { Set-Item "Env:$k" $saved[$k] }
    }
}
# In the world: the mod's state file, written since the start, finds the player (or them in a vehicle).
function Test-World([datetime]$since) {
    if (-not (Test-Path $state) -or (Get-Item $state).LastWriteTime -lt $since) { return $false }
    $s = Get-Content $state -ErrorAction SilentlyContinue
    $s -match 'vehicle=1' -or ($s -match 'phase=(\S+)' -and $Matches[1] -notin 'no-player', 'no-offsets')
}
# The menu's file as it was, with these NAME=VALUE lines replaced or added (only for one variant's runs).
function Set-Menu([string[]]$pairs) {
    # An empty file is still a file (an empty byte array is falsy); a BOM would hide the first key.
    $text = if ($null -ne $menuSaved) { [Text.Encoding]::UTF8.GetString($menuSaved).TrimStart([char]0xFEFF) } else { '' }
    foreach ($p in $pairs) {
        $k, $v = $p -split '=', 2
        $line = "$k=$v"
        # '$' in the value would be a substitution in -replace's replacement: doubled, it stays literal.
        if ($text -match "(?m)^$([regex]::Escape($k))=") { $text = $text -replace "(?m)^$([regex]::Escape($k))=[^\r\n]*", $line.Replace('$', '$$') }
        else { if ($text -and -not $text.EndsWith("`n")) { $text += "`r`n" }; $text += "$line`r`n" }
    }
    [IO.File]::WriteAllText($menuFile, $text, (New-Object Text.UTF8Encoding $false))
}
function Restore-Menu {
    if ($null -ne $menuSaved) { [IO.File]::WriteAllBytes($menuFile, $menuSaved) } elseif (Test-Path $menuFile) { Remove-Item $menuFile }
}
function Median($xs) {
    $s = @($xs | Where-Object { $null -ne $_ -and $_ -ne '' } | ForEach-Object { [double]$_ } | Sort-Object)
    if (-not $s.Count) { return $null }
    if ($s.Count % 2) { return $s[[int][math]::Floor($s.Count / 2)] }
    ($s[$s.Count / 2 - 1] + $s[$s.Count / 2]) / 2
}

if ((Get-Game).Count) { throw 'the game is running already: close it first' }
$runs = New-Object System.Collections.Generic.List[object]
$halt = $false
try {
:batch foreach ($rep in 1..$Repeats) {
    foreach ($spec in $Variants) {
        $head, $setText = $spec -split '=', 2
        $name, $exeName = $head -split '@', 2
        $runExe = Resolve-Exe $exeName
        if (-not (Test-Path $runExe)) { Write-Host "no ${runExe}: $name skipped" -ForegroundColor Red; continue }
        $all = @(if ($setText) { $setText -split ';' | Where-Object { $_ } })
        $menuSets = @($all | Where-Object { $_ -match '^VICTORY_MENU_\w+=' })
        $sets = @($all | Where-Object { $_ -notmatch '^VICTORY_MENU_\w+=' })
        if ($Layer -eq 'play') {
            if ($menuSets.Count) { Set-Menu $menuSets } else { Restore-Menu }
        } elseif ($menuSets.Count) {
            Write-Host "-Layer run has no F1 menu: $($menuSets -join ' ') left out" -ForegroundColor Yellow
        }
        $keys = Join-Path $out "keys-$name-$rep.txt"; Set-Content -Path $keys -Value '' -NoNewline
        # run: the layer's output is the run's game log; play: the layer writes its own.
        $runLog = if ($Layer -eq 'run') { Join-Path $out "game-$name-$rep.log" } else { '' }
        Write-Host "`n=== $name (run $rep of $Repeats) $(Get-Date -Format HH:mm:ss) $(Split-Path -Leaf $runExe) $($all -join ' ')" -ForegroundColor Cyan
        $since = Get-Date
        $null = Start-Game $keys $sets $runExe $runLog
        $world = $false; $relaunched = $false; $note = ''
        $until = (Get-Date).AddSeconds($MaxLoadSec)
        Start-Sleep 6
        $tick = 0
        while ((Get-Date) -lt $until) {
            if (Test-World $since) { $world = $true; break }
            # The world is looked for every second, Enter pressed every third.
            if ($tick++ % 3) { Start-Sleep 1; continue }
            if (-not (Get-Game).Count) {
                # The first start of a new build ends and starts itself again after its shader warm-up,
                # without our switches: let it, close that one, and start again (warmed up now).
                Start-Sleep 8
                if ((Get-Game).Count -and -not $relaunched) {
                    Write-Host 'warm-up restart seen: starting again with the switches' -ForegroundColor Yellow
                    Start-Sleep 15
                    if (-not (Close-Game 90)) { $note = 'the warmed-up game did not close: batch stopped, close it by hand'; $halt = $true; break }
                    $since = Get-Date; Set-Content -Path $keys -Value '' -NoNewline
                    $null = Start-Game $keys $sets $runExe $runLog; $relaunched = $true; Start-Sleep 12; continue
                }
                if (-not (Get-Game).Count) { $note = 'the game ended while loading'; break }
            }
            Add-Key $keys 'Enter 0.2'
            Start-Sleep 1
        }
        # After a load the game takes no teleport until the player has moved once, and it ignores keys
        # while the loading picture still shows (the player is found behind it). On foot, a step is
        # asked for every 2.5 s until the mod says `ready` (20 s at most), so the plan's first goto does
        # not spend its tries on it (one walk sent once was lost behind the picture in 7 of 8 runs).
        if ($world) {
            $settle = (Get-Date).AddSeconds(20)
            while ((Get-Date) -lt $settle) {
                $s = Get-Content $state -ErrorAction SilentlyContinue
                if ($s -match 'phase=ready|vehicle=1') { break }
                if ($s -match 'phase=need-move') { Add-Key $keys 'W 1' }
                Start-Sleep -Milliseconds 2500
            }
        }
        $report = $null; $result = ''
        if (-not $world) {
            if (-not $note) { $note = if ((Select-String -Path $modLog -Pattern '^victory-probe-mod: image' -Quiet) -and (Get-Item $modLog).LastWriteTime -ge $since) { 'the world was not reached' } else { 'victory-probe-mod did not start (not installed, or this build does not load mods)' } }
            Write-Host $note -ForegroundColor Red
        } else {
            Write-Host "in the world $(Get-Date -Format HH:mm:ss); running the plan" -ForegroundColor Green
            $planArgs = @('-NoProfile', '-File', (Join-Path $here 'run-plan.ps1'), '-Plan', $plan, '-SkipSeconds', $SkipSeconds)
            if ($runLog) { $planArgs += '-GameLog', $runLog }
            # The plan's errors are its report's, not the bench's: under 'Stop' the first line the child
            # writes to stderr would end the bench and hide the rest of the message. All of it is kept.
            $ErrorActionPreference = 'Continue'
            $lines = @(& powershell @planArgs 2>&1 | ForEach-Object { "$_" })
            $planCode = $LASTEXITCODE
            $ErrorActionPreference = 'Stop'
            $lines | Set-Content (Join-Path $out "plan-$name-$rep.out") -Encoding UTF8
            if ($planCode -and -not ($lines -match 'plan: (done|failed|stopped)')) {
                $err = @($lines | Where-Object { $_ -match 'Exception|error|no se puede|cannot' } | Select-Object -First 3) -join ' '
                $note = ("run-plan.ps1 failed (exit $planCode): $err (all of it in plan-$name-$rep.out)").Trim()
                Write-Host $note -ForegroundColor Red
            }
            $lines | Where-Object { $_ -match '^\s+(plan: (done|failed|stopped)|Test plan not run)' } | ForEach-Object { Write-Host $_ }
            $report = ($lines | Where-Object { $_ -match '^report: (.*)$' } | ForEach-Object { $Matches[1] } | Select-Object -Last 1)
            $result = ($lines | Where-Object { $_ -match 'plan: (done|failed|stopped)' } | Select-Object -Last 1)
        }
        # A plan that ends with `end` closes the game itself; wait for that, else close it.
        $until = (Get-Date).AddSeconds(60)
        while ((Get-Game).Count -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 500 }
        if (-not $halt -and (Get-Game).Count -and -not (Close-Game 90)) { $note = ($note + ' the game did not close in 90 s: batch stopped, close it by hand').Trim(); $halt = $true }
        $runs.Add([pscustomobject]@{ Variant = $name; Run = $rep; Exe = Split-Path -Leaf $runExe; Sets = ($all -join ' '); Report = $report; Result = "$result".Trim(); Note = $note })
        if ($halt) { Write-Host $note -ForegroundColor Red; break batch }
        Start-Sleep 1
    }
}
} finally {
    # The menu's file as the user left it, whatever happened.
    if ($Layer -eq 'play') { Restore-Menu }
}

# Side by side: per stretch, each variant's medians over its runs.
$rows = foreach ($r in $runs | Where-Object { $_.Report }) {
    $csv = [IO.Path]::ChangeExtension($r.Report, 'csv')
    if (Test-Path $csv) { Import-Csv $csv | ForEach-Object { $_ | Add-Member Variant $r.Variant -PassThru | Add-Member Run $r.Run -PassThru } }
}
$names = @($Variants | ForEach-Object { (($_ -split '=', 2)[0] -split '@', 2)[0] })
$stretches = @($rows | ForEach-Object Label | Select-Object -Unique)
$summary = foreach ($label in $stretches) {
    $o = [ordered]@{ Stretch = $label }
    foreach ($n in $names) {
        $in = @($rows | Where-Object { $_.Label -eq $label -and $_.Variant -eq $n })
        $o["$n fps"] = Median ($in | ForEach-Object Fps)
        $o["$n ms"] = Median ($in | ForEach-Object MsFrame)
        $o["$n p95"] = Median ($in | ForEach-Object P95Ms)
        $o["$n CPU"] = Median ($in | ForEach-Object CpuMs)
        $o["$n GPU"] = Median ($in | ForEach-Object GpuMs)
        $o["$n draws"] = Median ($in | ForEach-Object Draws)
    }
    [pscustomobject]$o
}
$summary | Export-Csv (Join-Path $out 'summary.csv') -NoTypeInformation -Encoding UTF8
$md = @("# Bench: $([IO.Path]::GetFileName($plan))", '', "Variants: $($Variants -join ', '); repeats: $Repeats. Medians over each variant's runs.", '')
$cols = @('Stretch') + @(foreach ($n in $names) { "$n fps", "$n ms", "$n p95", "$n GPU" })
$md += '| ' + ($cols -join ' | ') + ' |'
$md += '|' + ('---|' * $cols.Count)
foreach ($s in $summary) { $md += '| ' + (($cols | ForEach-Object { $s.$_ }) -join ' | ') + ' |' }
$md += '', '## Runs', '', '| variant | run | exe | switches | result | note | report |', '|---|---|---|---|---|---|---|'
foreach ($r in $runs) { $md += "| $($r.Variant) | $($r.Run) | $($r.Exe) | $($r.Sets) | $($r.Result) | $($r.Note) | $($r.Report) |" }
$md += '', 'Draws differing much between variants at the same stretch mean a different view (people, traffic, the camera against a wall): read that stretch with care.'
Set-Content (Join-Path $out 'summary.md') $md -Encoding UTF8
$summary | Format-Table -AutoSize | Out-String -Width 300 | Write-Host
Write-Host "summary: $(Join-Path $out 'summary.md')"
if (@($runs | Where-Object { $_.Result -notmatch 'plan: done' }).Count) { exit 1 }
