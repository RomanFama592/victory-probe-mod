//! What the trainer knows about the title right now, and whether an action
//! can work: the offsets for this build, the player, the phase after a load
//! or a respawn, the window focus, the saved spots.
//!
//! Why every action checks first (the user's rule, 2026-11-29): an action
//! that cannot work must not run at all, nor be left half done. Each one
//! below found by trial on an RTX 4060 Ti, Ryzen 9 5900X, with the title's
//! own placing routine:
//!
//! * without the focus the title pauses its input and simulation, and a
//!   placing call made then is lost;
//! * after a load or a respawn the title ignores the first placing until the
//!   player has moved (walking for a second was enough). Told here by the
//!   title's own respawn routine (an execute breakpoint counts its calls),
//!   then by the player's position: it settles at the respawn point, and the
//!   phase is ready once it moves away from there;
//! * a wrong entity handed to the routine ends the title, so the player is
//!   checked by its table of virtual functions and its entity's handle type.
//!
//! Where things live: per-build offsets under names of our own, keyed by
//! the build (the loader names the title's image after the first 16 hex
//! digits of the BLAKE3 of its executable), which VIctory's asset policy
//! allows; nothing of the title itself is stored. The build this was made
//! on is in [`BUILT_IN`]; `mod.cfg` adds other builds, or replaces single
//! values of a known one, in a `[<build>]` section. Offsets are never used
//! on a build they were not found for.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
};
use windows_sys::core::BOOL;

use crate::features::{Keep, Num, in_cutscene};
use crate::home;
use crate::text::Msg;

/// Calls of the title's respawn routine seen by its execute breakpoint.
pub static RESPAWNS: AtomicU64 = AtomicU64::new(0);

/// The player moved this far (flat, metres) from where they settled: ready.
const MOVED: f32 = 0.75;
/// Settled: moved less than this (metres) for [`STILL`].
const JITTER: f32 = 0.05;
const STILL: Duration = Duration::from_millis(1500);
/// A respawn that never settles (falling forever, a scripted scene) gives up waiting here.
const SETTLE_MAX: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Memory, read and written without faulting

pub fn read<const N: usize>(a: u64) -> Option<[u8; N]> {
    let mut b = [0u8; N];
    let mut got = 0usize;
    // SAFETY: the system checks the range; a page that is not there fails the call.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), a as *const c_void, b.as_mut_ptr().cast(), N, &mut got) };
    (ok != 0 && got == N).then_some(b)
}

pub fn read_u64(a: u64) -> Option<u64> {
    read::<8>(a).map(u64::from_le_bytes)
}

pub fn read_u32(a: u64) -> Option<u32> {
    read::<4>(a).map(u32::from_le_bytes)
}

pub fn write(a: u64, b: &[u8]) -> bool {
    let mut put = 0usize;
    // SAFETY: as for `read`.
    let ok = unsafe { WriteProcessMemory(GetCurrentProcess(), a as *const c_void, b.as_ptr().cast(), b.len(), &mut put) };
    ok != 0 && put == b.len()
}

/// A position in the title's encoding: three local floats, then two i16
/// sector indices of 32 m (x low, y high).
pub fn read_pos(a: u64) -> Option<[f32; 3]> {
    let b = read::<16>(a)?;
    let v = crate::decode(&b);
    v.iter().all(|f| f.is_finite() && f.abs() < 1.0e6).then_some(v)
}

