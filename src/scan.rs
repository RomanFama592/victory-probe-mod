//! Memory research: where a value lives in the running title, and a path to
//! it from the image that stays the same from run to run.
//!
//! Why scans of the data: `watch`, `trace` and `peek` need an address to
//! start from, and the DLL has four debug registers, one of them always
//! counting respawns and one kept for the teleports. What the new features
//! need (money, ammunition, the weapons held) has to be found first by what
//! it holds, as a value searched and narrowed down as it changes in the
//! game, and then by who points at it:
//!
//! * `scan <u32|i32|f32|health> <value>`, `rescan = <v> | changed |
//!   unchanged | less | more`, `scan list [n]`, `scan stop`: every
//!   committed, writable region of the process, searched 4-byte aligned;
//!   `health` decodes each place as a health segment would be (the word at
//!   `+4`, its key at `+8`, see [`game::decode_health`]), so a segment is
//!   found by the value the menu shows;
//! * `ptrs <address> [depth N] [range R]`: paths to the address from the
//!   image's writable globals, each hop a pointer plus an offset, written
//!   as the pointer chains `mod.cfg` reads (`img+0x...->0x10->0x48`, see
//!   [`game::parse`]): objects the title allocates at each load are at
//!   another address every run, the path from a global is not;
//! * `dump <address> <bytes>`: memory with what each word could be.
//!
//! Every read goes through ReadProcessMemory: a page freed or protected
//! meanwhile fails the call, not the title. Scans and pointer searches run
//! on a thread of their own, so the worker keeps ticking (state.txt, the
//! menu's commands, god mode's store) while they read gigabytes.
//!
//! Our own memory is in what is scanned: the candidates and the pointer
//! search's steps live in this process's heap. Kept plain, a list of
//! candidates for 100 is itself full of 100s, and of addresses whose high
//! halves are small numbers, so the next scan would find the list; a
//! pointer search would find its own list of targets at offset 0. They are
//! kept XOR'd with [`VEIL`], and the chunk being read is skipped.
//!
//! Left out on purpose: write-combined and uncached pages (the GPU's upload
//! memory; reading them is uncached and slow by orders of magnitude), and
//! pages the layer has write-protected for its own tracking at that moment.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOCACHE,
    PAGE_READWRITE, PAGE_WRITECOMBINE, PAGE_WRITECOPY, VirtualQuery,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::{Image, Log, game, note_line, show};

/// Most candidates kept: about 80 MB. A value as common as 0 or 1 fills it
/// long before the end of memory; the log says so.
const CAP: usize = 5_000_000;
/// Bytes read at once by a scan.
const CHUNK: usize = 1 << 20;
const PAGE: usize = 4096;
/// Bytes read at once by a rescan, around candidates close together.
const WINDOW: usize = 1 << 16;
/// Floats are equal this close (absolute), or within a millionth: a value
/// shown rounded in the game (health 37.5 kept as 37.4999) is still found.
const TOLERANCE: f32 = 0.01;
/// What our own lists are kept XOR'd with (see the module's documentation).
const VEIL: u64 = 0x9e37_79b9_7f4a_7c15;
/// Lines of `scan list` when not said.
const LIST: usize = 32;
/// Paths `ptrs` writes.
const PATHS: usize = 32;
/// Places kept per level of a pointer search: a popular object (pointed at
/// from thousands of places) would otherwise make each level slower than the last.
const LEVEL: usize = 4096;
/// A u64 below or above these is no pointer of this process.
const LOW: u64 = 0x10000;
const HIGH: u64 = 1 << 47;

/// A scan or a pointer search is running.
static BUSY: AtomicBool = AtomicBool::new(false);
/// `scan stop`: the running one ends at its next chunk.
static STOP: AtomicBool = AtomicBool::new(false);
/// The last scan's candidates; None while a rescan has them.
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

struct Found {
    kind: Kind,
    cands: Vec<Cand>,
}

// ---------------------------------------------------------------------------
// What is searched for

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    U32,
    I32,
    F32,
    /// A health segment's value, decoded; the candidate is the segment.
    Health,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "u32" => Kind::U32,
            "i32" => Kind::I32,
            "f32" => Kind::F32,
            "health" => Kind::Health,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Kind::U32 => "u32",
            Kind::I32 => "i32",
            Kind::F32 => "f32",
            Kind::Health => "health",
        }
    }

    /// A value as the bits it is kept in.
    fn value(self, s: &str) -> Option<u32> {
        match self {
            Kind::U32 => match s.strip_prefix("0x") {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => s.parse().ok(),
            },
            Kind::I32 => s.parse::<i32>().ok().map(|v| v as u32),
            Kind::F32 | Kind::Health => s.parse::<f32>().ok().filter(|v| v.is_finite()).map(f32::to_bits),
        }
    }

    /// Bytes read from a candidate.
    fn span(self) -> usize {
        match self {
            Kind::Health => 12,
            _ => 4,
        }
    }

    /// The value at the start of `b` (at least [`Kind::span`] bytes).
    fn read(self, b: &[u8]) -> u32 {
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        match self {
            Kind::Health => game::decode_health(word(4), word(8)).to_bits(),
            _ => word(0),
        }
    }

    fn same(self, a: u32, b: u32) -> bool {
        match self {
            Kind::U32 | Kind::I32 => a == b,
            Kind::F32 | Kind::Health => close(f32::from_bits(a), f32::from_bits(b)),
        }
    }

    fn order(self, a: u32, b: u32) -> Option<std::cmp::Ordering> {
        match self {
            Kind::U32 => Some(a.cmp(&b)),
            Kind::I32 => Some((a as i32).cmp(&(b as i32))),
            Kind::F32 | Kind::Health => f32::from_bits(a).partial_cmp(&f32::from_bits(b)),
        }
    }

    fn show(self, v: u32) -> String {
        match self {
            Kind::U32 => format!("{v} ({v:#x})"),
            Kind::I32 => format!("{}", v as i32),
            Kind::F32 | Kind::Health => format!("{}", f32::from_bits(v)),
        }
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= TOLERANCE.max(b.abs() * 1e-6)
}

