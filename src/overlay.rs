//! The F4 menu: a small window over the title's, drawn with GDI.
//!
//! Why a window of its own and not the layer's F1 menu: this DLL is a mod,
//! outside the layer, and must not depend on its present path.
//!
//! Why a low-level keyboard hook and no focus: the layer reads the keyboard
//! with `GetAsyncKeyState` whenever the foreground window belongs to this
//! process (crates/victory-hle/src/modules/gameinput.rs, `focused()`), and
//! the menu's window does, so giving it the focus hid nothing from the
//! title: arrows and Enter reached the game too (seen 2026-11-29). A key a
//! low-level hook swallows never reaches the async key state, so while the
//! menu is shown the hook takes the keys it uses (arrows, Enter, Esc,
//! Delete, the menu key; letters, digits and Backspace while a name is
//! typed) and hands them to the menu; every other key, the mouse and the
//! layer's scripted keys (VICTORY_KEYS_FILE) still reach the title. The
//! window never takes the focus, so an action runs with the title's focus
//! as it was. Keys are only taken while this process is in the foreground,
//! and never with Alt held (Alt+F4, Alt+Enter stay the layer's).
//!
//! The key: F4, unless another program holds it as a global hotkey; then the
//! nearest free one. The layer itself reads F1, F2, F3, F7, F8 and F9
//! (crates/victory-gpu/src/host/menu.rs, host/panel.rs, capture.rs) and F10
//! is Windows' menu key, so those are never taken. `menu_key = F6` at the top
//! of mod.cfg asks for another.
//!
//! Where it shows: one of the four corners or the middle of an edge of the
//! title's window, and the language (text.rs): both chosen under Settings
//! in the menu, applied at once and kept in `menu.cfg` (`position`,
//! `language = auto|en|es|pt`).
//!
//! Every action here is a command line of the worker (`goto`, `save`,
//! `forget`, `hour`, `freeze`), so a script can do the same through mod.txt.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DeleteDC, DeleteObject, EndPaint, FillRect, HDC, HFONT,
    InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    TextOutW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F4,
    VK_F5, VK_F6, VK_F11, VK_F12, VK_LEFT, VK_OEM_MINUS, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, HC_ACTION, HWND_TOPMOST, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LWA_ALPHA, MSG, PostMessageW,
    RegisterClassW, SMTO_ABORTIFHUNG, SW_HIDE, SendMessageTimeoutW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetLayeredWindowAttributes, SetTimer, SetWindowPos,
    SetWindowsHookExW, ShowWindow, TranslateMessage, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_PAINT, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, MA_NOACTIVATE,
};

use crate::game::{self, State};
use crate::text::{Msg, pick};

pub static MENU: AtomicUsize = AtomicUsize::new(0);
pub static TOAST: AtomicUsize = AtomicUsize::new(0);

/// Our own windows, never taken for the title's.
pub fn ours() -> [HWND; 2] {
    [MENU.load(Ordering::Relaxed) as HWND, TOAST.load(Ordering::Relaxed) as HWND]
}

const WIDTH: i32 = 640;
const ROW: i32 = 26;
const PAD: i32 = 14;
const MARGIN: i32 = 24;
pub const TOAST_FOR: Duration = Duration::from_secs(4);
/// A key the hook took, for the menu: wparam = the key, lparam = 1 with Shift.
const WM_MENU_KEY: u32 = WM_APP + 1;
/// Hide the menu and the message (a screenshot is taken).
const WM_HIDE_ALL: u32 = WM_APP + 2;

const BG: u32 = 0x00201c1c;
const FG: u32 = 0x00f0f0f0;
const DIM: u32 = 0x00808080;
const SEL: u32 = 0x00704a1e;
const OK: u32 = 0x0060d070;
const WARN: u32 = 0x0040b0f0;

/// The eight places, clockwise from the top-left: the name kept in
/// menu.cfg, the label in each language, (column, row) 0..=2.
const PLACES: [(&str, [&str; 3], i32, i32); 8] = [
    ("top-left", ["top left", "arriba a la izquierda", "em cima à esquerda"], 0, 0),
    ("top", ["top centre", "arriba al centro", "em cima ao centro"], 1, 0),
    ("top-right", ["top right", "arriba a la derecha", "em cima à direita"], 2, 0),
    ("right", ["right, middle", "a la derecha, al medio", "à direita, no meio"], 2, 1),
    ("bottom-right", ["bottom right", "abajo a la derecha", "embaixo à direita"], 2, 2),
    ("bottom", ["bottom centre", "abajo al centro", "embaixo ao centro"], 1, 2),
    ("bottom-left", ["bottom left", "abajo a la izquierda", "embaixo à esquerda"], 0, 2),
    ("left", ["left, middle", "a la izquierda, al medio", "à esquerda, no meio"], 0, 1),
];
/// The Spanish names the first build of the menu saved, still read.
const OLD_PLACES: [&str; 8] =
    ["arriba-izquierda", "arriba-centro", "arriba-derecha", "derecha-centro", "abajo-derecha", "abajo-centro", "abajo-izquierda", "izquierda-centro"];

