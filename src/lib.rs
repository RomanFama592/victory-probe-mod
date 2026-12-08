//! victory-probe-mod: a mod DLL (`%LOCALAPPDATA%\victory\mods`) for
//! unattended test runs: a trainer (teleport to saved places, the world
//! clock) with an F4 menu over the game and the same actions as commands
//! for scripts, and the tools it was found with (watch who writes a word of
//! the title's memory). docs/guide.md is the user's guide.
//!
//! Why a DLL: watching who writes a word of the title's memory with a
//! debugger (cdb's `ba w4`) works, but every first-chance access violation
//! the layer takes for its own page tracking then goes through the debugger,
//! and the title drops to about 0.1 fps (measured 2026-11-29, RTX 4060 Ti,
//! Ryzen 9 5900X): a write that does not happen in the first frame is not
//! caught in any useful time, and ending the debugger without detaching
//! froze the title twice. A hardware breakpoint taken by a vectored handler
//! in the process costs microseconds instead. Writing the player's position
//! from outside does not move them either (the title takes a write as a move
//! with a collision sweep, and snaps back): the teleport has to be the
//! title's own routine, called on one of its threads.
//!
//! What it does: a thread of its own waits for the title's image (the
//! loader's `victory-image-*` module, the largest), then runs the commands
//! appended to `%LOCALAPPDATA%\victory\probe\mod.txt` (and those the menu
//! gives) and writes what it does to `mod-log.txt` beside it, in English.
//! No title code is changed: everything goes through the four debug
//! registers (one counts the respawn routine's calls for the whole run, one
//! is taken for an instant by each teleport, two are left for `watch`).
//!
//! The trainer (game.rs: offsets, conditions; overlay.rs: the menu; text.rs:
//! its languages):
//!
//! * `goto <spot>` | `goto <x> <y> <z>`: teleports the player, only when it
//!   can work (see game.rs), and checks that the title took it;
//! * `save <name>`, `forget <name>`: places kept in `spots.cfg`;
//! * `hour <h>[:<mm>]`, `freeze on|off`: the world clock;
//! * `view` (where the camera looks, to the log), `view <yaw> <pitch>`
//!   (turns it there with the right stick; a saved place keeps its camera
//!   and a teleport there turns it back);
//! * `god on|off`: no damage to the player (see `god_fatal` and `god_hit`:
//!   two execute breakpoints that turn the player's damage into none),
//!   `nofall on|off`: no damage from falls only (the first of the two, for
//!   events of the fall's type), and `health` (the player's health,
//!   decoded, to the log);
//! * `stamina|ammo|knockdown on|off`, `money [add <n>]`, `weapons`,
//!   `vehicles`, `weapon give|equip <name|id>`, `spawn <name|id>`: the data
//!   features (features.rs), each on once the build's offsets have its keys;
//!   the calls go through `call_at_safe_point`, as the teleport does;
//! * `status` (the state, to the log), `reload` (mod.cfg and spots.cfg);
//! * `plan <file>`, `stop`: a test plan (plan.rs), checked whole, then run
//!   step by step on a thread of its own, with a screenshot (shot.rs) at
//!   the end of each measured stretch.
//!
//! `state.txt` beside the log is rewritten every second with the phase
//! (`ready`, `need-move`, `settling`, `no-player`, `no-offsets`), the focus,
//! the position and the clock, for scripts to wait on.
//!
//! The tools, for finding where things live in another build:
//!
//! * `watch <address> [len 4|8] [jump <metres>]`: a write breakpoint on the
//!   address in every thread, in the next free debug register. Each write
//!   is noted with the writing instruction, eight registers, the 16-byte
//!   vector around the address read as a position, and the call stack
//!   (unwound through the image's own unwind data), as `img+0x...` offsets.
//!   Without `jump` the first 32 writes of each watch are noted; with
//!   `jump`, only writes that move the position by more than that many
//!   metres (a teleport the title makes itself, as at a respawn), up to 32.
//! * `trace <address>`: an execute breakpoint whose runs are noted like
//!   `watch`'s writes (how god mode's places were found); `peek <address>
//!   [words]`: words of memory to the log;
//! * `guard <address>`: a write breakpoint that puts an f32 back at once
//!   when the title lowers it (for holding a plain value; the player's
//!   health is not one: see god mode).
//! * `tp <routine> <entity> <x> <y> <z> <safe point>`: the placing routine
//!   with everything given, unchecked (see `run_call`); `call <routine>
//!   [args]`: any routine with up to four arguments, unchecked.
//! * `unwatch` (all but the respawn count), `img` (the image's base and
//!   size), `stats`.
//! * `scan`, `rescan`, `ptrs`, `dump` (scan.rs): values searched for in all
//!   of the writable memory and narrowed down, pointer paths to them from
//!   the image's globals, and memory read with what each word could be;
//!   for what the debug registers cannot find without an address.
//!
//! Addresses are `img+0x1234`, `0x1d2345678`, or a pointer chain from one
//! (`img+0x1234->0x10->0x48`, game.rs). Positions are read in the
//! title's own encoding: three local floats and, in the fourth word, two
//! i16 sector indices of 32 m (x in the low half, y in the high half).
//!
//! Nothing of the title is stored here (README, "What is never stored"): only offsets
//! under our own names, per build, keyed by the build's hash (game.rs).

#![cfg(windows)]

mod features;
mod game;
mod overlay;
mod plan;
mod scan;
mod shot;
mod text;

use text::Msg;

use std::cell::UnsafeCell;
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, EXCEPTION_SINGLE_STEP, GetLastError, HANDLE, HMODULE, INVALID_HANDLE_VALUE, TRUE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, CONTEXT_DEBUG_REGISTERS_AMD64, EXCEPTION_POINTERS, GetThreadContext,
    RtlLookupFunctionEntry, RtlVirtualUnwind, SetThreadContext, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE, TH32CS_SNAPTHREAD,
    THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT,
    THREAD_QUERY_INFORMATION, THREAD_SET_CONTEXT, THREAD_SUSPEND_RESUME,
};

const EXCEPTION_CONTINUE_EXECUTION: i32 = -1;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
/// Writes noted per watch.
const MAX_NOTED: u64 = 32;
const SECTOR: f32 = 32.0;
/// How often the debug registers are set again while watching.
const REAPPLY: Duration = Duration::from_secs(3);

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // The thread starts once the loader lets go; nothing else happens here.
        let _ = std::thread::Builder::new().name("victory-probe-mod".into()).spawn(worker);
    }
    TRUE
}

// ---------------------------------------------------------------------------
// The watches: four debug registers in every thread, a vectored handler, a ring of hits

/// One debug register's watch.
struct Watch {
    /// The watched address; 0: free.
    addr: AtomicU64,
    /// An execute breakpoint (the teleport's safe point), not a write one.
    exec: AtomicBool,
    /// An execute breakpoint that only counts the calls (the title's respawn
    /// routine, game.rs): kept by `unwatch`.
    notify: AtomicBool,
    /// An execute breakpoint whose hits are noted like a watch's writes
    /// (registers and call stack): `trace`.
    trace: AtomicBool,
    /// God mode: an execute breakpoint on the title's damage routine
    /// (`health_hit`) that turns damage to the player's segments into none;
    /// kept by `unwatch`.
    god: AtomicBool,
    /// A guard: a write that lowers the f32 below this (bits) is undone at
    /// once (god mode); 0: not a guard.
    guard: AtomicU32,
    len: AtomicU64,
    /// Metres (f32 bits); 0: every write.
    jump: AtomicU32,
    last: [AtomicU32; 3],
    have_last: AtomicBool,
    hits: AtomicU64,
    noted: AtomicU64,
}

// A `const` on purpose: it is the initial value each of the four statics
// copies, never shared itself.
#[allow(clippy::declare_interior_mutable_const)]
const FREE: Watch = Watch {
    addr: AtomicU64::new(0),
    exec: AtomicBool::new(false),
    notify: AtomicBool::new(false),
    trace: AtomicBool::new(false),
    god: AtomicBool::new(false),
    guard: AtomicU32::new(0),
    len: AtomicU64::new(4),
    jump: AtomicU32::new(0),
    last: [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)],
    have_last: AtomicBool::new(false),
    hits: AtomicU64::new(0),
    noted: AtomicU64::new(0),
};
static WATCHES: [Watch; 4] = [FREE, FREE, FREE, FREE];
static HANDLER: AtomicBool = AtomicBool::new(false);
/// Single steps whose context had no debug registers (then every watch is checked).
static BLIND: AtomicU64 = AtomicU64::new(0);

const FRAMES: usize = 32;
const SLOTS: usize = 128;

#[derive(Clone, Copy)]
struct Hit {
    watch: usize,
    /// A `trace` hit (the instruction at the address is about to run), not a write.
    exec: bool,
    tid: u32,
    rip: u64,
    /// rax rcx rdx rbx rsi rdi r8 r9, then rbp rsp r10 r11 r12 r13 r14 r15
    regs: [u64; 16],
    vector: [u8; 16],
    moved: f32,
    frames: [u64; FRAMES],
    depth: usize,
}

const NO_HIT: Hit = Hit { watch: 0, exec: false, tid: 0, rip: 0, regs: [0; 16], vector: [0; 16], moved: 0.0, frames: [0; FRAMES], depth: 0 };

struct Ring(UnsafeCell<[Hit; SLOTS]>);
// SAFETY: a slot is written by the one handler call that took its sequence
// number and read only after that number is published in `READY`.
unsafe impl Sync for Ring {}
static RING: Ring = Ring(UnsafeCell::new([NO_HIT; SLOTS]));
static NEXT: AtomicU64 = AtomicU64::new(0);
static READY: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

fn decode(b: &[u8; 16]) -> [f32; 3] {
    let f = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let w = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
    let sx = f32::from((w & 0xffff) as u16 as i16);
    let sy = f32::from((w >> 16) as u16 as i16);
    [f(0) + sx * SECTOR, f(4) + sy * SECTOR, f(8)]
}

