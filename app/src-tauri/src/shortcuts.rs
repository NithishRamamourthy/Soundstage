//! The three system-wide shortcuts and the rules a custom one must meet. Standard library
//! only, so the tests run without the Tauri toolchain:
//! `rustc --edition 2021 --test src/shortcuts.rs -o /tmp/shortcuts && /tmp/shortcuts`.
//!
//! A shortcut is written as modifiers and one key joined by "+", for example
//! "Ctrl+Alt+S". The shell keeps the user's choice in its own config file
//! (shortcuts.json, see lib.rs), not in the engine's settings: shortcuts belong to the
//! window shell, work the same with either engine, and need no engine protocol.

/// The actions a shortcut can run: (id the window uses, engine command, default).
pub const ACTIONS: [(&str, &str, &str); 3] = [
    ("toggleSpatial", "toggleSpatial", "Ctrl+Alt+S"),
    ("recenter", "recenter", "Ctrl+Alt+R"),
    ("toggleNoise", "hp.toggleNoise", "Ctrl+Alt+N"),
];

/// Named keys: (name written in a shortcut, key code as keyboard-types spells it).
const NAMED: [(&str, &str); 22] = [
    ("Space", "Space"),
    ("Insert", "Insert"),
    ("Delete", "Delete"),
    ("Home", "Home"),
    ("End", "End"),
    ("PageUp", "PageUp"),
    ("PageDown", "PageDown"),
    ("Up", "ArrowUp"),
    ("Down", "ArrowDown"),
    ("Left", "ArrowLeft"),
    ("Right", "ArrowRight"),
    ("Minus", "Minus"),
    ("Equal", "Equal"),
    ("Comma", "Comma"),
    ("Period", "Period"),
    ("Slash", "Slash"),
    ("Semicolon", "Semicolon"),
    ("Quote", "Quote"),
    ("BracketLeft", "BracketLeft"),
    ("BracketRight", "BracketRight"),
    ("Backslash", "Backslash"),
    ("Backquote", "Backquote"),
];

/// One shortcut: modifiers and a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// The key as written in a shortcut: "S", "7", "F5", "PageUp", ...
    pub key: String,
}

impl Binding {
    /// The canonical text: modifiers in the order Ctrl, Alt, Shift, Win, then the key.
    pub fn label(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.win {
            parts.push("Win");
        }
        parts.push(&self.key);
        parts.join("+")
    }

    /// The key's code name for the global shortcut plugin ("KeyS", "Digit7", "F5", ...).
    pub fn code_name(&self) -> String {
        let k = self.key.as_str();
        if k.len() == 1 && k.as_bytes()[0].is_ascii_uppercase() {
            format!("Key{}", k)
        } else if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() {
            format!("Digit{}", k)
        } else if let Some((_, code)) = NAMED.iter().find(|(name, _)| *name == k) {
            code.to_string()
        } else {
            k.to_string() // F1..F24
        }
    }

    fn modifier_count(&self) -> usize {
        [self.ctrl, self.alt, self.shift, self.win]
            .iter()
            .filter(|m| **m)
            .count()
    }
}

/// The canonical key name for one key token, or None. Accepts what a shortcut is written
/// with ("S", "PageUp", "Up") and the browser's KeyboardEvent.code names ("KeyS",
/// "Digit7", "ArrowUp"), in any case.
fn key_name(token: &str) -> Option<String> {
    let t = token.trim();
    let lower = t.to_ascii_lowercase();
    let single = |s: &str| s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric();
    if single(t) {
        return Some(t.to_ascii_uppercase());
    }
    if let Some(rest) = lower
        .strip_prefix("key")
        .filter(|r| r.len() == 1 && r.as_bytes()[0].is_ascii_alphabetic())
    {
        return Some(rest.to_ascii_uppercase());
    }
    if let Some(rest) = lower
        .strip_prefix("digit")
        .filter(|r| r.len() == 1 && r.as_bytes()[0].is_ascii_digit())
    {
        return Some(rest.to_string());
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|r| r.parse::<u32>().ok()) {
        if (1..=24).contains(&n) && lower == format!("f{}", n) {
            return Some(format!("F{}", n));
        }
    }
    NAMED
        .iter()
        .find(|(name, code)| name.eq_ignore_ascii_case(t) || code.eq_ignore_ascii_case(t))
        .map(|(name, _)| name.to_string())
}

