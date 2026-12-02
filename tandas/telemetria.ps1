# What the card and the game's process do during a batch, beside the game's own log (comun.ps1 starts it with the
# screenshots; TANDAS_TELEMETRIA=0 leaves it out). No admin needed. One line every ~2 s to <prefix>-tele.csv:
#   card (nvidia-smi): memory used / total MB, GPU load %, memory-controller load %, clocks, power W, temperature,
#     throttle reasons (bit mask: 0x1 idle, 0x4 power cap, 0x20/0x40 thermal...), P-state; PCIe rx/tx MB/s
#     (traffic between the PC's memory and the card: high when textures or buffers live in shared memory).
#   the running game's process (Windows GPU counters): the card's own memory it holds (dedicated) and the PC memory
#     it has the card use (shared: what did not fit in 8 GB), the 3D / copy / compute engines' load, its CPU
#     (% of the whole PC), private memory and threads. Empty when no game runs.
# Stops when <prefix>.stop appears (or when killed). nvidia-smi is called once a line (its own -f file loses the
# lines it buffered when it is stopped).
param([Parameter(Mandatory)][string]$Out, [int]$Every = 2,
    # Where guardar-logs.ps1 keeps copies of the game's logs.
    [string]$Archive = (Join-Path $env:LOCALAPPDATA 'victory\probe\tandas\logs-juego'))
$ErrorActionPreference = 'SilentlyContinue'
# Dots in the numbers whatever the PC's language (a Spanish Windows writes 12,5 and breaks the CSV).
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture
$stop = "$Out.stop"
Remove-Item $stop -Force
$smi = 'C:\WINDOWS\system32\nvidia-smi.exe'
$q = 'memory.used,memory.total,utilization.gpu,utilization.memory,clocks.gr,clocks.mem,power.draw,temperature.gpu,clocks_event_reasons.active,pstate'
$csv = "$Out-tele.csv"
# A restarted collector appends to the same file (the header once). $procText, not $game: PowerShell names ignore case, and $game was $Game.
if (-not (Test-Path $csv)) { Set-Content -Path $csv -Encoding ASCII -Value ('time,card_used_mb,card_total_mb,gpu_pct,memctl_pct,clk_gr,clk_mem,power_w,temp_c,throttle,pstate,rx_mbs,tx_mbs,' +
    'pid,exe,ded_mb,shared_mb,eng_3d,eng_copy,eng_compute,eng_other,cpu_pct,private_mb,threads') }
$cores = [Environment]::ProcessorCount
$last = @{}
# The game keeps only its ten newest logs (apps/victory/src/play.rs `log_file`): a batch of 18 runs lost most of
# them (2026-12-01). Every 30 s the logs written since the last look are copied to -Archive.
$copiedAt = [datetime]::MinValue
function Save-GameLogs { & (Join-Path $PSScriptRoot 'guardar-logs.ps1') -Archive $Archive }
while (-not (Test-Path $stop)) {
    $t0 = Get-Date
    if (($t0 - $copiedAt).TotalSeconds -ge 30) { Save-GameLogs; $copiedAt = $t0 }
    $card = ((& $smi "--query-gpu=$q" --format=csv,noheader,nounits | Select-Object -First 1) -split ',\s*') -join ','
    if (-not $card) { $card = ',,,,,,,,,' }
    $pci = ',,'
    $d = & $smi dmon -s t -c 1 | Where-Object { $_ -notmatch '^#' } | Select-Object -First 1
    if ($d -match '^\s*\d+\s+(\d+)\s+(\d+)') { $pci = "$($Matches[1]),$($Matches[2])" }
    $procText = ',,,,,,,,,,'
    # The game: the victory*.exe from the game folder with the most memory (a new build's first start runs a
    # preload child beside it).
    $g = @(Get-Process | Where-Object { $_.ProcessName -like 'victory*' } | Sort-Object WorkingSet64 -Descending | Select-Object -First 1)
    if ($g.Count) {
        $p = $g[0]
        $id = $p.Id
        $paths = @("\GPU Process Memory(pid_${id}_*)\Dedicated Usage", "\GPU Process Memory(pid_${id}_*)\Shared Usage", "\GPU Engine(pid_${id}_*)\Utilization Percentage")
        $c = Get-Counter -Counter $paths -SampleInterval 1 -MaxSamples 1
        $ded = 0.0; $sh = 0.0; $e3d = 0.0; $ecp = 0.0; $ecm = 0.0; $eot = 0.0
        foreach ($s in $c.CounterSamples) {
            $path = $s.Path
            if ($path -like '*dedicated usage') { $ded += $s.CookedValue / 1MB }
            elseif ($path -like '*shared usage') { $sh += $s.CookedValue / 1MB }
            elseif ($path -like '*engtype_3d)*') { $e3d += $s.CookedValue }
            elseif ($path -like '*engtype_copy)*') { $ecp += $s.CookedValue }
            elseif ($path -like '*engtype_compute*') { $ecm += $s.CookedValue }
            else { $eot += $s.CookedValue }
        }
        $now = Get-Date
        $p.Refresh()
        $cpu = ''
        if ($last.ContainsKey($id)) {
            $dt = ($now - $last[$id].t).TotalSeconds
            if ($dt -gt 0) { $cpu = '{0:F1}' -f (100 * ($p.TotalProcessorTime - $last[$id].cpu).TotalSeconds / $dt / $cores) }
        }
        $last[$id] = @{ t = $now; cpu = $p.TotalProcessorTime }
        $procText = '{0},{1},{2:F0},{3:F0},{4:F1},{5:F1},{6:F1},{7:F1},{8},{9:F0},{10}' -f $id, $p.ProcessName, $ded, $sh, $e3d, $ecp, $ecm, $eot, $cpu, ($p.PrivateMemorySize64 / 1MB), $p.Threads.Count
    }
    Add-Content -Path $csv -Encoding ASCII -Value ('{0},{1},{2},{3}' -f $t0.ToString('yyyy-MM-ddTHH:mm:ss.fff'), $card, $pci, $procText)
    $left = $Every - ((Get-Date) - $t0).TotalSeconds
    if ($left -gt 0) { Start-Sleep -Milliseconds ([int]($left * 1000)) }
}
Save-GameLogs
Remove-Item $stop -Force