unsafe extern "system" fn on_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system passes the exception being dispatched.
    let (record, ctx) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    if record.ExceptionCode != EXCEPTION_SINGLE_STEP || ctx.EFlags & 0x100 != 0 {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let has_debug = ctx.ContextFlags & CONTEXT_DEBUG_REGISTERS_AMD64 == CONTEXT_DEBUG_REGISTERS_AMD64;
    let fired = if has_debug {
        ctx.Dr6 & 0xf
    } else {
        BLIND.fetch_add(1, Ordering::Relaxed);
        0xf
    };
    let mut ours = false;
    for (i, w) in WATCHES.iter().enumerate() {
        if fired & (1 << i) == 0 {
            continue;
        }
        let addr = w.addr.load(Ordering::Acquire);
        if addr == 0 {
            continue;
        }
        ours = true;
        w.hits.fetch_add(1, Ordering::Relaxed);
        if w.exec.load(Ordering::Relaxed) {
            // A fault before the instruction: it runs on resume (RF set).
            ctx.EFlags |= 0x1_0000;
            if w.notify.load(Ordering::Relaxed) {
                game::RESPAWNS.fetch_add(1, Ordering::AcqRel);
                continue;
            }
            if w.god.load(Ordering::Relaxed) {
                // SAFETY: the context belongs to the thread being dispatched.
                unsafe {
                    if addr == GOD_FATAL.load(Ordering::Relaxed) {
                        god_fatal(ctx);
                    } else {
                        god_hit(ctx);
                    }
                }
                continue;
            }
            if w.trace.load(Ordering::Relaxed) {
                // SAFETY: the context belongs to the thread being dispatched;
                // the code address is mapped (it is running).
                unsafe { note(i, w, addr, ctx) };
                continue;
            }
            if TP_PENDING.swap(false, Ordering::AcqRel) {
                // SAFETY: on a title thread, at the start of a function the
                // title calls between scripts; the routine and its arguments
                // were given by the `tp` command.
                unsafe { run_call() };
            }
            continue;
        }
        let guard = w.guard.load(Ordering::Relaxed);
        if guard != 0 {
            // SAFETY: the guarded word was just written by the title, so it
            // is mapped; restoring it before the next instruction runs keeps
            // the title from seeing the lowered value.
            unsafe {
                let p = addr as *mut f32;
                if p.read_volatile() < f32::from_bits(guard) {
                    p.write_volatile(f32::from_bits(guard));
                    w.noted.fetch_add(1, Ordering::Relaxed);
                }
            }
            continue;
        }
        // SAFETY: the context belongs to the thread being dispatched.
        unsafe { note(i, w, addr, ctx) };
    }
    if !ours {
        // A debug register this thread still had when its watch was taken
        // away (the registers of all threads are not changed at one
        // instant): turned off in this thread and passed, never left to the
        // title, which would stop at it. Execute breakpoints need RF set.
        let stale = if has_debug { ctx.Dr6 & 0xf & enabled(ctx.Dr7) } else { 0 };
        if stale == 0 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        for i in 0..4 {
            if stale & (1 << i) != 0 {
                if (ctx.Dr7 >> (16 + 4 * i)) & 0b11 == 0 {
                    ctx.EFlags |= 0x1_0000;
                }
                ctx.Dr7 &= !(0b11 << (2 * i));
            }
        }
        STALE.fetch_add(1, Ordering::Relaxed);
    }
    if has_debug {
        ctx.Dr6 = 0;
    }
    EXCEPTION_CONTINUE_EXECUTION
}

// ---------------------------------------------------------------------------
// God mode and no fall damage

/// The player's health store, for the handler (the worker keeps it current).
static GOD_STORE: AtomicU64 = AtomicU64::new(0);
/// Hits on the player undone by god mode.
static GOD_BLOCKED: AtomicU64 = AtomicU64::new(0);
/// Falls on the player undone by "no fall damage".
static FALL_BLOCKED: AtomicU64 = AtomicU64::new(0);
/// The damage event's decision point while it is watched (`health_fatal`).
static GOD_FATAL: AtomicU64 = AtomicU64::new(0);
/// The player's entity, for the handler (the worker keeps it current).
static GOD_ENTITY: AtomicU64 = AtomicU64::new(0);
/// God mode: every damage to the player is undone.
static GOD_ALL: AtomicBool = AtomicBool::new(false);
/// No fall damage: damage events of the fall's type are undone.
static NO_FALL: AtomicBool = AtomicBool::new(false);
/// The fall's damage type (`fall_type`).
static FALL_TYPE: AtomicU32 = AtomicU32::new(0);

/// At the damage event's `health - damage`: rbp is the entity hit, xmm9 the
/// damage (also kept at `[rsp+0x4c]`), r15 the event, whose `+0x7c` is the
/// damage's type (a hash the title looks its weapon data up with; a fall's
/// is `fall_type`). For the player, with god mode on, or with no fall damage
/// on and a fall's type, the damage becomes 0 in both places, so the title
/// finds the hit does not kill and takes nothing off.
unsafe fn god_fatal(ctx: &mut CONTEXT) {
    let entity = GOD_ENTITY.load(Ordering::Acquire);
    if entity == 0 || ctx.Rbp != entity {
        return;
    }
    let all = GOD_ALL.load(Ordering::Relaxed);
    let fall = NO_FALL.load(Ordering::Relaxed) && game::read_u32(ctx.R15 + 0x7c) == Some(FALL_TYPE.load(Ordering::Relaxed));
    if !all && !fall {
        return;
    }
    // SAFETY: the union's x64 view, the one this context was filled with.
    let xmm9 = unsafe { &mut ctx.Anonymous.Anonymous.Xmm9 };
    if f32::from_bits(xmm9.Low as u32) > 0.0 {
        if fall { &FALL_BLOCKED } else { &GOD_BLOCKED }.fetch_add(1, Ordering::Relaxed);
    }
    xmm9.Low &= !0xffff_ffff;
    // The thread's own stack, where the routine keeps the damage.
    game::write(ctx.Rsp + 0x4c, &0f32.to_le_bytes());
}

/// At the start of the damage routine: the segment in rcx, the change in
/// xmm1's low float. When the segment is one of the player's and the change
/// takes health away, the change becomes 0: the routine then writes back
/// the value it read and returns 0 taken, and the title goes on as if the
/// hit did nothing. Other characters are left alone. Reads go through
/// ReadProcessMemory: a store freed at a respawn fails the read, not the
/// title.
unsafe fn god_hit(ctx: &mut CONTEXT) {
    let store = GOD_STORE.load(Ordering::Acquire);
    if store == 0 || !GOD_ALL.load(Ordering::Relaxed) {
        return;
    }
    let (Some(n), Some(arr)) = (game::read_u32(store + 4), game::read_u64(store + 8)) else { return };
    if n == 0 || n > game::MAX_SEGMENTS || ctx.Rcx < arr || ctx.Rcx >= arr + u64::from(n) * 0x44 {
        return;
    }
    // SAFETY: the union's x64 view, the one this context was filled with.
    let xmm1 = unsafe { &mut ctx.Anonymous.Anonymous.Xmm1 };
    let change = f32::from_bits(xmm1.Low as u32);
    if change < 0.0 {
        xmm1.Low &= !0xffff_ffff;
        GOD_BLOCKED.fetch_add(1, Ordering::Relaxed);
    }
}

fn not_found_health() -> Msg {
    Msg::new([
        "the player's health is not found (be on foot in the world)",
        "no encuentro la vida del personaje (tiene que estar a pie en el mundo)",
        "não encontro a vida do personagem (tem que estar a pé no mundo)",
    ])
}

fn missing(keys: &str) -> Msg {
    let k = Msg::plain(keys);
    Msg::fill(
        ["{0} missing for this build", "falta {0} para este build", "falta {0} para esta build"],
        &[&k],
    )
}

/// Puts the debug registers god mode and no fall damage need: the decision
/// point for either, the segment routine for god mode. Only when the
/// build's offsets have what each needs and the player is found (the
/// trainer's rule: never act on something that cannot work); one register
/// always stays free for the teleports. Nothing changes on a refusal.
fn protect(img_base: u64, god: bool, no_fall: bool) -> Result<(), Msg> {
    let s = game::snapshot().ok_or_else(|| Msg::plain("no state yet"))?;
    let o = s.offsets.as_ref();
    let mut wanted = Vec::new();
    if god || no_fall {
        let fatal = o.and_then(|o| o.addr(img_base, "health_fatal")).ok_or_else(|| missing("'health_fatal'"))?;
        let entity = if s.entity != 0 { s.entity } else { GOD_ENTITY.load(Ordering::Acquire) };
        if entity == 0 {
            return Err(not_found_health());
        }
        GOD_ENTITY.store(entity, Ordering::Release);
        GOD_FATAL.store(fatal, Ordering::Relaxed);
        wanted.push(fatal);
    }
    if no_fall {
        let t = o.and_then(|o| o.num("fall_type")).ok_or_else(|| missing("'fall_type'"))?;
        FALL_TYPE.store(t as u32, Ordering::Relaxed);
    }
    if god {
        let hit = o.and_then(|o| o.addr(img_base, "health_hit")).ok_or_else(|| missing("'health_hit'"))?;
        if s.store == 0 || game::health_segments(s.store).is_none() {
            return Err(not_found_health());
        }
        GOD_STORE.store(s.store, Ordering::Release);
        wanted.push(hit);
    }
    let ours = |w: &&Watch| w.god.load(Ordering::Relaxed) && w.addr.load(Ordering::Relaxed) != 0;
    let usable = WATCHES.iter().filter(|w| ours(w) || w.addr.load(Ordering::Relaxed) == 0).count();
    if !wanted.is_empty() && usable < wanted.len() + 1 {
        return Err(Msg::new([
            "not enough free debug registers (unwatch first)",
            "no hay registros de depuración libres (unwatch primero)",
            "não há registradores de depuração livres (unwatch antes)",
        ]));
    }
    if !HANDLER.swap(true, Ordering::AcqRel) {
        // SAFETY: as for `watch`.
        unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
    }
    GOD_ALL.store(god, Ordering::Release);
    NO_FALL.store(no_fall, Ordering::Release);
    for w in WATCHES.iter().filter(|w| w.god.load(Ordering::Relaxed)) {
        w.addr.store(0, Ordering::Release);
        w.god.store(false, Ordering::Relaxed);
        w.exec.store(false, Ordering::Relaxed);
    }
    let free: Vec<&Watch> = WATCHES.iter().filter(|w| w.addr.load(Ordering::Relaxed) == 0).collect();
    for (w, a) in free.iter().zip(wanted) {
        w.len.store(1, Ordering::Relaxed);
        w.guard.store(0, Ordering::Relaxed);
        w.notify.store(false, Ordering::Relaxed);
        w.trace.store(false, Ordering::Relaxed);
        w.exec.store(true, Ordering::Relaxed);
        w.god.store(true, Ordering::Relaxed);
        w.hits.store(0, Ordering::Relaxed);
        w.addr.store(a, Ordering::Release);
    }
    let (_, failed, why) = apply();
    if failed > 0 {
        note_line(&format!("protect: {failed} threads not reached ({why})"));
    }
    game::with(|s| {
        s.god = god;
        s.no_fall = no_fall;
    });
    Ok(())
}