pub fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (flat(a, b).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// One health segment's value: the word at `+4`, kept XOR'd with a key made
/// from the word at `+8`, swapped, rotated and inverted (as the title's own
/// `img+0x8dc880` reads it).
pub fn decode_health(word: u32, key_word: u32) -> f32 {
    let k = key_word.rotate_right(18);
    let x = (word ^ k).rotate_right(16).rotate_left((k & 0xf) + 2);
    f32::from_bits(!x)
}

/// The inverse of [`decode_health`] (for tests).
#[cfg(test)]
pub(crate) fn encode_health(v: f32, key_word: u32) -> u32 {
    let k = key_word.rotate_right(18);
    (!v.to_bits()).rotate_right((k & 0xf) + 2).rotate_right(16) ^ k
}

/// Most segments a store is believed to have.
pub const MAX_SEGMENTS: u32 = 16;

/// A health store's segments, decoded; None when it does not look like one.
pub fn health_segments(store: u64) -> Option<Vec<f32>> {
    let n = read_u32(store + 4)?;
    let arr = read_u64(store + 8)?;
    if n == 0 || n > MAX_SEGMENTS || arr == 0 {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..u64::from(n) {
        let seg = arr + i * 0x44;
        let v = decode_health(read_u32(seg + 4)?, read_u32(seg + 8)?);
        if !v.is_finite() || !(0.0..=100_000.0).contains(&v) {
            return None;
        }
        out.push(v);
    }
    Some(out)
}

/// The camera's distance from the player, if it is one a camera behind the
/// player can have (a matrix read during a load or a cut scene is not).
fn believable_distance(player: [f32; 3], camera: [f32; 3]) -> Option<f32> {
    let d = dist(player, camera);
    (0.2..=50.0).contains(&d).then_some(d)
}

// ---------------------------------------------------------------------------
// Offsets, per build

/// Offsets found on a build, under our names:
///
/// * `place`: the title's "place this entity at a world position" routine
///   (its respawn uses it); `safe_point`: a function the title runs between
///   scripts on one of its threads, where the routine is called from;
/// * `respawn`: a routine the title runs at a respawn (and around its pause
///   menu and phone), whose calls are counted;
/// * `player`: image globals that point at the player object, whose table
///   of virtual functions is `player_vtable`; `player_entity`: the object's
///   field with its entity; `entity_pos`, `entity_handle`: the entity's
///   encoded position and handle, whose type bits (`entity_handle_mask`)
///   are `entity_handle_type` for the player;
/// * `hour`, `minute`: the world clock, two i32 words of the image;
/// * `camera_matrix` (optional): the camera's matrix, rows right, forward,
///   up, position (the forward row gives where it looks; the camera turns
///   with the right stick, measured 2026-11-29);
/// * `health_table` (optional): the title's table of entity archetypes
///   (`img+0xabbf3b0` here), where an entity's handle finds its health
///   component: the handle's bits 17-21 pick the archetype (0x238 bytes
///   each), its low 17 bits the row, and the archetype's column byte at
///   `+0x4d` the health component's column (read from the title's own
///   lookup at `img+0x5049640`, measured 2026-11-30). The record's `+0x20`
///   is the component, whose `+0x68` is its health store.
/// * `health_hit` (optional): the routine that takes damage off one segment
///   of a health store (`img+0x8dc880`): the segment in rcx, the change (a
///   negative f32) in xmm1. Health is kept in segments of 0x44 bytes (count
///   at the store's `+4`, array at `+8`), each value XOR'd and rotated with
///   a key of its own (see [`decode_health`]), which is why no plain float
///   that falls with damage was ever found in the player's objects. All
///   damage seen (falls) reaches it through `img+0x8dc650`, which applies a
///   change segment by segment.
/// * `health_fatal` (optional): in the title's handler of a damage event
///   (`img+0x26d22a0`), the instruction that takes the damage (xmm9, also
///   at `[rsp+0x4c]`) from the entity's health (xmm6) to decide whether the
///   hit kills (`img+0x26d3476`; rbp is the entity hit). A fall that kills
///   is decided there and never reaches `health_hit`: the title sets the
///   health to 0 and starts the death at once (seen 2026-11-30: with only
///   the health kept, the player lay dead and never got up). A damage of 0
///   there keeps the player alive and unhurt.
/// * `fall_type` (optional): the damage type of a fall, as the damage event
///   at `health_fatal` holds it (`[r15+0x7c]`): 0x4c9ef866, the same in a
///   fall that hurts and one that kills (measured 2026-11-30). It is the
///   hash the handler looks the damage's weapon data up with
///   (`img+0x52f7180`); which other damage, if any, shares it is not known
///   yet.
/// * `vehicle_handle_type` (optional): the handle type of a vehicle's
///   entity. In a vehicle, the player object's entity field holds the
///   vehicle's entity instead of its own (seen 2026-11-29 getting back into
///   a car, and on a load that starts in one; on foot, every time, its own).
///   Words of the object that looked like an "in a vehicle" flag in four
///   snapshots (in, out, in, out) stayed 1 next to the car on foot, so they
///   are not used: pressing the get-out button on a wrong guess would get
///   the player into a vehicle instead.
pub const BUILT_IN: &[Known] = &[Known {
    build: "b99f876b74d4a77f",
    label: "Xbox Series master (victory-game's KNOWN_BUILDS)",
    keys: &[
        ("place", "img+0x1caad40"),
        ("safe_point", "img+0x29e5a80"),
        ("respawn", "img+0x5bb4260"),
        ("player", "img+0x98c1580,img+0x98c1588,img+0x98c15b8"),
        ("player_vtable", "img+0x65b60b0"),
        ("player_entity", "0x258"),
        ("entity_pos", "0x70"),
        ("entity_handle", "0x9c"),
        ("entity_handle_type", "0x60000"),
        ("entity_handle_mask", "0xf0000"),
        ("hour", "img+0xab5cdd0"),
        ("minute", "img+0xab5cdd4"),
        ("vehicle_handle_type", "0x40000"),
        ("camera_matrix", "img+0xa02cf40"),
        ("health_table", "img+0xabbf3b0"),
        ("health_hit", "img+0x8dc880"),
        ("health_fatal", "img+0x26d3476"),
        ("fall_type", "0x4c9ef866"),
    ],
}];

/// A build's built-in offsets.
pub struct Known {
    /// The first 16 hex digits of the BLAKE3 of its executable.
    pub build: &'static str,
    /// Our own label for it.
    pub label: &'static str,
    pub keys: &'static [(&'static str, &'static str)],
}

/// Places that come with a known build, written to `spots.cfg` when there
/// is none yet (then they are the user's to change): the ones the example
/// test plan (plans/bench-example.txt) goes to. World metres, where the
/// player stood when each was saved.
pub const DEFAULT_SPOTS: &[(&str, &[DefaultSpot])] = &[(
    "b99f876b74d4a77f",
    &[
        ("casa", [-2354.25, -5519.25, 5.98], Some([101.5, -8.4])),
        ("porche", [-2341.98, -5526.71, 2.99], Some([-106.2, -9.5])),
        ("salida_casa", [-2294.03, -5563.36, 2.91], Some([116.7, -3.3])),
        ("avenida", [-2111.14, -5636.82, 5.92], Some([-126.6, -5.4])),
    ],
)];

/// A place that comes with a build: its name, world position and camera.
pub type DefaultSpot = (&'static str, [f32; 3], Option<[f32; 2]>);

/// A saved place: where the player stood, where the camera looked (yaw and
/// pitch in degrees; yaw 0 along +x, 90 along +y), and how far the camera
/// was from the player (metres). The title's camera stays where the player
/// left it: the same yaw and pitch from farther away is another picture, so
/// a stretch is only compared with one whose camera was as far.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub name: String,
    pub pos: [f32; 3],
    pub view: Option<[f32; 2]>,
    pub dist: Option<f32>,
}

/// The keys every build needs, for checking a section of mod.cfg.
pub const KEYS: [&str; 12] = [
    "place",
    "safe_point",
    "respawn",
    "player",
    "player_vtable",
    "player_entity",
    "entity_pos",
    "entity_handle",
    "entity_handle_type",
    "entity_handle_mask",
    "hour",
    "minute",
];

#[derive(Clone, Default)]
pub struct Offsets {
    pub map: BTreeMap<String, String>,
}

impl Offsets {
    /// An address: `img+0x...`, `0x...`, or a pointer chain from one
    /// (`img+0x...->0x10->0x48`, see [`parse`]).
    pub fn addr(&self, base: u64, k: &str) -> Option<u64> {
        parse(base, self.map.get(k)?)
    }
    /// All addresses of a comma list (alternatives, as `player`'s globals;
    /// each may be a chain).
    pub fn addrs(&self, base: u64, k: &str) -> Vec<u64> {
        self.map.get(k).map(|v| v.split(',').filter_map(|s| parse(base, s)).collect()).unwrap_or_default()
    }
    /// The keys of [`KEYS`] it lacks.
    pub fn missing(&self) -> Vec<&'static str> {
        KEYS.iter().copied().filter(|k| !self.map.contains_key(*k)).collect()
    }
    /// A plain number (hex with 0x).
    pub fn num(&self, k: &str) -> Option<u64> {
        let v = self.map.get(k)?.trim();
        match v.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16).ok(),
            None => v.parse().ok(),
        }
    }
}