#[derive(Clone, PartialEq)]
enum Item {
    Spot(String),
    Save,
    Hour,
    Freeze,
    God,
    NoFall,
    Settings,
    Close,
    // Under Settings:
    Place,
    Language,
    Back,
}

#[derive(Default)]
struct Ui {
    open: bool,
    /// Showing the Settings page.
    settings: bool,
    sel: usize,
    /// Typing a name for the spot being saved.
    entry: Option<String>,
    /// The spot a first Delete asked about.
    confirm: Option<String>,
    msg: String,
    key: u16,
    key_name: &'static str,
    /// Index into [`PLACES`].
    place: usize,
    toast: Option<(String, Instant, Duration)>,
    font: HFONT,
    bold: HFONT,
    /// Keys whose press the hook took: their release is taken too (a release
    /// alone would leave the title's key state as it was, and the reverse
    /// would leave a key held down for it).
    swallowed: HashSet<u32>,
}

thread_local! {
    static UI: RefCell<Ui> = RefCell::new(Ui::default());
}

/// Hides the menu and the message for a screenshot, and waits until they are
/// (from any thread but the menu's).
pub fn hide_for_shot() {
    let menu = MENU.load(Ordering::Relaxed) as HWND;
    if menu.is_null() {
        return;
    }
    let mut done = 0usize;
    // SAFETY: a message to our own window, answered by the menu's thread.
    unsafe { SendMessageTimeoutW(menu, WM_HIDE_ALL, 0, 0, SMTO_ABORTIFHUNG, 1000, &mut done) };
}

/// Shows `text` over the title for `how_long` (from any thread).
pub fn toast(text: &str, how_long: Duration) {
    crate::TOASTS.lock().unwrap_or_else(|e| e.into_inner()).push((text.to_owned(), how_long));
}

fn items(s: &State, settings: bool) -> Vec<Item> {
    if settings {
        return vec![Item::Place, Item::Language, Item::Back];
    }
    let mut v: Vec<Item> = s.spots.iter().map(|sp| Item::Spot(sp.name.clone())).collect();
    v.extend([Item::Save, Item::Hour, Item::Freeze, Item::God, Item::NoFall, Item::Settings, Item::Close]);
    v
}

fn page() -> bool {
    UI.with_borrow(|u| u.settings)
}

/// The language choices, as menu.cfg keeps them: auto, then text::NAMES.
const LANGUAGES: [&str; 4] = ["auto", "en", "es", "pt"];
/// Each language's name in itself.
const LANGUAGE_NAMES: [&str; 3] = ["English", "Español", "Português"];