/// `god on|off`: no damage to the player at all.
pub(crate) fn god(img_base: u64, on: bool) -> Result<Msg, Msg> {
    protect(img_base, on, NO_FALL.load(Ordering::Relaxed))?;
    Ok(if on {
        Msg::new(["God mode on: no damage", "Modo dios prendido: sin daño", "Modo deus ligado: sem dano"])
    } else {
        Msg::new(["God mode off", "Modo dios apagado", "Modo deus desligado"])
    })
}

/// `nofall on|off`: no damage from falls; any other damage still hurts.
pub(crate) fn no_fall(img_base: u64, on: bool) -> Result<Msg, Msg> {
    protect(img_base, GOD_ALL.load(Ordering::Relaxed), on)?;
    Ok(if on {
        Msg::new(["No fall damage: on", "Sin daño de caída: prendido", "Sem dano de queda: ligado"])
    } else {
        Msg::new(["Fall damage back", "Vuelve el daño de caída", "O dano de queda volta"])
    })
}

// ---------------------------------------------------------------------------
// The teleport: the title's own routine, called on one of its threads

static TP_PENDING: AtomicBool = AtomicBool::new(false);
static TP_ROUTINE: AtomicU64 = AtomicU64::new(0);
static TP_ENTITY: AtomicU64 = AtomicU64::new(0);
static TP_POS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
static TP_DONE: AtomicU64 = AtomicU64::new(0);
static TP_TID: AtomicU32 = AtomicU32::new(0);

/// A world position as the routine takes it: x, y, z as plain floats (it
/// splits them into the 32 m sector and the local part itself), 16-byte
/// aligned (it reads them with an aligned vector load).
#[repr(C, align(16))]
struct World([u32; 4]);

fn world(v: [f32; 3]) -> [u32; 4] {
    [v[0].to_bits(), v[1].to_bits(), v[2].to_bits(), 0]
}

/// The title's "place this entity here" routine: (entity, &position, then
/// nine flags), called with the flags its respawn uses.
type PlaceRoutine = unsafe extern "system" fn(u64, *const World, u8, u8, u8, u8, u8, u8, u8, u8, u8) -> u64;

/// The pending call is a plain one (`call_routine`), not the placing routine.
static CALL_PLAIN: AtomicBool = AtomicBool::new(false);
/// Its four arguments ([`POS_ARG`]: a pointer to `TP_POS` as a [`World`]).
static CALL_ARGS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// What it returned.
static CALL_RET: AtomicU64 = AtomicU64::new(0);
/// An argument standing for a pointer to the call's world position.
const POS_ARG: u64 = 0xffff_fffe_0000_0001;

/// Calls `f` with four arguments, each in both its integer register and
/// its vector register (the Windows x64 convention passes a float in the
/// vector register of its place, so a routine reads each where it looks).
/// The stack is 16-byte aligned on entry (the asm! rule), and 32 bytes of
/// home space are given as the convention wants.
unsafe fn call4(f: u64, a: [u64; 4]) -> u64 {
    let ret: u64;
    // SAFETY: the caller vouches for the routine; registers the convention
    // lets it change are declared clobbered.
    unsafe {
        std::arch::asm!(
            "sub rsp, 0x20",
            "call {f}",
            "add rsp, 0x20",
            f = in(reg) f,
            in("rcx") a[0],
            in("rdx") a[1],
            in("r8") a[2],
            in("r9") a[3],
            in("xmm0") f64::from_bits(a[0]),
            in("xmm1") f64::from_bits(a[1]),
            in("xmm2") f64::from_bits(a[2]),
            in("xmm3") f64::from_bits(a[3]),
            lateout("rax") ret,
            clobber_abi("win64"),
        );
    }
    ret
}

/// The pending call, on the title's thread at the safe point.
unsafe fn run_call() {
    let routine = TP_ROUTINE.load(Ordering::Acquire);
    if routine == 0 {
        return;
    }
    let pos = World(TP_POS.each_ref().map(|a| a.load(Ordering::Acquire)));
    if CALL_PLAIN.load(Ordering::Acquire) {
        let args = CALL_ARGS.each_ref().map(|a| match a.load(Ordering::Acquire) {
            POS_ARG => &pos as *const World as u64,
            v => v,
        });
        // SAFETY: the routine and its arguments come from the build's offsets
        // or the `call` command; the position outlives the call.
        let ret = unsafe { call4(routine, args) };
        CALL_RET.store(ret, Ordering::Release);
    } else {
        let entity = TP_ENTITY.load(Ordering::Acquire);
        if entity == 0 {
            return;
        }
        // SAFETY: the routine was named by the offsets or the command (an
        // address the user found for their own copy of the title); the
        // position outlives the call.
        unsafe {
            let place: PlaceRoutine = std::mem::transmute(routine as usize);
            place(entity, &pos, 0, 1, 1, 0, 1, 0, 0, 0, 1);
        }
    }
    // SAFETY: a plain call.
    TP_TID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    TP_DONE.fetch_add(1, Ordering::AcqRel);
}

/// The debug registers `dr7` enables, as bits 0..3.
fn enabled(dr7: u64) -> u64 {
    (0..4).filter(|i| dr7 & (0b11 << (2 * i)) != 0).fold(0, |m, i| m | 1 << i)
}

/// Hits of a debug register whose watch was already gone.
static STALE: AtomicU64 = AtomicU64::new(0);

/// Notes a write to watch `i` if it is one to note.
unsafe fn note(i: usize, w: &Watch, addr: u64, ctx: &CONTEXT) {
    if w.noted.load(Ordering::Relaxed) >= MAX_NOTED {
        return;
    }
    let mut vector = [0u8; 16];
    // SAFETY: the address was just written by the title (or is watched and
    // so mapped), and its aligned 16-byte vector with it.
    unsafe { std::ptr::copy_nonoverlapping((addr & !15) as *const u8, vector.as_mut_ptr(), 16) };
    let jump = f32::from_bits(w.jump.load(Ordering::Relaxed));
    let now = decode(&vector);
    let last = w.last.each_ref().map(|a| f32::from_bits(a.load(Ordering::Relaxed)));
    for (a, v) in w.last.iter().zip(now) {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
    let had = w.have_last.swap(true, Ordering::Relaxed);
    let moved = ((now[0] - last[0]).powi(2) + (now[1] - last[1]).powi(2) + (now[2] - last[2]).powi(2)).sqrt();
    // A NaN distance (no position yet) is not a jump either.
    if jump > 0.0 && (!had || moved.partial_cmp(&jump) != Some(std::cmp::Ordering::Greater)) {
        return;
    }
    w.noted.fetch_add(1, Ordering::Relaxed);
    let mut hit = Hit {
        watch: i,
        exec: w.trace.load(Ordering::Relaxed),
        // SAFETY: plain call.
        tid: unsafe { GetCurrentThreadId() },
        rip: ctx.Rip,
        regs: [
            ctx.Rax, ctx.Rcx, ctx.Rdx, ctx.Rbx, ctx.Rsi, ctx.Rdi, ctx.R8, ctx.R9, ctx.Rbp, ctx.Rsp, ctx.R10, ctx.R11, ctx.R12, ctx.R13, ctx.R14, ctx.R15,
        ],
        vector,
        moved,
        frames: [0; FRAMES],
        depth: 0,
    };
    // SAFETY: unwinding a copy of the context through the system's own
    // unwind data; frames without any stop the walk.
    unsafe { unwind(*ctx, &mut hit) };
    let seq = NEXT.fetch_add(1, Ordering::AcqRel) + 1;
    let slot = (seq % SLOTS as u64) as usize;
    // SAFETY: this call owns `slot` for `seq` (see `Ring`).
    unsafe { (*RING.0.get())[slot] = hit };
    READY[slot].store(seq, Ordering::Release);
}

/// `GetThreadContext` wants its CONTEXT 16-byte aligned, which windows-sys's
/// x86-64 CONTEXT does not ask for: unaligned, the call fails (error 998).
#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// The call stack from `start`, into `hit.frames`.
unsafe fn unwind(start: CONTEXT, hit: &mut Hit) {
    let mut held = Aligned(start);
    let ctx = &mut held.0;
    for i in 0..FRAMES {
        if ctx.Rip == 0 {
            break;
        }
        hit.frames[i] = ctx.Rip;
        hit.depth = i + 1;
        let mut base = 0u64;
        // SAFETY: a lookup in the process's registered function tables.
        let entry = unsafe { RtlLookupFunctionEntry(ctx.Rip, &mut base, std::ptr::null_mut()) };
        if entry.is_null() {
            if i > 0 {
                break;
            }
            // A leaf function: its return address is at the stack's top.
            // SAFETY: the thread's own stack pointer, at the write.
            ctx.Rip = unsafe { (ctx.Rsp as *const u64).read() };
            ctx.Rsp += 8;
            continue;
        }
        let mut data = std::ptr::null_mut();
        let mut frame = 0u64;
        // SAFETY: the entry belongs to `base`'s image and `ctx` is a copy.
        unsafe { RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, ctx.Rip, entry, ctx, &mut data, &mut frame, std::ptr::null_mut()) };
    }
}

/// Threads that already have the registers of the current watches.
static APPLIED: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

/// Sets the four debug registers from [`WATCHES`] in every thread of the
/// process but this one.
fn apply() -> (u32, u32, String) {
    apply_to(true)
}