/// Reads a shortcut such as "Ctrl+Alt+S" (case and spaces do not matter).
pub fn parse(text: &str) -> Result<Binding, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Press a key combination.".into());
    }
    if text.len() > 64 {
        return Err("That shortcut is too long.".into());
    }
    let tokens: Vec<&str> = text.split('+').map(str::trim).collect();
    if tokens.iter().any(|t| t.is_empty()) {
        return Err(format!("\"{}\" is not a shortcut.", text));
    }
    let mut b = Binding {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
        key: String::new(),
    };
    let (key, mods) = tokens.split_last().expect("split gives at least one token");
    for m in mods {
        let flag = match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => &mut b.ctrl,
            "alt" => &mut b.alt,
            "shift" => &mut b.shift,
            "win" | "super" | "meta" => &mut b.win,
            _ => {
                return Err(format!(
                    "\"{}\" is not a modifier key. Use Ctrl, Alt, Shift or Win.",
                    m
                ))
            }
        };
        if *flag {
            return Err(format!("{} appears twice.", m));
        }
        *flag = true;
    }
    b.key = key_name(key).ok_or_else(|| {
        if matches!(key.to_ascii_lowercase().as_str(), "ctrl" | "control" | "alt" | "shift" | "win" | "super" | "meta") {
            "Add a letter, number or function key after the modifiers.".to_string()
        } else {
            format!("Soundstage cannot use \"{}\" in a shortcut. Use a letter, a number, F1 to F24 or a named key such as Space or PageUp.", key)
        }
    })?;
    Ok(b)
}

/// Combinations Windows keeps for itself.
const WINDOWS_RESERVED: [&str; 14] = [
    "Ctrl+Alt+Delete",
    "Alt+F4",
    "Alt+Space",
    "Win+L",
    "Ctrl+Shift+Win+B",
    "Shift+Win+S",
    "Ctrl+Win+D",
    "Ctrl+Win+F4",
    "Ctrl+Win+Left",
    "Ctrl+Win+Right",
    "Alt+Win+R",
    "Alt+Win+G",
    "Alt+Win+B",
    "Alt+Win+K",
];

/// Checks one shortcut against the rules. It must use at least two modifiers, one of them
/// Ctrl, Alt or Win: a global shortcut works in every app, so Ctrl+C or Alt+F alone would
/// take copy or a menu away from them. A few combinations Windows or the Soundstage
/// window use are refused too.
pub fn check(b: &Binding) -> Result<(), String> {
    let label = b.label();
    if !(b.ctrl || b.alt || b.win) {
        return Err(format!("{} needs Ctrl, Alt or the Windows key.", label));
    }
    if b.modifier_count() < 2 {
        return Err(format!(
            "{} would stop that key working in other apps. Use two modifiers, such as Ctrl+Alt.",
            label
        ));
    }
    if WINDOWS_RESERVED.iter().any(|r| *r == label)
        || (b.win
            && b.shift
            && matches!(b.key.as_str(), "Left" | "Right" | "Up" | "Down")
            && !b.ctrl
            && !b.alt)
    {
        return Err(format!("Windows uses {} itself.", label));
    }
    Ok(())
}

/// A full set of shortcuts, one per action, in the order of [`ACTIONS`].
pub type Set = Vec<(&'static str, Binding)>;

/// The default shortcuts.
pub fn defaults() -> Set {
    ACTIONS
        .iter()
        .map(|(id, _, d)| (*id, parse(d).expect("defaults parse")))
        .collect()
}

/// The engine command an action runs.
pub fn command_of(action: &str) -> Option<&'static str> {
    ACTIONS
        .iter()
        .find(|(id, _, _)| *id == action)
        .map(|(_, cmd, _)| *cmd)
}