/// An address of the process: `img+0x...`, `0x...`, or a pointer chain
/// from one, `img+0x1234->0x10->0x48`: the first element, then for each
/// later one the u64 read there plus that offset.
///
/// Why chains: what the new features need (money, ammo, the weapons) lives
/// in objects the title allocates at each load, so only a path from one of
/// the image's globals stays the same from run to run (`ptrs` finds them).
/// `->` and not a comma, because a comma list already means alternatives
/// (`player`'s three globals).
pub(crate) fn parse(base: u64, s: &str) -> Option<u64> {
    resolve(base, s, read_u64)
}

/// [`parse`] with the memory read by `read`, so the parsing is tested
/// without a process. A hop through a null or unreadable pointer is no
/// address: a chain read during a load, with an object not there yet, must
/// not name a small number as if it were one.
pub(crate) fn resolve(base: u64, s: &str, read: impl Fn(u64) -> Option<u64>) -> Option<u64> {
    resolve_from(|name| (name == "img").then_some(base), s, read)
}

/// [`resolve`] with named starts: `<name>+0x...`, the name looked up by
/// `bases` (`img`, and in [`State::at`] also `player`, the player's entity,
/// and `object`, the player object: what the trainer's features need is
/// mostly in those, at the same offset in every run). An unknown name, or one
/// whose object is not there now (0), is no address.
pub(crate) fn resolve_from(bases: impl Fn(&str) -> Option<u64>, s: &str, read: impl Fn(u64) -> Option<u64>) -> Option<u64> {
    let hex = |t: &str| {
        let t = t.trim();
        u64::from_str_radix(t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t), 16).ok()
    };
    let mut parts = s.trim().split("->");
    let first = parts.next()?.trim();
    let mut at = match first.split_once('+') {
        Some((name, o)) => bases(name.trim()).filter(|&b| b != 0)?.checked_add(hex(o)?)?,
        None => hex(first)?,
    };
    for off in parts {
        let off = hex(off)?;
        let p = read(at).filter(|&p| p != 0)?;
        at = p.checked_add(off)?;
    }
    Some(at)
}

pub fn cfg_path() -> PathBuf {
    home().join("mod.cfg")
}

/// The section of `mod.cfg` for `build`, and the keys outside any section.
pub fn load_offsets(build: &str) -> (Option<Offsets>, BTreeMap<String, String>) {
    parse_offsets(&std::fs::read_to_string(cfg_path()).unwrap_or_default(), build)
}

/// The build part of an image name's hash: `-p<patches>` (title-code
/// patches, which change bytes, not where things are) left out.
pub fn build_of(image_hash: &str) -> String {
    image_hash.split('-').next().unwrap_or(image_hash).to_ascii_lowercase()
}

/// This build's offsets: the built-in ones, with mod.cfg's section over
/// them key by key, and where they came from.
pub fn offsets_for(build: &str) -> (Option<Offsets>, String) {
    let known = BUILT_IN.iter().find(|k| k.build == build);
    let built_in = known.map(|k| Offsets { map: k.keys.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect() });
    let label = known.map(|k| k.label).unwrap_or_default();
    match (built_in, load_offsets(build).0) {
        (None, None) => (None, "none".into()),
        (Some(b), None) => (Some(b), format!("built in, {label}")),
        (None, Some(c)) => (Some(c), "mod.cfg".into()),
        (Some(mut b), Some(c)) => {
            b.map.extend(c.map);
            (Some(b), format!("built in, {label}, with mod.cfg over it"))
        }
    }
}

fn parse_offsets(text: &str, build: &str) -> (Option<Offsets>, BTreeMap<String, String>) {
    let mut global = BTreeMap::new();
    let mut mine: Option<Offsets> = None;
    let mut section: Option<String> = None;
    for line in text.lines() {
        // A comment: a whole line from `#` or `;`, or the rest of one after `;` or ` #`.
        let line = line.split(';').next().unwrap_or_default();
        let line = line.split(" #").next().unwrap_or_default().trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = Some(name.trim().to_ascii_lowercase());
            if section.as_deref() == Some(build) {
                mine.get_or_insert_with(Offsets::default);
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim().to_owned(), v.trim().to_owned());
        match &section {
            None => {
                global.insert(k, v);
            }
            Some(s) if s == build => {
                mine.get_or_insert_with(Offsets::default).map.insert(k, v);
            }
            Some(_) => {}
        }
    }
    (mine, global)
}

// ---------------------------------------------------------------------------
// Spots

pub fn spots_path() -> PathBuf {
    home().join("spots.cfg")
}

/// Saved places, `name = x y z [yaw pitch [dist]]` (world metres, degrees,
/// the camera's distance in metres), kept across runs.
pub fn load_spots() -> Vec<Spot> {
    parse_spots(&std::fs::read_to_string(spots_path()).unwrap_or_default())
}

fn parse_spots(text: &str) -> Vec<Spot> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let n: Vec<f32> = v.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        let (pos, view, dist) = match n[..] {
            [x, y, z] => ([x, y, z], None, None),
            [x, y, z, yaw, pitch] => ([x, y, z], Some([yaw, pitch]), None),
            [x, y, z, yaw, pitch, d] => ([x, y, z], Some([yaw, pitch]), Some(d)),
            _ => continue,
        };
        out.push(Spot { name: k.trim().to_owned(), pos, view, dist });
    }
    out
}

pub fn save_spots(spots: &[Spot]) -> bool {
    let mut text = String::from(
        "# victory-probe-mod: saved places, name = x y z [yaw pitch [dist]] (world metres; the camera in degrees, and its distance in metres)\n",
    );
    for s in spots {
        text.push_str(&spot_line(s));
    }
    std::fs::write(spots_path(), text).is_ok()
}