/// `all`: every thread (the watches changed); else only threads started
/// since (the periodic pass while something is watched: the respawn watch
/// stays for the whole run, and suspending every thread every few seconds
/// for nothing would be a cost the title pays).
fn apply_to(all: bool) -> (u32, u32, String) {
    let mut seen = APPLIED.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashSet::new);
    if all {
        seen.clear();
    }
    let mut dr = [0u64; 4];
    let mut dr7 = 0u64;
    for (i, w) in WATCHES.iter().enumerate() {
        let addr = w.addr.load(Ordering::Acquire);
        if addr == 0 {
            continue;
        }
        let len_bits: u64 = match w.len.load(Ordering::Relaxed) {
            8 => 0b10,
            2 => 0b01,
            1 => 0b00,
            _ => 0b11,
        };
        dr[i] = addr;
        // Local enable; write only with the length, or execute (RW 00, LEN 00).
        let rw_len = if w.exec.load(Ordering::Relaxed) { 0 } else { 0b01 | len_bits << 2 };
        dr7 |= 1 << (2 * i) | rw_len << (16 + 4 * i);
    }
    let (mut done, mut failed) = (0, 0);
    let mut why = String::new();
    let mut fail = |stage: &str| {
        failed += 1;
        if why.is_empty() {
            // SAFETY: plain call.
            why = format!("{stage}: error {}", unsafe { GetLastError() });
        }
    };
    // SAFETY: plain Win32 calls on handles and structures we own.
    unsafe {
        let pid = GetCurrentProcessId();
        let me = GetCurrentThreadId();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == INVALID_HANDLE_VALUE {
            return (0, 0, "no thread snapshot".into());
        }
        let mut e: THREADENTRY32 = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut ok = Thread32First(snap, &mut e) != 0;
        while ok {
            if e.th32OwnerProcessID == pid && e.th32ThreadID != me && !seen.contains(&e.th32ThreadID) {
                let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SET_CONTEXT | THREAD_QUERY_INFORMATION;
                let h: HANDLE = OpenThread(access, 0, e.th32ThreadID);
                if h.is_null() {
                    fail("OpenThread");
                } else {
                    if SuspendThread(h) != u32::MAX {
                        let mut held = Aligned(std::mem::zeroed());
                        let ctx = &mut held.0;
                        ctx.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
                        if GetThreadContext(h, ctx) != 0 {
                            ctx.Dr0 = dr[0];
                            ctx.Dr1 = dr[1];
                            ctx.Dr2 = dr[2];
                            ctx.Dr3 = dr[3];
                            ctx.Dr7 = dr7;
                            ctx.Dr6 = 0;
                            if SetThreadContext(h, ctx) != 0 {
                                done += 1;
                                seen.insert(e.th32ThreadID);
                            } else {
                                fail("SetThreadContext");
                            }
                        } else {
                            fail("GetThreadContext");
                        }
                        ResumeThread(h);
                    } else {
                        fail("SuspendThread");
                    }
                    CloseHandle(h);
                }
            }
            ok = Thread32Next(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    (done, failed, why)
}

fn watching() -> bool {
    WATCHES.iter().any(|w| w.addr.load(Ordering::Relaxed) != 0)
}

// ---------------------------------------------------------------------------
// The worker: commands in, notes out

#[derive(Clone)]
struct Image {
    base: u64,
    size: u64,
    /// The build: the image name's hash part (the loader names the image
    /// after the first 16 hex digits of the title executable's hash).
    build: String,
}

/// The title's image: the largest `victory-image-*` module.
fn find_image() -> Option<Image> {
    let mut best: Option<Image> = None;
    // SAFETY: plain Win32 calls on a structure we own.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: MODULEENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
        let mut ok = Module32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szModule.iter().position(|&c| c == 0).unwrap_or(e.szModule.len());
            let name = String::from_utf16_lossy(&e.szModule[..len]).to_ascii_lowercase();
            // VIctory names the image `victory-image-<hash>`, Darner (its fork after the rename) `darner-image-<hash>`.
            let prefix = ["victory-image-", "darner-image-"].into_iter().find(|p| name.starts_with(p));
            if let Some(prefix) = prefix
                && best.as_ref().is_none_or(|b| u64::from(e.modBaseSize) > b.size)
            {
                let build = game::build_of(name.trim_start_matches(prefix).trim_end_matches(".dll"));
                best = Some(Image { base: e.modBaseAddr as u64, size: u64::from(e.modBaseSize), build });
            }
            ok = Module32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    best
}

pub(crate) fn home() -> PathBuf {
    // Darner with DARNER_HOME (its folder moved out of AppData): the probe folder beside its mods.
    if let Some(home) = std::env::var_os("DARNER_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join("probe");
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("victory").join("probe")
}

struct Log(std::fs::File);

impl Log {
    fn line(&mut self, text: &str) {
        let _ = writeln!(self.0, "{text}");
        let _ = self.0.flush();
    }
}

/// `img+0x...` inside the image, `module+0x...` inside another module, else hex.
fn show(img: &Image, a: u64) -> String {
    if a >= img.base && a < img.base + img.size {
        return format!("img+{:#x}", a - img.base);
    }
    let mut module: HMODULE = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    // SAFETY: plain Win32 calls; the buffer is ours.
    unsafe {
        if GetModuleHandleExW(flags, a as *const u16, &mut module) != 0 {
            let mut buf = [0u16; 260];
            let n = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) as usize;
            let path = String::from_utf16_lossy(&buf[..n]);
            let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned();
            return format!("{name}+{:#x}", a - module as u64);
        }
    }
    format!("{a:#x}")
}

/// An address as `mod.cfg` reads one, pointer chains included (`img+0x...->0x10`).
/// An address as `mod.cfg` writes them, also from the player (`player+`,
/// `object+`) as the trainer last found it.
pub(crate) fn parse_addr(img: &Image, text: &str) -> Option<u64> {
    match game::snapshot() {
        Some(s) => s.address(text),
        None => game::parse(img.base, text),
    }
}

fn applied(done: u32, failed: u32, why: &str) -> String {
    let first = if why.is_empty() { String::new() } else { format!(", first: {why}") };
    format!("{done} threads ({failed} failed{first})")
}

fn run(img: &Image, log: &mut Log, line: &str) {
    let w: Vec<&str> = line.split_whitespace().collect();
    match w.as_slice() {
        [] => {}
        ["img"] => log.line(&format!("image at {:#x}, {:#x} bytes", img.base, img.size)),
        ["stats"] => {
            for (i, w) in WATCHES.iter().enumerate() {
                let a = w.addr.load(Ordering::Relaxed);
                if a != 0 {
                    log.line(&format!("watch {i} at {}: {} writes, {} noted", show(img, a), w.hits.load(Ordering::Relaxed), w.noted.load(Ordering::Relaxed)));
                }
            }
            log.line(&format!("single steps with no debug registers in their context: {}; stale hits passed: {}", BLIND.load(Ordering::Relaxed), STALE.load(Ordering::Relaxed)));
        }
        ["unwatch"] => {
            for w in WATCHES.iter().filter(|w| !w.notify.load(Ordering::Relaxed) && !w.god.load(Ordering::Relaxed)) {
                w.addr.store(0, Ordering::Release);
                w.guard.store(0, Ordering::Relaxed);
                w.exec.store(false, Ordering::Relaxed);
                w.trace.store(false, Ordering::Relaxed);
            }
            let (done, failed, why) = apply();
            log.line(&format!("unwatched all in {}", applied(done, failed, &why)));
        }
        ["watch", addr, rest @ ..] => {
            let Some(a) = parse_addr(img, addr) else {
                log.line(&format!("not an address: {addr}"));
                return;
            };
            let mut len = 4u64;
            let mut jump = 0f32;
            let mut it = rest.iter();
            while let Some(k) = it.next() {
                match (*k, it.next()) {
                    ("len", Some(v)) => len = v.parse().unwrap_or(4),
                    ("jump", Some(v)) => jump = v.parse().unwrap_or(0.0),
                    _ => {
                        log.line(&format!("watch: unknown option {k}"));
                        return;
                    }
                }
            }
            if a % len != 0 {
                log.line(&format!("watch: {addr} is not aligned to {len} bytes"));
                return;
            }
            let Some((i, slot)) = WATCHES.iter().enumerate().find(|(_, w)| w.addr.load(Ordering::Relaxed) == 0) else {
                log.line("watch: all four debug registers are in use (unwatch first)");
                return;
            };
            if !HANDLER.swap(true, Ordering::AcqRel) {
                // SAFETY: the handler only reads the exception it is given and
                // takes nothing but single steps of its own watches.
                unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
            }
            slot.len.store(len, Ordering::Relaxed);
            slot.guard.store(0, Ordering::Relaxed);
            slot.exec.store(false, Ordering::Relaxed);
            slot.notify.store(false, Ordering::Relaxed);
            slot.trace.store(false, Ordering::Relaxed);
            slot.jump.store(jump.to_bits(), Ordering::Relaxed);
            slot.have_last.store(false, Ordering::Relaxed);
            slot.hits.store(0, Ordering::Relaxed);
            slot.noted.store(0, Ordering::Relaxed);
            slot.addr.store(a, Ordering::Release);
            let (done, failed, why) = apply();
            let jumps = if jump > 0.0 { format!(", jumps over {jump} m") } else { String::new() };
            log.line(&format!("watch {i}: {} ({len} bytes{jumps}) in {}", show(img, a), applied(done, failed, &why)));
        }
        ["trace", addr] => {
            let Some(a) = parse_addr(img, addr) else {
                log.line(&format!("not an address: {addr}"));
                return;
            };
            let Some((i, slot)) = WATCHES.iter().enumerate().find(|(_, w)| w.addr.load(Ordering::Relaxed) == 0) else {
                log.line("trace: all four debug registers are in use (unwatch first)");
                return;
            };
            if !HANDLER.swap(true, Ordering::AcqRel) {
                // SAFETY: as for `watch`.
                unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
            }
            slot.len.store(1, Ordering::Relaxed);
            slot.guard.store(0, Ordering::Relaxed);
            slot.exec.store(true, Ordering::Relaxed);
            slot.notify.store(false, Ordering::Relaxed);
            slot.trace.store(true, Ordering::Relaxed);
            slot.jump.store(0, Ordering::Relaxed);
            slot.have_last.store(false, Ordering::Relaxed);
            slot.hits.store(0, Ordering::Relaxed);
            slot.noted.store(0, Ordering::Relaxed);
            slot.addr.store(a, Ordering::Release);
            let (done, failed, why) = apply();
            log.line(&format!("trace {i}: {} (each run of the instruction noted, up to {MAX_NOTED}) in {}", show(img, a), applied(done, failed, &why)));
        }
        ["peek", addr, rest @ ..] => {
            let Some(a) = parse_addr(img, addr) else {
                log.line(&format!("not an address: {addr}"));
                return;
            };
            let words = rest.first().and_then(|n| n.parse::<u64>().ok()).unwrap_or(8).clamp(1, 64);
            for k in 0..words {
                let at = a + 4 * k;
                match game::read::<4>(at) {
                    Some(b) => {
                        let u = u32::from_le_bytes(b);
                        let q = if at % 8 == 0 { game::read_u64(at).map(|q| format!(" q {q:#x}")).unwrap_or_default() } else { String::new() };
                        log.line(&format!("peek {}: {u:#010x} i {} f {}{q}", show(img, at), u as i32, f32::from_bits(u)));
                    }
                    None => {
                        log.line(&format!("peek {}: not readable", show(img, at)));
                        break;
                    }
                }
            }
        }
        ["guard", addr] => {
            let Some(a) = parse_addr(img, addr) else {
                log.line(&format!("not an address: {addr}"));
                return;
            };
            let Some((i, slot)) = WATCHES.iter().enumerate().find(|(_, w)| w.addr.load(Ordering::Relaxed) == 0) else {
                log.line("guard: all four debug registers are in use (unwatch first)");
                return;
            };
            if !HANDLER.swap(true, Ordering::AcqRel) {
                // SAFETY: as for `watch`.
                unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
            }
            // SAFETY: the address was given as a word of the title's memory.
            let value = unsafe { (a as *const f32).read_volatile() };
            slot.guard.store(value.to_bits(), Ordering::Relaxed);
            slot.exec.store(false, Ordering::Relaxed);
            slot.notify.store(false, Ordering::Relaxed);
            slot.trace.store(false, Ordering::Relaxed);
            slot.len.store(4, Ordering::Relaxed);
            slot.hits.store(0, Ordering::Relaxed);
            slot.noted.store(0, Ordering::Relaxed);
            slot.addr.store(a, Ordering::Release);
            let (done, failed, why) = apply();
            log.line(&format!("guard {i}: {} held at {value} or more in {}", show(img, a), applied(done, failed, &why)));
        }
        ["tp", routine, entity, x, y, z, safe] => {
            let (Some(r), Some(e), Some(sp)) = (parse_addr(img, routine), parse_addr(img, entity), parse_addr(img, safe)) else {
                log.line("tp: <routine> <entity> <x> <y> <z> <safe point>, addresses as img+0x... or 0x...");
                return;
            };
            let (Ok(x), Ok(y), Ok(z)) = (x.parse::<f32>(), y.parse::<f32>(), z.parse::<f32>()) else {
                log.line("tp: x y z are numbers");
                return;
            };
            match place(r, e, [x, y, z], sp) {
                Ok((tid, i)) => log.line(&format!("tp: {} placed at {x} {y} {z} by {} on thread {tid} (debug register {i})", show(img, e), show(img, r))),
                Err(why) => log.line(&format!("tp: {why}")),
            }
        }
        ["goto" | "hour" | "freeze", ..] if plan::running() => tell(log, &plan::busy()),
        ["goto", rest @ ..] => goto(img, log, rest),
        ["plan", rest @ ..] if !rest.is_empty() => match plan::start(&plan::resolve(&rest.join(" ")), img.base) {
            Ok(m) | Err(m) => tell(log, &m),
        },
        ["view"] => match game::snapshot().map(|s| (s.camera_view(), s.camera_pos(), s.pos, s.camera_distance())) {
            Some((Some([yaw, pitch]), cam, player, d)) => {
                let xyz = |v: Option<[f32; 3]>| v.map(|[x, y, z]| format!("{x:.2} {y:.2} {z:.2}")).unwrap_or_else(|| "-".into());
                let d = d.map(|d| format!("{d:.2} m")).unwrap_or_else(|| "-".into());
                log.line(&format!("view: yaw {yaw:.1} pitch {pitch:.1} distance {d} (camera {}, player {})", xyz(cam), xyz(player)));
            }
            _ => log.line("view: the camera is not readable (no camera_matrix, or not in the world)"),
        },
        ["view", yaw, pitch] => match (yaw.parse::<f32>(), pitch.parse::<f32>()) {
            (Ok(y), Ok(p)) => match plan::align_camera([y, p]) {
                Ok(n) => log.line(&format!("view: aligned to yaw {y:.1} pitch {p:.1} ({n} presses)")),
                Err(why) => tell(log, &why),
            },
            _ => log.line("view [<yaw> <pitch>] (degrees)"),
        },
        ["stop"] => {
            if plan::running() {
                plan::STOP.store(true, Ordering::Release);
                log.line("plan: stop asked");
            } else {
                log.line("stop: no test plan is running");
            }
        }
        ["save", name] => {
            let name = game::clean_name(name);
            let r = game::with(|s| {
                let Some(p) = s.pos else {
                    return Err(Msg::new(["the player is not found", "no encuentro al personaje", "personagem não encontrado"]));
                };
                if name.is_empty() {
                    return Err(Msg::new(["the name is missing", "falta el nombre", "falta o nome"]));
                }
                let view = s.camera_view();
                let dist = s.camera_distance();
                match s.spots.iter_mut().find(|sp| sp.name == name) {
                    Some(sp) => {
                        sp.pos = p;
                        sp.view = view;
                        sp.dist = dist;
                    }
                    None => s.spots.push(game::Spot { name: name.clone(), pos: p, view, dist }),
                }
                if !game::save_spots(&s.spots) {
                    let file = Msg::plain(game::spots_path().display().to_string());
                    return Err(Msg::fill(["could not write {0}", "no pude escribir {0}", "não consegui escrever {0}"], &[&file]));
                }
                Ok(p)
            });
            let n = Msg::plain(&name);
            match r {
                Some(Ok(p)) => {
                    let at = Msg::plain(format!("{:.1} {:.1} {:.1}", p[0], p[1], p[2]));
                    tell(log, &Msg::fill(["Saved «{0}» at {1}", "Guardé «{0}» en {1}", "Salvei «{0}» em {1}"], &[&n, &at]));
                }
                Some(Err(why)) => tell(log, &Msg::fill(["Place not saved: {0}", "No guardé el lugar: {0}", "Local não salvo: {0}"], &[&why])),
                None => {}
            }
        }
        ["forget", name] => {
            let r = game::with(|s| {
                let before = s.spots.len();
                s.spots.retain(|sp| sp.name.as_str() != *name);
                before != s.spots.len() && game::save_spots(&s.spots)
            });
            let n = Msg::plain(*name);
            tell(
                log,
                &if r == Some(true) {
                    Msg::fill(["Deleted «{0}»", "Borré «{0}»", "Apaguei «{0}»"], &[&n])
                } else {
                    Msg::fill(["There is no place «{0}»", "No hay un lugar «{0}»", "Não há um local «{0}»"], &[&n])
                },
            );
        }
        ["hour", rest @ ..] if !rest.is_empty() => match plan::parse_time(&rest.join(" ")) {
            Some((h, m)) => match set_hour(h, m) {
                Ok(t) | Err(t) => tell(log, &t),
            },
            None => log.line("hour: <h>[:<mm>] (0-23) or 1-12 with am/pm"),
        },
        ["freeze", on @ ("on" | "off")] => match freeze(*on == "on") {
            Ok(t) | Err(t) => tell(log, &t),
        },
        ["god", on @ ("on" | "off")] => match god(img.base, *on == "on") {
            Ok(t) => tell(log, &t),
            Err(why) => tell(log, &Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why])),
        },
        ["nofall", on @ ("on" | "off")] => match no_fall(img.base, *on == "on") {
            Ok(t) => tell(log, &t),
            Err(why) => tell(log, &Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why])),
        },
        ["health"] => match game::snapshot() {
            Some(s) if s.store != 0 => match game::health_segments(s.store) {
                Some(v) => {
                    let parts: Vec<String> = v.iter().map(|x| format!("{x:.1}")).collect();
                    log.line(&format!(
                        "health: {:.1} in {} segments ({}) at store {:#x}; god mode {} ({} hits undone), no fall damage {} ({} falls undone)",
                        v.iter().sum::<f32>(),
                        v.len(),
                        parts.join(" + "),
                        s.store,
                        if s.god { "on" } else { "off" },
                        GOD_BLOCKED.load(Ordering::Relaxed),
                        if s.no_fall { "on" } else { "off" },
                        FALL_BLOCKED.load(Ordering::Relaxed)
                    ));
                }
                None => log.line(&format!("health: the store at {:#x} does not read as one now", s.store)),
            },
            _ => log.line("health: the player's health store is not found (no health_table, or not in the world yet)"),
        },
        ["status"] => {
            if let Some(s) = game::snapshot() {
                let why = s.teleport_blocker(true).map(|m| m.en().to_owned()).unwrap_or_else(|| "teleport ready".into());
                log.line(&format!("status: {} ({why})", s.state_line()));
            }
        }
        ["scan" | "rescan" | "ptrs" | "dump", ..] => scan::command(img, log, w.as_slice()),
        ["stamina" | "ammo" | "knockdown", on @ ("on" | "off")] => match keep_toggle(w[0], *on == "on") {
            Ok(t) => tell(log, &t),
            Err(why) => tell(log, &Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why])),
        },
        ["money"] => match money(None) {
            Ok(t) | Err(t) => tell(log, &t),
        },
        ["money", "add", n] => match n.replace(['.', '_'], "").parse::<i64>() {
            Ok(n) => match money(Some(n)) {
                Ok(t) => tell(log, &t),
                Err(why) => tell(log, &Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why])),
            },
            Err(_) => log.line("money add <amount>"),
        },
        [which @ ("weapons" | "vehicles")] => {
            let l = if *which == "weapons" { features::List::Weapons } else { features::List::Vehicles };
            match game::snapshot().ok_or_else(|| Msg::plain("no state yet")).and_then(|s| entries(&s, l)) {
                Ok(e) => {
                    log.line(&format!("{which}: {} in the title's list", e.len()));
                    for x in &e {
                        log.line(&format!("  {:#010x} {}", x.hash, x.name.as_deref().unwrap_or("")));
                    }
                }
                Err(why) => tell(log, &Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why])),
            }
        }
        ["weapon", how @ ("give" | "equip"), rest @ ..] if !rest.is_empty() => match weapon(*how == "give", &rest.join(" ")) {
            Ok(t) => tell(log, &t),
            Err(why) => tell(log, &Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why])),
        },
        ["spawn", rest @ ..] if !rest.is_empty() => match spawn(&rest.join(" ")) {
            Ok(t) => tell(log, &t),
            Err(why) => tell(log, &Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why])),
        },
        ["call", routine, args @ ..] => match call_command(img, routine, &args.join(" ")) {
            Ok(t) | Err(t) => log.line(&t),
        },
        ["reload"] => {
            game::with(|s| {
                let held = s.held;
                *s = game::State::new(s.build.clone(), s.img);
                s.held = held;
            });
            arm_respawn(img, log);
            if let Some(s) = game::snapshot() {
                log.line(&format!("reload: offsets {}, {} spots", if s.offsets.is_some() { "found" } else { "missing" }, s.spots.len()));
            }
        }
        _ => log.line(&format!("unknown command: {line}")),
    }
}