/// Checks a requested set: every entry must name a known action and pass [`check`], no two
/// actions may share a shortcut. Actions not mentioned keep `current`'s shortcut. Returns
/// the full set, or every problem found as (action, message).
pub fn validate_set(entries: &[(&str, &str)], current: &Set) -> Result<Set, Vec<(String, String)>> {
    let mut problems: Vec<(String, String)> = Vec::new();
    let mut set: Set = current.clone();
    for (action, text) in entries {
        let Some(slot) = set.iter_mut().find(|(id, _)| id == action) else {
            problems.push((
                action.to_string(),
                format!("There is no shortcut called \"{}\".", action),
            ));
            continue;
        };
        match parse(text).and_then(|b| check(&b).map(|_| b)) {
            Ok(b) => slot.1 = b,
            Err(e) => problems.push((action.to_string(), e)),
        }
    }
    for i in 0..set.len() {
        for j in (i + 1)..set.len() {
            if set[i].1 == set[j].1 {
                let message = format!(
                    "{} is already the shortcut for {}.",
                    set[j].1.label(),
                    describe(set[i].0)
                );
                if !problems.iter().any(|(a, _)| a == set[j].0) {
                    problems.push((set[j].0.to_string(), message));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(set)
    } else {
        Err(problems)
    }
}

/// A short description of an action, for messages.
pub fn describe(action: &str) -> &'static str {
    match action {
        "toggleSpatial" => "spatial audio on or off",
        "recenter" => "recentre",
        "toggleNoise" => "noise cancelling or ambient",
        _ => "another action",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_of(entries: &[(&str, &str)]) -> Result<Set, Vec<(String, String)>> {
        validate_set(entries, &defaults())
    }

    #[test]
    fn defaults_are_the_original_three_and_pass_the_rules() {
        let d = defaults();
        let labels: Vec<String> = d.iter().map(|(_, b)| b.label()).collect();
        assert_eq!(labels, ["Ctrl+Alt+S", "Ctrl+Alt+R", "Ctrl+Alt+N"]);
        for (_, b) in &d {
            assert!(check(b).is_ok(), "{}", b.label());
        }
        assert_eq!(command_of("toggleNoise"), Some("hp.toggleNoise"));
        assert_eq!(command_of("recenter"), Some("recenter"));
        assert_eq!(command_of("nope"), None);
    }

    #[test]
    fn parses_and_canonicalises() {
        let b = parse(" alt + control + s ").unwrap();
        assert_eq!(b.label(), "Ctrl+Alt+S");
        assert_eq!(b.code_name(), "KeyS");
        assert_eq!(parse("Ctrl+Shift+Digit7").unwrap().label(), "Ctrl+Shift+7");
        assert_eq!(parse("Ctrl+Shift+7").unwrap().code_name(), "Digit7");
        assert_eq!(parse("win+ctrl+f12").unwrap().label(), "Ctrl+Win+F12");
        assert_eq!(parse("Ctrl+Alt+F12").unwrap().code_name(), "F12");
        assert_eq!(parse("Ctrl+Alt+ArrowUp").unwrap().label(), "Ctrl+Alt+Up");
        assert_eq!(parse("Ctrl+Alt+Up").unwrap().code_name(), "ArrowUp");
        assert_eq!(parse("Ctrl+Alt+pageup").unwrap().label(), "Ctrl+Alt+PageUp");
        assert_eq!(parse("Ctrl+Alt+KeyQ").unwrap().key, "Q");
        assert_eq!(parse("Super+Alt+M").unwrap().label(), "Alt+Win+M");
    }

    #[test]
    fn refuses_malformed_text() {
        for bad in [
            "",
            "Ctrl+",
            "+S",
            "Ctrl++S",
            "Ctrl+Alt",
            "Hyper+S",
            "Ctrl+Ctrl+S",
            "Ctrl+Alt+F25",
            "Ctrl+Alt+F0",
            "Ctrl+Alt+Tab",
            "Ctrl+Alt+SS",
            "Ctrl+Alt+é",
        ] {
            assert!(parse(bad).is_err(), "{:?} should not parse", bad);
        }
        assert!(parse(&format!("Ctrl+Alt+{}", "x".repeat(80))).is_err());
    }

    #[test]
    fn rules_keep_other_apps_and_windows_working() {
        let rule = |s: &str| check(&parse(s).unwrap());
        assert!(rule("Ctrl+S").is_err(), "one modifier");
        assert!(rule("Alt+F").is_err(), "menu accelerator");
        assert!(rule("Shift+F5").is_err(), "needs ctrl, alt or win");
        assert!(rule("Win+K").is_err(), "one modifier");
        assert!(rule("Ctrl+Alt+Delete").is_err());
        assert!(rule("Shift+Win+S").is_err());
        assert!(rule("Shift+Win+Left").is_err());
        assert!(rule("Ctrl+Win+Right").is_err());
        assert!(rule("Ctrl+Alt+S").is_ok());
        assert!(rule("Ctrl+Shift+F9").is_ok());
        assert!(rule("Alt+Win+M").is_ok());
        assert!(rule("Ctrl+Shift+Win+Left").is_ok());
    }

    #[test]
    fn validates_a_set_and_finds_conflicts() {
        let set = set_of(&[("recenter", "Ctrl+Shift+R")]).unwrap();
        assert_eq!(set[1].1.label(), "Ctrl+Shift+R");
        assert_eq!(
            set[0].1.label(),
            "Ctrl+Alt+S",
            "untouched actions keep theirs"
        );

        let clash = set_of(&[("recenter", "ctrl+alt+s")]).unwrap_err();
        assert_eq!(clash.len(), 1);
        assert_eq!(clash[0].0, "recenter");
        assert!(clash[0].1.contains("spatial audio"), "{}", clash[0].1);

        // Swapping two shortcuts in one request is fine.
        let swapped =
            set_of(&[("toggleSpatial", "Ctrl+Alt+R"), ("recenter", "Ctrl+Alt+S")]).unwrap();
        assert_eq!(swapped[0].1.label(), "Ctrl+Alt+R");
        assert_eq!(swapped[1].1.label(), "Ctrl+Alt+S");

        let many = set_of(&[
            ("toggleSpatial", "Ctrl+X"),
            ("bogus", "Ctrl+Alt+B"),
            ("toggleNoise", "nonsense+"),
        ])
        .unwrap_err();
        let actions: Vec<&str> = many.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(actions, ["toggleSpatial", "bogus", "toggleNoise"]);
    }
}