/// How `rescan` keeps a candidate.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    Is(u32),
    Changed,
    Unchanged,
    Less,
    More,
}

impl Rule {
    fn parse(kind: Kind, w: &[&str]) -> Option<Rule> {
        Some(match w {
            ["=", v] | [v] if kind.value(v).is_some() => Rule::Is(kind.value(v)?),
            ["changed"] => Rule::Changed,
            ["unchanged"] => Rule::Unchanged,
            ["less"] => Rule::Less,
            ["more"] => Rule::More,
            _ => return None,
        })
    }

    fn keeps(self, kind: Kind, old: u32, new: u32) -> bool {
        use std::cmp::Ordering::{Greater, Less};
        match self {
            Rule::Is(v) => kind.same(new, v),
            Rule::Changed => !kind.same(new, old),
            Rule::Unchanged => kind.same(new, old),
            Rule::Less => kind.order(new, old) == Some(Less),
            Rule::More => kind.order(new, old) == Some(Greater),
        }
    }
}

/// A candidate: where, and the value last read there, both veiled.
#[derive(Clone, Copy)]
struct Cand {
    at: u64,
    last: u32,
}

impl Cand {
    fn new(at: u64, last: u32) -> Cand {
        Cand { at: at ^ VEIL, last: last ^ VEIL as u32 }
    }
    fn at(self) -> u64 {
        self.at ^ VEIL
    }
    fn last(self) -> u32 {
        self.last ^ VEIL as u32
    }
}

// ---------------------------------------------------------------------------
// The memory searched: the process, or a fake one in the tests

trait Memory {
    /// Committed, writable regions (start, size), ascending.
    fn regions(&self) -> Vec<(u64, u64)>;
    /// All of `buf` from `at`, or false.
    fn read(&self, at: u64, buf: &mut [u8]) -> bool;
}

struct Process;

