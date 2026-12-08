//! Test plans: a file of steps the DLL runs on its own, for unattended,
//! repeatable measurements (`plan <file>`; `run-plan.ps1` beside the crate
//! sends it, follows it and makes the report).
//!
//! A plan may start with `start` and end with `end`, which closes the game
//! once the plan is done (an unattended run then leaves nothing running).
//!
//! A plan is checked whole before its first step: every line must be a known
//! step, every place it names must be saved, the offsets must be there, and
//! the clock too if it sets the clock. A plan that cannot run to its end
//! does not start. While it runs, a step that cannot work stops it there
//! with the reason (a teleport the game would not take is never forced),
//! and the menu's own actions wait.
//!
//! A player in a vehicle gets out first: the trainer knows it for sure (the
//! player object's entity is then the vehicle's), and only then presses the
//! pad's Y (get out; on foot it would get into a vehicle nearby, so never on
//! a guess).
//!
//! When the plan ends, done or not, the clock is left as it was before.
//!
//! A plan runs unattended: if another window takes the front (the title
//! pauses without the focus), the plan brings the game's back before a
//! teleport, and says so in the log.
//!
//! Before each teleport the player is moved a little (the game ignores a
//! teleport until the player has moved after a load or a respawn, and the
//! first input after a respawn too): forward for a second through the
//! layer's keys file (`VICTORY_KEYS_FILE`, which `--set` puts in this
//! process's environment), else as a key press while the game has the
//! focus, up to four times, until the trainer says a teleport can work.
//!
//! Each `wait` is a measured stretch: its start and end go to the log in
//! UTC, the layer's log has its frame times every few seconds, and the
//! runner puts the two together. A screenshot ends each stretch.
//!
//! With `action-shots on [seconds]`, every action (freeze, hour, goto,
//! nudge) is also shot just before it (`NN-pre-<action>.bmp`) and a few
//! seconds after (`NN-post-<action>.bmp`, 5 s if not said), NN being the
//! step. Everything of a run goes to one folder,
//! `%LOCALAPPDATA%\victory\probe\runs\<time>-<plan>\` (named in the log
//! as `plan: folder`): the screenshots, and the runner's report beside them.
//!
//! The camera is kept where the place's looked through the whole stretch:
//! standing still, the game soon swaps to cinematic idle shots (seen
//! 2026-11-29: far away and from another side, at the end of a 60 s wait),
//! which spoil the screenshot and change what is drawn while measuring. So
//! every 12 s the stretch touches the right stick: it turns the camera back
//! if it moved, or nudges it a hair and back, which keeps the idle shots
//! away; and the camera is turned back once more before the screenshot.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, keybd_event};

use crate::game::{self, Phase};
use crate::text::Msg;

/// Asked to stop (`stop`).
pub static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Status> = Mutex::new(Status::Idle);

#[derive(Clone, PartialEq, Debug)]
pub enum Status {
    Idle,
    Running { name: String, step: usize, of: usize },
    Done,
    Failed,
    Stopped,
}

fn set_status(s: Status) {
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = s;
}

fn status() -> Status {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn running() -> bool {
    matches!(status(), Status::Running { .. })
}

/// For state.txt: `idle`, `running:3/17`, `done`, `failed`, `stopped`.
pub fn status_word() -> String {
    match status() {
        Status::Idle => "idle".into(),
        Status::Running { step, of, .. } => format!("running:{step}/{of}"),
        Status::Done => "done".into(),
        Status::Failed => "failed".into(),
        Status::Stopped => "stopped".into(),
    }
}

/// For the menu, while a plan runs.
pub fn running_text() -> Option<Msg> {
    match status() {
        Status::Running { name, step, of } => {
            let (n, at) = (Msg::plain(name), Msg::plain(format!("{step}/{of}")));
            Some(Msg::fill(
                [
                    "Test plan «{0}» running: step {1} (`stop` in mod.txt ends it)",
                    "Prueba «{0}» en curso: paso {1} (`stop` en mod.txt la termina)",
                    "Teste «{0}» em andamento: passo {1} (`stop` no mod.txt encerra)",
                ],
                &[&n, &at],
            ))
        }
        _ => None,
    }
}

pub fn busy() -> Msg {
    Msg::new([
        "a test plan is running (`stop` ends it)",
        "hay una prueba en curso (`stop` la termina)",
        "há um teste em andamento (`stop` encerra)",
    ])
}

// ---------------------------------------------------------------------------
// Steps

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Freeze(bool),
    Hour(i32, i32),
    Goto(String),
    GotoAt([f32; 3]),
    /// Seconds, and a label (else the place and the hour).
    Wait(u32, Option<String>),
    Shot(String),
    Nudge,
    /// How many times a teleport is tried before the plan gives up.
    Retries(u32),
    /// When the plan gives up: close the game (`true`) or leave it running.
    OnFailClose(bool),
    /// Screenshots before and this many seconds after each action; None: off.
    ActionShots(Option<u32>),
    /// Waits turn the camera back to the place's view every 12 s (`camera
    /// hold`, the default, for measurements) or leave it to the player
    /// (`camera free`, for a session someone plays).
    Camera(bool),
    /// God mode on or off (`god on|off`), as the command does.
    God(bool),
    /// The plan's first line, if written: nothing to do.
    Start,
    /// The plan's last line: done, and the game closed.
    End,
}

