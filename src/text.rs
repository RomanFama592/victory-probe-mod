//! The menu's language: English, Spanish or Portuguese.
//!
//! Which one: `language = en|es|pt` in menu.cfg, else the title's own. The
//! layer gives the title the host user's locale as its language
//! (crates/victory-hle/src/modules/xpackage.rs, `user_locale`, from
//! `GetUserDefaultLocaleName`), so reading the same here follows the game:
//! `es-*` Spanish, `pt-*` Portuguese, anything else English. A language
//! chosen inside the game's own settings is not seen; menu.cfg covers it.
//!
//! The log stays in English whatever the language (scripts read it); the
//! menu and the messages over the game use the chosen one.

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;

/// 0 English, 1 Spanish, 2 Portuguese.
static LANG: AtomicUsize = AtomicUsize::new(0);

pub const NAMES: [&str; 3] = ["en", "es", "pt"];

pub fn lang() -> usize {
    LANG.load(Ordering::Relaxed)
}

/// The language from menu.cfg's `language` (`auto` or missing: the game's).
pub fn init(asked: Option<&str>) {
    let pick = |code: &str| NAMES.iter().position(|n| code.to_ascii_lowercase().starts_with(n));
    let chosen = asked.filter(|a| *a != "auto").and_then(pick).or_else(|| pick(&host_locale())).unwrap_or(0);
    LANG.store(chosen, Ordering::Relaxed);
}

pub fn host_locale() -> String {
    let mut name = [0u16; 85];
    // SAFETY: a buffer of LOCALE_NAME_MAX_LENGTH characters.
    let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    if len <= 1 {
        return String::new();
    }
    String::from_utf16_lossy(&name[..len as usize - 1])
}

/// The text for the current language.
pub fn pick(t: [&'static str; 3]) -> &'static str {
    t[lang()]
}

/// A message in the three languages.
#[derive(Clone, Debug)]
pub struct Msg(pub [String; 3]);

impl Msg {
    /// Language-neutral text (a name, a number).
    pub fn plain(s: impl Into<String>) -> Msg {
        let s = s.into();
        Msg([s.clone(), s.clone(), s])
    }
    pub fn new(t: [&str; 3]) -> Msg {
        Msg(t.map(str::to_owned))
    }
    /// `{0}`, `{1}`… of each language's template, from the same language of each argument.
    pub fn fill(t: [&str; 3], args: &[&Msg]) -> Msg {
        let mut out = t.map(str::to_owned);
        for (l, s) in out.iter_mut().enumerate() {
            for (i, a) in args.iter().enumerate() {
                *s = s.replace(&format!("{{{i}}}"), &a.0[l]);
            }
        }
        Msg(out)
    }
    pub fn en(&self) -> &str {
        &self.0[0]
    }
    pub fn local(&self) -> &str {
        &self.0[lang()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_takes_each_language_from_each_argument() {
        let why = Msg::new(["no player", "sin personaje", "sem personagem"]);
        let name = Msg::plain("casa");
        let m = Msg::fill(["To {0}: {1}", "A {0}: {1}", "Para {0}: {1}"], &[&name, &why]);
        assert_eq!(m.0, ["To casa: no player".to_owned(), "A casa: sin personaje".to_owned(), "Para casa: sem personagem".to_owned()]);
        assert_eq!(m.en(), "To casa: no player");
    }
}