/// Calls the title's placing routine for `entity` on one of its threads, at
/// the execute breakpoint `safe`. The thread and debug register used, or why not.
fn place(routine: u64, entity: u64, v: [f32; 3], safe: u64) -> Result<(u32, usize), String> {
    call_at_safe_point(safe, || {
        CALL_PLAIN.store(false, Ordering::Release);
        TP_ROUTINE.store(routine, Ordering::Release);
        TP_ENTITY.store(entity, Ordering::Release);
        for (a, w) in TP_POS.iter().zip(world(v)) {
            a.store(w, Ordering::Release);
        }
    })
}

/// Calls `routine` with four arguments on one of the title's threads, at the
/// execute breakpoint `safe` (`pos`: the world position a [`POS_ARG`]
/// argument points at). What it returned, the thread and the debug
/// register used, or why not.
fn call_routine(routine: u64, args: [u64; 4], pos: [f32; 3], safe: u64) -> Result<(u64, u32, usize), String> {
    let (tid, i) = call_at_safe_point(safe, || {
        CALL_PLAIN.store(true, Ordering::Release);
        TP_ROUTINE.store(routine, Ordering::Release);
        for (a, v) in CALL_ARGS.iter().zip(args) {
            a.store(v, Ordering::Release);
        }
        for (a, w) in TP_POS.iter().zip(world(pos)) {
            a.store(w, Ordering::Release);
        }
    })?;
    Ok((CALL_RET.load(Ordering::Acquire), tid, i))
}