impl Step {
    /// An action's name for its screenshots; None: not an action.
    fn action(&self) -> Option<String> {
        Some(match self {
            Step::Freeze(on) => format!("freeze-{}", if *on { "on" } else { "off" }),
            Step::Hour(h, m) => format!("hour-{h:02}{m:02}"),
            Step::Goto(n) => format!("goto-{}", game::clean_name(n)),
            Step::GotoAt(v) => format!("goto-{:.0}_{:.0}", v[0], v[1]),
            Step::Nudge => "nudge".into(),
            _ => return None,
        })
    }
}

/// Tries of a teleport, unless the plan says (`retries <n>`).
const RETRIES: u32 = 5;

/// `13`, `13:30`, `1pm`, `1:30 pm`, `12am` (midnight), `12pm` (noon).
pub fn parse_time(t: &str) -> Option<(i32, i32)> {
    let t = t.trim().to_ascii_lowercase();
    let (body, half) = if let Some(b) = t.strip_suffix("am") {
        (b.trim(), Some(0))
    } else if let Some(b) = t.strip_suffix("pm") {
        (b.trim(), Some(12))
    } else {
        (t.as_str(), None)
    };
    let (h, m) = body.split_once(':').unwrap_or((body, "0"));
    let (mut h, m) = (h.trim().parse::<i32>().ok()?, m.trim().parse::<i32>().ok()?);
    if let Some(add) = half {
        if !(1..=12).contains(&h) {
            return None;
        }
        h = h % 12 + add;
    }
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some((h, m))
}

/// The steps of a plan, with their line numbers; the first bad line's
/// number and what is wrong with it.
pub fn parse(text: &str) -> Result<Vec<(usize, Step)>, (usize, String)> {
    let mut steps = Vec::new();
    // Windows PowerShell's `Set-Content -Encoding UTF8` starts the file with a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if steps.last().is_some_and(|(_, s)| *s == Step::End) {
            return Err((n, "nothing comes after end".into()));
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        let step = match w.as_slice() {
            ["freeze", "on"] => Step::Freeze(true),
            ["freeze", "off"] => Step::Freeze(false),
            ["hour", rest @ ..] if !rest.is_empty() => {
                let t = rest.join(" ");
                let (h, m) = parse_time(&t).ok_or((n, format!("not a time: {t} (13, 13:30, 1pm, 12am)")))?;
                Step::Hour(h, m)
            }
            ["goto", name] => Step::Goto((*name).to_owned()),
            ["goto", x, y, z] => match (x.parse(), y.parse(), z.parse()) {
                (Ok(x), Ok(y), Ok(z)) => Step::GotoAt([x, y, z]),
                _ => return Err((n, "goto <place> | goto <x> <y> <z>".into())),
            },
            ["wait", secs, label @ ..] => match secs.parse::<u32>() {
                Ok(s) if s > 0 => Step::Wait(s, (!label.is_empty()).then(|| label.join(" "))),
                _ => return Err((n, format!("not a number of seconds: {secs}"))),
            },
            ["shot", name] => Step::Shot((*name).to_owned()),
            ["nudge"] => Step::Nudge,
            ["camera", "hold"] => Step::Camera(true),
            ["camera", "free"] => Step::Camera(false),
            ["god", "on"] => Step::God(true),
            ["god", "off"] => Step::God(false),
            ["retries", t] => match t.parse::<u32>() {
                Ok(t) if (1..=50).contains(&t) => Step::Retries(t),
                _ => return Err((n, format!("retries is 1 to 50: {t}"))),
            },
            ["action-shots", "off"] => Step::ActionShots(None),
            ["action-shots", "on"] => Step::ActionShots(Some(5)),
            ["action-shots", "on", t] => match t.parse::<u32>() {
                Ok(t) if t <= 120 => Step::ActionShots(Some(t)),
                _ => return Err((n, format!("action-shots on [0 to 120 seconds]: {t}"))),
            },
            ["start"] if steps.is_empty() => Step::Start,
            ["start"] => return Err((n, "start is the plan's first step".into())),
            ["end"] => Step::End,
            ["on-fail", "close"] => Step::OnFailClose(true),
            ["on-fail", "keep"] => Step::OnFailClose(false),
            _ => {
                return Err((n, format!("not a step: {line} (start, freeze, hour, goto, wait, shot, nudge, retries, on-fail, action-shots, camera, god, end)")));
            }
        };
        steps.push((n, step));
    }
    if steps.is_empty() {
        return Err((0, "the plan has no steps".into()));
    }
    Ok(steps)
}

