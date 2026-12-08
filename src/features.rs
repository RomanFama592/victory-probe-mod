//! What the trainer does with the title's data rather than its code: values
//! kept from going down (stamina, the ammunition of the weapon in hand), a
//! word kept set (the guard against being knocked down), money, the
//! cutscene flag, and the title's own lists of weapons and vehicles, read at
//! each run (so no list is stored here). Each feature reads where its data
//! lives from the build's offsets (mod.cfg, or game.rs's built-in section)
//! and stays off, saying which key it lacks, until the build has it.
//!
//! Keys, under our own names (addresses may start at `img+`, `player+` (the
//! player's entity) or `object+` (the player object), and may be pointer
//! chains, see [`game::resolve_from`]):
//!
//! * `stamina`: an f32 kept from going down while god mode or `stamina on`
//!   is on (`stamina_keep = low` for a title that counts tiredness up);
//! * `ammo`: the weapon in hand's ammunition, kept from going down while
//!   `ammo on` is on; when the chain points elsewhere (another weapon) the
//!   value kept starts again from what that one has;
//! * `knock_flag` and `knock_value`: a word written every tick while god mode
//!   or `knockdown on` is on;
//! * `money` (and `money_max`, 2147483647 when not said): the player's money,
//!   which `money add <n>` adds to;
//! * `cutscene` (and `cutscene_mask`, all bits when not said, and
//!   `cutscene_value`, any bit set when not said): a cutscene is playing,
//!   and the actions that would break one wait;
//! * `<list>_table`, `<list>_count` (an address of the count, or a plain
//!   number), `<list>_stride` (bytes from one entry to the next), and
//!   `<list>_hash` (offset of the entry's id, 0 when not said) and
//!   `<list>_name` (offset of a pointer to its name, if the entry has one),
//!   for list = `weapon` or `vehicle`;
//! * `<key>_type` = `i32`, `u32` or `f32`: how a value is kept (f32 for
//!   stamina, i32 for the others, when not said).
//!
//! What needs a call into the title (giving a weapon, making a vehicle) is
//! lib.rs's `call_at_safe_point`, with the routine and its arguments also
//! read from the offsets (see [`Call`]).

use crate::game::{self, Offsets};

/// How a value is kept in memory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    I32,
    U32,
    F32,
}

impl Num {
    /// `<key>_type`, else `default`.
    pub fn of(o: &Offsets, key: &str, default: Num) -> Num {
        match o.map.get(&format!("{key}_type")).map(|s| s.trim()) {
            Some("i32") => Num::I32,
            Some("u32") => Num::U32,
            Some("f32") => Num::F32,
            _ => default,
        }
    }

    fn less(self, a: u32, b: u32) -> bool {
        match self {
            Num::I32 => (a as i32) < (b as i32),
            Num::U32 => a < b,
            Num::F32 => f32::from_bits(a) < f32::from_bits(b),
        }
    }

    /// The value as a whole number (floats rounded toward zero).
    pub fn whole(self, v: u32) -> i64 {
        match self {
            Num::I32 => i64::from(v as i32),
            Num::U32 => i64::from(v),
            Num::F32 => f32::from_bits(v) as i64,
        }
    }

    fn make(self, n: i64) -> u32 {
        match self {
            Num::I32 => n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32 as u32,
            Num::U32 => n.clamp(0, i64::from(u32::MAX)) as u32,
            Num::F32 => (n as f32).to_bits(),
        }
    }

    pub fn show(self, v: u32) -> String {
        match self {
            Num::F32 => format!("{:.1}", f32::from_bits(v)),
            _ => self.whole(v).to_string(),
        }
    }
}

/// A value kept from going down (or up, `low`) while on: the best value seen
/// at that address since it was turned on is written back whenever the
/// title moves it the other way.
#[derive(Clone, Debug, Default)]
pub struct Keep {
    pub on: bool,
    /// The address and the best value seen there.
    best: Option<(u64, u32)>,
}

