# Batches: whole nights of unattended measurements

`scripts\run-bench.ps1` compares variants of the game on one plan
([guide.md](guide.md#comparing-builds-or-switches-run-benchps1)). The scripts in
`tandas\` ("batches") put several run-bench calls into one queue that runs
with nobody at the PC, and add what a person would otherwise watch for:

- **screenshots in pairs** while the plan runs in the world, to judge the
  picture and not only the numbers;
- **telemetry** of the card and of the game's process every 2 seconds;
- a copy of every game log;
- **one report** for the whole queue: per variant, the frame rate next to
  what the card did and how the picture looked.

```
tanda-<topic>.ps1                  (a queue: several Invoke-Batch calls)
  └─ . comun.ps1   Start-Log, Test-Ready, Invoke-Batch (settings: config.ps1 + config.local.ps1)
        ├─ fotos.ps1        (hidden, screenshot pairs)         ─► <Out>\fotos\<bench>\<variant>-<run>\*.jpg
        ├─ telemetria.ps1   (hidden, every 2 s)                ─► <Out>\logs\<queue>-<date>-<batch>-tele.csv
        ├─ scripts\run-bench.ps1                               ─► %LOCALAPPDATA%\victory\probe\runs\bench-<time>-<plan>\summary.md
        │     └─ per variant and run: starts the game ─► run-plan.ps1 ─► probe\runs\<time>-<plan>\report.md
        └─ guardar-logs.ps1 (after each batch)                 ─► <Out>\logs-juego\
  ─► analizar-fotos.ps1 [-Bench <bench>]   ─► <Out>\fotos\<bench>\metricas.csv, resumen.md, hoja-<place>.jpg
  ─► analizar-noche.py <queue log> [<profile dir>]  ─► <Out>\informes\<queue log>.md
```

`<Out>` is `%LOCALAPPDATA%\victory\probe\tandas` unless `config.local.ps1`
says otherwise. It holds screenshots and logs of the game: keep it outside
any repository.

## Settings

`tandas\config.ps1` has the defaults; copy what differs on your PC into
`tandas\config.local.ps1` (start from `config.local.example.ps1`; git
leaves the local file out):

| Setting | What it is |
|---|---|
| `$Game` | the folder with the title |
| `$Layer` | `play` (VIctory's `victory play`, exes in the game folder) or `run` (foxhound's `victory run`, switches as environment variables) |
| `$Exe` | the default layer exe: a name in the game folder, or a full path |
| `$EnvFile` | `run`: the switches every run starts from (`examples\foxhound.env`) |
| `$Console` | `run`: `series-s` or `series-x` |
| `$Out` | where batches write |
| `$Plans` | the plans' folder (`plans\` here) |
| `$Common` | switches every variant of every batch gets |
| `$TestCache` | a shader cache of their own for test builds (`''`: the layer's own) |

## A queue

Copy `tandas\tanda-ejemplo.ps1` to `tanda-<topic>.ps1`. A batch is one
call:

```powershell
Invoke-Batch <name> <plan> <variants> <runs> [<exe>] [<switches for all>] [<max load s = 300>] [<min variants = 2>]
```

- A variant is `name[@exe][=VAR=VALUE;VAR2=VALUE2]`. Variants whose exe does
  not exist are left out, and the log says so, so a queue still runs when
  one build failed.
- Three runs a variant, taken in turns (A B A B): a drift over the night
  does not land on one of them.
- `play`: entries of the F1 menu (`VICTORY_MENU_CONSOLE`, `_DLSS`,
  `_FRAMEGEN`...) go **inside each variant**: `victory play` takes its saved
  menu over `--set`, and run-bench writes them into the menu's file for that
  variant only.
- A new build or translator compiles its shaders on its first start: give
  that first batch 900 s of load (`maxLoad`), or warm it up with a short
  plan first.
- A variant that sets `VICTORY_SKIP_BINK` is refused, and so is a queue
  while the mod's `menu.cfg` has `skip_intro = 1`: skipping movies froze the
  game when one came up in play.

## Running it

1. Nobody at the PC: no browser, OBS or build running (`Test-Ready` warns).
2. The mod in `%LOCALAPPDATA%\victory\mods`, the game closed.
3. Dry first; the log then only has the run-bench commands:

   ```powershell
   $env:TANDAS_DRY = '1'; powershell -NoProfile -ExecutionPolicy Bypass -File tandas\tanda-ejemplo.ps1; Remove-Item Env:TANDAS_DRY
   ```

4. For real: `powershell -NoProfile -ExecutionPolicy Bypass -File tandas\tanda-ejemplo.ps1`.
5. Read it:

   ```powershell
   powershell -File tandas\analizar-fotos.ps1 -Bench bench-20261201-113355-plan-vram
   python tandas\analizar-noche.py "$env:LOCALAPPDATA\victory\probe\tandas\logs\ejemplo-20261201-2300.log"
   ```

   then the report in `<Out>\informes`, the contact sheets
   `<Out>\fotos\<bench>\hoja-*.jpg` and the logs.

The game is always closed with `WM_SYSCOMMAND`/`SC_CLOSE`, as its close
button does, and never killed: one that does not close in 90 s stops the
batch. A batch that ends on an error and leaves the game open has it closed
the same way, so the next batch can start.

## Controls

| Control | Where | Effect |
|---|---|---|
| `TANDAS_DRY=1` | environment | batches only write the run-bench command they would run |
| `TANDAS_FOTOS=0` | environment | no screenshots |
| `TANDAS_TELEMETRIA=0` | environment | no telemetry |
| file `<Out>\STOP` | create it by hand | the running batch finishes, the next ones do not start; a new queue deletes it |
| `stop` in `probe\mod.txt` | append it | the running plan ends (and closes the game) |
| `TANDAS_OUT`, `TANDAS_GAME` | environment, for `analizar-noche.py` | `<Out>`, and the game folder (CPU profiles only) |

## What each script measures

| Script | What it writes |
|---|---|
| `fotos.ps1` | a screenshot, another `-Gap` s later, every `-Every` s (PrintWindow, below-normal priority, JPEG 1280 wide), only while a plan runs in the world; named after the bench and the variant from run-bench's keys file |
| `telemetria.ps1` | nvidia-smi (card memory, loads, clocks, power, temperature, throttle reasons, PCIe rx/tx) and, for the game's process, Windows' GPU counters (dedicated and **shared** memory: what did not fit on the card), engine loads, CPU, private memory, threads. NVIDIA cards only for the card's columns |
| `guardar-logs.ps1` | copies `victory play`'s logs (it keeps only ten), `crashes.log` and the mod's `mod-log.txt` when they changed |
| `analizar-fotos.ps1` | per screenshot, in the plan stretch it belongs to: `dark` (% of near-black pixels: black textures, holes) and `diff` (change within a 1-s pair: flicker, jumping shadows); medians per variant and place; contact sheets |
| `analizar-noche.py` | per batch and variant: fps, p95, CPU and card ms, dropped draws, the texture queue's "no room" share, warnings, lost-card lines, telemetry in the same stretches, the photos' dark/diff; with a diagnostics build, the card's time by command (`VICTORY_GPU_TIMES`) and CPU profiles (`VICTORY_PROFILE`) |

Some report columns need lines a layer may not log (the card meter, the
texture queue's room): they stay empty then.

## Plans

`plans\` has the plans these batches were made with (all with `retries 5`,
`on-fail close`, `freeze on`):

| Plan | Hour | Stretches | For |
|---|---|---|---|
| `plan-corto.txt` | 13 h | `casa` 30 s | warm-up, quick checks |
| `plan-noche.txt` | 7 → 17 → 22 h | start 5 s, `casa` 15 s, `base_militar` 15 s | CPU |
| `plan-vram.txt` | 17 h | `casa`, `avenida`, `base_militar`, `casa_vuelta` 20 s each, a screenshot at each end | memory: how the card fills, textures going grey or black |
| `plan-reflejos.txt` | 20 h | `dentro_casa`, `estacion_servicio`, `avenida`, `casa`: 12 s still, a nudge, 6 s moving | reflections, ray tracing, frame generation |
| `plan-perfil.txt` | 20 h | `avenida`, `casa`, `estacion_servicio` 70 s each | CPU profiles, card time by command |

They name places from `examples\spots.cfg`. Copy that file to
`%LOCALAPPDATA%\victory\probe\spots.cfg`, or save places of your own from
the F4 menu and change the plans.