/// The places a plan goes to, once each, in order.
pub fn places(steps: &[(usize, Step)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, s) in steps {
        if let Step::Goto(n) = s
            && !out.contains(n)
        {
            out.push(n.clone());
        }
    }
    out
}

/// A plan's file: as given, or `<name>[.txt]` in `%LOCALAPPDATA%\victory\probe\plans`.
pub fn resolve(given: &str) -> PathBuf {
    let p = PathBuf::from(given);
    if p.is_absolute() || p.exists() {
        return p;
    }
    let dir = crate::home().join("plans");
    let named = dir.join(given);
    if named.exists() { named } else { dir.join(format!("{given}.txt")) }
}

// ---------------------------------------------------------------------------
// Running

fn not_run(why: &Msg) -> Msg {
    Msg::fill(["Test plan not run: {0}", "No corrí la prueba: {0}", "Teste não executado: {0}"], &[why])
}

/// Checks the plan whole and starts it on a thread of its own.
pub fn start(file: &Path, base: u64) -> Result<Msg, Msg> {
    if running() {
        return Err(not_run(&busy()));
    }
    let name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = std::fs::read_to_string(file).map_err(|e| {
        not_run(&Msg::plain(format!("{}: {e}", file.display())))
    })?;
    let steps = parse(&text).map_err(|(n, why)| not_run(&Msg::plain(format!("line {n}: {why}"))))?;
    let Some(s) = game::snapshot() else { return Err(not_run(&Msg::plain("no state yet"))) };
    if s.phase == Phase::NoOffsets {
        return Err(not_run(&s.teleport_blocker(false).unwrap_or_else(|| Msg::plain("no offsets"))));
    }
    let missing: Vec<String> = places(&steps).into_iter().filter(|p| !s.spots.iter().any(|sp| &sp.name == p)).collect();
    if !missing.is_empty() {
        let list = Msg::plain(missing.iter().map(|m| format!("«{m}»")).collect::<Vec<_>>().join(", "));
        return Err(not_run(&Msg::fill(
            [
                "these places are not saved: {0} (save them in the menu first)",
                "faltan estos lugares: {0} (guárdalos primero en el menú)",
                "estes locais não estão salvos: {0} (salve-os primeiro no menu)",
            ],
            &[&list],
        )));
    }
    let uses_clock = steps.iter().any(|(_, s)| matches!(s, Step::Hour(..) | Step::Freeze(_)));
    let o = s.offsets.as_ref();
    if uses_clock && (o.and_then(|o| o.addr(base, "hour")).is_none() || o.and_then(|o| o.addr(base, "minute")).is_none()) {
        return Err(not_run(&Msg::plain("'hour' or 'minute' is missing in mod.cfg")));
    }
    let of = steps.len();
    set_status(Status::Running { name: name.clone(), step: 0, of });
    STOP.store(false, Ordering::Release);
    let thread_name = name.clone();
    if std::thread::Builder::new().name("victory-probe-plan".into()).spawn(move || run(&thread_name, &steps, base)).is_err() {
        set_status(Status::Failed);
        return Err(not_run(&Msg::plain("no thread")));
    }
    let n = Msg::plain(name);
    let count = Msg::plain(of.to_string());
    Ok(Msg::fill(["Test plan «{0}» started ({1} steps)", "Prueba «{0}» empezada ({1} pasos)", "Teste «{0}» iniciado ({1} passos)"], &[&n, &count]))
}

/// What a step gives back: what to tell, or why the plan stops.
type Outcome = Result<Option<Msg>, Msg>;