impl Memory for Process {
    fn regions(&self) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut at = LOW;
        while at < HIGH {
            // SAFETY: plain call; the structure is ours.
            let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: as above; any address may be asked about.
            let n = unsafe { VirtualQuery(at as *const c_void, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
            if n == 0 {
                break;
            }
            let (start, size) = (m.BaseAddress as u64, m.RegionSize as u64);
            if m.State == MEM_COMMIT && searched(m.Protect) {
                out.push((start, size));
            }
            if start + size <= at {
                break;
            }
            at = start + size;
        }
        out
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> bool {
        let mut got = 0usize;
        // SAFETY: the system checks the range; a page that is not there fails the call.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, buf.as_mut_ptr().cast(), buf.len(), &mut got) };
        ok != 0 && got == buf.len()
    }
}

/// A page protection whose pages a scan reads (see the module's documentation).
fn searched(protect: u32) -> bool {
    let writable = PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    protect & writable != 0 && protect & (PAGE_GUARD | PAGE_NOCACHE | PAGE_WRITECOMBINE) == 0
}

/// Calls `f(at, bytes, usable)` for every chunk of `regions`: `bytes` has
/// up to `extra` bytes past the `usable` ones, so a value that starts in a
/// chunk and ends in the next is still seen. A chunk that fails (a page
/// freed meanwhile) is read again page by page. Ends early when `f` says
/// so or at `scan stop`. The bytes read.
fn each_chunk(mem: &impl Memory, regions: &[(u64, u64)], extra: usize, mut f: impl FnMut(u64, &[u8], usize) -> bool) -> u64 {
    let mut buf = vec![0u8; CHUNK + extra];
    let own = (buf.as_ptr() as u64, buf.as_ptr() as u64 + buf.len() as u64);
    let mut bytes = 0u64;
    'all: for &(start, size) in regions {
        let end = start + size;
        let mut at = start;
        while at < end {
            if STOP.load(Ordering::Relaxed) {
                break 'all;
            }
            let left = (end - at) as usize;
            let step = CHUNK.min(left);
            let len = (step + extra).min(left);
            // The buffer itself holds a copy of what was read last.
            if at < own.1 && at + len as u64 > own.0 {
                at += step as u64;
                continue;
            }
            if mem.read(at, &mut buf[..len]) {
                bytes += step as u64;
                if !f(at, &buf[..len], step) {
                    break 'all;
                }
            } else {
                let mut p = at;
                while p < at + step as u64 {
                    let left = (end - p) as usize;
                    let (step, len) = (PAGE.min(left), (PAGE + extra).min(left));
                    if mem.read(p, &mut buf[..len]) {
                        bytes += step as u64;
                        if !f(p, &buf[..len], step) {
                            break 'all;
                        }
                    }
                    p += PAGE as u64;
                }
            }
            at += step as u64;
        }
    }
    // A copy of the title's memory is not left behind in our heap.
    buf.fill(0);
    bytes
}

// ---------------------------------------------------------------------------
// Scans

/// The places of `bytes` (4-aligned, the first `usable`) that hold `want`,
/// given to `push(offset, value)` until it says stop. The kind is matched
/// once, outside the loops, which read a gigabyte or more.
fn hits(kind: Kind, want: Option<u32>, bytes: &[u8], usable: usize, mut push: impl FnMut(usize, u32) -> bool) -> bool {
    let word = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let end = usable.min((bytes.len() + 1).saturating_sub(kind.span()));
    // `any`: every place, with what it holds now, for rescans to narrow down.
    let Some(want) = want else {
        for i in (0..end).step_by(4) {
            if !push(i, kind.read(&bytes[i..i + kind.span()])) {
                return false;
            }
        }
        return true;
    };
    let w = f32::from_bits(want);
    match kind {
        Kind::U32 | Kind::I32 => {
            for i in (0..end).step_by(4) {
                if word(i) == want && !push(i, want) {
                    return false;
                }
            }
        }
        Kind::F32 => {
            for i in (0..end).step_by(4) {
                let v = word(i);
                if close(f32::from_bits(v), w) && !push(i, v) {
                    return false;
                }
            }
        }
        Kind::Health => {
            for i in (0..end).step_by(4) {
                let v = game::decode_health(word(i + 4), word(i + 8));
                if close(v, w) && !push(i, v.to_bits()) {
                    return false;
                }
            }
        }
    }
    true
}

/// A first scan: the candidates, the bytes read, and whether `cap` was reached.
fn search(mem: &impl Memory, regions: &[(u64, u64)], kind: Kind, want: Option<u32>, cap: usize) -> (Vec<Cand>, u64, bool) {
    let mut out = Vec::new();
    let mut capped = false;
    let bytes = each_chunk(mem, regions, kind.span() - 4, |at, b, usable| {
        hits(kind, want, b, usable, |i, v| {
            out.push(Cand::new(at + i as u64, v));
            capped = out.len() >= cap;
            !capped
        })
    });
    (out, bytes, capped)
}

/// The candidates `rule` keeps, read again. Candidates are in address
/// order, so those close together are read in one window: five million
/// reads of 4 bytes would be five million system calls.
fn refine(mem: &impl Memory, kind: Kind, cands: &[Cand], rule: Rule) -> Vec<Cand> {
    let span = kind.span();
    let mut buf = vec![0u8; WINDOW];
    let mut win: Option<(u64, usize)> = None;
    let mut out = Vec::new();
    for c in cands {
        if STOP.load(Ordering::Relaxed) {
            break;
        }
        let a = c.at();
        let inside = win.is_some_and(|(s, l)| a >= s && a + span as u64 <= s + l as u64);
        if !inside {
            // The window, else to the end of the candidate's page, else the candidate alone.
            let to_page = PAGE - (a as usize & (PAGE - 1));
            win = [WINDOW, to_page, span].into_iter().filter(|&l| l >= span).find(|&l| mem.read(a, &mut buf[..l])).map(|l| (a, l));
        }
        let Some((s, _)) = win else { continue };
        let off = (a - s) as usize;
        let v = kind.read(&buf[off..off + span]);
        if rule.keeps(kind, c.last(), v) {
            out.push(Cand::new(a, v));
        }
    }
    buf.fill(0);
    out
}

// ---------------------------------------------------------------------------
// Pointer paths

/// A place on a path: its address (veiled), the offset from the pointer it
/// holds to its parent, and the parent (`NONE`: the target).
struct Node {
    at: u64,
    off: u32,
    parent: u32,
}

const NONE: u32 = u32::MAX;

impl Node {
    fn new(at: u64, off: u32, parent: u32) -> Node {
        Node { at: at ^ VEIL, off, parent }
    }
    fn at(&self) -> u64 {
        self.at ^ VEIL
    }
}

/// A path: the global it starts from, then the offset after each pointer.
type Path = (u64, Vec<u32>);

/// Paths to `target` from a place in `data` (the image's writable
/// regions), breadth first, so the shortest come first: each level is one
/// pass over `regions` for the u64 words that point at most `range` bytes
/// before a place of the level before. `say` gets a line per level.
fn pointer_paths(mem: &impl Memory, regions: &[(u64, u64)], data: &[(u64, u64)], target: u64, depth: usize, range: u64, mut say: impl FnMut(String)) -> Vec<Path> {
    let in_data = |a: u64| data.iter().any(|&(s, n)| a >= s && a < s + n);
    let mut paths: Vec<Path> = Vec::new();
    if !(LOW..HIGH).contains(&target) {
        return paths;
    }
    let mut nodes = vec![Node::new(target, 0, NONE)];
    let mut seen: HashSet<u64> = HashSet::from([target ^ VEIL]);
    if in_data(target) {
        paths.push((target, Vec::new()));
    }
    let mut level = 0..1;
    for d in 1..=depth {
        if level.is_empty() || paths.len() >= PATHS || STOP.load(Ordering::Relaxed) {
            break;
        }
        // Which places a value may reach, by 4 KB page; and a bitmap of the
        // 1 MB granules among them, so that most words cost one bit test.
        let mut by_page: HashMap<u64, Vec<u32>> = HashMap::new();
        let mut coarse = vec![0u64; 1 << 21];
        for i in level.clone() {
            let t = nodes[i].at();
            let lo = t.saturating_sub(range);
            for g in (lo >> 12)..=(t >> 12) {
                by_page.entry(g).or_default().push(i as u32);
            }
            for g in (lo >> 20)..=(t >> 20) {
                coarse[(g >> 6) as usize] |= 1 << (g & 63);
            }
        }
        let mut next: Vec<Node> = Vec::new();
        let mut dropped = 0usize;
        each_chunk(mem, regions, 0, |at, b, usable| {
            for (k, w) in b[..usable].as_chunks::<8>().0.iter().enumerate() {
                let v = u64::from_le_bytes(*w);
                if !(LOW..HIGH).contains(&v) || coarse[(v >> 26) as usize] & (1 << ((v >> 20) & 63)) == 0 {
                    continue;
                }
                let Some(list) = by_page.get(&(v >> 12)) else { continue };
                let loc = at + 8 * k as u64;
                let Some(&i) = list.iter().find(|&&i| {
                    let t = nodes[i as usize].at();
                    v <= t && t - v <= range
                }) else {
                    continue;
                };
                if !seen.insert(loc ^ VEIL) {
                    continue;
                }
                let off = (nodes[i as usize].at() - v) as u32;
                if in_data(loc) {
                    if paths.len() < PATHS {
                        let mut offs = vec![off];
                        let mut j = i as usize;
                        while nodes[j].parent != NONE {
                            offs.push(nodes[j].off);
                            j = nodes[j].parent as usize;
                        }
                        paths.push((loc, offs));
                    }
                } else if d < depth && next.len() < LEVEL {
                    next.push(Node::new(loc, off, i));
                } else if d < depth {
                    dropped += 1;
                }
            }
            true
        });
        let kept = if dropped > 0 { format!(" ({dropped} more not followed)") } else { String::new() };
        say(format!("ptrs: level {d}: {} places to follow{kept}, {} paths so far", next.len(), paths.len()));
        let start = nodes.len();
        nodes.extend(next);
        level = start..nodes.len();
    }
    paths.truncate(PATHS);
    paths
}

/// A path as `mod.cfg` reads it: `img+0x...->0x..->0x..`.
fn path_text(base: u64, (at, offs): &Path) -> String {
    let mut s = format!("img+{:#x}", at - base);
    for o in offs {
        s.push_str(&format!("->{o:#x}"));
    }
    s
}

// ---------------------------------------------------------------------------
// Dumps

/// What 8 bytes could be: the two u32 halves, the halves as floats when
/// they look like ones, and a pointer (into the image as `img+0x...`, else
/// when `points` says it reaches readable memory).
fn dump_notes(b: [u8; 8], img: (u64, u64), points: impl Fn(u64) -> bool) -> String {
    let q = u64::from_le_bytes(b);
    let lo = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let hi = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    let mut s = format!("u32 {lo} {hi}");
    let float = |v: u32| {
        let f = f32::from_bits(v);
        if f.is_finite() && (1e-4..=1e7).contains(&f.abs()) { format!("{f}") } else { "-".into() }
    };
    if [lo, hi].iter().any(|&v| float(v) != "-") {
        s.push_str(&format!("  f {} {}", float(lo), float(hi)));
    }
    if q >= img.0 && q < img.0 + img.1 {
        s.push_str(&format!("  -> img+{:#x}", q - img.0));
    } else if (LOW..HIGH).contains(&q) && points(q) {
        s.push_str(&format!("  q {q:#x}"));
    }
    s
}

fn dump(img: &Image, log: &mut Log, a: u64, bytes: u64) {
    for k in 0..bytes.div_ceil(8) {
        let at = a + 8 * k;
        match game::read::<8>(at) {
            Some(b) => {
                let hex: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
                log.line(&format!("dump {}: {}  {}", show(img, at), hex.join(" "), dump_notes(b, (img.base, img.size), |q| game::read::<1>(q).is_some())));
            }
            None => {
                log.line(&format!("dump {}: not readable", show(img, at)));
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The commands

/// Clears [`BUSY`] when the thread ends, even by a panic.
struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

/// Runs `job` on a thread of its own, unless one already runs.
fn spawn(log: &mut Log, name: &str, job: impl FnOnce() + Send + 'static) {
    if BUSY.swap(true, Ordering::AcqRel) {
        log.line(&format!("{name}: a scan or a pointer search is running (scan stop ends it)"));
        return;
    }
    STOP.store(false, Ordering::Release);
    let started = std::thread::Builder::new().name("victory-probe-scan".into()).spawn(move || {
        let _busy = Busy;
        job();
    });
    if started.is_err() {
        BUSY.store(false, Ordering::Release);
        log.line(&format!("{name}: could not start a thread"));
    }
}

fn mb(bytes: u64) -> u64 {
    bytes >> 20
}

/// A number, decimal or `0x` hexadecimal.
fn number(s: &str) -> Option<u64> {
    match s.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

/// Where `near` points: an address as `mod.cfg` writes them, or the
/// player's object (`player`: its entity, `object`: the object the globals
/// gave, `store`: its health store) as the trainer last found them.
fn near_address(img: &Image, s: &str) -> Option<u64> {
    let st = || game::snapshot();
    match s {
        "player" => st().map(|s| s.entity),
        "object" => st().map(|s| s.object()),
        "store" => st().map(|s| s.store),
        _ => crate::parse_addr(img, s),
    }
    .filter(|&a| a != 0)
}

/// The parts of `regions` between `from` and `to`.
fn clip(regions: &[(u64, u64)], from: u64, to: u64) -> Vec<(u64, u64)> {
    regions
        .iter()
        .filter_map(|&(s, n)| {
            let (a, b) = (s.max(from) & !3, (s + n).min(to));
            (a < b).then_some((a, b - a))
        })
        .collect()
}

/// `scan`, `rescan`, `ptrs` and `dump`.
pub(crate) fn command(img: &Image, log: &mut Log, w: &[&str]) {
    let usage = "scan <u32|i32|f32|health> <value|any> [near <address|player|object|store> <bytes>] | scan list [n] | scan stop | rescan = <v> | changed | unchanged | less | more | ptrs <address> [depth N] [range R] | dump <address> <bytes>";
    match w {
        ["scan", "stop"] => {
            let running = BUSY.load(Ordering::Acquire);
            STOP.store(true, Ordering::Release);
            log.line(if running { "scan: stop asked" } else { "scan: nothing is running" });
        }
        ["scan", "list", rest @ ..] => {
            let n = rest.first().and_then(|n| n.parse::<usize>().ok()).unwrap_or(LIST);
            let found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
            let Some(f) = found.as_ref() else {
                log.line(if BUSY.load(Ordering::Acquire) { "scan: a rescan is running" } else { "scan: no scan yet" });
                return;
            };
            log.line(&format!("scan: {} {} candidates, the first {}:", f.cands.len(), f.kind.name(), n.min(f.cands.len())));
            for c in f.cands.iter().take(n) {
                let now = match f.kind {
                    Kind::Health => game::read::<12>(c.at()).map(|b| f.kind.read(&b)),
                    _ => game::read::<4>(c.at()).map(|b| f.kind.read(&b)),
                };
                let now = now.map(|v| f.kind.show(v)).unwrap_or_else(|| "not readable".into());
                log.line(&format!("  {}: {} (last {})", show(img, c.at()), now, f.kind.show(c.last())));
            }
        }
        ["scan", kind, value, rest @ ..] => {
            let Some(kind) = Kind::parse(kind) else { return log.line(usage) };
            let want = match *value {
                "any" => None,
                v => match kind.value(v) {
                    Some(w) => Some(w),
                    None => return log.line(&format!("scan: not a {} value: {value}", kind.name())),
                },
            };
            let mut regions = Process.regions();
            let mut around = String::new();
            match rest {
                [] if want.is_none() => return log.line("scan <kind> any needs near <address|player|object|store> <bytes>: all of memory would be billions of places"),
                [] => {}
                ["near", at, bytes] => {
                    let Some(at) = near_address(img, at) else { return log.line(&format!("scan: no address for {at} now")) };
                    let Some(bytes) = number(bytes).filter(|&b| b > 0) else { return log.line("scan: near <address> <bytes>") };
                    regions = clip(&regions, at.saturating_sub(bytes), at.saturating_add(bytes));
                    around = format!(" near {} (+-{bytes:#x})", show(img, at));
                }
                _ => return log.line(usage),
            }
            let total: u64 = regions.iter().map(|r| r.1).sum();
            let what = want.map_or_else(|| "any value".to_owned(), |w| kind.show(w));
            let unit = if total >= 1 << 20 { format!("{} MB", mb(total)) } else { format!("{} KB", total >> 10) };
            log.line(&format!("scan: {} {what}{around} in {unit} of writable memory ({} regions), on a thread of its own", kind.name(), regions.len()));
            spawn(log, "scan", move || {
                let t = Instant::now();
                let (cands, bytes, capped) = search(&Process, &regions, kind, want, CAP);
                let n = cands.len();
                *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some(Found { kind, cands });
                let why = if capped {
                    format!(" (capped at {CAP}: the rest of memory was not searched; a less common value finds fewer)")
                } else if STOP.load(Ordering::Relaxed) {
                    " (stopped)".into()
                } else {
                    String::new()
                };
                note_line(&format!("scan: done, {n} candidates in {:.1} s, {} MB read{why}", t.elapsed().as_secs_f32(), mb(bytes)));
            });
        }
        ["rescan", rest @ ..] => {
            let kind = match FOUND.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                Some(f) => f.kind,
                None => return log.line(if BUSY.load(Ordering::Acquire) { "rescan: a scan is running" } else { "rescan: no scan yet" }),
            };
            let Some(rule) = Rule::parse(kind, rest) else { return log.line(&format!("rescan = <{}> | changed | unchanged | less | more", kind.name())) };
            spawn(log, "rescan", move || {
                let t = Instant::now();
                let Some(old) = FOUND.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
                let cands = refine(&Process, kind, &old.cands, rule);
                let (before, n) = (old.cands.len(), cands.len());
                // What `scan stop` cut short keeps the old list, not a half of it.
                let stopped = STOP.load(Ordering::Relaxed);
                *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some(if stopped { old } else { Found { kind, cands } });
                let how = if stopped { ", stopped: the old list kept".to_owned() } else { String::new() };
                note_line(&format!("rescan: done, {n} of {before} candidates kept in {:.1} s{how}", t.elapsed().as_secs_f32()));
            });
        }
        ["ptrs", addr, rest @ ..] => {
            let Some(target) = crate::parse_addr(img, addr) else { return log.line(&format!("not an address: {addr}")) };
            let (mut depth, mut range) = (3usize, 0x400u64);
            let mut it = rest.iter();
            while let Some(k) = it.next() {
                let v = it.next().and_then(|v| match v.strip_prefix("0x") {
                    Some(h) => u64::from_str_radix(h, 16).ok(),
                    None => v.parse().ok(),
                });
                match (*k, v) {
                    ("depth", Some(v)) => depth = (v as usize).clamp(1, 6),
                    ("range", Some(v)) => range = v.clamp(8, 0x10000),
                    _ => return log.line("ptrs <address> [depth N (1-6, 3)] [range R (0x400, up to 0x10000)]"),
                }
            }
            let regions = Process.regions();
            let data: Vec<(u64, u64)> = regions.iter().copied().filter(|&(s, _)| s >= img.base && s < img.base + img.size).collect();
            if data.is_empty() {
                return log.line("ptrs: the image has no writable region");
            }
            log.line(&format!("ptrs: paths to {} from the image's globals ({} KB), depth {depth}, range {range:#x}, on a thread of its own", show(img, target), data.iter().map(|r| r.1).sum::<u64>() >> 10));
            let base = img.base;
            spawn(log, "ptrs", move || {
                let t = Instant::now();
                let paths = pointer_paths(&Process, &regions, &data, target, depth, range, |s| note_line(&s));
                for p in &paths {
                    note_line(&format!("  {}", path_text(base, p)));
                }
                let stopped = if STOP.load(Ordering::Relaxed) { " (stopped)" } else { "" };
                note_line(&format!("ptrs: done, {} paths in {:.1} s{stopped}", paths.len(), t.elapsed().as_secs_f32()));
            });
        }
        ["dump", addr, bytes] => {
            let Some(a) = crate::parse_addr(img, addr) else { return log.line(&format!("not an address: {addr}")) };
            let n = match bytes.strip_prefix("0x") {
                Some(h) => u64::from_str_radix(h, 16).ok(),
                None => bytes.parse().ok(),
            };
            let Some(n) = n.filter(|&n| n > 0) else { return log.line("dump <address> <bytes> (up to 4096)") };
            dump(img, log, a, n.min(4096));
        }
        _ => log.line(usage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake process: regions of bytes at addresses well away from where
    /// the test's own heap could be.
    struct Fake(Vec<(u64, Vec<u8>)>);

    const AT: u64 = 0x6000_0000_0000;

    impl Fake {
        fn put(&mut self, at: u64, b: &[u8]) {
            let (s, r) = self.0.iter_mut().find(|(s, r)| at >= *s && at + b.len() as u64 <= *s + r.len() as u64).expect("inside a region");
            let o = (at - *s) as usize;
            r[o..o + b.len()].copy_from_slice(b);
        }
        fn put_u64(&mut self, at: u64, v: u64) {
            self.put(at, &v.to_le_bytes());
        }
    }

    impl Memory for Fake {
        fn regions(&self) -> Vec<(u64, u64)> {
            self.0.iter().map(|(s, r)| (*s, r.len() as u64)).collect()
        }
        fn read(&self, at: u64, buf: &mut [u8]) -> bool {
            let Some((s, r)) = self.0.iter().find(|(s, r)| at >= *s && at + buf.len() as u64 <= *s + r.len() as u64) else { return false };
            let o = (at - s) as usize;
            buf.copy_from_slice(&r[o..o + buf.len()]);
            true
        }
    }

    fn addrs(c: &[Cand]) -> Vec<u64> {
        c.iter().map(|c| c.at()).collect()
    }

    #[test]
    fn values_are_read_as_their_kind() {
        assert_eq!(Kind::parse("u32"), Some(Kind::U32));
        assert_eq!(Kind::parse("health"), Some(Kind::Health));
        assert_eq!(Kind::parse("f64"), None);
        assert_eq!(Kind::U32.value("0x10"), Some(16));
        assert_eq!(Kind::U32.value("-1"), None);
        assert_eq!(Kind::I32.value("-1"), Some(u32::MAX));
        assert_eq!(Kind::F32.value("2.5"), Some(2.5f32.to_bits()));
        assert_eq!(Kind::F32.value("nan"), None);
        assert!(Kind::F32.same(37.4999f32.to_bits(), 37.5f32.to_bits()));
        assert!(!Kind::F32.same(37.4f32.to_bits(), 37.5f32.to_bits()));
        assert!(!Kind::F32.same(f32::NAN.to_bits(), f32::NAN.to_bits()));
    }

    #[test]
    fn rescan_rules() {
        let k = Kind::I32;
        let v = |x: i32| x as u32;
        assert_eq!(Rule::parse(k, &["=", "-5"]), Some(Rule::Is(v(-5))));
        assert_eq!(Rule::parse(k, &["7"]), Some(Rule::Is(7)));
        assert_eq!(Rule::parse(k, &["less"]), Some(Rule::Less));
        assert_eq!(Rule::parse(k, &["=", "x"]), None);
        assert_eq!(Rule::parse(k, &[]), None);
        assert!(Rule::Less.keeps(k, v(1), v(-3)));
        assert!(!Rule::Less.keeps(Kind::U32, 1, u32::MAX));
        assert!(Rule::More.keeps(Kind::U32, 1, u32::MAX));
        assert!(Rule::Changed.keeps(k, 1, 2));
        assert!(Rule::Unchanged.keeps(Kind::F32, 1.0f32.to_bits(), 1.001f32.to_bits()));
        assert!(Rule::Is(100.0f32.to_bits()).keeps(Kind::Health, 0, 99.995f32.to_bits()));
    }

    #[test]
    fn our_own_lists_do_not_hold_the_values_they_list() {
        let c = Cand::new(0x1d2_3456_7890, 100);
        assert_eq!((c.at(), c.last()), (0x1d2_3456_7890, 100));
        assert_ne!(c.last, 100);
        assert_ne!(c.at >> 32, 0x1d2);
        assert_ne!(Node::new(0x1d2_3456_7890, 0, NONE).at, 0x1d2_3456_7890);
    }

    #[test]
    fn any_value_near_a_place_keeps_every_word_there_and_rescans_narrow_it() {
        let mut m = Fake(vec![(AT, vec![0; 0x100]), (AT + 0x10000, vec![0; 0x40])]);
        m.put(AT + 0x80, &50.0f32.to_le_bytes());
        let near = clip(&m.regions(), AT + 0x80 - 0x10, AT + 0x80 + 0x10);
        assert_eq!(near, vec![(AT + 0x70, 0x20)]);
        let (c, _, capped) = search(&m, &near, Kind::F32, None, CAP);
        assert_eq!((c.len(), capped), (8, false));
        // The stamina drops while running: only that place is kept.
        m.put(AT + 0x80, &31.5f32.to_le_bytes());
        assert_eq!(addrs(&refine(&m, Kind::F32, &c, Rule::Less)), vec![AT + 0x80]);
        assert_eq!(refine(&m, Kind::F32, &c, Rule::Unchanged).len(), 7);
        assert!(clip(&m.regions(), AT + 0x200, AT + 0x300).is_empty());
    }

    #[test]
    fn a_scan_finds_each_kind() {
        let mut m = Fake(vec![(AT, vec![0; 0x100]), (AT + 0x10000, vec![0; 0x40])]);
        m.put(AT + 0x10, &1234u32.to_le_bytes());
        m.put(AT + 0x10000 + 0x3c, &1234u32.to_le_bytes());
        m.put(AT + 0x20, &(-7i32).to_le_bytes());
        m.put(AT + 0x30, &99.999f32.to_le_bytes());
        // A health segment at +0x40: its word at +4, the key at +8.
        let key = 0xdead_beef;
        m.put(AT + 0x44, &game::encode_health(250.0, key).to_le_bytes());
        m.put(AT + 0x48, &key.to_le_bytes());
        let r = m.regions();
        let (c, bytes, capped) = search(&m, &r, Kind::U32, Some(1234), CAP);
        assert_eq!((addrs(&c), bytes, capped), (vec![AT + 0x10, AT + 0x1003c], 0x140, false));
        assert_eq!(addrs(&search(&m, &r, Kind::I32, Some((-7i32) as u32), CAP).0), vec![AT + 0x20]);
        let c = search(&m, &r, Kind::F32, Some(100.0f32.to_bits()), CAP).0;
        assert_eq!(addrs(&c), vec![AT + 0x30]);
        assert_eq!(c[0].last(), 99.999f32.to_bits());
        assert_eq!(addrs(&search(&m, &r, Kind::Health, Some(250.0f32.to_bits()), CAP).0), vec![AT + 0x40]);
    }

    #[test]
    fn a_value_across_two_chunks_is_found() {
        let mut m = Fake(vec![(AT, vec![0; CHUNK + 0x40])]);
        let key = 0x1234_5678;
        // A segment whose word ends one chunk and whose key starts the next.
        let seg = AT + CHUNK as u64 - 8;
        m.put(seg + 4, &game::encode_health(80.0, key).to_le_bytes());
        m.put(seg + 8, &key.to_le_bytes());
        let r = m.regions();
        assert_eq!(addrs(&search(&m, &r, Kind::Health, Some(80.0f32.to_bits()), CAP).0), vec![seg]);
    }

    #[test]
    fn a_scan_stops_at_its_cap() {
        let m = Fake(vec![(AT, vec![0; 0x100])]);
        let (c, _, capped) = search(&m, &m.regions(), Kind::U32, Some(0), 10);
        assert_eq!((c.len(), capped), (10, true));
    }

    #[test]
    fn a_rescan_rereads_and_filters() {
        let mut m = Fake(vec![(AT, vec![0; 0x100]), (AT + 0x20000, vec![0; 0x10])]);
        for a in [AT, AT + 0x8, AT + 0xf0, AT + 0x20000] {
            m.put(a, &10u32.to_le_bytes());
        }
        let c = search(&m, &m.regions(), Kind::U32, Some(10), CAP).0;
        assert_eq!(c.len(), 4);
        m.put(AT + 0x8, &9u32.to_le_bytes());
        m.put(AT + 0x20000, &12u32.to_le_bytes());
        assert_eq!(addrs(&refine(&m, Kind::U32, &c, Rule::Unchanged)), vec![AT, AT + 0xf0]);
        assert_eq!(addrs(&refine(&m, Kind::U32, &c, Rule::Less)), vec![AT + 0x8]);
        let more = refine(&m, Kind::U32, &c, Rule::More);
        assert_eq!((addrs(&more), more[0].last()), (vec![AT + 0x20000], 12));
        assert_eq!(addrs(&refine(&m, Kind::U32, &c, Rule::Is(9))), vec![AT + 0x8]);
        // A region that went away takes its candidates with it.
        m.0.pop();
        assert_eq!(refine(&m, Kind::U32, &c, Rule::Changed).len(), 1);
    }

    #[test]
    fn pointer_paths_come_from_the_image_shortest_first() {
        let (img, heap_a, heap_b) = (AT, AT + 0x10_0000, AT + 0x20_0000);
        let mut m = Fake(vec![(img, vec![0; 0x100]), (heap_a, vec![0; 0x100]), (heap_b, vec![0; 0x100])]);
        let target = heap_b + 0x48;
        // img+0x40 -> A; A+0x18 holds B; and img+0x80 -> B directly.
        m.put_u64(img + 0x40, heap_a);
        m.put_u64(heap_a + 0x18, heap_b);
        m.put_u64(img + 0x80, heap_b);
        // B points at itself: no loop.
        m.put_u64(heap_b + 0x8, heap_b);
        let r = m.regions();
        let data = [(img, 0x100)];
        let p = pointer_paths(&m, &r, &data, target, 3, 0x400, |_| {});
        let texts: Vec<String> = p.iter().map(|p| path_text(img, p)).collect();
        assert_eq!(texts, ["img+0x80->0x48", "img+0x40->0x18->0x48"]);
        // Too shallow, or a range too short for the last hop.
        assert_eq!(pointer_paths(&m, &r, &data, target, 1, 0x400, |_| {}).len(), 1);
        assert!(pointer_paths(&m, &r, &data, target, 3, 0x40, |_| {}).is_empty());
        // A global itself is a path of no hops.
        let own = pointer_paths(&m, &r, &data, img + 0x10, 1, 0x400, |_| {});
        assert_eq!(path_text(img, &own[0]), "img+0x10");
    }

    #[test]
    fn paths_read_back_as_chains() {
        let (img, a, b) = (AT, AT + 0x10_0000, AT + 0x20_0000);
        let mut m = Fake(vec![(img, vec![0; 0x100]), (a, vec![0; 0x100]), (b, vec![0; 0x100])]);
        m.put_u64(img + 0x40, a);
        m.put_u64(a + 0x18, b);
        let p = pointer_paths(&m, &m.regions(), &[(img, 0x100)], b + 0x48, 3, 0x400, |_| {});
        let text = path_text(img, &p[0]);
        assert_eq!(text, "img+0x40->0x18->0x48");
        // Read back through the fake memory the way mod.cfg's values are.
        let read = |at: u64| {
            let mut buf = [0u8; 8];
            m.read(at, &mut buf).then(|| u64::from_le_bytes(buf))
        };
        assert_eq!(game::resolve(img, &text, read), Some(b + 0x48));
    }

    #[test]
    fn dumps_say_what_a_word_could_be() {
        let img = (0x7ff6_0000_0000, 0x100_0000);
        let all = |_| true;
        assert_eq!(dump_notes(0x7ff6_0012_3450u64.to_le_bytes(), img, all), "u32 1193040 32758  -> img+0x123450");
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&1.5f32.to_le_bytes());
        b[4..].copy_from_slice(&7u32.to_le_bytes());
        // As a u64 it would be an address, but not one that reads.
        assert_eq!(dump_notes(b, img, |_| false), format!("u32 {} 7  f 1.5 -", 1.5f32.to_bits()));
        assert_eq!(dump_notes(0x1d2_3456_7890u64.to_le_bytes(), img, all), "u32 878082192 466  q 0x1d234567890");
        assert_eq!(dump_notes([0; 8], img, all), "u32 0 0");
    }
}
