# victory-probe-mod

A trainer and an unattended test bench for VIctory-family layers (VIctory,
and forks such as foxhound) running the Xbox Series build of the title.

- **The trainer** is a mod DLL the layer loads from
  `%LOCALAPPDATA%\victory\mods`: an **F4 menu** over the game (teleport to
  saved places with their camera, set and freeze the world clock, god mode,
  no fall damage; money, unlimited stamina and ammunition, weapons and
  vehicles from the title's own lists once a build's offsets have them),
  and the same actions as commands for scripts.
- **Test plans**: a text file of steps (clock, teleports, measured waits,
  screenshots) the DLL runs on its own, and `scripts\run-plan.ps1`, which
  turns a run into a report of frame times per stretch.
- **Benches**: `scripts\run-bench.ps1` starts the game once per variant (other
  exes, other switches), gets into the world, runs the plan, closes the game
  cleanly, and puts the variants side by side.
- **Batches** (`tandas\`): whole nights of benches with screenshots in pairs,
  telemetry of the card and one report for everything.

It started inside VIctory as `tools/victory-probe-mod`; this repository is
that tool on its own, plus the batch scripts it was used with. The DLL does
not link to any layer: it builds without one, and works with any layer that
loads the mods folder and names the title's image `victory-image-<hash>`.

## Quick start

With Rust 1.88 or later:

```bat
cargo build --release
copy target\release\victory_probe_mod.dll %LOCALAPPDATA%\victory\mods\
```

Copy it with the game closed. Start the game as usual; in the world, the
first time the player moves, *Trainer ready: press F4 to open the menu*
shows for 8 seconds. Press **F4**.

To run a test plan in the running game (started with the switch
`VICTORY_KEYS_FILE=<an empty file>`, so the plan can move the player):

```bat
powershell -File scripts\run-plan.ps1 -Plan plans\bench-example.txt
```

With foxhound, whose log is its console output, save that output to a file
(`VICTORY_LOG=info`) and add `-GameLog <that file>`.

To compare variants with nobody at the PC:

```bat
rem VIctory (victory play), exes in the game folder
powershell -File scripts\run-bench.ps1 -Game D:\game -Plan plans\plan-vram.txt -Variants base,fix@victory-fix.exe -Repeats 3

rem foxhound (victory run): switches as environment variables
powershell -File scripts\run-bench.ps1 -Layer run -Game D:\game -Exe D:\foxhound\target\release\victory.exe -EnvFile examples\foxhound.env -Plan plans\plan-corto.txt -Variants "back=VICTORY_WC_NO_BACK=0,noback=VICTORY_WC_NO_BACK=1"
```

## What is where

| Path | What it is |
|---|---|
| `src\` | the DLL: `lib.rs` (commands, debug registers, the worker thread), `game.rs` (per-build offsets, finding the player, phases, places), `plan.rs` (test plans), `overlay.rs` (the F4 menu), `features.rs` (money, kept values, the title's lists), `scan.rs` (memory search), `shot.rs` (screenshots), `text.rs` (English, Spanish, Portuguese) |
| `scripts\run-plan.ps1` | runs a plan in the running game and writes `report.md` / `report.csv` |
| `scripts\run-bench.ps1` | runs a plan on several variants, starting and closing the game for each |
| `tandas\` | batch queues: `comun.ps1` and its settings, screenshots, telemetry, log copies, the photo and night reports, an example queue |
| `plans\` | the example plan and the plans the batches used |
| `examples\` | `spots.cfg` (the places those plans name), `menu.cfg`, `foxhound.env` (foxhound's launcher switches) |
| `docs\guide.md` | the full guide: the menu, every command, the plan steps, the file contract, rules for agents, other builds, how it works |
| `docs\batches.md` | the batch scripts |

## Files at run time

Everything a run makes stays in `%LOCALAPPDATA%\victory\probe\`, outside
this repository: `mod.txt` (commands in), `mod-log.txt` (what the DLL did),
`state.txt` (the state, every second), `spots.cfg`, `menu.cfg`, `mod.cfg`
(other builds), `plans\`, `runs\` (each run's screenshots and report).
Batches write to `%LOCALAPPDATA%\victory\probe\tandas\`.

## What is never stored

Nothing of the title: no code, data, screenshots, logs or saves go into this
repository. The DLL holds only per-build offsets under names of its own,
keyed by the first 16 hex digits of the build's BLAKE3; the Xbox Series
master build (`b99f876b74d4a77f…`) works out of the box, and other builds
take a section in `mod.cfg` (guide: *Another build*). Nothing is found by
byte patterns and no title code is changed: the trainer works through the
four debug registers and the title's own routines.

## Checks

```bat
cargo test --release
cargo clippy --release --all-targets -- -D warnings
```

The tests need no game, no GPU and no files.

## Rules the scripts keep

- The game is closed with `WM_SYSCOMMAND`/`SC_CLOSE`, as its close button
  does, and never killed: it may be saving.
- Movies are never skipped in measurements (`VICTORY_SKIP_BINK`,
  `skip_intro = 1` are refused): skipping froze the game when one came up.
- Runs compared with each other use the same plan, so places, the clock and
  the camera are the same every time.

## License

GPL-3.0-or-later, as VIctory, where it started. See `LICENSE`.

By RomanFama592.