/// Runs the call `set` prepared on one of the title's threads, at the
/// execute breakpoint `safe`, in a free debug register; with none free, in
/// one of god mode's, lent for the call (milliseconds; the breakpoint's
/// hits meanwhile are the call's, not god mode's) and given back. The
/// thread and debug register used, or why not.
fn call_at_safe_point(safe: u64, set: impl FnOnce()) -> Result<(u32, usize), String> {
    // One at a time: the menu's, mod.txt's and a plan's calls share the statics.
    let _one = PLACING.lock().unwrap_or_else(|e| e.into_inner());
    let free = WATCHES.iter().enumerate().find(|(_, w)| w.addr.load(Ordering::Relaxed) == 0);
    let lent = match free {
        Some(_) => None,
        None => WATCHES.iter().enumerate().find(|(_, w)| w.god.load(Ordering::Relaxed) && w.addr.load(Ordering::Relaxed) != 0),
    };
    let Some((i, slot)) = free.or(lent) else {
        return Err("all four debug registers are in use (unwatch first)".into());
    };
    let lent_addr = lent.map(|(_, w)| w.addr.load(Ordering::Acquire));
    if lent_addr.is_some() {
        slot.addr.store(0, Ordering::Release);
        slot.god.store(false, Ordering::Release);
    }
    if !HANDLER.swap(true, Ordering::AcqRel) {
        // SAFETY: as for `watch`.
        unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
    }
    set();
    let before = TP_DONE.load(Ordering::Acquire);
    TP_PENDING.store(true, Ordering::Release);
    slot.guard.store(0, Ordering::Relaxed);
    slot.notify.store(false, Ordering::Relaxed);
    slot.trace.store(false, Ordering::Relaxed);
    slot.exec.store(true, Ordering::Relaxed);
    slot.hits.store(0, Ordering::Relaxed);
    slot.addr.store(safe, Ordering::Release);
    apply();
    let start = Instant::now();
    while TP_DONE.load(Ordering::Acquire) == before && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(5));
    }
    TP_PENDING.store(false, Ordering::Release);
    slot.addr.store(0, Ordering::Release);
    slot.exec.store(false, Ordering::Relaxed);
    if let Some(a) = lent_addr {
        slot.exec.store(true, Ordering::Relaxed);
        slot.god.store(true, Ordering::Release);
        slot.addr.store(a, Ordering::Release);
    }
    apply();
    if TP_DONE.load(Ordering::Acquire) != before {
        Ok((TP_TID.load(Ordering::Relaxed), i))
    } else {
        Err("the safe point was not reached in 3 s; nothing done".into())
    }
}

// ---------------------------------------------------------------------------
// The data features (features.rs) and the calls they need

fn no_player() -> Msg {
    Msg::new([
        "the player is not found (be on foot in the world)",
        "no encuentro al personaje (tiene que estar a pie en el mundo)",
        "não encontro o personagem (tem que estar a pé no mundo)",
    ])
}

fn on_off(on: bool) -> Msg {
    if on { Msg::new(["on", "prendido", "ligado"]) } else { Msg::new(["off", "apagado", "desligado"]) }
}

/// `stamina|ammo|knockdown on|off`: a value kept up, or the knockdown guard.
fn keep_toggle(what: &str, on: bool) -> Result<Msg, Msg> {
    let s = game::snapshot().ok_or_else(|| Msg::plain("no state yet"))?;
    let (keys, name): (&[&str], [&str; 3]) = match what {
        "stamina" => (&["stamina"], ["Unlimited stamina", "Estamina sin límite", "Estamina sem limite"]),
        "ammo" => (&["ammo"], ["Infinite ammo", "Munición infinita", "Munição infinita"]),
        _ => (&["knock_flag", "knock_value"], ["Not knocked down", "Sin caídas al piso", "Sem quedas no chão"]),
    };
    if on {
        if let Some(k) = keys.iter().find(|k| !s.has(k)) {
            return Err(missing(&format!("'{k}'")));
        }
        if s.entity == 0 {
            return Err(no_player());
        }
    }
    game::with(|s| match what {
        "stamina" => s.stamina.on = on,
        "ammo" => s.ammo.on = on,
        _ => s.knock = on,
    });
    Ok(Msg::fill(["{0}: {1}", "{0}: {1}", "{0}: {1}"], &[&Msg::new(name), &on_off(on)]))
}

/// `money`, `money add <n>`: the player's money, and adding to it (never
/// past `money_max`, never below 0); checked by reading it back.
fn money(add: Option<i64>) -> Result<Msg, Msg> {
    let s = game::snapshot().ok_or_else(|| Msg::plain("no state yet"))?;
    let at = s.at("money").ok_or_else(|| if s.has("money") { no_player() } else { missing("'money'") })?;
    let ty = s.num_type("money", features::Num::I32);
    let unreadable = || Msg::new(["the money does not read now", "el dinero no se puede leer ahora", "o dinheiro não pode ser lido agora"]);
    let now = game::read_u32(at).ok_or_else(unreadable)?;
    let Some(n) = add else {
        return Ok(Msg::fill(["Money: {0}", "Dinero: {0}", "Dinheiro: {0}"], &[&Msg::plain(ty.show(now))]));
    };
    if let Some(why) = s.action_blocker() {
        return Err(why);
    }
    let max = s.num("money_max").map_or(i64::from(i32::MAX), |m| m as i64);
    let new = features::add_money(ty, now, n, max);
    if !game::write(at, &new.to_le_bytes()) || game::read_u32(at) != Some(new) {
        return Err(Msg::new(["could not write the money", "no pude escribir el dinero", "não consegui escrever o dinheiro"]));
    }
    Ok(Msg::fill(["Money: {0} → {1}", "Dinero: {0} → {1}", "Dinheiro: {0} → {1}"], &[&Msg::plain(ty.show(now)), &Msg::plain(ty.show(new))]))
}

/// One of the title's lists as it is now.
pub(crate) fn entries(s: &game::State, list: features::List) -> Result<Vec<features::Entry>, Msg> {
    if !s.has(list.key()) {
        return Err(missing(&format!("'{}'", list.key())));
    }
    features::read_list(list, |k| s.at(k), |k| s.num(k)).map_err(|k| {
        let k = Msg::plain(format!("'{k}'"));
        Msg::fill(["{0} does not read now", "{0} no se puede leer ahora", "{0} não pode ser lido agora"], &[&k])
    })
}

/// The four argument words of `args`, for the chosen entry's `hash`.
fn arg_words(s: &game::State, args: &[features::Arg], hash: u32) -> [u64; 4] {
    let yaw = s.camera_view().map_or(0.0, |v| v[0]).to_radians();
    let mut words = [0u64; 4];
    for (slot, a) in words.iter_mut().zip(args) {
        *slot = match a {
            features::Arg::Player => s.entity,
            features::Arg::Object => s.object(),
            features::Arg::Hash => u64::from(hash),
            features::Arg::Pos => POS_ARG,
            features::Arg::Heading => u64::from(yaw.to_bits()),
            features::Arg::Word(w) => *w,
        };
    }
    words
}

