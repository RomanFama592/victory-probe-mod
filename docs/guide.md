# victory-probe-mod: a trainer for unattended test runs

victory-probe-mod is a mod DLL: a VIctory-family layer (VIctory, its forks
such as foxhound) loads it into the title's process from
`%LOCALAPPDATA%\victory\mods`. It gives test runs what a person
at the keyboard would otherwise do by hand:

- **teleport** the player to saved places, so one run can measure several
  scenes; each place also keeps where the camera looked, and the camera is
  turned back there, so every run sees the same view;
- **set and freeze the world clock**: the time of day changes how much an
  8 GB card holds and draws (the same place ran at about 16 fps at night and
  6 fps at noon on an RTX 4060 Ti), so runs compared with each other must
  hold it;
- a **state file** a script waits on, so it never sends an action that
  cannot work;
- **test plans**: a file of steps (clock, teleports, measured waits,
  screenshots) the DLL runs on its own, and a script that turns the run into
  a report of frame times per stretch.

There is an **F4 menu** over the game for people, and every action is also
a **command** for scripts. No title code is changed and nothing of the title
is stored in the repository (see [Where the offsets come from](#where-the-offsets-come-from)).

Contents:

- For people: [What you need](#what-you-need), [Build and install](#build-and-install),
  [The menu](#the-menu), [When an action runs](#when-an-action-runs).
- For scripts: [Commands for scripts](#commands-for-scripts),
  [Test plans](#test-plans), [Running a plan](#running-a-plan-and-getting-a-report),
  [Comparing builds or switches](#comparing-builds-or-switches-run-benchps1),
  [Files](#files).
- For developers and AI agents: [the contract](#the-contract) (every input
  and output, line by line), [a run from start to end](#a-run-from-start-to-end),
  [rules for agents](#rules-for-agents), [the code](#the-code),
  [when something does not work](#when-something-does-not-work).
- Other builds and internals: [Another build](#another-build),
  [Where the offsets come from](#where-the-offsets-come-from),
  [How it works](#how-it-works), [Not there yet](#not-there-yet).

## What you need

- A layer build that loads the mods folder. VIctory's `victory play` and
  `victory run` both load it; so does foxhound's `victory run`. Look for
  this line near the top of the layer's log or output:
  `mod victory_probe_mod (victory\mods): loaded` (VIctory) or
  `Mod ...\victory_probe_mod.dll loaded.` (foxhound).
- The game in a window or borderless window. The menu is a window of its
  own over the game's.
- For the trainer, the offsets of your build of the title. The
  **Xbox Series master** build (the one in `victory-game`'s `KNOWN_BUILDS`,
  BLAKE3 `b99f876b74d4a77f…`) works out of the box. Other builds need a
  section in `mod.cfg` (see [Another build](#another-build)). Without one,
  the menu opens and says what is missing, and nothing else runs.

## Build and install

From this repository's root, with Rust installed (see the README):

```bat
cargo build --release
copy target\release\victory_probe_mod.dll %LOCALAPPDATA%\victory\mods\
```

Copy it while the game is closed: the file is in use while the game runs.
The DLL does not link to the layer: it needs no layer source to build, and
building it changes nothing in a layer's repository.

Start the game as usual. In the world, after the player first moves, a
message shows for 8 seconds: *Trainer ready: press F4 to open the menu*.

## The menu

| Key | What it does |
|---|---|
| F4 | opens or closes the menu (another key if F4 is taken, see below) |
| ↑ ↓ | choose |
| Enter | use the chosen item |
| ← → | change the hour, the menu position, the language |
| Del | on a place: press twice to delete it |
| Esc | back from Settings, or close |

Items:

- **Go to «place»**, one per saved place. It is greyed out while a teleport
  cannot work, and the second line says why.
- **Save the current place…** asks for a name: letters, digits, `-` and `_`.
  It keeps where the player stands and where the camera looks. Saving
  under an existing name moves that place. After a teleport to a place with
  a camera, the camera is turned back to it (with the right stick, within
  4 degrees; a few seconds).
- **Time** (← → one hour) and **Freeze the time**.
- **Settings…**:
  - **Menu position**: the four corners or the middle of an edge of the
    game window.
  - **Language**: Auto, English, Español or Português.
  - Both apply at once and are kept. The page also names who made the
    tool.

While the menu is shown, it takes only the keys it uses. These are the
arrows, Enter, Esc, Del and F4, plus letters, digits and Backspace while a
name is typed. The game never sees those keys. Every other key, the mouse
and the layer's scripted keys (`VICTORY_KEYS_FILE`) still reach the game.
Alt combinations are never taken, so Alt+F4 and Alt+Enter keep working.

Why the key handling works this way:

- The layer reads the keyboard whenever any window of the process is in
  front, and the menu is one of them. So the menu cannot just take the
  focus; it takes its keys through a low-level keyboard hook instead.
- The menu never takes the focus from the game, so an action runs with the
  game's focus as it was.

**The menu key** is F4, which the layer does not use (it reads F1 to F3 and
F7 to F9). If another program holds F4 as a global hotkey, the menu takes
the nearest free key: F5, F6, F11 or F12. To ask for another key, put
`menu_key = F6` at the top of `mod.cfg`. The message over the game and the
menu's title name the key in use.

**The language**: Auto follows the game. The layer gives the title the
Windows user's locale (`GetUserDefaultLocaleName`), and the menu reads the
same locale:

- `es-*` gives Spanish;
- `pt-*` gives Portuguese;
- anything else gives English.

A language chosen in the game's own settings is not seen; choose it in
Settings instead. The log is always in English.

## When an action runs

An action that cannot work does not run at all. The menu and the log say
what is missing, and `state.txt` shows the phase:

| Phase (`state.txt`) | Menu says | What to do |
|---|---|---|
| `no-offsets` | no offsets for this build | add a `mod.cfg` section ([Another build](#another-build)) |
| (any) | the player is in a vehicle | get out (a test plan does it by itself) |
| `no-player` | the player is not found | wait: loading, a game menu, the phone, the death screen |
| `settling` | the player is spawning | wait until they stand still |
| `need-move` | move the player once | walk a step: the game ignores a teleport until the player has moved after a load or a respawn |
| `ready` | Ready to teleport | |

A teleport also needs the game window in front: without the focus, the
game pauses its input and simulation. After the call, the trainer checks
that the player arrived within 2 seconds:

- if they did, the result is *Teleport to «place»: done*;
- if they did not, the result says the game did not take it, and the phase
  goes back to `need-move`.

How each condition is told:

- The player: the object behind one of a few globals has the player's
  table of virtual functions, and its entity has a handle of the player's
  type. A wrong entity handed to the title's routine ends the title, so
  this is checked every time.
- A respawn: an execute breakpoint counts the calls of a routine the title
  runs at each respawn. The title also runs it around its pause menu and
  phone, so leaving those asks for one more step too.
- Moved: the player stood still at a spot for 1.5 seconds, then went more
  than 0.75 m from it. After a respawn, the game also ignores the first
  keyboard input.
- In a vehicle: the player object's entity field then holds the vehicle's
  entity, of another type, instead of the player's own. On a load that
  starts in a vehicle, the globals point at something else, and the player
  object is found in the memory near it. Some words of the object that
  looked like an "in a vehicle" flag stayed set next to the car on foot, so
  they are not used: pressing the get-out button on a wrong guess would get
  the player into a car instead.

## Commands for scripts

Append lines to `%LOCALAPPDATA%\victory\probe\mod.txt`. The menu runs the
same commands.

| Command | What it does |
|---|---|
| `goto <place>` / `goto <x> <y> <z>` | teleports, with the checks above (world metres) |
| `save <name>` / `forget <name>` | saves the player's place and camera under a name / deletes it |
| `view` / `view <yaw> <pitch>` | writes where the camera looks to the log / turns it there (degrees) |
| `hour <h>[:<mm>]` | sets the world clock |
| `freeze on` / `freeze off` | holds the clock where it is / lets it run |
| `god on` / `god off` | god mode: no damage to the player, a fall that kills included ([God mode](#god-mode)) / off |
| `nofall on` / `nofall off` | no damage from falls only; any other damage still hurts ([God mode](#god-mode)) / off |
| `health` | writes the player's health to the log, segment by segment |
| `stamina on` / `stamina off` | stamina never runs down (god mode does this too); needs `stamina` ([Data features](#data-features)) |
| `ammo on` / `ammo off` | the weapon in hand never runs out; needs `ammo` |
| `knockdown on` / `knockdown off` | nothing knocks the player down (god mode does this too); needs `knock_flag` and `knock_value` |
| `money` / `money add <n>` | writes the player's money to the log / adds n (never past `money_max`, never below 0); needs `money` |
| `weapons` / `vehicles` | writes the title's own list to the log, each entry's id and name; needs `weapon_table` / `vehicle_table` |
| `weapon give <name or id>` / `weapon equip <name or id>` | gives a weapon of the list and puts it in hand / puts one the player has in hand; needs `weapon_give` / `weapon_equip` |
| `spawn <name or id>` | makes a vehicle of the list 5 m in front of the camera, with the player on foot; needs `vehicle_create` |
| `status` | writes the state and what blocks a teleport to the log |
| `reload` | reads `mod.cfg` and `spots.cfg` again |
| `plan <file>` | checks a test plan and runs it ([Test plans](#test-plans)) |
| `stop` | stops the running test plan |

Results go to `mod-log.txt` in English, one line each, and over the game in
the menu's language.

`state.txt` is rewritten every second as one line:

```
build=b99f876b74d4a77f phase=ready focus=1 pos=-2354.16 -5523.75 7.02 clock=14:45 held=0 respawns=2 vehicle=0 plan=idle god=0 nofall=0 stamina=0 ammo=0 knock=0 cutscene=-
```

- `focus=1`: the game window is in front.
- `held=1`: the clock is frozen.
- `respawns`: calls of the respawn routine so far.
- `vehicle`: `1` in a vehicle, `0` on foot, `-` unknown.
- `plan`: `idle`, `running:<step>/<steps>`, `done`, `failed` or `stopped`.
- `god`, `nofall`, `stamina`, `ammo`, `knock`: `1` while each is on
  (`stamina` and `knock` also with god mode, when the build has their keys).
- `cutscene`: `1` while a cutscene plays, `0` when not, `-` when the
  build has no `cutscene` key. While it is `1`, teleports, money, weapons
  and vehicles wait; god mode and the kept values go on.

`hour` takes `13`, `13:30`, `1pm`, `1:30 pm` or `12am` (midnight).

### A script

This example waits until a teleport can work, goes to a saved place, holds
the clock at noon, waits for the scene to stream in, and takes a
screenshot:

```powershell
$probe = "$env:LOCALAPPDATA\victory\probe"
$keys = 'C:\tests\keys.txt'     # the game started with --set VICTORY_KEYS_FILE=C:\tests\keys.txt
function Send([string]$line) { Add-Content "$probe\mod.txt" $line }
function Wait-Phase([string]$phase, [int]$seconds = 120) {
    $until = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $until) {
        if ((Get-Content "$probe\state.txt" -ErrorAction SilentlyContinue) -match "phase=$phase\b") { return $true }
        Start-Sleep -Milliseconds 500
    }
    $false
}

# After a load the game wants one step first. The layer presses the keys
# appended to the VICTORY_KEYS_FILE file: walk forward for a second (after a
# respawn the game ignores the first input, so ask twice if need be).
if (-not (Wait-Phase 'ready' 5)) { Add-Content $keys 'W 1' -Encoding ascii }
if (-not (Wait-Phase 'ready' 5)) { Add-Content $keys 'W 1' -Encoding ascii }
if (-not (Wait-Phase 'ready')) { throw 'the trainer never got ready: see mod-log.txt' }

Send 'hour 12:00'
Send 'freeze on'
Send 'goto casa'
Start-Sleep 2
$result = Get-Content "$probe\mod-log.txt" -Tail 1 -Encoding utf8
if ($result -notmatch ': done$') { throw $result }
Start-Sleep 20      # let the scene stream in before measuring
# ... take a screenshot, read the layer's fps lines, go to the next place
```

The keys file takes lines of `<key> [<hold seconds> [<then wait seconds>]]`
(`W`/`A`/`S`/`D`: the left stick, `I`/`J`/`K`/`L`: the camera, `Enter`: A). A
place's height is where the player stood when it was saved, so save places
standing on the ground: a place in the air means a fall.

## Test plans

A test plan is a text file of steps. The DLL runs it on its own, so the same
measurement can be repeated on another build, another day, or another PC.
This is the example in `plans/bench-example.txt`:

```
start
retries 5
on-fail close
action-shots on 5
freeze on
hour 12am
goto casa
hour 8pm
wait 60
goto porche
hour 7am
wait 60
goto salida_casa
hour 11pm
wait 60
goto avenida
hour 1am
wait 60
hour 1pm
wait 60
end
```

| Step | What it does |
|---|---|
| `start` | optional, the first line: marks the start |
| `freeze on` / `freeze off` | holds the clock / lets it run |
| `hour <time>` | sets the clock (`13`, `13:30`, `1pm`, `12am`) |
| `goto <place>` / `goto <x> <y> <z>` | teleports (see below) |
| `wait <seconds> [label]` | a measured stretch, ended by a screenshot; the label defaults to the place and the hour |
| `shot <name>` | a screenshot |
| `nudge` | moves the player forward for a second |
| `retries <n>` | how many times each teleport is tried (1 to 50; 5 if not said) |
| `on-fail close` / `on-fail keep` | when the plan gives up: close the game (the default) / leave it running |
| `action-shots on [seconds]` / `action-shots off` | a screenshot just before each action and this many seconds after it (5 if not said) / none (the default) |
| `camera hold` / `camera free` | waits turn the camera back to the place's view every 12 s, so screenshots compare (the default) / waits leave the camera alone, for a session someone plays |
| `god on` / `god off` | god mode, as the command (a session someone plays starts with it) |
| `end` | optional, the last line: the plan is done and the game is closed (cleanly, as its close button does) |

`#` starts a comment.

**Checked before the first step.** The plan does not start at all if:

- a line is not a known step (the log names the line);
- a place it goes to is not saved;
- the offsets for the build are missing;
- it uses the clock and the clock's offsets are missing.

**Each teleport, only when it can work:**

1. If the player is in a vehicle (known for sure, see
   [When an action runs](#when-an-action-runs)), the plan presses the pad's
   Y to get out and waits until they are on foot.
2. It waits until the player stands still. After a load, a respawn or
   getting out, a step taken before that is lost.
3. It moves the player forward for a second, up to four times, until the
   trainer says a teleport can work.
4. It teleports and checks the player arrived.
5. If the place has a camera, it turns the camera there. A camera that does
   not get within 4 degrees is told, but the plan goes on: the stretch's
   numbers still hold.

A try that fails at any point is tried again from the start, up to
`retries` times (5 if not said; the log names each try and why the last
one failed). Then the plan stops there and says why. It never forces a
teleport. With `on-fail close` (the default), it then closes the game as
its close button does, so an unattended run does not leave the game
waiting; a script sees `plan=failed` and the game's end.

**Unattended.** If another window takes the front during a plan (the game
pauses without the focus), the plan brings the game's window back before
the next teleport and says so in the log. While the player stands still
during a `wait`, the game would soon swap to cinematic idle shots, far away
and from another side, which spoil the screenshot and change what is drawn.
So every 12 seconds of a stretch the plan touches the right stick (turning
the camera back to the place's if it moved), and it turns the camera back
once more before the screenshot.

**When the plan ends**, done, failed or stopped, the clock is left as it was
before it started. While a plan runs, the menu's actions and mod.txt's
`goto`, `hour` and `freeze` wait (they say a test plan is running); `stop`
ends the plan.

**Moving the player.** The plan uses the layer's keys file: start the game
with `--set VICTORY_KEYS_FILE=<a file>`; `--set` puts it in the process's
environment, where the DLL reads it. In that file a letter is the stand-in
pad's control of that name: `W` is the left stick up and `Y` the Y button.
Without the keys file, the plan presses real keys, and the game window must
then be in front.

**The example's places** (`casa`, `porche`, `salida_casa` and `avenida`) come
with the Xbox Series master build. They are written to `spots.cfg` the first
time the DLL runs without one; after that they are yours to change. To use
your own places, save them in the menu and name them in a plan.

### Running a plan and getting a report

With the game running and in the world:

```bat
powershell -File scripts\run-plan.ps1 -Plan plans\bench-example.txt
```

The script does four things:

1. sends `plan <file>` to the DLL;
2. prints its progress;
3. when the plan ends, takes from the layer's log the lines written during
   each `wait`, less its first 10 seconds (`-SkipSeconds`), while the scene
   streams in. The log is `-GameLog <file>`, else the newest `*.log` in
   `-LogDir` (`%LOCALAPPDATA%\victory\logs`, where `victory play` writes
   them). foxhound prints its log instead: save that output to a file (with
   `VICTORY_LOG=info`) and give it as `-GameLog`;
4. writes `report.md` and `report.csv` into the run's folder (below).

Each stretch of the report has its median values and its screenshot:

| Column | What it is |
|---|---|
| fps | frames a second |
| ms/frame | time a frame takes |
| p95 ms | 95th percentile frame time (stutter) |
| CPU ms | preparing a frame on the layer's submitting thread |
| GPU ms | the card meter: the card's time in lists, per frame (empty with a layer that does not log it, such as foxhound) |
| draws | draws a frame |
| dropped | draws left out (shaders not translated yet) |
| camera | where the camera looked at the end (yaw/pitch) |

It exits with 1 if the plan did not finish.

A run of the example on an RTX 4060 Ti 8 GB with a Ryzen 9 5900X took about
6.5 minutes. It started with the player in a car: the plan got them out,
made the four teleports, turned the camera to each place's within 4
degrees, and measured the five stretches. Another run had a window put in
front of the game halfway: the plan brought the game back and went on.

**Everything of a run is in one folder**,
`%LOCALAPPDATA%\victory\probe\runs\<time>-<plan>\` (the log names it as
`plan: folder`), outside the repository. The files are named by step
number, so they sort in the plan's order:

| File | What it is |
|---|---|
| `08-wait-casa-2000.bmp` | the end of a measured stretch (step 8, `casa` at 20:00) |
| `06-pre-goto-casa.bmp`, `06-post-goto-casa.bmp` | just before and 5 s after an action, with `action-shots on` |
| `12-<name>.bmp` | a `shot <name>` step |
| `report.md`, `report.csv` | `run-plan.ps1`'s report |

Screenshots are 24-bit BMP files of the game window. They are taken from
the screen, so keep the game window visible; the menu and messages are
hidden for the moment of the copy.

### Comparing builds or switches: run-bench.ps1

`run-bench.ps1` runs one plan on several variants of the game, one after
another, with nobody at the PC, and puts the reports side by side. For each
variant and repeat it:

1. starts the game (`victory play <title>`) with a keys file
   (`VICTORY_KEYS_FILE`);
2. presses Enter (the pad's A, Continue) every 3 seconds until `state.txt`
   shows the player in the world, and walks them a step if they are on foot
   (the game takes no teleport after a load until the player has moved), so
   the plan's first `goto` needs no extra tries;
3. runs the plan with `run-plan.ps1`;
4. waits for the plan's `end` to close the game, and otherwise closes it
   itself, as the window's close button does (`WM_SYSCOMMAND`/`SC_CLOSE`).
   The game is never killed: one that does not close in 90 seconds stops
   the batch, and the summary says so.

```bat
powershell -File scripts\run-bench.ps1 -Game D:\game -Plan plans\bench-example.txt -Variants base@victory-base.exe,fix@victory-fix.exe -Repeats 2
powershell -File scripts\run-bench.ps1 -Game D:\game -Plan my-plan.txt -Variants on,off=VICTORY_RESIDENCY_PRIORITY=0
```

A variant is `name[@exe][=VAR=VALUE;VAR2=VALUE2]`: an exe in the game folder
(or a full path) instead of `-Exe`, and switches given to it as `--set`.
`-Set` gives switches to every variant; `-Options` replaces the usual
`victory play` options. `victory play` takes the F1 menu's saved settings
over its options and over `--set` (the console, DLSS mode, frame
generation...), so a `VICTORY_MENU_*` entry in a variant is written into the
menu's file (`%LOCALAPPDATA%\victory\victory-settings.txt`) for that
variant's runs instead, and the file is put back as it was after each run
and at the end:

```bat
powershell -File scripts\run-bench.ps1 -Game D:\game -Plan plans\bench-example.txt -Variants "x=VICTORY_MENU_CONSOLE=series-x,s=VICTORY_MENU_CONSOLE=series-s,perf=VICTORY_MENU_DLSS=performance"
```

Repeats go round the variants (A B A B), so a drift
over time does not land on one of them.

**foxhound and other layers without `victory play`** (`-Layer run`): the
game is started as `victory run <title> --console <-Console> --execute`, and
the switches go in as environment variables instead of `--set`:
`VICTORY_GAME_DIR` (the `-Game` folder), then the lines of `-EnvFile`, then
`-Set`, then the variant's own. Each run gets only these `VICTORY_*`
variables. What the layer prints is saved as the run's game log,
`game-<variant>-<run>.log` in the bench folder, and the report is made from
it. `VICTORY_MENU_*` entries are left out (there is no F1 menu).
`examples/foxhound.env` is foxhound's launcher set, with `VICTORY_LOG=info`
(the report reads info lines) and a windowed display:

```bat
powershell -File scripts\run-bench.ps1 -Layer run -Game D:\game -Exe D:\foxhound\target\release\victory.exe -EnvFile examples\foxhound.env -Plan plans\plan-corto.txt -Variants "back=VICTORY_WC_NO_BACK=0,noback=VICTORY_WC_NO_BACK=1"
```

A variant's exe can then be a full path, a name in the game folder, or a
name beside `-Exe`. The script does not prepare shaders or pipelines: start
the game once (or run `victory shaders` and `victory warm`) before
measuring, or the first run of each scene measures compiling.

The first start of a build ends and starts again by itself after its shader
warm-up, without the switches; the script sees that, closes the warmed-up
game and starts it again with them.

Everything goes to `%LOCALAPPDATA%\victory\probe\runs\bench-<time>-<plan>\`:

| File | What it is |
|---|---|
| `summary.md`, `summary.csv` | per stretch, each variant's median fps, ms a frame, p95, CPU, GPU and draws over its repeats; then each run's result |
| `keys-<variant>-<run>.txt` | the keys file the run was given |

Each plan run also keeps its own folder, with its screenshots and report.
The script exits with 1 if any run did not finish its plan. The exe must be
a layer build that loads the mods folder; if the DLL never writes to the
log, the summary says so.

For whole nights of batches (screenshots in pairs, telemetry of the card,
one report for many batches), see [batches.md](batches.md).

## Files

All of these are in `%LOCALAPPDATA%\victory\probe\`, outside the
repository:

| File | What it holds |
|---|---|
| `mod.txt` | commands, appended by scripts (lines written before the game starts are not run) |
| `mod-log.txt` | what the DLL did, in English |
| `state.txt` | the state, rewritten every second |
| `spots.cfg` | saved places, `name = x y z [yaw pitch [dist]]`: world metres, the camera in degrees and its distance from the player in metres (yours: not tied to a build; lines without the distance still load) |
| `menu.cfg` | the menu's position and language |
| `mod.cfg` | optional: offsets for other builds, `menu_key` |
| `plans\` | optional: plans named by `plan <name>` without a path |
| `runs\` | test plans' runs, a folder each: screenshots and the report |

## Another build

The DLL takes the build from the name the loader gives the title's image:
`victory-image-<first 16 hex digits of the BLAKE3 of the executable>.dll`.
A `-p…` suffix (title-code patches) changes bytes, not where things are, so
it is left out. Offsets found on one build are never used on another.

For a build that is not built in, add a section to `mod.cfg` named after
the build. The log's first lines name it:
`victory-probe-mod: image at … (build <hash>)`. The section looks like this
(the values are placeholders):

```ini
[0123456789abcdef]
place = img+0x...           ; the title's "place this entity at a world position" routine
safe_point = img+0x...      ; a function the title runs between scripts, on its own thread
respawn = img+0x...         ; a routine the title runs at each respawn
player = img+0x...,img+0x...; image globals that point at the player object
player_vtable = img+0x...   ; the player object's table of virtual functions
player_entity = 0x...       ; the object's field holding its entity
entity_pos = 0x...          ; the entity's encoded position (3 floats + two 16-bit 32 m sectors)
entity_handle = 0x...       ; the entity's handle
entity_handle_type = 0x...  ; the player's handle type bits...
entity_handle_mask = 0x...  ; ...under this mask
hour = img+0x...            ; the world clock, two 32-bit words
minute = img+0x...
vehicle_handle_type = 0x... ; optional: a vehicle entity's handle type bits
camera_matrix = img+0x...   ; optional: the camera's matrix (rows right, forward, up, position)
health_table = img+0x...    ; optional: the entity archetype table that finds an entity's health
health_hit = img+0x...      ; optional: the routine that takes damage off one health segment
health_fatal = img+0x...    ; optional: where a damage event decides whether it kills
fall_type = 0x...           ; optional: a fall's damage type in that event
```

Keys in a section of a built-in build replace that single value. The log
names any key a section lacks. Whatever needs a missing key says so and
does not run.

The DLL also has the tools these offsets were found with, as commands:

- `watch <address> [len 4|8] [jump <metres>]`: notes each write to a word,
  with the writing instruction, the registers and the call stack as
  `img+0x…` offsets. With `jump`, it notes only writes that move a position
  by more than that many metres, as when the title moves the player itself
  at a respawn.
- `trace <address>`: an execute breakpoint; notes each run of the
  instruction (up to 32) with the registers and the call stack, like
  `watch` does for writes.
- `peek <address> [words]`: writes words of memory to the log (as hex,
  integer and float; 8 if not said, up to 64).
- `guard <address>`: puts an f32 back when the title lowers it.
- `tp <routine> <entity> <x> <y> <z> <safe point>`: the teleport with
  everything given and nothing checked.
- `unwatch`, `stats`, `img`.

Addresses in commands, as in `mod.cfg`, are `img+0x…`, `0x…`, or a pointer
chain: `img+0x1234->0x10->0x48` reads the u64 at `img+0x1234`, adds `0x10`,
reads the u64 there, adds `0x48`. A null or unreadable pointer on the way
makes it no address, and whatever needs it says so. A comma still means
alternatives (`player = img+0x…,img+0x…`), and each alternative may be a
chain. Objects the title allocates at each load are somewhere else every
run; the path from one of the image's globals is not, which is why
offsets for them are chains.

Searching memory, for what has no address yet (all of these use no debug
register):

- `scan <u32|i32|f32|health> <value|any> [near <address|player|object|store> <bytes>]`: searches every committed, writable
  region of the process, 4-byte aligned, for the value. Floats match
  within 0.01. `health` reads each place as a health segment: the word at
  `+4` decoded with its key at `+8` (see [God mode](#god-mode)), and the
  candidate is the segment's start. It runs on a thread of its own and
  writes `scan: done, N candidates in X s` when it ends. At most 5 million
  candidates are kept; a value as common as 0 or 1 reaches that before the
  end of memory, and the log says so. With `near`, only the memory that
  many bytes either side of the address is searched; `player`, `object`
  and `store` are the player's entity, the player object and its health
  store as the trainer last found them. `any` keeps every place there with
  what it holds now (it needs `near`), for values whose number you do not
  know, such as stamina: narrow them down with `rescan less` while it runs
  down, `more` while it fills, `unchanged` while it stays.
- `call <routine> [args]`: calls one of the title's routines at the safe
  point with up to four arguments written as `<action>_args` takes them
  (below), and writes what it returned. Unchecked: a wrong routine or
  argument can end the title, as `tp` can. For trying a routine before
  writing it into `mod.cfg`.
- `rescan = <v>` (or just `rescan <v>`), `rescan changed`, `rescan
  unchanged`, `rescan less`, `rescan more`: reads the last candidates again
  and keeps those that pass. Change the value in the game between rescans
  (spend money, fire a shot, take a hit).
- `scan list [n]`: the first n candidates (32 if not said), each with its
  value now and the value last read.
- `scan stop`: ends a running scan, rescan or `ptrs` (a stopped rescan
  keeps the old list).
- `ptrs <address> [depth N] [range R]`: pointer paths from the image's
  writable globals to the address, shortest first, up to 32, written as
  chains that go into `mod.cfg` as they are. Each hop is a pointer plus an
  offset of at most R (`0x400` if not said, up to `0x10000`); N hops at
  most (3, up to 6). Each level is one pass over memory and follows at
  most 4096 places, so it ends in seconds; the log has a line per level.
  Run it on a few loads: a path found every time is the one to keep.
- `dump <address> <bytes>`: 8 bytes a line, up to 4096 bytes, with what
  each could be: the two u32 halves, the halves as floats when they look
  like ones, a pointer into the image as `img+0x…`, other readable
  pointers in hex.

A way to find a value and keep it across runs:

1. `scan i32 <money>`; spend some; `rescan = <money now>`; repeat until a
   few candidates are left (`scan list`).
2. Check one with `peek`, or `watch` it to see who writes it.
3. `ptrs <candidate>`; load again, find the value again and run `ptrs`
   again; keep a path both runs gave, under a name of our own, in the
   build's `mod.cfg` section.

Writable pages only: write-combined and uncached pages (the GPU's upload
memory) are left out, since reading them is slow by orders of magnitude.

### Data features

Money, stamina, ammunition, the knockdown guard, the cutscene flag and the
weapon and vehicle lists turn on by themselves once the build's offsets
have their keys (`mod.cfg` or the built-in section); until then the menu
shows them grey and says which key is missing. Addresses may start at
`img+`, at `player+` (the player's entity) or at `object+` (the player
object), and may be chains. A value found with `scan … any near player`
at the same distance from the entity on every load is `player+0x…`.

| Key | What it is |
|---|---|
| `stamina` | an f32 kept from going down (`stamina_keep = low` keeps it from going up instead) |
| `ammo` | the ammunition of the weapon in hand, kept from going down; when the address moves (another weapon), what that one has is kept |
| `knock_flag`, `knock_value` | a word written every tick while it is on |
| `money`, `money_max` | the player's money; its top (2147483647 if not said) |
| `cutscene`, `cutscene_mask`, `cutscene_value` | a word that says a cutscene plays: the bits of the mask (all if not said) equal to the value, or any of them set when no value is said |
| `<list>_table`, `<list>_count`, `<list>_stride`, `<list>_hash`, `<list>_name` | a list of the title's, `list` being `weapon` or `vehicle`: the first entry, how many (a number, or an address holding a u32), bytes from one entry to the next, the offset of the entry's id (0 if not said), the offset of a pointer to its name (if it has one) |
| `weapon_give`, `weapon_equip`, `vehicle_create` and each `…_args` | routines of the title, called at the safe point with up to four arguments: `player`, `object`, `hash` (the entry chosen), `pos` (a pointer to a position 5 m in front of the camera), `heading` (the camera's yaw, radians, as an f32), `f:<x>` (an f32) or a number. Each goes in both the integer and the vector register of its place, so a routine that takes floats finds them |
| `<key>_type` | `i32`, `u32` or `f32`: how a value is kept (f32 for stamina, i32 for the rest, if not said) |

Values are kept by the trainer's thread writing them back, ten times a
second; they use no debug register. A call borrows a free debug register
for a moment, or one of god mode's when none is free (god mode does not
see the hits of those milliseconds).

The module documentation in `src/lib.rs` and `src/game.rs` records how the
built-in offsets were found and why each check exists.

## For developers and AI agents

Everything the tool does can be driven and checked from outside the game,
with files only. There is no network port, no window message to send and
no memory to read: a person, a script or an AI agent uses the same three
files, and none of them has to look at the screen.

### The contract

**Input.**

- `%LOCALAPPDATA%\victory\probe\mod.txt`: append one command per line in
  UTF-8 (see [Commands for scripts](#commands-for-scripts)). The DLL reads
  new lines about every 100 ms. Lines already in the file when the game
  starts are not run, so the file never has to be emptied.
- The layer's keys file, if the game was started with
  `--set VICTORY_KEYS_FILE=<file>`: append `<key> [<hold seconds> [<then
  wait seconds>]]` lines to press the stand-in pad's controls. The DLL
  writes to it itself during plans.

**Output.**

- `state.txt`: one line of `key=value` pairs, rewritten every second. This
  is the file to poll; nothing else changes as often. The fields, in
  order:

  | Field | Values |
  |---|---|
  | `build` | the build's hash, 16 hex digits |
  | `phase` | `ready`, `need-move`, `settling`, `no-player`, `no-offsets` ([When an action runs](#when-an-action-runs)) |
  | `focus` | `1`: the game window is in front |
  | `pos` | `x y z` in world metres, or `-` |
  | `clock` | `HH:MM`, or `-` |
  | `held` | `1`: the clock is frozen |
  | `respawns` | calls of the respawn routine so far |
  | `vehicle` | `1` in a vehicle, `0` on foot, `-` unknown |
  | `plan` | `idle`, `running:<step>/<steps>`, `done`, `failed`, `stopped` |

  `pos` holds a space, so split the line on the field names, not on
  spaces. A regex that works: `(\w+)=(.*?)(?= \w+=|$)`.

- `mod-log.txt`: what happened, one line each, always in English. It is
  appended to and never cleared; count its lines before acting and read
  only the new ones. The lines a program can rely on:

  | Line | Meaning |
  |---|---|
  | `victory-probe-mod: image at 0x… (build <hash>); commands from …` | the DLL started (once per game start) |
  | `trainer: offsets for build <hash>: <where from>` | the trainer can work on this build |
  | `trainer: no offsets for build <hash> …` | it cannot; only the menu runs |
  | `menu: <key> opens the trainer menu over the game` | the menu key in use |
  | `Teleport to «<place>»: done` | a teleport worked and was checked |
  | `No teleport to «<place>»: <why>` | it did not run, and why |
  | `The game did not take the teleport to «<place>»: …` | it ran, and the player did not arrive |
  | `Time HH:MM` / `Time frozen at HH:MM` / `The time runs again` | the clock |
  | `Saved «<name>» at x y z` / `Deleted «<name>»` | places |
  | `view: yaw <deg> pitch <deg>` | the answer to `view` |
  | `status: <the state.txt line> (<what blocks a teleport>)` | the answer to `status` |
  | `Test plan not run: <why>` | a plan was refused whole; nothing ran |
  | `plan: start "<name>" at <utc> (<n> steps)` | a plan started |
  | `plan: folder <path>` | where its files go |
  | `plan: teleport to «<place>»: try <n> of <m> (<why the last failed>)` | a try was repeated |
  | `plan: segment <n> "<label>" from <utc> to <utc> view <yaw>/<pitch> dist <m> [want <m>] shot <file>` | a measured stretch ended; `dist`: the camera's distance from the player (`-`: not readable), `want`: the one the place was saved with |
  | `plan: shot <file>` | a screenshot was saved |
  | `plan: done "<name>" at <utc>` | the plan finished |
  | `plan: failed at step <n> (line <l>): <why> "<name>" at <utc>` | the plan stopped on a step |
  | `plan: stopped … "<name>" at <utc>` | `stop` ended it |
  | `plan: end: closing the game` / `plan: closing the game …` | the game is being closed |

  Times are UTC in the layer's own format (`2026-11-29T16:10:46.909Z`), so
  they line up with the VIctory log's.

- `runs\<time>-<plan>\`: a plan's screenshots and `run-plan.ps1`'s
  `report.md` and `report.csv` ([Running a plan](#running-a-plan-and-getting-a-report)).

**`run-plan.ps1`** exits with `0` when the plan finished and `1` otherwise
(refused, failed, stopped, or timed out after `-TimeoutMinutes`, 60 by
default). It prints the log lines as they come and the report's table at
the end.

### A run from start to end

This is what an agent does to measure a build without anyone at the PC:

1. **Build and install the DLL** (once per change):

   ```bat
   cargo build --release
   copy target\release\victory_probe_mod.dll %LOCALAPPDATA%\victory\mods\
   ```

   The game must be closed for the copy.

2. **Start the game** with a keys file and the person's usual options:

   ```bat
   victory.exe play <the title's executable> <usual options> --set VICTORY_KEYS_FILE=C:\tests\keys.txt
   ```

   With foxhound, the keys file is an environment variable and the output
   is the log: `set VICTORY_KEYS_FILE=C:\tests\keys.txt` and `set
   VICTORY_LOG=info`, then `victory.exe run <title> --console series-s
   --execute > C:\tests\game.log 2>&1`.

   Create the keys file empty first. A layer build that loads the mods
   folder is needed: its log names the DLL near the top.

3. **Get into the world.** The title's menu wants Continue: append
   `Enter 0.2` to the keys file every few seconds until `state.txt` shows
   a `phase` other than `no-player`, or `vehicle=1`. A load takes about a
   minute.

4. **Run the plan**:

   ```bat
   powershell -File scripts\run-plan.ps1 -Plan <plan file> [-GameLog C:\tests\game.log]
   ```

   or append `plan <file>` to `mod.txt` and poll `state.txt` until `plan=`
   is `done`, `failed` or `stopped`.

5. **Read the result**: the exit code, then `report.md` in the run's
   folder. A plan that ends with `end`, or fails with `on-fail close` (the
   default), closes the game itself.

6. **Never kill the game process.** If it has to be closed by hand, send
   its window `WM_SYSCOMMAND` with `SC_CLOSE`, as its close button does;
   the layer then ends the title cleanly.

### Rules for agents

- Act only on what the files say. Before a teleport, wait for
  `phase=ready`; a refused action says why in the log, and the reason is
  the next thing to fix, not something to retry blindly.
- Do not write the title's memory yourself to get around a check. Each
  check exists because doing without it lost the action or ended the title
  ([When an action runs](#when-an-action-runs)).
- Keep the game window visible during plans: the screenshots are copies of
  the screen.
- Nothing a run makes goes into the repository: no screenshots, logs,
  reports or game files ([What is never stored](../README.md#what-is-never-stored)).
  They all stay in `%LOCALAPPDATA%\victory\probe\`.
- To compare builds, run the same plan file on each: the places, the clock
  and the camera are the same every time, so the reports compare.

### The code

The crate is this repository's root. Check it with:

```bat
cargo test --release
cargo clippy --release --all-targets -- -D warnings
```

The tests need no game, no GPU and no files.

| File | What is in it |
|---|---|
| `src/lib.rs` | the DLL's entry, the worker thread (commands, the state file, the log), the four debug registers and the exception handler, the call of the title's placing routine on one of its threads, the commands |
| `src/game.rs` | the offsets (the built-in table and `mod.cfg`), finding the player, the phases and every check, places, the camera, the game window |
| `src/plan.rs` | test plans: parsing, checking, running, the teleport with tries, the camera's alignment, key presses, time stamps |
| `src/scan.rs` | memory research: `scan`, `rescan`, `ptrs`, `dump` |
| `src/shot.rs` | screenshots to BMP |
| `src/overlay.rs` | the menu: its windows, drawing, the keyboard hook, its settings |
| `src/text.rs` | the three languages |
| `plans/bench-example.txt` | the example plan |
| `run-plan.ps1` | runs a plan and makes the report |
| `run-bench.ps1` | starts the game per variant, runs a plan on each, and makes the summary |

Every module opens with why it is built the way it is, with what was
measured; keep that when changing it.

**To add a plan step:**

1. add a variant to `Step`;
2. add its line to `parse`;
3. add its arm to `run`, returning what to tell (`Ok(Some(msg))`), nothing
   (`Ok(None)`), or why the plan stops (`Err(msg)`);
4. if it is an action that should get `action-shots`, name it in
   `Step::action`;
5. add a test in `plan.rs` and a row to this guide's table of steps.

**To add a command:** add an arm to `run` in `lib.rs`. A result the user
should see goes through `tell` (the log in English, the screen in the
menu's language); from another thread, through `say`. A command that
changes the game must say no while a plan runs, as `goto`, `hour` and
`freeze` do.

**To add text the user sees:** write it in the three languages, as
`Msg::new(["English", "Español", "Português"])`, with `{0}`, `{1}` for
values and `Msg::fill`. The log takes `.en()` and the screen `.local()`.

**To support another build of the title:** add a section to `mod.cfg`
([Another build](#another-build)). Once its offsets have been checked, add
them to `BUILT_IN` in `game.rs`, keyed by the build's hash, so everyone
with that build gets them; the test `every_built_in_build_has_every_key`
checks the entry.

The offsets here were found with the DLL's own `watch` command:

1. Watch a word that changes when the thing does, with `jump` for
   positions.
2. Make the game change it: walk, die and respawn, get into a car.
3. Read the writing instruction and the call stack in the log.

The module documentation in `game.rs` and `lib.rs` records what each offset
is and how it was told apart.

### When something does not work

| What you see | Why, and what to do |
|---|---|
| No `victory-probe-mod:` line in `mod-log.txt` | The DLL did not load: the game's VIctory build does not load the mods folder (look for `mod victory_probe_mod (victory\mods): loaded` in the VIctory log), or the DLL is not in `%LOCALAPPDATA%\victory\mods`. |
| `trainer: no offsets for build …` | Not the built-in build: add a `mod.cfg` section. |
| `run-bench.ps1`: `victory-probe-mod did not start` | The variant's exe does not load the mods folder (an old build), or the DLL is not installed. |
| F4 does nothing | The game window must be in front. Another program may hold F4: the log's `menu:` line names the key in use. |
| `phase=need-move` stays | The player has not moved since a load or a respawn: walk a step (a plan does it itself). |
| `phase=no-player` stays | Loading, a game menu, the phone, the death screen, or a cut-scene. |
| `Test plan not run: these places are not saved` | Save them in the menu, or use names that are in `spots.cfg`. |
| `the camera did not turn …` | Something else moved the camera meanwhile (a mouse, a gamepad). |
| Black or wrong screenshots | The game window was covered or minimised: screenshots copy the screen. |
| The game closed during a plan | A step failed `retries` times with `on-fail close`; the log's `plan: failed` line says which and why. |

## Where the offsets come from

The built-in table in `src/game.rs` holds only:

- per-build offsets under names of our own;
- the build's identity, a BLAKE3 prefix.

Neither is part of the title (VIctory's asset policy allows both). No bytes
of the title are stored, and nothing is found by byte patterns.

## How it works

- **Teleport.** A thread of the DLL waits for the title's image. A teleport
  calls the title's own placing routine on one of the title's threads. The
  call is made from a vectored exception handler, when an execute
  breakpoint (a debug register) is hit at the start of a function the title
  runs between scripts.
- **Why the title's own routine.** Writing the player's position from
  outside does not move them: the title takes the write as a move with a
  collision sweep, and snaps back.
- **Debug registers.** Of the four:
  - one counts the respawn routine for the whole run;
  - one is taken for an instant by each teleport;
  - two are left for `watch`.
- **Cost.** New threads get the registers every few seconds; the threads
  that already have them are not touched again.

## God mode

"God mode" in the menu, or `god on` / `god off`. Only when the player is
on foot in the world and the build has the three `health_*` offsets (the
Xbox Series master has them built in). "No fall damage" is the lighter
option: falls only (see below).

- **Where health lives.** Not in the player's objects: in a health
  component found through the entity's handle and the title's archetype
  table, split in segments, each kept XOR'd and rotated with a key of its
  own. That is why no plain float that falls with damage was ever found.
  `health` decodes it the way the title does.
- **How it holds.** Two execute breakpoints, no title code changed:
  - where a damage event decides whether it kills (`health_fatal`): for
    the player the damage becomes 0 there, so a fall that kills is never
    decided (the title would otherwise set the health to 0 and start the
    death at once: keeping only the health left the player lying dead);
  - the routine that takes damage off a segment (`health_hit`): for the
    player's segments the change becomes 0.
- **Tried (2026-11-30):** falls of 12, 40 and 55 m with it on: alive, able
  to walk, health unchanged; the same 40 m with it off: dead and respawned.
  Gunfire, vehicles, explosions, fire and drowning are not tried yet.
- **No fall damage** ("No fall damage" in the menu, `nofall on|off`): only
  the first of the two breakpoints, and only for events whose damage type
  (`[r15+0x7c]` there) is a fall's (`fall_type`): the same in a fall that
  hurts and one that kills. Tried the same way (12, 40, 55 m: alive and
  unhurt; off: dead). Whether some other damage shares that type is not
  known yet. With god mode on as well, god mode decides.
- **Registers.** God mode takes two of the four, no fall damage one (the
  same one when both are on); with the respawn counter one is always left
  for teleports, so `watch` and `trace` need them off first.

## Not there yet

- **God mode** against damage other than falls is not tried yet (see
  above).
- **Weather**: not found yet.
- The camera is turned with the stand-in pad's right stick, so a mouse
  moved at the same time throws it off.
- Teleports move the player on foot; in a vehicle the menu asks you to get
  out first, and a test plan does it by itself.