fn move_language(by: i32) {
    let now = LANGUAGES.iter().position(|l| Some(*l) == setting("language").as_deref()).unwrap_or(0);
    let next = LANGUAGES[(now as i32 + by).rem_euclid(LANGUAGES.len() as i32) as usize];
    crate::text::init(Some(next));
    set_setting("language", next);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn queue(line: String) {
    crate::QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(line);
}

// ---------------------------------------------------------------------------
// Settings of the menu itself

fn settings_path() -> std::path::PathBuf {
    crate::home().join("menu.cfg")
}

fn settings() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

/// A key of menu.cfg.
pub fn setting(key: &str) -> Option<String> {
    settings().into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Sets a key of menu.cfg, keeping the others.
fn set_setting(key: &str, value: &str) {
    let mut all = settings();
    match all.iter_mut().find(|(k, _)| k == key) {
        Some(kv) => kv.1 = value.to_owned(),
        None => all.push((key.to_owned(), value.to_owned())),
    }
    if !all.iter().any(|(k, _)| k == "language") {
        all.push(("language".into(), "auto".into()));
    }
    let mut text = format!(
        "# victory-probe-mod: the F4 menu's own settings\n# position: {}\n# language: auto (the game's), en, es, pt\n",
        PLACES.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")
    );
    for (k, v) in all {
        text.push_str(&format!("{k} = {v}\n"));
    }
    let _ = std::fs::write(settings_path(), text);
}

fn load_place() -> usize {
    setting("position")
        .and_then(|v| PLACES.iter().position(|p| p.0 == v).or_else(|| OLD_PLACES.iter().position(|p| *p == v)))
        .unwrap_or(0)
}

fn save_place(i: usize) {
    set_setting("position", PLACES[i].0);
}

/// The key for the menu: the one asked for, else F4, else the nearest that
/// no other program holds.
fn pick_key() -> (u16, &'static str) {
    let names: [(&str, u16); 5] = [("F4", VK_F4), ("F5", VK_F5), ("F6", VK_F6), ("F11", VK_F11), ("F12", VK_F12)];
    let (_, global) = game::load_offsets("");
    let asked = global.get("menu_key").map(|k| k.to_ascii_uppercase());
    let mut order: Vec<(&'static str, u16)> = names.to_vec();
    if let Some(a) = asked
        && let Some(i) = order.iter().position(|(n, _)| *n == a)
    {
        let k = order.remove(i);
        order.insert(0, k);
    }
    for (name, vk) in &order {
        // SAFETY: a thread hotkey, given back at once: only asks whether another program holds it.
        unsafe {
            if RegisterHotKey(std::ptr::null_mut(), 0x5650, MOD_NOREPEAT, u32::from(*vk)) != 0 {
                UnregisterHotKey(std::ptr::null_mut(), 0x5650);
                return (*vk, name);
            }
        }
    }
    (VK_F4, "F4")
}

fn font(height: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    // SAFETY: plain call; the face name outlives it.
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            u32::from(OUT_DEFAULT_PRECIS),
            u32::from(CLIP_DEFAULT_PRECIS),
            u32::from(CLEARTYPE_QUALITY),
            0,
            face.as_ptr(),
        )
    }
}

/// The menu's thread: makes the windows and the keyboard hook and runs their messages.
pub fn run() {
    let (key, key_name) = pick_key();
    game::with(|s| s.menu_key = key_name);
    // SAFETY: plain Win32 calls; class names and procedures are 'static.
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let menu_class = wide("VictoryProbeMenu");
        let toast_class = wide("VictoryProbeToast");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(menu_proc);
        wc.hInstance = inst;
        wc.lpszClassName = menu_class.as_ptr();
        RegisterClassW(&wc);
        wc.lpfnWndProc = Some(toast_proc);
        wc.lpszClassName = toast_class.as_ptr();
        RegisterClassW(&wc);
        let title = wide("victory-probe-mod");
        // A hidden owner: owned windows are not "main windows", so scripts
        // that take a process's main window (.NET's MainWindowHandle, the
        // screenshot and teleport helpers) still find the title's.
        let owner = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            toast_class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            inst,
            std::ptr::null(),
        );
        let make = |class: &[u16], ex: u32, h: i32| {
            CreateWindowExW(ex, class.as_ptr(), title.as_ptr(), WS_POPUP, 0, 0, WIDTH, h, owner, std::ptr::null_mut(), inst, std::ptr::null())
        };
        let base = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE;
        let menu = make(&menu_class, base, 200);
        let toast = make(&toast_class, base | WS_EX_TRANSPARENT, ROW + PAD);
        if menu.is_null() || toast.is_null() {
            crate::note_line("menu: the windows could not be made; no menu this run");
            return;
        }
        SetLayeredWindowAttributes(menu, 0, 248, LWA_ALPHA);
        SetLayeredWindowAttributes(toast, 0, 240, LWA_ALPHA);
        MENU.store(menu as usize, Ordering::Relaxed);
        TOAST.store(toast as usize, Ordering::Relaxed);
        UI.with_borrow_mut(|u| {
            u.key = key;
            u.key_name = key_name;
            u.place = load_place();
            u.font = font(20, 400);
            u.bold = font(20, 700);
        });
        if SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), inst, 0).is_null() {
            crate::note_line("menu: no keyboard hook; no menu this run");
            return;
        }
        crate::note_line(&format!("menu: {key_name} opens the trainer menu over the game"));
        SetTimer(menu, 1, 100, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

// ---------------------------------------------------------------------------
// The keyboard hook

fn ours_in_front() -> bool {
    let mut pid = 0u32;
    // SAFETY: plain queries.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        pid == GetCurrentProcessId()
    }
}

/// Keys typed into a spot's name.
fn typable(vk: u32) -> bool {
    matches!(vk, 0x30..=0x39 | 0x41..=0x5A) || [VK_SPACE, VK_OEM_MINUS, VK_SUBTRACT, VK_BACK].map(u32::from).contains(&vk)
}

/// Whether the menu takes this key now.
fn wanted(u: &Ui, vk: u32) -> bool {
    if vk == u32::from(u.key) {
        return true;
    }
    if !u.open {
        return false;
    }
    if u.entry.is_some() && typable(vk) {
        return true;
    }
    [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_ESCAPE, VK_DELETE].map(u32::from).contains(&vk)
}