impl Keep {
    /// The value to write back at `at`, which holds `now`, if any.
    pub fn step(&mut self, ty: Num, low: bool, at: u64, now: u32) -> Option<u32> {
        if !self.on {
            self.best = None;
            return None;
        }
        let worse = |a: u32, b: u32| if low { ty.less(b, a) } else { ty.less(a, b) };
        match self.best {
            Some((a, b)) if a == at && worse(now, b) => Some(b),
            Some((a, b)) if a == at && !worse(b, now) => None,
            _ => {
                self.best = Some((at, now));
                None
            }
        }
    }
}

/// Money after adding `n` to `now`, never below 0 nor above `max`.
pub fn add_money(ty: Num, now: u32, n: i64, max: i64) -> u32 {
    ty.make(ty.whole(now).saturating_add(n).clamp(0, max.max(0)))
}

/// The amounts the menu's money item steps through with ← →.
pub const AMOUNTS: [i64; 4] = [1_000, 10_000, 100_000, 1_000_000];

/// Whether the cutscene word says one is playing.
pub fn in_cutscene(word: u32, mask: u32, value: Option<u32>) -> bool {
    match value {
        Some(v) => word & mask == v & mask,
        None => word & mask != 0,
    }
}

/// An entry of one of the title's lists: its id and, if the entry has one,
/// its name.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub hash: u32,
    pub name: Option<String>,
}

impl Entry {
    /// What the menu and the log show: the name, else the id.
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("{:#010x}", self.hash))
    }
}

/// Most entries read from a list: a count read wrong (a load) must not walk
/// gigabytes.
pub const MAX_ENTRIES: u64 = 4096;

/// The lists the trainer reads: weapons, vehicles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum List {
    Weapons,
    Vehicles,
}

impl List {
    pub fn prefix(self) -> &'static str {
        match self {
            List::Weapons => "weapon",
            List::Vehicles => "vehicle",
        }
    }
    /// The key whose presence turns the list on.
    pub fn key(self) -> &'static str {
        match self {
            List::Weapons => "weapon_table",
            List::Vehicles => "vehicle_table",
        }
    }
}

/// A list's entries as the title has them now, or the key that is missing
/// (or unreadable). `at` resolves an address key, `num` reads a plain number.
pub fn read_list(list: List, at: impl Fn(&str) -> Option<u64>, num: impl Fn(&str) -> Option<u64>) -> Result<Vec<Entry>, String> {
    let p = list.prefix();
    let k = |s: &str| format!("{p}_{s}");
    let start = at(&k("table")).ok_or_else(|| k("table"))?;
    // The count: a plain number, else a u32 at an address.
    let count = num(&k("count")).or_else(|| at(&k("count")).and_then(game::read_u32).map(u64::from)).ok_or_else(|| k("count"))?;
    let stride = num(&k("stride")).filter(|&s| s >= 4).ok_or_else(|| k("stride"))?;
    let hash_at = num(&k("hash")).unwrap_or(0);
    let name_at = num(&k("name"));
    let mut out = Vec::new();
    for i in 0..count.min(MAX_ENTRIES) {
        let e = start + i * stride;
        let Some(hash) = game::read_u32(e + hash_at) else { break };
        if hash == 0 {
            continue;
        }
        let name = name_at.and_then(|n| game::read_u64(e + n)).and_then(read_name);
        out.push(Entry { hash, name });
    }
    Ok(out)
}

/// A name the title keeps as a pointer to text: up to 64 printable bytes
/// before a zero, else none.
fn read_name(p: u64) -> Option<String> {
    if p < 0x10000 {
        return None;
    }
    let b = game::read::<64>(p).or_else(|| game::read::<16>(p).map(|s| {
        let mut b = [0u8; 64];
        b[..16].copy_from_slice(&s);
        b
    }))?;
    let end = b.iter().position(|&c| c == 0)?;
    let s = &b[..end];
    (!s.is_empty() && s.iter().all(|c| c.is_ascii_graphic() || *c == b' ')).then(|| String::from_utf8_lossy(s).into_owned())
}