/// One place as `spots.cfg` writes it (the distance only after a camera).
fn spot_line(s: &Spot) -> String {
    let [x, y, z] = s.pos;
    let view = match (s.view, s.dist) {
        (Some([yaw, pitch]), Some(d)) => format!(" {yaw:.1} {pitch:.1} {d:.2}"),
        (Some([yaw, pitch]), None) => format!(" {yaw:.1} {pitch:.1}"),
        (None, _) => String::new(),
    };
    format!("{} = {x:.2} {y:.2} {z:.2}{view}\n", s.name)
}

/// A spot name: letters, digits, `-` and `_` (one word, for `goto <name>`).
pub fn clean_name(s: &str) -> String {
    s.trim().chars().map(|c| if c.is_whitespace() { '-' } else { c }).filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').take(24).collect()
}

// ---------------------------------------------------------------------------
// The game window

/// The title's window: the largest visible top-level window of this
/// process that is not one of ours.
pub fn game_window(ours: &[HWND]) -> Option<HWND> {
    struct Find<'a> {
        pid: u32,
        ours: &'a [HWND],
        best: Option<(HWND, i64)>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the `Find` passed below, alive for the enumeration.
        let f = unsafe { &mut *(l as *mut Find) };
        let mut pid = 0u32;
        // SAFETY: plain calls on a window handle the system gave.
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
            if pid != f.pid || IsWindowVisible(h) == 0 || f.ours.contains(&h) {
                return 1;
            }
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(h, &mut r);
            let area = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
            if area > 0 && f.best.is_none_or(|(_, a)| area > a) {
                f.best = Some((h, area));
            }
        }
        1
    }
    // SAFETY: plain call.
    let mut f = Find { pid: unsafe { GetCurrentProcessId() }, ours, best: None };
    // SAFETY: the callback only touches `f`, which outlives the call.
    unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
    f.best.map(|(h, _)| h)
}

/// Brings the game window to the front for a test plan, when another window
/// took it (the title pauses without the focus). Windows lets a thread set
/// the foreground only with the foreground window's input attached, so it
/// is attached for the moment of the call.
pub fn bring_to_front(game: HWND) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, SetForegroundWindow};
    // SAFETY: plain calls; the input is detached again before returning.
    unsafe {
        let front = GetForegroundWindow();
        let theirs = GetWindowThreadProcessId(front, std::ptr::null_mut());
        let mine = GetCurrentThreadId();
        let attached = theirs != 0 && theirs != mine && AttachThreadInput(mine, theirs, 1) != 0;
        BringWindowToTop(game);
        let done = SetForegroundWindow(game) != 0;
        if attached {
            AttachThreadInput(mine, theirs, 0);
        }
        done
    }
}

pub fn has_focus(game: Option<HWND>) -> bool {
    // SAFETY: plain call.
    let fg = unsafe { GetForegroundWindow() };
    game.is_some_and(|g| g == fg)
}

// ---------------------------------------------------------------------------
// The state

#[derive(Clone, Copy, PartialEq)]
pub enum Phase {
    /// No section for this build in mod.cfg.
    NoOffsets,
    /// No player found (menus, loading).
    NoPlayer,
    /// After a load or a respawn, until the player stands still.
    Settling { since: Instant, still: Instant, last: [f32; 3] },
    /// Settled at `base`; the title ignores a placing until they move.
    NeedMove { base: [f32; 3] },
    Ready,
}

#[derive(Clone)]
pub struct State {
    pub build: String,
    pub img: (u64, u64),
    pub offsets: Option<Offsets>,
    pub phase: Phase,
    pub entity: u64,
    pub pos: Option<[f32; 3]>,
    pub respawns_seen: u64,
    pub clock: Option<(i32, i32)>,
    pub held: Option<(i32, i32)>,
    pub spots: Vec<Spot>,
    pub game: Option<HWND>,
    pub menu_key: &'static str,
    /// Where the offsets came from (built in, mod.cfg).
    pub offsets_from: String,
    /// In a vehicle (the object's entity is a vehicle's), on foot (its own),
    /// or unknown (no object found, or no `vehicle_handle_type`).
    pub vehicle: Option<bool>,
    /// The player object last found, kept for when the globals point at
    /// something else (on a load that starts in a vehicle, at a death).
    object: u64,
    /// The player's health store (see `health_table`), kept while the player
    /// is not found (in a vehicle the object's entity is the vehicle's); 0:
    /// none yet.
    pub store: u64,
    /// God mode is on (`god on`).
    pub god: bool,
    /// No fall damage is on (`nofall on`).
    pub no_fall: bool,
    /// Stamina kept up (`stamina on`; god mode keeps it too).
    pub stamina: Keep,
    /// The weapon in hand's ammunition kept up (`ammo on`).
    pub ammo: Keep,
    /// The knockdown guard written (`knockdown on`; god mode writes it too).
    pub knock: bool,
    /// A cutscene is playing; None: the build has no `cutscene` key, or it
    /// does not read now.
    pub cutscene: Option<bool>,
    /// When the memory near the globals' object was last searched for it.
    searched: Option<Instant>,
}

impl State {
    /// The player object last found (0: none yet).
    pub fn object(&self) -> u64 {
        self.object
    }
}

// SAFETY: HWND is a handle, valid from any thread.
unsafe impl Send for State {}

pub static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn snapshot() -> Option<State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

impl State {
    pub fn new(build: String, img: (u64, u64)) -> State {
        let (offsets, offsets_from) = offsets_for(&build);
        if !spots_path().exists()
            && let Some((_, spots)) = DEFAULT_SPOTS.iter().find(|(b, _)| *b == build)
        {
            save_spots(&spots.iter().map(|(n, pos, view)| Spot { name: (*n).to_owned(), pos: *pos, view: *view, dist: None }).collect::<Vec<_>>());
        }
        let phase = if offsets.is_some() { Phase::NoPlayer } else { Phase::NoOffsets };
        State {
            build,
            img,
            offsets,
            phase,
            entity: 0,
            pos: None,
            respawns_seen: RESPAWNS.load(Ordering::Acquire),
            clock: None,
            held: None,
            spots: load_spots(),
            game: None,
            menu_key: "F4",
            offsets_from,
            vehicle: None,
            object: 0,
            searched: None,
            store: 0,
            god: false,
            no_fall: false,
            stamina: Keep::default(),
            ammo: Keep::default(),
            knock: false,
            cutscene: None,
        }
    }