/// Runs on the menu's thread, between the key and everything else (the
/// title's async key state included); must return quickly, so the menu
/// gets the key as a posted message.
unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, l points at the key's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        let down = matches!(w as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let vk = k.vkCode;
        let take = UI.with_borrow_mut(|u| {
            if !down {
                return u.swallowed.remove(&vk);
            }
            if k.flags & LLKHF_ALTDOWN != 0 || !ours_in_front() || !wanted(u, vk) {
                return false;
            }
            let repeat = !u.swallowed.insert(vk);
            let repeats_ok = [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_BACK].map(u32::from).contains(&vk);
            if !repeat || repeats_ok {
                // SAFETY: plain queries and a post to our own window.
                unsafe {
                    let shift = GetAsyncKeyState(i32::from(VK_SHIFT)) < 0;
                    PostMessageW(MENU.load(Ordering::Relaxed) as HWND, WM_MENU_KEY, vk as WPARAM, LPARAM::from(shift));
                }
            }
            true
        });
        if take {
            return 1;
        }
    }
    // SAFETY: passing the key on.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
}

// ---------------------------------------------------------------------------
// Placement

/// Top-left for a `w`×`h` window at the chosen place of the title's window.
fn place_at(game: Option<HWND>, w: i32, h: i32) -> (i32, i32) {
    let (_, _, col, row) = PLACES[UI.with_borrow(|u| u.place)];
    let Some(g) = game else { return (MARGIN, MARGIN) };
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: plain calls; a zeroed RECT is valid.
    let mut r: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        ClientToScreen(g, &mut p);
        GetClientRect(g, &mut r);
    }
    let pick = |origin: i32, size: i32, own: i32, at: i32| match at {
        0 => origin + MARGIN,
        1 => origin + (size - own) / 2,
        _ => origin + size - own - MARGIN,
    };
    (pick(p.x, r.right, w, col), pick(p.y, r.bottom, h, row))
}

fn rows(s: &State) -> i32 {
    // Settings has one more line: who made it.
    3 + items(s, page()).len() as i32 + 2 + i32::from(page())
}

fn place_menu(menu: HWND) {
    let Some(s) = game::snapshot() else { return };
    let h = rows(&s) * ROW + 2 * PAD;
    let (x, y) = place_at(s.game, WIDTH, h);
    // SAFETY: plain call on our own window.
    unsafe { SetWindowPos(menu, HWND_TOPMOST, x, y, WIDTH, h, SWP_NOACTIVATE) };
}

fn open_menu(menu: HWND) {
    let Some(s) = game::snapshot() else { return };
    let main = items(&s, false).len();
    UI.with_borrow_mut(|u| {
        u.open = true;
        u.settings = false;
        u.entry = None;
        u.confirm = None;
        u.msg.clear();
        u.sel = u.sel.min(main - 1);
    });
    place_menu(menu);
    // SAFETY: plain calls on our own window; it never takes the focus.
    unsafe {
        ShowWindow(menu, SW_SHOWNOACTIVATE);
        InvalidateRect(menu, std::ptr::null(), 0);
    }
}

fn close_menu(menu: HWND) {
    UI.with_borrow_mut(|u| {
        u.open = false;
        u.entry = None;
    });
    // SAFETY: plain call.
    unsafe { ShowWindow(menu, SW_HIDE) };
}

fn show_toast(text: String, how_long: Duration) {
    let t = TOAST.load(Ordering::Relaxed) as HWND;
    let game = game::snapshot().and_then(|s| s.game);
    let (x, y) = place_at(game, WIDTH, ROW + PAD);
    UI.with_borrow_mut(|u| u.toast = Some((text, Instant::now(), how_long)));
    // SAFETY: plain calls on our own window.
    unsafe {
        SetWindowPos(t, HWND_TOPMOST, x, y, WIDTH, ROW + PAD, SWP_NOACTIVATE);
        ShowWindow(t, SW_SHOWNOACTIVATE);
        InvalidateRect(t, std::ptr::null(), 0);
    }
}