fn run(name: &str, steps: &[(usize, Step)], base: u64) {
    crate::note_line(&format!("plan: start \"{name}\" at {} ({} steps)", utc_now(), steps.len()));
    let shots = crate::home().join("runs").join(format!("{}-{name}", stamp()));
    let _ = std::fs::create_dir_all(&shots);
    crate::note_line(&format!("plan: folder {}", shots.display()));
    let shoot = |file: &str| {
        let path = shots.join(file);
        match crate::shot::take(&path) {
            Ok(()) => crate::note_line(&format!("plan: shot {}", path.display())),
            Err(why) => crate::note_line(&format!("plan: no screenshot {file}: {why}")),
        }
    };
    // The player first: the plan may be sent while the world loads.
    let until = Instant::now() + Duration::from_secs(180);
    let away = |s: &game::State| s.phase == Phase::NoPlayer && s.vehicle != Some(true);
    while game::snapshot().is_some_and(|s| away(&s)) && Instant::now() < until && !STOP.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(200));
    }
    let held_before = game::snapshot().and_then(|s| s.held);
    let restore = move || {
        if held_before.is_none() && game::snapshot().is_some_and(|s| s.held.is_some()) {
            let _ = crate::freeze(false);
            crate::note_line("plan: the clock runs again, as before the plan");
        }
    };
    let mut place = String::from("start");
    let mut clock: Option<(i32, i32)> = None;
    let mut tries = RETRIES;
    let mut close_on_fail = true;
    // Where the camera should look at the place the player is at, and how far
    // from the player it was when the place was saved.
    let mut view: Option<[f32; 2]> = None;
    let mut want_dist: Option<f32> = None;
    let mut segment = 0usize;
    let mut action_shots: Option<u32> = None;
    let mut hold_camera = true;
    for (i, (line, step)) in steps.iter().enumerate() {
        if STOP.load(Ordering::Acquire) {
            restore();
            return finish(name, Status::Stopped, &format!("stopped before step {}", i + 1));
        }
        set_status(Status::Running { name: name.to_owned(), step: i + 1, of: steps.len() });
        let shot_name = step.action().filter(|_| action_shots.is_some()).map(|a| format!("{:02}-{{}}-{a}.bmp", i + 1));
        if let Some(n) = &shot_name {
            shoot(&n.replace("{}", "pre"));
        }
        let outcome: Outcome = match step {
            Step::Freeze(on) => crate::freeze(*on).map(Some),
            Step::Hour(h, m) => crate::set_hour(*h, *m).map(|t| {
                clock = Some((*h, *m));
                Some(t)
            }),
            Step::Goto(n) => {
                let target = game::snapshot().and_then(|s| s.spots.iter().find(|sp| &sp.name == n).map(|sp| (sp.pos, sp.view, sp.dist)));
                match target {
                    Some((v, look, d)) => go(base, v, look, &Msg::plain(format!("«{n}»")), tries).map(|t| {
                        place.clone_from(n);
                        view = look;
                        want_dist = d;
                        Some(t)
                    }),
                    None => Err(Msg::plain(format!("«{n}» is no longer saved"))),
                }
            }
            Step::Retries(t) => {
                tries = *t;
                Ok(None)
            }
            Step::OnFailClose(c) => {
                close_on_fail = *c;
                Ok(None)
            }
            Step::ActionShots(after) => {
                action_shots = *after;
                Ok(None)
            }
            Step::Camera(hold) => {
                hold_camera = *hold;
                Ok(None)
            }
            Step::God(on) => crate::god(base, *on).map(Some),
            Step::Start => Ok(None),
            Step::End => {
                restore();
                finish(name, Status::Done, "done");
                crate::note_line("plan: end: closing the game");
                std::thread::sleep(Duration::from_secs(2));
                crate::close_game();
                return;
            }
            Step::GotoAt(v) => go(base, *v, None, &Msg::plain(format!("{:.1} {:.1} {:.1}", v[0], v[1], v[2])), tries).map(|t| {
                place = format!("{:.0},{:.0}", v[0], v[1]);
                view = None;
                want_dist = None;
                Some(t)
            }),
            Step::Wait(secs, label) => {
                segment += 1;
                let label = label.clone().unwrap_or_else(|| match clock {
                    Some((h, m)) => format!("{place} {h:02}:{m:02}"),
                    None => place.clone(),
                });
                let from = utc_now();
                let end = Instant::now() + Duration::from_secs(u64::from(*secs));
                let mut touched = Instant::now();
                while Instant::now() < end && !STOP.load(Ordering::Acquire) {
                    if hold_camera && touched.elapsed() >= Duration::from_secs(12) {
                        keep_camera(view);
                        touched = Instant::now();
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let to = utc_now();
                if hold_camera && let Some(v) = view {
                    let _ = align_camera(v);
                }
                if STOP.load(Ordering::Acquire) {
                    restore();
                    return finish(name, Status::Stopped, &format!("stopped in step {} (segment {segment} cut short)", i + 1));
                }
                let file = shots.join(format!("{:02}-wait-{}.bmp", i + 1, game::clean_name(&label)));
                let shot = crate::shot::take(&file).map(|_| file.display().to_string()).unwrap_or_else(|why| format!("- ({why})"));
                let now = game::snapshot();
                let looked = now.as_ref().and_then(|s| s.camera_view()).map(|[y, p]| format!("{y:.0}/{p:.0}")).unwrap_or_else(|| "-".into());
                let far = distance_words(now.as_ref().and_then(|s| s.camera_distance()), want_dist);
                crate::note_line(&format!("plan: segment {segment} \"{label}\" from {from} to {to} view {looked} {far} shot {shot}"));
                Ok(None)
            }
            Step::Shot(n) => {
                let file = shots.join(format!("{:02}-{}.bmp", i + 1, game::clean_name(n)));
                match crate::shot::take(&file) {
                    Ok(()) => {
                        crate::note_line(&format!("plan: shot {}", file.display()));
                        Ok(None)
                    }
                    Err(why) => Err(Msg::plain(format!("no screenshot: {why}"))),
                }
            }
            Step::Nudge => nudge().map(|()| None),
        };
        // What a step did is shown at once. Told after the `post` screenshot (5 s later), the
        // previous step's message stayed over a scene the step had already changed: "Time frozen
        // at 13:00" over the night of the `hour 12am` after it (2026-11-29).
        if let Ok(Some(t)) = &outcome {
            crate::say(t);
        }
        if let (Some(n), Some(after), true) = (&shot_name, action_shots, outcome.is_ok()) {
            std::thread::sleep(Duration::from_secs(u64::from(after)));
            shoot(&n.replace("{}", "post"));
        }
        match outcome {
            Ok(_) => {}
            Err(why) => {
                let at = Msg::plain(format!("{} (line {line})", i + 1));
                let m = Msg::fill(
                    ["Test plan stopped at step {0}: {1}", "La prueba se detuvo en el paso {0}: {1}", "O teste parou no passo {0}: {1}"],
                    &[&at, &why],
                );
                crate::say(&m);
                restore();
                finish(name, Status::Failed, &format!("failed at step {} (line {line}): {}", i + 1, why.en()));
                if close_on_fail {
                    crate::note_line("plan: closing the game (on-fail close; `on-fail keep` in the plan leaves it running)");
                    std::thread::sleep(Duration::from_secs(2));
                    crate::close_game();
                }
                return;
            }
        }
    }
    restore();
    finish(name, Status::Done, "done");
}

fn finish(name: &str, s: Status, how: &str) {
    crate::note_line(&format!("plan: {how} \"{name}\" at {}", utc_now()));
    if s == Status::Done {
        let n = Msg::plain(name);
        crate::say(&Msg::fill(["Test plan «{0}» done", "Prueba «{0}» terminada", "Teste «{0}» concluído"], &[&n]));
    }
    set_status(s);
}

/// The camera's distance for a stretch's line: `dist <now>`, `-` when not
/// readable, and ` want <saved>` when the place was saved with one.
fn distance_words(now: Option<f32>, want: Option<f32>) -> String {
    let now = now.map(|d| format!("{d:.2}")).unwrap_or_else(|| "-".into());
    match want {
        Some(w) => format!("dist {now} want {w:.2}"),
        None => format!("dist {now}"),
    }
}

/// The teleport of a plan, tried up to `tries` times; then the camera
/// turned to where the place's looked (a camera that does not get there is
/// told, not a reason to stop: the stretch's numbers still hold).
fn go(base: u64, target: [f32; 3], view: Option<[f32; 2]>, label: &Msg, tries: u32) -> Result<Msg, Msg> {
    let mut last = Msg::plain("not tried");
    for attempt in 1..=tries {
        if STOP.load(Ordering::Acquire) {
            break;
        }
        if attempt > 1 {
            crate::note_line(&format!("plan: teleport to {}: try {attempt} of {tries} ({})", label.en(), last.en()));
        }
        match try_go(base, target, label) {
            Ok(done) => {
                if let Some(v) = view
                    && let Err(why) = align_camera(v)
                {
                    crate::say(&why);
                }
                return Ok(done);
            }
            Err(why) => last = why,
        }
    }
    let n = Msg::plain(tries.to_string());
    Err(Msg::fill(["{0} (after {1} tries)", "{0} (tras {1} intentos)", "{0} (após {1} tentativas)"], &[&last, &n]))
}

/// One try: out of a vehicle, still, moved a little, then the teleport only
/// if the trainer says it can work.
fn try_go(base: u64, target: [f32; 3], label: &Msg) -> Result<Msg, Msg> {
    get_out()?;
    // After a load, a respawn or getting out, the player is placed and
    // stands still a moment first; a step taken before that is lost.
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until && !game::snapshot().is_some_and(|s| matches!(s.phase, Phase::NeedMove { .. } | Phase::Ready)) {
        std::thread::sleep(Duration::from_millis(200));
    }
    if let Some(g) = game::snapshot().and_then(|s| s.game).filter(|&g| !game::has_focus(Some(g))) {
        let back = game::bring_to_front(g);
        crate::note_line(&format!("plan: another window had the front: bringing the game's back ({})", if back { "done" } else { "Windows refused" }));
        std::thread::sleep(Duration::from_millis(1000));
    }
    for _ in 0..2 {
        nudge()?;
        let until = Instant::now() + Duration::from_secs(5);
        std::thread::sleep(Duration::from_millis(1000));
        while Instant::now() < until {
            if game::snapshot().is_some_and(|s| s.phase == Phase::Ready) {
                return crate::teleport(base, target, label);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let why = game::snapshot().and_then(|s| s.teleport_blocker(true)).unwrap_or_else(|| Msg::plain("not ready"));
    Err(Msg::fill(["no teleport to {0}: {1}", "sin teleport a {0}: {1}", "sem teleporte para {0}: {1}"], &[label, &why]))
}

/// Out of a vehicle, if the player is in one for sure.
fn get_out() -> Result<(), Msg> {
    let in_vehicle = || game::snapshot().is_some_and(|s| s.vehicle == Some(true));
    for _ in 0..2 {
        if !in_vehicle() {
            return Ok(());
        }
        crate::note_line("plan: the player is in a vehicle: pressing Y to get out");
        press(b'Y', 200)?;
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until && in_vehicle() {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    if in_vehicle() {
        return Err(Msg::new([
            "the player did not get out of the vehicle",
            "el personaje no se bajó del vehículo",
            "o personagem não saiu do veículo",
        ]));
    }
    Ok(())
}

/// Keeps the game's idle camera away: turns the camera back to `view` if it
/// moved, else nudges it a hair right and back.
fn keep_camera(view: Option<[f32; 2]>) {
    let turned = view.and_then(|v| align_camera(v).ok()).unwrap_or(0);
    if turned == 0 {
        let _ = press(b'L', 50);
        std::thread::sleep(Duration::from_millis(250));
        let _ = press(b'J', 50);
    }
}

/// Turns the camera with the right stick until it looks along `target`
/// (yaw, pitch in degrees), within 4 degrees. How far a press turns depends
/// on the frame rate and the game's settings, so each press is sized from
/// what the last one did, and a press that turned the wrong way flips that
/// axis.
/// How many presses it took.
pub fn align_camera(target: [f32; 2]) -> Result<usize, Msg> {
    const CLOSE: f32 = 4.0;
    let read = || game::snapshot().and_then(|s| s.camera_view());
    let wrap = |d: f32| (d + 540.0).rem_euclid(360.0) - 180.0;
    let error = |now: [f32; 2]| [wrap(target[0] - now[0]), target[1] - now[1]];
    // Degrees a second for each axis, learned; +1: J turns yaw up, I pitch up.
    let mut rate = [80.0f32, 40.0];
    let mut sign = [1.0f32, 1.0];
    let unreadable = || Msg::new(["the camera is not readable", "no puedo leer la cámara", "não consigo ler a câmera"]);
    for presses in 0..20 {
        let now = read().ok_or_else(unreadable)?;
        let e = error(now);
        let axis = if e[0].abs() > CLOSE {
            0
        } else if e[1].abs() > CLOSE {
            1
        } else {
            return Ok(presses);
        };
        let up = e[axis] * sign[axis] > 0.0;
        let key = [*b"LJ", *b"KI"][axis][usize::from(up)];
        let secs = (e[axis].abs() / rate[axis]).clamp(0.05, 0.6);
        press(key, (secs * 1000.0) as u64)?;
        std::thread::sleep(Duration::from_secs_f32(secs + 0.6));
        let after = read().ok_or_else(unreadable)?;
        let turned = wrap(after[axis] - now[axis]);
        let e2 = error(after)[axis];
        if e2.abs() > e[axis].abs() + 1.0 && e2.signum() == e[axis].signum() {
            sign[axis] = -sign[axis];
        }
        if turned.abs() > 0.5 {
            rate[axis] = (0.5 * rate[axis] + 0.5 * turned.abs() / secs).clamp(5.0, 400.0);
        }
    }
    let now = read().map(|v| format!("{:.0}°/{:.0}°", v[0], v[1])).unwrap_or_default();
    let (want, got) = (Msg::plain(format!("{:.0}°/{:.0}°", target[0], target[1])), Msg::plain(now));
    Err(Msg::fill(
        [
            "the camera did not turn to {0} (it looks at {1})",
            "la cámara no llegó a {0} (mira a {1})",
            "a câmera não chegou a {0} (olha para {1})",
        ],
        &[&want, &got],
    ))
}

/// Moves the player forward for a moment.
pub fn nudge() -> Result<(), Msg> {
    press(b'W', 1000)
}

/// Holds a key for `ms`: through the layer's keys file (`VICTORY_KEYS_FILE`,
/// where a letter is the stand-in pad's control of that name: W the left
/// stick up, Y the Y button), else as a real key press while the game has
/// the focus.
fn press(key: u8, ms: u64) -> Result<(), Msg> {
    // Darner's name for the same file is DARNER_KEYS_FILE.
    let named = ["VICTORY_KEYS_FILE", "DARNER_KEYS_FILE"].into_iter().find_map(|n| std::env::var_os(n).filter(|k| !k.is_empty()));
    if let Some(keys) = named {
        use std::io::Write as _;
        let line = format!("{} {:.1}\n", key as char, ms as f64 / 1000.0);
        let done = std::fs::OpenOptions::new().append(true).open(&keys).and_then(|mut f| f.write_all(line.as_bytes()));
        return done.map_err(|e| Msg::plain(format!("cannot write the keys file: {e}")));
    }
    if game::snapshot().is_some_and(|s| game::has_focus(s.game)) {
        // SAFETY: plain calls: the key down, a moment, up.
        unsafe {
            keybd_event(key, 0, 0, 0);
            std::thread::sleep(Duration::from_millis(ms));
            keybd_event(key, 0, KEYEVENTF_KEYUP, 0);
        }
        return Ok(());
    }
    Err(Msg::new([
        "cannot move the player: start the game with --set VICTORY_KEYS_FILE=<file>, or give it the focus",
        "no puedo mover al personaje: arranca el juego con --set VICTORY_KEYS_FILE=<archivo>, o dale el foco",
        "não consigo mover o personagem: inicie o jogo com --set VICTORY_KEYS_FILE=<arquivo>, ou dê o foco a ele",
    ]))
}

// ---------------------------------------------------------------------------
// Time stamps

/// Now, in UTC, as the layer's log writes it: `2026-11-29T16:10:46.909Z`.
pub fn utc_now() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let (y, mo, day, h, mi, s) = civil(d.as_secs());
    format!("{y:04}-{mo:02}-{day:02}T{h:02}:{mi:02}:{s:02}.{:03}Z", d.subsec_millis())
}

/// Now, for a folder name: `20261129-161046`.
fn stamp() -> String {
    let (y, mo, day, h, mi, s) = civil(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs());
    format!("{y:04}{mo:02}{day:02}-{h:02}{mi:02}{s:02}")
}

/// Seconds since 1970 to a UTC date and time (Howard Hinnant's days_from_civil, reversed).
fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, (rem / 3600) as u32, (rem / 60 % 60) as u32, (rem % 60) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stretch_tells_the_camera_distance_and_the_saved_one() {
        assert_eq!(distance_words(Some(4.256), Some(4.0)), "dist 4.26 want 4.00");
        assert_eq!(distance_words(Some(4.0), None), "dist 4.00");
        assert_eq!(distance_words(None, Some(4.0)), "dist - want 4.00");
        assert_eq!(distance_words(None, None), "dist -");
    }

    #[test]
    fn a_byte_order_mark_before_the_first_line_is_not_a_step() {
        let steps = parse("\u{feff}# made by Set-Content\nstart\nwait 5 x\nend\n").unwrap();
        assert_eq!(steps.first().map(|(n, s)| (*n, s.clone())), Some((2, Step::Start)));
    }

    #[test]
    fn times_take_twelve_hour_and_twenty_four_hour_forms() {
        assert_eq!(parse_time("12am"), Some((0, 0)));
        assert_eq!(parse_time("12pm"), Some((12, 0)));
        assert_eq!(parse_time("8pm"), Some((20, 0)));
        assert_eq!(parse_time("7am"), Some((7, 0)));
        assert_eq!(parse_time("1:30 pm"), Some((13, 30)));
        assert_eq!(parse_time("23:05"), Some((23, 5)));
        assert_eq!(parse_time("0"), Some((0, 0)));
        assert_eq!(parse_time("13pm"), None);
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("noon"), None);
    }

    #[test]
    fn a_plan_parses_with_comments_and_names_its_places() {
        let text = "# a test\nfreeze on\nhour 12am\ngoto casa   # first\nwait 60\ngoto porche\nwait 30 porch at dawn\ngoto casa\nshot end\nnudge\n";
        let steps = parse(text).expect("a plan");
        assert_eq!(steps[0], (2, Step::Freeze(true)));
        assert_eq!(steps[1], (3, Step::Hour(0, 0)));
        assert_eq!(steps[2], (4, Step::Goto("casa".into())));
        assert_eq!(steps[3], (5, Step::Wait(60, None)));
        assert_eq!(steps[5], (7, Step::Wait(30, Some("porch at dawn".into()))));
        assert_eq!(places(&steps), ["casa", "porche"]);
    }

    #[test]
    fn retries_and_on_fail_are_steps() {
        let steps = parse("retries 7\non-fail keep\ngoto casa\n").expect("a plan");
        assert_eq!(steps[0].1, Step::Retries(7));
        assert_eq!(steps[1].1, Step::OnFailClose(false));
        assert!(parse("retries 0\n").is_err());
        assert!(parse("on-fail later\n").is_err());
    }

    #[test]
    fn action_shots_are_a_step_and_name_their_actions() {
        let steps = parse("action-shots on\naction-shots on 2\naction-shots off\n").expect("a plan");
        assert_eq!(steps[0].1, Step::ActionShots(Some(5)));
        assert_eq!(steps[1].1, Step::ActionShots(Some(2)));
        assert_eq!(steps[2].1, Step::ActionShots(None));
        assert_eq!(Step::Goto("salida_casa".into()).action().as_deref(), Some("goto-salida_casa"));
        assert_eq!(Step::Hour(20, 0).action().as_deref(), Some("hour-2000"));
        assert_eq!(Step::Wait(60, None).action(), None);
    }

    #[test]
    fn the_camera_and_god_mode_are_steps() {
        let steps = parse("camera free\ngod on\ncamera hold\ngod off\n").expect("a plan");
        let got: Vec<Step> = steps.into_iter().map(|(_, s)| s).collect();
        assert_eq!(got, [Step::Camera(false), Step::God(true), Step::Camera(true), Step::God(false)]);
        assert!(parse("camera loose\n").is_err());
    }

    #[test]
    fn start_comes_first_and_end_last() {
        let steps = parse("start\nhour 1pm\nend\n").expect("a plan");
        assert_eq!(steps[0].1, Step::Start);
        assert_eq!(steps[2].1, Step::End);
        assert_eq!(parse("hour 1pm\nstart\n").unwrap_err().0, 2);
        assert_eq!(parse("end\nhour 1pm\n").unwrap_err().0, 2);
    }

    #[test]
    fn a_bad_line_is_named() {
        assert_eq!(parse("freeze on\njump 3\n").unwrap_err().0, 2);
        assert_eq!(parse("hour 25\n").unwrap_err().0, 1);
        assert_eq!(parse("wait soon\n").unwrap_err().0, 1);
        assert_eq!(parse("# nothing\n").unwrap_err().0, 0);
    }

    #[test]
    fn utc_dates_are_right() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        // 2026-11-29T16:10:46Z
        assert_eq!(civil(1_795_968_646), (2026, 11, 29, 16, 10, 46));
        // 2024-02-29T23:59:59Z, a leap day
        assert_eq!(civil(1_709_251_199), (2024, 2, 29, 23, 59, 59));
    }

    #[test]
    fn the_example_plan_parses() {
        let text = include_str!("../plans/bench-example.txt");
        let steps = parse(text).expect("the example plan");
        assert_eq!(places(&steps), ["casa", "porche", "salida_casa", "avenida"]);
        assert_eq!(steps.iter().filter(|(_, s)| matches!(s, Step::Wait(60, _))).count(), 5);
    }
}