/// Calls one of the title's routines the offsets describe (`action`, with
/// `<action>_args`), for `hash` and the world position `pos`.
fn call_action(s: &game::State, action: &str, hash: u32, pos: [f32; 3]) -> Result<u64, Msg> {
    let routine = s.at(action).ok_or_else(|| missing(&format!("'{action}'")))?;
    let safe = s.at("safe_point").ok_or_else(|| missing("'safe_point'"))?;
    let text = s.offsets.as_ref().and_then(|o| o.map.get(&format!("{action}_args")).cloned()).unwrap_or_default();
    let args = features::parse_args(&text).map_err(|w| Msg::plain(format!("{action}_args: {w}")))?;
    if args.iter().any(|a| matches!(a, features::Arg::Player | features::Arg::Object)) && s.entity == 0 {
        return Err(no_player());
    }
    call_routine(routine, arg_words(s, &args, hash), pos, safe).map(|(ret, _, _)| ret).map_err(Msg::plain)
}

/// What an action on the player waits for: no cutscene, the player found
/// and settled (as for a teleport, but the focus is not needed).
fn ready_for_action(s: &game::State) -> Result<(), Msg> {
    if let Some(why) = s.action_blocker() {
        return Err(why);
    }
    if s.entity == 0 {
        return Err(no_player());
    }
    if !matches!(s.phase, game::Phase::Ready | game::Phase::NeedMove { .. }) {
        return Err(Msg::new([
            "the player is spawning: wait until they stand still",
            "el personaje está apareciendo: espera a que quede quieto",
            "o personagem está aparecendo: espere até ele ficar parado",
        ]));
    }
    Ok(())
}

/// `weapon give|equip <name|id>`: a weapon of the title's list given (with
/// `weapon_give`, then put in hand with `weapon_equip` if the build has it),
/// or one the player has put in hand.
fn weapon(give: bool, words: &str) -> Result<Msg, Msg> {
    let s = game::snapshot().ok_or_else(|| Msg::plain("no state yet"))?;
    let action = if give { "weapon_give" } else { "weapon_equip" };
    if !s.has(action) {
        return Err(missing(&format!("'{action}'")));
    }
    ready_for_action(&s)?;
    let list = entries(&s, features::List::Weapons)?;
    let e = features::find(&list, words).ok_or_else(|| {
        let w = Msg::plain(words);
        Msg::fill(["no weapon «{0}» in the list", "no hay un arma «{0}» en la lista", "não há uma arma «{0}» na lista"], &[&w])
    })?;
    let here = s.pos.unwrap_or_default();
    call_action(&s, action, e.hash, here)?;
    if give && s.has("weapon_equip") {
        call_action(&s, "weapon_equip", e.hash, here)?;
    }
    let n = Msg::plain(e.label());
    Ok(if give {
        Msg::fill(["Weapon «{0}» given", "Arma «{0}» entregada", "Arma «{0}» entregue"], &[&n])
    } else {
        Msg::fill(["Weapon «{0}» in hand", "Arma «{0}» en la mano", "Arma «{0}» na mão"], &[&n])
    })
}

/// `spawn <name|id>`: a vehicle of the title's list made 5 m in front of the
/// camera, with the player on foot.
fn spawn(words: &str) -> Result<Msg, Msg> {
    let s = game::snapshot().ok_or_else(|| Msg::plain("no state yet"))?;
    if !s.has("vehicle_create") {
        return Err(missing("'vehicle_create'"));
    }
    ready_for_action(&s)?;
    if s.vehicle == Some(true) {
        return Err(Msg::new([
            "the player is in a vehicle: get out first",
            "el personaje está en un vehículo: bájate primero",
            "o personagem está em um veículo: saia primeiro",
        ]));
    }
    let list = entries(&s, features::List::Vehicles)?;
    let e = features::find(&list, words).ok_or_else(|| {
        let w = Msg::plain(words);
        Msg::fill(["no vehicle «{0}» in the list", "no hay un vehículo «{0}» en la lista", "não há um veículo «{0}» na lista"], &[&w])
    })?;
    let (Some(pos), Some(view)) = (s.pos, s.camera_view()) else { return Err(no_player()) };
    call_action(&s, "vehicle_create", e.hash, features::ahead(pos, view[0], 5.0))?;
    let n = Msg::plain(e.label());
    Ok(Msg::fill(["Vehicle «{0}» made in front of you", "Vehículo «{0}» creado delante tuyo", "Veículo «{0}» criado na sua frente"], &[&n]))
}

/// `call <routine> [args]` (development): a routine of the title called at
/// the safe point with up to four arguments as `<action>_args` takes them
/// (`hash` is 0 here; `pos` is 5 m in front of the camera). Unchecked: a
/// wrong routine or argument can end the title, as `tp` can.
fn call_command(img: &Image, routine: &str, args: &str) -> Result<String, String> {
    let s = game::snapshot().ok_or("no state yet")?;
    let r = parse_addr(img, routine).ok_or_else(|| format!("not an address: {routine}"))?;
    let safe = s.at("safe_point").ok_or("'safe_point' missing for this build")?;
    let args = features::parse_args(args)?;
    let yaw = s.camera_view().map_or(0.0, |v| v[0]);
    let pos = s.pos.map(|p| features::ahead(p, yaw, 5.0)).unwrap_or_default();
    let (ret, tid, i) = call_routine(r, arg_words(&s, &args, 0), pos, safe)?;
    Ok(format!("call: {} returned {ret:#x} (thread {tid}, debug register {i})", show(img, r)))
}

/// A result the user should see: the log (in English), and over the game
/// (in the menu's language).
fn tell(log: &mut Log, text: &Msg) {
    log.line(text.en());
    overlay::toast(text.local(), overlay::TOAST_FOR);
}

/// The same from another thread (a test plan's): the log through the worker.
pub(crate) fn say(text: &Msg) {
    note_line(text.en());
    overlay::toast(text.local(), overlay::TOAST_FOR);
}

/// The menu's and mod.txt's teleport.
fn goto(img: &Image, log: &mut Log, args: &[&str]) {
    let Some(s) = game::snapshot() else { return };
    let (label, target, view) = match args {
        [name] => match s.spots.iter().find(|sp| sp.name == *name) {
            Some(sp) => (Msg::plain(format!("«{}»", sp.name)), sp.pos, sp.view),
            None => {
                let n = Msg::plain(*name);
                return tell(log, &Msg::fill(["There is no place «{0}»", "No hay un lugar «{0}»", "Não há um local «{0}»"], &[&n]));
            }
        },
        [x, y, z] => match (x.parse::<f32>(), y.parse::<f32>(), z.parse::<f32>()) {
            (Ok(x), Ok(y), Ok(z)) => (Msg::plain(format!("{x:.1} {y:.1} {z:.1}")), [x, y, z], None),
            _ => return log.line("goto: <spot> | <x> <y> <z>"),
        },
        _ => return log.line("goto: <spot> | <x> <y> <z>"),
    };
    match teleport(img.base, target, &label) {
        Ok(m) => {
            tell(log, &m);
            if let Some(v) = view
                && let Err(why) = plan::align_camera(v)
            {
                tell(log, &why);
            }
        }
        Err(m) => tell(log, &m),
    }
}

/// Closes the game as its window's close button does (the layer then ends
/// the title cleanly), for a test plan that cannot go on.
pub(crate) fn close_game() {
    if let Some(g) = game::snapshot().and_then(|s| s.game) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_CLOSE, WM_SYSCOMMAND};
        // SAFETY: a message posted to the title's window.
        unsafe { PostMessageW(g, WM_SYSCOMMAND, SC_CLOSE as usize, 0) };
    }
}