fn on_timer(menu: HWND) {
    let open = UI.with_borrow(|u| u.open);
    if open && !ours_in_front() {
        // Another program in front: the menu goes, and gives its keys back.
        close_menu(menu);
    }
    let next: Vec<(String, Duration)> = std::mem::take(&mut *crate::TOASTS.lock().unwrap_or_else(|e| e.into_inner()));
    if let Some((last, how_long)) = next.into_iter().last() {
        if UI.with_borrow(|u| u.open) {
            UI.with_borrow_mut(|u| u.msg = last);
        } else {
            show_toast(last, how_long);
        }
    }
    let expired = UI.with_borrow(|u| u.toast.as_ref().is_some_and(|(_, at, how_long)| at.elapsed() > *how_long));
    if expired {
        UI.with_borrow_mut(|u| u.toast = None);
        // SAFETY: plain call on our own window.
        unsafe { ShowWindow(TOAST.load(Ordering::Relaxed) as HWND, SW_HIDE) };
    }
    if UI.with_borrow(|u| u.open) {
        // The state lines follow the game; the window follows the title's.
        place_menu(menu);
        // SAFETY: plain call on our own window.
        unsafe { InvalidateRect(menu, std::ptr::null(), 0) };
    }
}

fn set_msg(text: impl Into<String>) {
    UI.with_borrow_mut(|u| u.msg = text.into());
}

/// "Can't: <why>", in the menu's language.
fn refuse(why: &Msg) {
    set_msg(Msg::fill(["Can't: {0}", "No: {0}", "Não: {0}"], &[why]).local());
}

fn move_place(menu: HWND, by: i32) {
    let i = UI.with_borrow_mut(|u| {
        u.place = (u.place as i32 + by).rem_euclid(PLACES.len() as i32) as usize;
        u.place
    });
    save_place(i);
    place_menu(menu);
}

/// Runs the chosen item.
fn choose(menu: HWND, item: &Item, s: &State) {
    match item {
        Item::Spot(name) => match s.teleport_blocker(true) {
            Some(why) => refuse(&why),
            None => {
                close_menu(menu);
                queue(format!("goto {name}"));
            }
        },
        Item::Save => match s.pos {
            Some(_) => UI.with_borrow_mut(|u| u.entry = Some(format!("{}{}", pick(["place", "lugar", "local"]), s.spots.len() + 1))),
            None => refuse(&Msg::new(["the player is not found", "no encuentro al personaje", "personagem não encontrado"])),
        },
        Item::Hour => step_hour(s, 1),
        Item::Freeze => match s.clock_blocker() {
            Some(why) => refuse(&why),
            None => queue(if s.held.is_some() { "freeze off".into() } else { "freeze on".into() }),
        },
        Item::God => match (s.god, s.store) {
            (true, _) => queue("god off".into()),
            (false, 0) => refuse(&Msg::new([
                "the player's health is not found (be on foot in the world)",
                "no encuentro la vida del personaje (tiene que estar a pie en el mundo)",
                "não encontro a vida do personagem (tem que estar a pé no mundo)",
            ])),
            (false, _) => queue("god on".into()),
        },
        Item::NoFall => match (s.no_fall, s.entity) {
            (true, _) => queue("nofall off".into()),
            (false, 0) => refuse(&Msg::new([
                "the player is not found (be on foot in the world)",
                "no encuentro al personaje (tiene que estar a pie en el mundo)",
                "não encontro o personagem (tem que estar a pé no mundo)",
            ])),
            (false, _) => queue("nofall on".into()),
        },
        Item::Settings => {
            UI.with_borrow_mut(|u| {
                u.settings = true;
                u.sel = 0;
                u.msg.clear();
            });
            place_menu(menu);
        }
        Item::Place => move_place(menu, 1),
        Item::Language => move_language(1),
        Item::Back => back(menu, s),
        Item::Close => close_menu(menu),
    }
}

/// From Settings back to the main page, on its Settings item.
fn back(menu: HWND, s: &State) {
    let at = items(s, false).iter().position(|i| *i == Item::Settings).unwrap_or(0);
    UI.with_borrow_mut(|u| {
        u.settings = false;
        u.sel = at;
        u.msg.clear();
    });
    place_menu(menu);
}

fn step_hour(s: &State, by: i32) {
    match (s.clock_blocker(), s.clock) {
        (None, Some((h, m))) => queue(format!("hour {}:{m:02}", (h + by).rem_euclid(24))),
        (Some(why), _) => refuse(&why),
        _ => {}
    }
}

/// The character a key types into a name, if any.
fn typed(vk: u32, shift: bool) -> Option<char> {
    match vk {
        0x30..=0x39 => char::from_u32(vk),
        0x41..=0x5A => char::from_u32(if shift { vk } else { vk + 0x20 }),
        v if v == u32::from(VK_SPACE) => Some('-'),
        v if v == u32::from(VK_OEM_MINUS) || v == u32::from(VK_SUBTRACT) => Some(if shift { '_' } else { '-' }),
        _ => None,
    }
}