/// The entry a user's words name: its name (any case), or its id in hex
/// (`0x...`) or decimal.
pub fn find<'a>(entries: &'a [Entry], words: &str) -> Option<&'a Entry> {
    let w = words.trim();
    let id = match w.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => w.parse().ok(),
    };
    entries.iter().find(|e| e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(w))).or_else(|| entries.iter().find(|e| Some(e.hash) == id))
}

/// A call into the title the offsets describe: the routine (`<action>`) and
/// up to four arguments (`<action>_args`, words apart). Each argument goes in
/// both the integer and the vector register of its place, so a routine that
/// takes floats in some places reads them where it looks:
///
/// * `player`, `object`: the player's entity, the player object;
/// * `hash`: the chosen entry's id;
/// * `pos`: a pointer to a world position 5 m in front of the camera
///   (16-byte aligned, as the placing routine takes one);
/// * `heading`: the camera's yaw as an f32 (radians);
/// * `f:<x>`: an f32; anything else: a number (hex with 0x).
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Player,
    Object,
    Hash,
    Pos,
    Heading,
    Word(u64),
}

/// `<action>_args`, or what in it is not an argument.
pub fn parse_args(text: &str) -> Result<Vec<Arg>, String> {
    let args: Vec<Arg> = text
        .split_whitespace()
        .map(|w| {
            Ok(match w {
                "player" => Arg::Player,
                "object" => Arg::Object,
                "hash" => Arg::Hash,
                "pos" => Arg::Pos,
                "heading" => Arg::Heading,
                _ => match w.strip_prefix("f:") {
                    Some(f) => Arg::Word(u64::from(f.parse::<f32>().map_err(|_| w.to_owned())?.to_bits())),
                    None => Arg::Word(match w.strip_prefix("0x") {
                        Some(h) => u64::from_str_radix(h, 16).map_err(|_| w.to_owned())?,
                        None => w.parse::<i64>().map_err(|_| w.to_owned())? as u64,
                    }),
                },
            })
        })
        .collect::<Result<_, String>>()?;
    if args.len() > 4 {
        return Err("more than four arguments".into());
    }
    Ok(args)
}