    fn a(&self, k: &str) -> Option<u64> {
        self.offsets.as_ref()?.addr(self.img.0, k)
    }

    /// The address a key names, which may start at the player's entity
    /// (`player+`) or the player object (`object+`): see [`resolve_from`].
    pub fn at(&self, k: &str) -> Option<u64> {
        self.address(self.offsets.as_ref()?.map.get(k)?)
    }

    /// An address written as the offsets write them, from the image or the player.
    pub fn address(&self, text: &str) -> Option<u64> {
        let bases = |name: &str| match name {
            "img" => Some(self.img.0),
            "player" => Some(self.entity),
            "object" => Some(self.object),
            _ => None,
        };
        resolve_from(bases, text, read_u64)
    }

    /// A plain number a key holds.
    pub fn num(&self, k: &str) -> Option<u64> {
        self.offsets.as_ref()?.num(k)
    }

    /// Whether the build's offsets have `k`.
    pub fn has(&self, k: &str) -> bool {
        self.offsets.as_ref().is_some_and(|o| o.map.contains_key(k))
    }

    /// How the value at `k` is kept.
    pub fn num_type(&self, k: &str, default: Num) -> Num {
        self.offsets.as_ref().map_or(default, |o| Num::of(o, k, default))
    }

    /// The kept values, the knockdown guard and the cutscene flag, every
    /// tick, while the player is found. Only data: no debug register.
    fn keep_values(&mut self) {
        for (key, god) in [("stamina", true), ("ammo", false)] {
            let ty = self.num_type(key, if key == "stamina" { Num::F32 } else { Num::I32 });
            let low = self.offsets.as_ref().and_then(|o| o.map.get(&format!("{key}_keep"))).is_some_and(|v| v.trim() == "low");
            let at = self.at(key);
            let now = at.and_then(read_u32);
            let keep = if key == "stamina" { &mut self.stamina } else { &mut self.ammo };
            let was = keep.on;
            keep.on = was || (god && self.god);
            if let (Some(at), Some(now)) = (at, now)
                && let Some(back) = keep.step(ty, low, at, now)
            {
                write(at, &back.to_le_bytes());
            }
            keep.on = was;
        }
        if (self.knock || self.god)
            && let (Some(at), Some(v)) = (self.at("knock_flag"), self.num("knock_value"))
            && read_u32(at) != Some(v as u32)
        {
            write(at, &(v as u32).to_le_bytes());
        }
    }

    fn read_cutscene(&mut self) {
        self.cutscene = self.at("cutscene").and_then(read_u32).map(|w| {
            let mask = self.num("cutscene_mask").map_or(u32::MAX, |m| m as u32);
            in_cutscene(w, mask, self.num("cutscene_value").map(|v| v as u32))
        });
    }

    /// Why an action that changes the world (a teleport, money, a weapon, a
    /// vehicle) waits now; None: it can go. God mode and the kept values do
    /// not wait: they only undo what happens to the player.
    pub fn action_blocker(&self) -> Option<Msg> {
        (self.cutscene == Some(true)).then(|| {
            Msg::new([
                "a cutscene is playing: wait until it ends",
                "hay una cinemática: espera a que termine",
                "há uma cena em andamento: espere terminar",
            ])
        })
    }

    /// The type bits of the entity in the object's entity field.
    fn entity_type(&self, obj: u64) -> Option<(u64, u64)> {
        let o = self.offsets.as_ref()?;
        let entity = read_u64(obj + o.num("player_entity")?)?;
        if entity == 0 {
            return None;
        }
        let h = read_u32(entity + o.num("entity_handle")?)?;
        Some((entity, u64::from(h) & o.num("entity_handle_mask")?))
    }

    /// A player object: the expected table of virtual functions, and an
    /// entity of the player's or a vehicle's type.
    fn is_object(&self, obj: u64) -> bool {
        let Some(o) = self.offsets.as_ref() else { return false };
        let (Some(vtable), Some(ty)) = (o.addr(self.img.0, "player_vtable"), o.num("entity_handle_type")) else { return false };
        let vehicle = o.num("vehicle_handle_type");
        obj != 0 && read_u64(obj) == Some(vtable) && self.entity_type(obj).is_some_and(|(_, t)| t == ty || Some(t) == vehicle)
    }