fn on_key(menu: HWND, vk: u32, shift: bool) {
    let Some(s) = game::snapshot() else { return };
    let (open, key) = UI.with_borrow(|u| (u.open, u32::from(u.key)));
    if !open {
        if vk == key {
            open_menu(menu);
        }
        return;
    }
    let list = items(&s, page());
    let (sel, entry) = UI.with_borrow(|u| (u.sel.min(list.len() - 1), u.entry.clone()));
    if let Some(name) = entry {
        match vk {
            v if v == u32::from(VK_RETURN) => {
                let name = game::clean_name(&name);
                UI.with_borrow_mut(|u| u.entry = None);
                if name.is_empty() {
                    set_msg(pick(["The name is empty", "El nombre quedó vacío", "O nome ficou vazio"]));
                } else {
                    queue(format!("save {name}"));
                }
            }
            v if v == u32::from(VK_ESCAPE) => UI.with_borrow_mut(|u| u.entry = None),
            v if v == u32::from(VK_BACK) => UI.with_borrow_mut(|u| {
                if let Some(e) = u.entry.as_mut() {
                    e.pop();
                }
            }),
            _ => {
                if let Some(c) = typed(vk, shift) {
                    UI.with_borrow_mut(|u| {
                        if let Some(e) = u.entry.as_mut()
                            && e.chars().count() < 24
                        {
                            e.push(c);
                        }
                    });
                }
            }
        }
        return;
    }
    if vk == u32::from(VK_ESCAPE) && page() {
        back(menu, &s);
        return;
    }
    if vk == key || vk == u32::from(VK_ESCAPE) {
        close_menu(menu);
        return;
    }
    let item = &list[sel];
    if vk != u32::from(VK_DELETE) {
        UI.with_borrow_mut(|u| u.confirm = None);
    }
    let vk16 = vk as u16;
    match vk16 {
        VK_UP => UI.with_borrow_mut(|u| u.sel = (sel + list.len() - 1) % list.len()),
        VK_DOWN => UI.with_borrow_mut(|u| u.sel = (sel + 1) % list.len()),
        VK_LEFT if *item == Item::Hour => step_hour(&s, -1),
        VK_RIGHT if *item == Item::Hour => step_hour(&s, 1),
        VK_LEFT if *item == Item::Place => move_place(menu, -1),
        VK_RIGHT if *item == Item::Place => move_place(menu, 1),
        VK_LEFT if *item == Item::Language => move_language(-1),
        VK_RIGHT if *item == Item::Language => move_language(1),
        VK_RETURN => choose(menu, item, &s),
        VK_DELETE => {
            if let Item::Spot(name) = item {
                let again = UI.with_borrow(|u| u.confirm.as_deref() == Some(name.as_str()));
                if again {
                    UI.with_borrow_mut(|u| u.confirm = None);
                    queue(format!("forget {name}"));
                } else {
                    UI.with_borrow_mut(|u| u.confirm = Some(name.clone()));
                    let n = Msg::plain(name.as_str());
                    set_msg(Msg::fill(["Del again to delete «{0}»", "Supr otra vez para borrar «{0}»", "Del de novo para apagar «{0}»"], &[&n]).local());
                }
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn menu_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => on_timer(h),
        WM_MENU_KEY => {
            on_key(h, w as u32, l != 0);
            // SAFETY: plain call on our own window.
            unsafe { InvalidateRect(h, std::ptr::null(), 0) };
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_HIDE_ALL => {
            close_menu(h);
            UI.with_borrow_mut(|u| u.toast = None);
            // SAFETY: plain call on our own window.
            unsafe { ShowWindow(TOAST.load(Ordering::Relaxed) as HWND, SW_HIDE) };
        }
        WM_LBUTTONDOWN => {
            let y = ((l >> 16) & 0xffff) as i16 as i32;
            let row = (y - PAD) / ROW - 3;
            if let Some(s) = game::snapshot() {
                let list = items(&s, page());
                if row >= 0 && (row as usize) < list.len() {
                    UI.with_borrow_mut(|u| u.sel = row as usize);
                    choose(h, &list[row as usize], &s);
                    // SAFETY: plain call on our own window.
                    unsafe { InvalidateRect(h, std::ptr::null(), 0) };
                }
            }
        }
        WM_PAINT => paint(h, false),
        // SAFETY: the default procedure for everything else.
        _ => return unsafe { DefWindowProcW(h, msg, w, l) },
    }
    0
}

unsafe extern "system" fn toast_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        paint(h, true);
        return 0;
    }
    // SAFETY: the default procedure.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

// ---------------------------------------------------------------------------
// Drawing

struct Painter {
    dc: HDC,
    y: i32,
}

impl Painter {
    fn text(&mut self, x: i32, color: u32, font: HFONT, s: &str) {
        let w: Vec<u16> = s.encode_utf16().collect();
        // SAFETY: plain GDI calls on our memory DC.
        unsafe {
            SelectObject(self.dc, font);
            SetTextColor(self.dc, color);
            TextOutW(self.dc, x, self.y + 3, w.as_ptr(), w.len() as i32);
        }
    }
    fn fill(&self, r: RECT, color: u32) {
        // SAFETY: plain GDI calls; the brush is freed here.
        unsafe {
            let b = CreateSolidBrush(color);
            FillRect(self.dc, &r, b);
            DeleteObject(b);
        }
    }
}

fn paint(h: HWND, is_toast: bool) {
    // SAFETY: the usual double-buffered WM_PAINT on our own window.
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(h, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(h, &mut rc);
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, rc.right, rc.bottom);
        let old = SelectObject(mem, bmp);
        SetBkMode(mem, TRANSPARENT as i32);
        let mut p = Painter { dc: mem, y: PAD / 2 };
        p.fill(rc, BG);
        UI.with_borrow(|u| {
            if is_toast {
                if let Some((t, _, _)) = &u.toast {
                    p.text(PAD, FG, u.font, t);
                }
            } else if let Some(s) = game::snapshot() {
                draw_menu(&mut p, u, &s, rc.right);
            }
        });
        BitBlt(dc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(h, &ps);
    }
}

fn draw_menu(p: &mut Painter, u: &Ui, s: &State, width: i32) {
    p.y = PAD;
    let short = s.build.get(..8).unwrap_or(&s.build);
    let key = Msg::plain(u.key_name);
    let build = Msg::plain(short);
    let title = if u.settings {
        Msg::fill(["Trainer · Settings · build {1}", "Trainer · Configuración · build {1}", "Trainer · Configurações · build {1}"], &[&key, &build])
    } else {
        Msg::fill(["Trainer · {0} closes · build {1}", "Trainer · {0} cierra · build {1}", "Trainer · {0} fecha · build {1}"], &[&key, &build])
    };
    p.text(PAD, FG, u.bold, title.local());
    p.y += ROW;
    let blocker = s.teleport_blocker(true);
    let (color, line) = match (crate::plan::running_text(), &blocker) {
        (Some(plan), _) => (WARN, plan.local().to_owned()),
        (None, None) => (OK, pick(["Ready to teleport", "Listo para teleport", "Pronto para teleporte"]).to_owned()),
        (None, Some(why)) => (WARN, Msg::fill(["Teleport: {0}", "Teleport: {0}", "Teleporte: {0}"], &[why]).local().to_owned()),
    };
    p.text(PAD, color, u.font, &line);
    p.y += ROW;
    let pos = Msg::plain(s.pos.map(|v| format!("{:.1}  {:.1}  {:.1}", v[0], v[1], v[2])).unwrap_or_else(|| "-".into()));
    let clock = Msg::plain(s.clock.map(|(h, m)| format!("{h:02}:{m:02}")).unwrap_or_else(|| "--:--".into()));
    p.text(PAD, DIM, u.font, Msg::fill(["Position {0}   ·   Time {1}", "Posición {0}   ·   Hora {1}", "Posição {0}   ·   Hora {1}"], &[&pos, &clock]).local());
    p.y += ROW;
    let tp_ok = blocker.is_none();
    let clock_ok = s.clock_blocker().is_none();
    let list = items(s, u.settings);
    for (i, item) in list.iter().enumerate() {
        if i == u.sel.min(list.len() - 1) {
            p.fill(RECT { left: PAD / 2, top: p.y, right: width - PAD / 2, bottom: p.y + ROW }, SEL);
        }
        let (enabled, label) = match item {
            Item::Spot(n) => {
                let marked = if u.confirm.as_deref() == Some(n.as_str()) {
                    pick(["   (Del again: delete)", "   (Supr otra vez: borrar)", "   (Del de novo: apagar)"])
                } else {
                    ""
                };
                let n = Msg::plain(n.as_str());
                (tp_ok, format!("{}{marked}", Msg::fill(["Go to «{0}»", "Ir a «{0}»", "Ir para «{0}»"], &[&n]).local()))
            }
            Item::Save => match &u.entry {
                Some(e) => {
                    let e = Msg::plain(e.as_str());
                    (
                        true,
                        Msg::fill(
                            ["Name: {0}_     (Enter saves, Esc cancels)", "Nombre: {0}_     (Enter guarda, Esc cancela)", "Nome: {0}_     (Enter salva, Esc cancela)"],
                            &[&e],
                        )
                        .local()
                        .to_owned(),
                    )
                }
                None => (s.pos.is_some(), pick(["Save the current place…", "Guardar el lugar actual…", "Salvar o local atual…"]).to_owned()),
            },
            Item::Hour => (
                clock_ok,
                Msg::fill(["Time: {0}     (← →  one hour)", "Hora: {0}     (← →  una hora)", "Hora: {0}     (← →  uma hora)"], &[&clock]).local().to_owned(),
            ),
            Item::Freeze => {
                let on = if s.held.is_some() { Msg::new(["yes", "sí", "sim"]) } else { Msg::new(["no", "no", "não"]) };
                (clock_ok, Msg::fill(["Freeze the time: {0}", "Congelar la hora: {0}", "Congelar a hora: {0}"], &[&on]).local().to_owned())
            }
            Item::God => {
                let on = if s.god { Msg::new(["yes", "sí", "sim"]) } else { Msg::new(["no", "no", "não"]) };
                (s.god || s.store != 0, Msg::fill(["God mode: {0}", "Modo dios: {0}", "Modo deus: {0}"], &[&on]).local().to_owned())
            }
            Item::NoFall => {
                let on = if s.no_fall { Msg::new(["yes", "sí", "sim"]) } else { Msg::new(["no", "no", "não"]) };
                (
                    s.no_fall || s.entity != 0,
                    Msg::fill(["No fall damage: {0}", "Sin daño de caída: {0}", "Sem dano de queda: {0}"], &[&on]).local().to_owned(),
                )
            }
            Item::Place => {
                let at = Msg::new(PLACES[u.place].1);
                (true, Msg::fill(["Menu position: {0}     (← →)", "Posición del menú: {0}     (← →)", "Posição do menu: {0}     (← →)"], &[&at]).local().to_owned())
            }
            Item::Close => (true, pick(["Close", "Cerrar", "Fechar"]).to_owned()),
            Item::Settings => (true, pick(["Settings…", "Configuración…", "Configurações…"]).to_owned()),
            Item::Language => {
                let lang = LANGUAGE_NAMES[crate::text::lang()];
                let name = if setting("language").is_none_or(|l| l == "auto") {
                    Msg::fill(["Auto ({0})", "Auto ({0})", "Auto ({0})"], &[&Msg::plain(lang)])
                } else {
                    Msg::plain(lang)
                };
                (true, Msg::fill(["Language: {0}     (← →)", "Idioma: {0}     (← →)", "Idioma: {0}     (← →)"], &[&name]).local().to_owned())
            }
            Item::Back => (true, pick(["Back", "Volver", "Voltar"]).to_owned()),
        };
        p.text(PAD, if enabled { FG } else { DIM }, u.font, &label);
        p.y += ROW;
    }
    if u.settings {
        p.text(PAD, DIM, u.font, "victory-probe-mod · by RomanFama592 · github.com/RomanFama592");
        p.y += ROW;
    }
    p.text(
        PAD,
        DIM,
        u.font,
        pick([
            "↑↓ choose · Enter use · Del delete a place · Esc close",
            "↑↓ elegir · Enter usar · Supr borrar un lugar · Esc cerrar",
            "↑↓ escolher · Enter usar · Del apagar um local · Esc fechar",
        ]),
    );
    p.y += ROW;
    if !u.msg.is_empty() {
        p.text(PAD, WARN, u.font, &u.msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_have_distinct_names_and_cells() {
        for (i, a) in PLACES.iter().enumerate() {
            for b in &PLACES[i + 1..] {
                assert_ne!(a.0, b.0);
                assert_ne!((a.2, a.3), (b.2, b.3));
            }
            assert_ne!((a.2, a.3), (1, 1), "the centre is not a place");
        }
    }

    #[test]
    fn names_type_lower_case_unless_shifted() {
        assert_eq!(typed(0x41, false), Some('a'));
        assert_eq!(typed(0x41, true), Some('A'));
        assert_eq!(typed(0x35, false), Some('5'));
        assert_eq!(typed(u32::from(VK_SPACE), false), Some('-'));
        assert_eq!(typed(u32::from(VK_OEM_MINUS), true), Some('_'));
        assert_eq!(typed(u32::from(VK_RETURN), false), None);
    }

    #[test]
    fn the_menu_key_is_always_taken_and_others_only_while_open() {
        let mut u = Ui { key: VK_F4, ..Ui::default() };
        assert!(wanted(&u, u32::from(VK_F4)));
        assert!(!wanted(&u, u32::from(VK_UP)));
        u.open = true;
        assert!(wanted(&u, u32::from(VK_UP)));
        assert!(!wanted(&u, 0x41), "letters only while a name is typed");
        u.entry = Some(String::new());
        assert!(wanted(&u, 0x41));
        assert!(!wanted(&u, 0x57 + 0x100), "nothing outside the keys it uses");
    }
}