/// A world position `metres` in front of `from`, toward the camera's yaw
/// (degrees, 0 along +x), on the same height.
pub fn ahead(from: [f32; 3], yaw_deg: f32, metres: f32) -> [f32; 3] {
    let r = yaw_deg.to_radians();
    [from[0] + r.cos() * metres, from[1] + r.sin() * metres, from[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_value_goes_back_up_and_follows_a_new_best() {
        let mut k = Keep { on: true, ..Keep::default() };
        let f = |v: f32| v.to_bits();
        assert_eq!(k.step(Num::F32, false, 0x10, f(100.0)), None);
        assert_eq!(k.step(Num::F32, false, 0x10, f(80.0)), Some(f(100.0)));
        // Above the best (a new maximum): kept from then on.
        assert_eq!(k.step(Num::F32, false, 0x10, f(120.0)), None);
        assert_eq!(k.step(Num::F32, false, 0x10, f(119.0)), Some(f(120.0)));
        // Another weapon: what it has is the start.
        assert_eq!(k.step(Num::F32, false, 0x20, f(5.0)), None);
        assert_eq!(k.step(Num::F32, false, 0x20, f(4.0)), Some(f(5.0)));
        k.on = false;
        assert_eq!(k.step(Num::F32, false, 0x20, f(1.0)), None);
        k.on = true;
        assert_eq!(k.step(Num::F32, false, 0x20, f(1.0)), None);
    }

    #[test]
    fn a_low_kept_value_is_kept_from_going_up() {
        let mut k = Keep { on: true, ..Keep::default() };
        assert_eq!(k.step(Num::I32, true, 1, 3), None);
        assert_eq!(k.step(Num::I32, true, 1, 9), Some(3));
        assert_eq!(k.step(Num::I32, true, 1, 0), None);
        assert_eq!(k.step(Num::I32, true, 1, 2), Some(0));
    }

    #[test]
    fn money_stays_between_zero_and_its_top() {
        assert_eq!(add_money(Num::I32, 500, 1_000, i64::from(i32::MAX)), 1_500);
        assert_eq!(add_money(Num::I32, (i32::MAX - 5) as u32, 1_000, i64::from(i32::MAX)), i32::MAX as u32);
        assert_eq!(add_money(Num::I32, 500, -1_000, i64::from(i32::MAX)), 0);
        assert_eq!(add_money(Num::U32, 10, 100, 50), 50);
        assert_eq!(f32::from_bits(add_money(Num::F32, 2.5f32.to_bits(), 10, 1_000)), 12.0);
    }

    #[test]
    fn the_cutscene_word_reads_with_its_mask_and_value() {
        assert!(in_cutscene(0x100, u32::MAX, None));
        assert!(!in_cutscene(0, u32::MAX, None));
        assert!(!in_cutscene(0x100, 0xff, None));
        assert!(in_cutscene(0x0203, 0xff, Some(3)));
        assert!(!in_cutscene(0x0204, 0xff, Some(3)));
    }

    #[test]
    fn a_list_is_read_from_the_titles_memory_and_skips_empty_entries() {
        // Three entries of 16 bytes: the id at +4, a pointer to the name at +8.
        let names = [c"pistol".as_ptr() as u64, 0, c"bat".as_ptr() as u64];
        let mut table = [0u8; 48];
        for (i, (id, name)) in [(0x11u32, names[0]), (0, names[1]), (0x33, names[2])].into_iter().enumerate() {
            table[i * 16 + 4..i * 16 + 8].copy_from_slice(&id.to_le_bytes());
            table[i * 16 + 8..i * 16 + 16].copy_from_slice(&name.to_le_bytes());
        }
        let start = table.as_ptr() as u64;
        let at = |k: &str| (k == "weapon_table").then_some(start);
        let num = |k: &str| match k {
            "weapon_count" => Some(3),
            "weapon_stride" => Some(16),
            "weapon_hash" => Some(4),
            "weapon_name" => Some(8),
            _ => None,
        };
        let got = read_list(List::Weapons, at, num).unwrap();
        assert_eq!(got, vec![Entry { hash: 0x11, name: Some("pistol".into()) }, Entry { hash: 0x33, name: Some("bat".into()) }]);
        assert_eq!(find(&got, "BAT").map(|e| e.hash), Some(0x33));
        assert_eq!(find(&got, "0x11").map(|e| e.label()), Some("pistol".into()));
        assert_eq!(find(&got, "51").map(|e| e.hash), Some(0x33));
        assert_eq!(read_list(List::Vehicles, at, num), Err("vehicle_table".into()));
        let no_stride = |k: &str| if k == "weapon_stride" { None } else { num(k) };
        assert_eq!(read_list(List::Weapons, at, no_stride), Err("weapon_stride".into()));
    }

    #[test]
    fn call_arguments_are_named_or_numbers() {
        assert_eq!(parse_args("object hash 0x10 -1").unwrap(), vec![Arg::Object, Arg::Hash, Arg::Word(16), Arg::Word(u64::MAX)]);
        assert_eq!(parse_args("pos f:1.5").unwrap(), vec![Arg::Pos, Arg::Word(u64::from(1.5f32.to_bits()))]);
        assert!(parse_args("player hash 1 2 3").is_err());
        assert_eq!(parse_args("player banana"), Err("banana".into()));
    }

    #[test]
    fn ahead_is_along_the_cameras_yaw() {
        let p = ahead([10.0, 20.0, 3.0], 90.0, 5.0);
        assert!((p[0] - 10.0).abs() < 1e-4 && (p[1] - 25.0).abs() < 1e-4 && p[2] == 3.0);
    }
}