    /// The player object: behind one of the globals; else the one found
    /// last, if it still is one; else searched for near the globals' object
    /// (at most every 5 s; the player object was 0x7000 bytes from it).
    fn find_object(&mut self) -> Option<u64> {
        let o = self.offsets.as_ref()?;
        let globals: Vec<u64> = o.addrs(self.img.0, "player").into_iter().filter_map(read_u64).collect();
        if let Some(&obj) = globals.iter().find(|&&g| self.is_object(g)) {
            self.object = obj;
            return Some(obj);
        }
        if self.is_object(self.object) {
            return Some(self.object);
        }
        let near = *globals.iter().find(|&&g| g != 0)?;
        if self.searched.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return None;
        }
        self.searched = Some(Instant::now());
        let vtable = o.addr(self.img.0, "player_vtable")?.to_le_bytes();
        const SPAN: u64 = 2 << 20;
        const CHUNK: usize = 1 << 16;
        let mut at = near.saturating_sub(SPAN) & !0xf;
        while at < near + SPAN {
            let mut buf = vec![0u8; CHUNK];
            let mut got = 0usize;
            // SAFETY: the system checks the range; unmapped pages fail the call.
            let ok = unsafe {
                windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
                    GetCurrentProcess(),
                    at as *const c_void,
                    buf.as_mut_ptr().cast(),
                    CHUNK,
                    &mut got,
                )
            };
            if ok != 0 && got == CHUNK {
                for i in (0..CHUNK).step_by(16) {
                    if buf[i..i + 8] == vtable && self.is_object(at + i as u64) {
                        self.object = at + i as u64;
                        return Some(self.object);
                    }
                }
            }
            at += CHUNK as u64;
        }
        None
    }

    /// Where the camera looks: yaw and pitch in degrees.
    pub fn camera_view(&self) -> Option<[f32; 2]> {
        let m = self.a("camera_matrix")?;
        let b = read::<12>(m + 0x10)?;
        let f = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let (x, y, z) = (f(0), f(4), f(8));
        let len = (x * x + y * y + z * z).sqrt();
        (len > 0.9 && len < 1.1).then(|| [y.atan2(x).to_degrees(), z.clamp(-1.0, 1.0).asin().to_degrees()])
    }

    /// Where the camera is: the matrix's last row (world metres).
    pub fn camera_pos(&self) -> Option<[f32; 3]> {
        let m = self.a("camera_matrix")?;
        let b = read::<12>(m + 0x30)?;
        let f = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Some([f(0), f(4), f(8)])
    }

    /// How far the camera is from the player, in metres; None when either
    /// is not readable or the answer is not a third-person camera's.
    pub fn camera_distance(&self) -> Option<f32> {
        believable_distance(self.pos?, self.camera_pos()?)
    }

    /// An entity's health store, found the way the title's lookup finds it
    /// (only reads; see `health_table`).
    pub fn health_store(&self, entity: u64) -> Option<u64> {
        let o = self.offsets.as_ref()?;
        let table = self.a("health_table")?;
        let handle = u64::from(read_u32(entity + o.num("entity_handle")?)?);
        let entry = table + ((handle >> 17) & 0x1f) * 0x238;
        let width = read_u32(entry + 0x14)?;
        let column = u64::from(read::<1>(entry + 0x4d)?[0]);
        if width == 0 || column == 0xff {
            return None;
        }
        let cell = u64::from(((handle & 0x1ffff) as u32).wrapping_mul(width)) + column;
        let row = u64::from(u16::from_le_bytes(read::<2>(read_u64(entry + 0x20)? + cell * 2)?));
        if row == 0xffff {
            return None;
        }
        let columns = read_u64(entry + 0x30)?;
        let record = read_u64(columns + column * 16)? + row * read_u64(columns + column * 16 + 8)?;
        let store = read_u64(read_u64(record + 0x20)? + 0x68)?;
        health_segments(store).map(|_| store)
    }

    pub fn entity_pos(&self, entity: u64) -> Option<[f32; 3]> {
        read_pos(entity + self.offsets.as_ref()?.num("entity_pos")?)
    }

    /// One look at the title, every ~100 ms.
    pub fn tick(&mut self, ours: &[HWND]) {
        self.game = game_window(ours);
        if self.offsets.is_none() {
            self.phase = Phase::NoOffsets;
            return;
        }
        let (h, m) = (self.a("hour"), self.a("minute"));
        if let (Some(ha), Some(ma), Some((hh, mm))) = (h, m, self.held) {
            write(ha, &hh.to_le_bytes());
            write(ma, &mm.to_le_bytes());
        }
        self.clock = match (h.and_then(read_u32), m.and_then(read_u32)) {
            (Some(h), Some(m)) if h < 24 && m < 60 => Some((h as i32, m as i32)),
            _ => None,
        };
        self.read_cutscene();
        let now = Instant::now();
        let obj = self.find_object();
        let player_type = self.offsets.as_ref().and_then(|o| o.num("entity_handle_type"));
        let vehicle_type = self.offsets.as_ref().and_then(|o| o.num("vehicle_handle_type"));
        let typed = obj.and_then(|o| self.entity_type(o));
        self.vehicle = match (typed, vehicle_type) {
            (Some((_, t)), Some(v)) if t == v => Some(true),
            (Some((_, t)), Some(_)) if Some(t) == player_type => Some(false),
            _ => None,
        };
        let found = typed.filter(|(_, t)| Some(*t) == player_type).and_then(|(e, _)| self.entity_pos(e).map(|p| (e, p)));
        let Some((entity, pos)) = found else {
            self.entity = 0;
            self.pos = None;
            self.phase = Phase::NoPlayer;
            return;
        };
        let respawns = RESPAWNS.load(Ordering::Acquire);
        let fresh = matches!(self.phase, Phase::NoPlayer | Phase::NoOffsets) || entity != self.entity || respawns != self.respawns_seen;
        self.entity = entity;
        self.pos = Some(pos);
        if let Some(store) = self.health_store(entity) {
            self.store = store;
        }
        self.respawns_seen = respawns;
        self.keep_values();
        if fresh {
            self.phase = Phase::Settling { since: now, still: now, last: pos };
            return;
        }
        match self.phase {
            Phase::Settling { since, still, last } => {
                if dist(pos, last) > JITTER {
                    self.phase = Phase::Settling { since, still: now, last: pos };
                } else if now - still >= STILL || now - since >= SETTLE_MAX {
                    self.phase = Phase::NeedMove { base: pos };
                }
            }
            Phase::NeedMove { base } if flat(pos, base) > MOVED => self.phase = Phase::Ready,
            _ => {}
        }
    }

    fn no_offsets(&self) -> Msg {
        Msg::fill(
            [
                "no offsets for this build ({0}) in mod.cfg",
                "no hay offsets para este build ({0}) en mod.cfg",
                "não há offsets para esta build ({0}) no mod.cfg",
            ],
            &[&Msg::plain(&self.build)],
        )
    }

    /// Why a teleport cannot run now, in the user's words; None: it can.
    pub fn teleport_blocker(&self, focus_needed: bool) -> Option<Msg> {
        if let Some(why) = self.action_blocker() {
            return Some(why);
        }
        if self.phase != Phase::NoOffsets && self.vehicle == Some(true) {
            return Some(Msg::new([
                "the player is in a vehicle: get out first",
                "el personaje está en un vehículo: bájate primero",
                "o personagem está em um veículo: saia primeiro",
            ]));
        }
        match self.phase {
            Phase::NoOffsets => return Some(self.no_offsets()),
            Phase::NoPlayer => {
                return Some(Msg::new([
                    "the player is not found (loading, or in a menu?)",
                    "no encuentro al personaje (¿está cargando o en un menú?)",
                    "personagem não encontrado (carregando, ou em um menu?)",
                ]));
            }
            Phase::Settling { .. } => {
                return Some(Msg::new([
                    "the player is spawning: wait until they stand still",
                    "el personaje está apareciendo: espera a que quede quieto",
                    "o personagem está aparecendo: espere até ele ficar parado",
                ]));
            }
            Phase::NeedMove { .. } => {
                return Some(Msg::new([
                    "move the player once (the game ignores a teleport until they move)",
                    "mueve al personaje una vez (el juego ignora el teleport hasta que se mueve)",
                    "mova o personagem uma vez (o jogo ignora o teleporte até ele se mover)",
                ]));
            }
            Phase::Ready => {}
        }
        if self.a("place").is_none() || self.a("safe_point").is_none() {
            return Some(Msg::new([
                "'place' or 'safe_point' is missing in mod.cfg",
                "faltan 'place' o 'safe_point' en mod.cfg",
                "faltam 'place' ou 'safe_point' no mod.cfg",
            ]));
        }
        if focus_needed && !has_focus(self.game) {
            return Some(Msg::new(["give the game window the focus", "dale el foco a la ventana del juego", "dê o foco à janela do jogo"]));
        }
        None
    }

    /// Why the clock cannot be set now; None: it can.
    pub fn clock_blocker(&self) -> Option<Msg> {
        if self.offsets.is_none() {
            return Some(self.no_offsets());
        }
        if self.a("hour").is_none() || self.a("minute").is_none() {
            return Some(Msg::new([
                "'hour' or 'minute' is missing in mod.cfg",
                "faltan 'hour' o 'minute' en mod.cfg",
                "faltam 'hour' ou 'minute' no mod.cfg",
            ]));
        }
        // In the world: the player found, on foot or in a vehicle.
        if self.clock.is_none() || (self.pos.is_none() && self.vehicle.is_none()) {
            return Some(Msg::new([
                "the clock is not there yet (loading, or in a menu?)",
                "el reloj todavía no está (¿está cargando o en un menú?)",
                "o relógio ainda não está disponível (carregando, ou em um menu?)",
            ]));
        }
        None
    }

    pub fn set_clock(&mut self, h: i32, m: i32) -> Result<(), Msg> {
        if let Some(why) = self.clock_blocker() {
            return Err(why);
        }
        let (ha, ma) = (self.a("hour").unwrap_or(0), self.a("minute").unwrap_or(0));
        if !(write(ha, &h.to_le_bytes()) && write(ma, &m.to_le_bytes())) {
            return Err(Msg::new(["could not write the clock", "no pude escribir el reloj", "não consegui escrever o relógio"]));
        }
        if self.held.is_some() {
            self.held = Some((h, m));
        }
        self.clock = Some((h, m));
        Ok(())
    }

    /// A one-line summary, for `status` and state.txt.
    pub fn state_line(&self) -> String {
        let pos = self.pos.map(|p| format!("{:.2} {:.2} {:.2}", p[0], p[1], p[2])).unwrap_or_else(|| "-".into());
        let clock = self.clock.map(|(h, m)| format!("{h:02}:{m:02}")).unwrap_or_else(|| "-".into());
        let phase = match self.phase {
            Phase::NoOffsets => "no-offsets",
            Phase::NoPlayer => "no-player",
            Phase::Settling { .. } => "settling",
            Phase::NeedMove { .. } => "need-move",
            Phase::Ready => "ready",
        };
        let flag = |b: Option<bool>| match b {
            Some(true) => "1",
            Some(false) => "0",
            None => "-",
        };
        format!(
            "build={} phase={phase} focus={} pos={pos} clock={clock} held={} respawns={} vehicle={} plan={} god={} nofall={} stamina={} ammo={} knock={} cutscene={}",
            self.build,
            u8::from(has_focus(self.game)),
            u8::from(self.held.is_some()),
            self.respawns_seen,
            match self.vehicle {
                Some(true) => "1",
                Some(false) => "0",
                None => "-",
            },
            crate::plan::status_word(),
            u8::from(self.god),
            u8::from(self.no_fall),
            u8::from(self.stamina.on || (self.god && self.has("stamina"))),
            u8::from(self.ammo.on),
            u8::from(self.knock || (self.god && self.has("knock_flag"))),
            flag(self.cutscene)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_applies_to_its_build_only() {
        let text = "menu_key = F6\n# a comment\n[aaaa]\nplace = img+0x10\n[bbbb]\nplace = img+0x20\nhour = 0x30\n";
        let (mine, global) = parse_offsets(text, "bbbb");
        let mine = mine.expect("a section for bbbb");
        assert_eq!(mine.addr(0x1000, "place"), Some(0x1020));
        assert_eq!(mine.num("hour"), Some(0x30));
        assert_eq!(global.get("menu_key").map(String::as_str), Some("F6"));
        assert!(parse_offsets(text, "cccc").0.is_none());
    }

    #[test]
    fn comments_end_a_line() {
        let text = "; a note\n[aaaa]\nplace = img+0x10   ; the placing routine\nhour = img+0x20 # the clock\n";
        let mine = parse_offsets(text, "aaaa").0.expect("a section");
        assert_eq!(mine.addr(0x1000, "place"), Some(0x1010));
        assert_eq!(mine.addr(0x1000, "hour"), Some(0x1020));
    }

    #[test]
    fn patched_images_count_as_their_build() {
        assert_eq!(build_of("b99f876b74d4a77f"), "b99f876b74d4a77f");
        assert_eq!(build_of("B99F876B74D4A77F-p0123abcd"), "b99f876b74d4a77f");
    }

    #[test]
    fn every_built_in_build_has_every_key() {
        for known in BUILT_IN {
            assert_eq!(known.build.len(), 16);
            assert!(known.build.bytes().all(|b| b.is_ascii_hexdigit()));
            let o = Offsets { map: known.keys.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect() };
            assert_eq!(o.missing(), Vec::<&str>::new(), "{}", known.build);
            assert!(o.addr(0x1000, "place").is_some_and(|a| a > 0x1000));
            assert_eq!(o.addrs(0x1000, "player").len(), 3);
        }
    }

    /// A fake memory: u64 words at addresses.
    fn words(w: &[(u64, u64)]) -> impl Fn(u64) -> Option<u64> + '_ {
        |a| w.iter().find(|(at, _)| *at == a).map(|(_, v)| *v)
    }

    #[test]
    fn plain_addresses_read_no_memory() {
        let none = |_| -> Option<u64> { panic!("a plain address reads nothing") };
        assert_eq!(resolve(0x1000, "img+0x10", none), Some(0x1010));
        assert_eq!(resolve(0x1000, " 0x2000 ", none), Some(0x2000));
        assert_eq!(resolve(0x1000, "2000", none), Some(0x2000));
        assert_eq!(resolve(0x1000, "", none), None);
        assert_eq!(resolve(0x1000, "img+", none), None);
        assert_eq!(resolve(0x1000, "img+0xzz", none), None);
    }

    #[test]
    fn pointer_chains_read_each_hop() {
        let mem = [(0x1234 + 0x1000, 0x5000), (0x5010, 0x9000)];
        let read = words(&mem);
        assert_eq!(resolve(0x1000, "img+0x1234->0x10", &read), Some(0x5010));
        assert_eq!(resolve(0x1000, "img+0x1234->0x10->0x48", &read), Some(0x9048));
        assert_eq!(resolve(0x1000, "img+0x1234 -> 0x10 -> 0x48", &read), Some(0x9048));
        assert_eq!(resolve(0x1000, "img+0x1234->0x0", &read), Some(0x5000));
        // A chain from a plain address.
        assert_eq!(resolve(0x1000, "0x5010->0x8", &read), Some(0x9008));
    }

    #[test]
    fn a_chain_may_start_at_the_player() {
        let mem = [(0x7000 + 0x40, 0x9000)];
        let read = words(&mem);
        let bases = |entity: u64| move |name: &str| match name {
            "img" => Some(0x1000),
            "player" => Some(entity),
            _ => None,
        };
        assert_eq!(resolve_from(bases(0x7000), "player+0xc8", &read), Some(0x70c8));
        assert_eq!(resolve_from(bases(0x7000), "player+0x40->0x10", &read), Some(0x9010));
        assert_eq!(resolve_from(bases(0x7000), "img+0x10", &read), Some(0x1010));
        // The player not found (0), or a name that is not a start: no address.
        assert_eq!(resolve_from(bases(0), "player+0xc8", &read), None);
        assert_eq!(resolve_from(bases(0x7000), "camera+0x10", &read), None);
    }

    #[test]
    fn a_broken_chain_is_no_address() {
        let mem = [(0x2000, 0), (0x3000, 0x4000)];
        let read = words(&mem);
        // A null pointer, an unreadable one, an empty or bad offset.
        assert_eq!(resolve(0, "0x2000->0x10", &read), None);
        assert_eq!(resolve(0, "0x2500->0x10", &read), None);
        assert_eq!(resolve(0, "0x3000->", &read), None);
        assert_eq!(resolve(0, "0x3000->0xq", &read), None);
        assert_eq!(resolve(0, "0x3000->0x8->", &read), None);
    }

    #[test]
    fn a_comma_still_means_alternatives() {
        let o = Offsets { map: [("player".to_owned(), "img+0x10,img+0x20,0x30".to_owned())].into_iter().collect() };
        assert_eq!(o.addrs(0x1000, "player"), vec![0x1010, 0x1020, 0x30]);
        // A chain is one value, not three.
        let mem = [(0x1010, 0x7000)];
        let read = words(&mem);
        let parts: Vec<Option<u64>> = "img+0x10->0x8,img+0x20".split(',').map(|s| resolve(0x1000, s, &read)).collect();
        assert_eq!(parts, vec![Some(0x7008), Some(0x1020)]);
    }

    #[test]
    fn spot_names_are_one_word() {
        assert_eq!(clean_name("  mi casa nueva "), "mi-casa-nueva");
        assert_eq!(clean_name("a/b\\c:d"), "abcd");
        assert_eq!(clean_name("salida_casa"), "salida_casa");
        assert_eq!(clean_name(&"x".repeat(40)).len(), 24);
    }

    #[test]
    fn default_spots_are_for_a_built_in_build() {
        for (build, spots) in DEFAULT_SPOTS {
            assert!(BUILT_IN.iter().any(|k| k.build == *build));
            for (name, _, _) in *spots {
                assert_eq!(clean_name(name), *name);
            }
        }
    }

    #[test]
    fn places_keep_the_camera_when_they_have_one() {
        let spots = parse_spots("# x\ncasa = 1 2 3\nporche = 4 5 6 -90.5 12\nbad = 1 2\n");
        assert_eq!(spots.len(), 2);
        assert_eq!(spots[0], Spot { name: "casa".into(), pos: [1.0, 2.0, 3.0], view: None, dist: None });
        assert_eq!(spots[1].view, Some([-90.5, 12.0]));
        assert_eq!(spots[1].dist, None);
    }

    #[test]
    fn places_keep_the_camera_distance_when_saved_with_one() {
        let spots = parse_spots("rocas = 1 2 3 45 -5 4.25\n");
        assert_eq!(spots[0].view, Some([45.0, -5.0]));
        assert_eq!(spots[0].dist, Some(4.25));
        let line = spot_line(&spots[0]);
        assert_eq!(line, "rocas = 1.00 2.00 3.00 45.0 -5.0 4.25\n");
        assert_eq!(parse_spots(&line), spots);
        // A distance without a camera is not written: the line stays one the parser reads.
        let lone = Spot { view: None, ..spots[0].clone() };
        assert_eq!(spot_line(&lone), "rocas = 1.00 2.00 3.00\n");
    }

    #[test]
    fn a_camera_distance_is_only_believed_near_the_player() {
        assert_eq!(believable_distance([0.0, 0.0, 0.0], [3.0, 4.0, 0.0]), Some(5.0));
        assert_eq!(believable_distance([0.0, 0.0, 0.0], [0.0, 0.0, 0.05]), None);
        assert_eq!(believable_distance([0.0, 0.0, 0.0], [300.0, 0.0, 0.0]), None);
        assert_eq!(believable_distance([0.0, 0.0, 0.0], [f32::NAN, 0.0, 0.0]), None);
    }

    #[test]
    fn health_decodes_as_the_title_reads_it() {
        for key in [0u32, 0x1234_5678, 0xdead_beef, 0xffff_ffff] {
            for v in [0.0f32, 1.0, 37.5, 100.0, 250.0] {
                assert_eq!(decode_health(encode_health(v, key), key), v);
            }
        }
        // Two keys give two different words for the same value.
        assert_ne!(encode_health(100.0, 1), encode_health(100.0, 0x8000_0000));
    }

    #[test]
    fn flat_distance_ignores_height() {
        assert_eq!(flat([0.0, 0.0, 0.0], [3.0, 4.0, 100.0]), 5.0);
    }
}