/// The trainer's teleport: only when it can work, and checked afterwards.
/// What happened, either way, to tell.
pub(crate) fn teleport(base: u64, target: [f32; 3], label: &Msg) -> Result<Msg, Msg> {
    let refused = |why: &Msg| {
        Msg::fill(["No teleport to {0}: {1}", "No hice el teleport a {0}: {1}", "Teleporte para {0} não feito: {1}"], &[label, why])
    };
    let Some(s) = game::snapshot() else { return Err(refused(&Msg::plain("no state yet"))) };
    if let Some(why) = s.teleport_blocker(false) {
        return Err(refused(&why));
    }
    // A moment for the focus, if it was just given back.
    let start = Instant::now();
    let s = loop {
        game::with(|s| {
            s.tick(&overlay::ours());
            GOD_STORE.store(s.store, Ordering::Release);
            if s.entity != 0 {
                GOD_ENTITY.store(s.entity, Ordering::Release);
            }
        });
        let Some(s) = game::snapshot() else { return Err(refused(&Msg::plain("no state yet"))) };
        match s.teleport_blocker(true) {
            None => break s,
            Some(why) if start.elapsed() > Duration::from_millis(1500) || s.teleport_blocker(false).is_some() => {
                return Err(refused(&why));
            }
            Some(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let Some(o) = s.offsets.as_ref() else { return Err(refused(&Msg::plain("no offsets"))) };
    let (routine, safe) = (o.addr(base, "place").unwrap_or(0), o.addr(base, "safe_point").unwrap_or(0));
    if let Err(why) = place(routine, s.entity, target, safe) {
        return Err(refused(&Msg::plain(why)));
    }
    // Taken? The entity's own position comes near the target within 2 s.
    let start = Instant::now();
    let mut last = None;
    while start.elapsed() < Duration::from_secs(2) {
        last = s.entity_pos(s.entity);
        if last.is_some_and(|p| game::flat(p, target) < 3.0) {
            game::with(|g| g.pos = last);
            return Ok(Msg::fill(["Teleport to {0}: done", "Teleport a {0}: hecho", "Teleporte para {0}: feito"], &[label]));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if let Some(p) = last {
        game::with(|g| g.phase = game::Phase::NeedMove { base: p });
    }
    Err(Msg::fill(
        [
            "The game did not take the teleport to {0}: move the player and try again",
            "El juego no aceptó el teleport a {0}: mueve al personaje y prueba otra vez",
            "O jogo não aceitou o teleporte para {0}: mova o personagem e tente de novo",
        ],
        &[label],
    ))
}

/// Sets the world clock.
pub(crate) fn set_hour(h: i32, m: i32) -> Result<Msg, Msg> {
    let at = Msg::plain(format!("{h:02}:{m:02}"));
    match game::with(|s| s.set_clock(h, m)) {
        Some(Ok(())) => Ok(Msg::fill(["Time {0}", "Hora {0}", "Hora {0}"], &[&at])),
        Some(Err(why)) => Err(Msg::fill(["Time not changed: {0}", "No cambié la hora: {0}", "Hora não alterada: {0}"], &[&why])),
        None => Err(Msg::plain("no state yet")),
    }
}

/// Holds the world clock where it is, or lets it run.
pub(crate) fn freeze(on: bool) -> Result<Msg, Msg> {
    let r = game::with(|s| match (on, s.clock_blocker(), s.clock) {
        (false, _, _) => {
            s.held = None;
            Ok(Msg::new(["The time runs again", "La hora corre otra vez", "A hora corre de novo"]))
        }
        (true, None, Some((h, m))) => {
            s.held = Some((h, m));
            let at = Msg::plain(format!("{h:02}:{m:02}"));
            Ok(Msg::fill(["Time frozen at {0}", "Hora congelada en {0}", "Hora congelada em {0}"], &[&at]))
        }
        (true, Some(why), _) => Err(why),
        (true, None, None) => Err(Msg::plain("the clock is not there yet")),
    });
    r.unwrap_or_else(|| Err(Msg::plain("no state yet"))).map_err(|why| Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[&why]))
}

/// Once per run, the menu's key over the game: when the player first moves
/// (the player object exists already behind the loading screen, so being
/// found is too early to be seen), or (no offsets for this build) a while
/// after the window shows.
/// Whether it was shown.
fn hint(log: &mut Log, s: &game::State, since_start: Duration) -> bool {
    let key = Msg::plain(s.menu_key);
    let text = match s.phase {
        game::Phase::Ready => Msg::fill(
            [
                "Trainer ready: press {0} to open the menu",
                "Trainer listo: pulsa {0} para abrir el menú",
                "Trainer pronto: aperte {0} para abrir o menu",
            ],
            &[&key],
        ),
        game::Phase::NoOffsets if s.game.is_some() && since_start > Duration::from_secs(20) => Msg::fill(
            [
                "Trainer active ({0} opens the menu): no offsets for this build",
                "Trainer activo ({0} abre el menú): no hay offsets para este build",
                "Trainer ativo ({0} abre o menu): não há offsets para esta build",
            ],
            &[&key],
        ),
        _ => return false,
    };
    log.line(text.en());
    overlay::toast(text.local(), Duration::from_secs(8));
    true
}

/// The execute breakpoint on the title's respawn routine, once per run.
fn arm_respawn(img: &Image, log: &mut Log) {
    if WATCHES.iter().any(|w| w.notify.load(Ordering::Relaxed) && w.addr.load(Ordering::Relaxed) != 0) {
        return;
    }
    let Some(a) = game::snapshot().and_then(|s| s.offsets.and_then(|o| o.addr(img.base, "respawn"))) else { return };
    let Some((i, slot)) = WATCHES.iter().enumerate().find(|(_, w)| w.addr.load(Ordering::Relaxed) == 0) else {
        log.line("trainer: no free debug register for the respawn watch");
        return;
    };
    if !HANDLER.swap(true, Ordering::AcqRel) {
        // SAFETY: as for `watch`.
        unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
    }
    slot.guard.store(0, Ordering::Relaxed);
    slot.exec.store(true, Ordering::Relaxed);
    slot.notify.store(true, Ordering::Relaxed);
    slot.hits.store(0, Ordering::Relaxed);
    slot.addr.store(a, Ordering::Release);
    let (done, failed, why) = apply();
    log.line(&format!("trainer: respawns counted at {} (debug register {i}) in {}", show(img, a), applied(done, failed, &why)));
}

/// Held while the placing routine is called.
static PLACING: Mutex<()> = Mutex::new(());

/// Commands from the menu, run by the worker like lines of mod.txt.
pub(crate) static QUEUE: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
/// Texts for the menu or a toast, and how long a toast stays.
pub(crate) static TOASTS: Mutex<Vec<(String, Duration)>> = Mutex::new(Vec::new());
/// Log lines from other threads.
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(crate) fn note_line(text: &str) {
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).push(text.to_owned());
}

/// Writes out the hits the handler published since `done`.
fn drain(img: &Image, log: &mut Log, done: &mut u64) {
    let next = NEXT.load(Ordering::Acquire);
    while *done < next {
        *done += 1;
        let slot = (*done % SLOTS as u64) as usize;
        if READY[slot].load(Ordering::Acquire) != *done {
            continue;
        }
        // SAFETY: published in `READY` (see `Ring`); a copy is taken.
        let hit = unsafe { (*RING.0.get())[slot] };
        let p = decode(&hit.vector);
        let r = hit.regs;
        let what = if hit.exec { "hit" } else { "write" };
        let mut text = format!(
            "{what} #{} (watch {}, moved {:.1} m) by thread {} at {}: rax {:#x} rcx {:#x} rdx {:#x} rbx {:#x} rsi {:#x} rdi {:#x} r8 {:#x} r9 {:#x}; position {:.2} {:.2} {:.2}",
            *done, hit.watch, hit.moved, hit.tid, show(img, hit.rip), r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], p[0], p[1], p[2]
        );
        let _ = write!(
            text,
            "\n  rbp {:#x} rsp {:#x} r10 {:#x} r11 {:#x} r12 {:#x} r13 {:#x} r14 {:#x} r15 {:#x}",
            r[8], r[9], r[10], r[11], r[12], r[13], r[14], r[15]
        );
        text.push_str("\n  stack:");
        for f in &hit.frames[..hit.depth] {
            let _ = write!(text, " {}", show(img, *f));
        }
        log.line(&text);
    }
}

fn worker() {
    let dir = home();
    let _ = std::fs::create_dir_all(&dir);
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("mod-log.txt")) else { return };
    let mut log = Log(file);
    let img = loop {
        if let Some(img) = find_image() {
            break img;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    log.line(&format!("victory-probe-mod: image at {:#x} (build {}); commands from {}", img.base, img.build, dir.join("mod.txt").display()));
    text::init(overlay::setting("language").as_deref());
    log.line(&format!("trainer: menu language {} (host locale {:?})", text::NAMES[text::lang()], text::host_locale()));
    *game::STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(game::State::new(img.build.clone(), (img.base, img.size)));
    match game::snapshot() {
        Some(s) if s.offsets.is_some() => {
            log.line(&format!("trainer: offsets for build {}: {}", img.build, s.offsets_from));
            let missing = s.offsets.as_ref().map(game::Offsets::missing).unwrap_or_default();
            if !missing.is_empty() {
                log.line(&format!("trainer: mod.cfg's [{}] lacks {}: what needs them says so", img.build, missing.join(", ")));
            }
        }
        _ => log.line(&format!("trainer: no offsets for build {} (built in or a [{}] section of {}): the menu only says why", img.build, img.build, game::cfg_path().display())),
    }
    arm_respawn(&img, &mut log);
    let _ = std::thread::Builder::new().name("victory-probe-menu".into()).spawn(overlay::run);
    let state_file = dir.join("state.txt");
    let mut state_at = Instant::now();
    let started = Instant::now();
    let mut hinted = false;
    // Commands written before this start are not run again.
    let commands = dir.join("mod.txt");
    let mut offset = std::fs::metadata(&commands).map(|m| m.len()).unwrap_or(0);
    let mut done = 0u64;
    let mut pending = String::new();
    let mut applied_at = Instant::now();
    loop {
        drain(&img, &mut log, &mut done);
        if watching() && applied_at.elapsed() >= REAPPLY {
            apply_to(false);
            applied_at = Instant::now();
        }
        game::with(|s| {
            s.tick(&overlay::ours());
            GOD_STORE.store(s.store, Ordering::Release);
            if s.entity != 0 {
                GOD_ENTITY.store(s.entity, Ordering::Release);
            }
        });
        if !hinted && let Some(s) = game::snapshot() {
            hinted = hint(&mut log, &s, started.elapsed());
        }
        if state_at.elapsed() >= Duration::from_secs(1) {
            if let Some(s) = game::snapshot() {
                let _ = std::fs::write(&state_file, format!("{}\n", s.state_line()));
            }
            state_at = Instant::now();
        }
        for text in std::mem::take(&mut *NOTES.lock().unwrap_or_else(|e| e.into_inner())) {
            log.line(&text);
        }
        loop {
            let next = QUEUE.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
            let Some(line) = next else { break };
            log.line(&format!("menu: {line}"));
            run(&img, &mut log, &line);
        }
        if let Ok(mut f) = std::fs::File::open(&commands) {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len < offset {
                offset = 0;
            }
            if len > offset && f.seek(SeekFrom::Start(offset)).is_ok() {
                let mut text = String::new();
                if f.read_to_string(&mut text).is_ok() {
                    offset += text.len() as u64;
                    pending.push_str(&text);
                    while let Some(end) = pending.find('\n') {
                        let line: String = pending.drain(..=end).collect();
                        run(&img, &mut log, line.trim());
                        applied_at = Instant::now();
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_decode_with_their_sectors() {
        let mut b = [0u8; 16];
        b[0..4].copy_from_slice(&1.5f32.to_le_bytes());
        b[4..8].copy_from_slice(&(-2.0f32).to_le_bytes());
        b[8..12].copy_from_slice(&7.0f32.to_le_bytes());
        let (sx, sy) = (-74i16, -173i16);
        b[12..14].copy_from_slice(&sx.to_le_bytes());
        b[14..16].copy_from_slice(&sy.to_le_bytes());
        assert_eq!(decode(&b), [1.5 - 74.0 * 32.0, -2.0 - 173.0 * 32.0, 7.0]);
    }

    #[test]
    fn world_positions_are_plain_floats_and_a_zero() {
        assert_eq!(world([1.0, -2.0, 3.5]), [1.0f32.to_bits(), (-2.0f32).to_bits(), 3.5f32.to_bits(), 0]);
    }

    #[test]
    fn enabled_registers_come_from_dr7() {
        assert_eq!(enabled(0), 0);
        assert_eq!(enabled(0b01 | 0b01 << 6), 0b1001);
    }
}
