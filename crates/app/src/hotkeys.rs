//! Global shortcuts: the notation users edit, conflicts between them, and their registration.

use crate::settings::Shortcuts;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Record,
    Pause,
    Camera,
    Replay,
}

pub const ACTIONS: [Action; 4] = [Action::Record, Action::Pause, Action::Camera, Action::Replay];

impl Shortcuts {
    pub fn get(&self, action: Action) -> &str {
        match action {
            Action::Record => &self.record,
            Action::Pause => &self.pause,
            Action::Camera => &self.camera,
            Action::Replay => &self.replay,
        }
    }

    pub fn set(&mut self, action: Action, text: String) {
        match action {
            Action::Record => self.record = text,
            Action::Pause => self.pause = text,
            Action::Camera => self.camera = text,
            Action::Replay => self.replay = text,
        }
    }
}

/// The text for a key press, such as `Ctrl+Alt+R`; `None` if the combination cannot be a global
/// shortcut: a plain letter would steal typing from every other application.
pub fn chord(ctrl: bool, alt: bool, shift: bool, meta: bool, key: &str) -> Option<String> {
    let key = match key.chars().next() {
        // With Ctrl held, the key arrives as a control character: 1 for A, 2 for B, ...
        Some(c @ '\u{1}'..='\u{1a}') => ((b'A' + c as u8 - 1) as char).to_string(),
        Some(' ') => "Space".into(),
        Some(c) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
        // Slint reports function keys as private-use characters from F1 at U+F704.
        Some(c @ '\u{f704}'..='\u{f70f}') => format!("F{}", c as u32 - 0xf703),
        _ => return None,
    };
    let function = key.starts_with('F') && key.len() > 1;
    let modifiers = [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (meta, "Super")];
    let held: Vec<_> = modifiers.iter().filter(|m| m.0).map(|m| m.1).collect();
    if held.is_empty() && !function {
        return None;
    }
    let text = held.into_iter().chain([key.as_str()]).collect::<Vec<_>>().join("+");
    text.parse::<HotKey>().is_ok().then_some(text)
}

/// The shortcut in the notation of the desktop portal, such as `CTRL+ALT+r` for `Ctrl+Alt+R`;
/// `None` for a key it has no name for here.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn xdg_trigger(text: &str) -> Option<String> {
    let mut words = text.split('+').map(str::trim).peekable();
    let mut parts = Vec::new();
    while let Some(word) = words.next() {
        let last = words.peek().is_none();
        let word = word.to_ascii_lowercase();
        let part = match word.as_str() {
            "ctrl" | "control" if !last => "CTRL".into(),
            "alt" | "option" if !last => "ALT".into(),
            "shift" if !last => "SHIFT".into(),
            "super" | "meta" | "cmd" | "command" if !last => "LOGO".into(),
            "space" if last => word,
            k if last && k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => word,
            k if last
                && k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n)) =>
            {
                word.to_ascii_uppercase()
            }
            _ => return None,
        };
        parts.push(part);
    }
    Some(parts.join("+"))
}

/// The shortcut as the system's own menus write it.
pub fn label(text: &str) -> String {
    if cfg!(target_os = "macos") { symbols(text) } else { text.into() }
}

fn symbols(text: &str) -> String {
    let symbol = |part| match part {
        "Ctrl" => "\u{2303}",
        "Alt" => "\u{2325}",
        "Shift" => "\u{21e7}",
        "Super" => "\u{2318}",
        key => key,
    };
    text.split('+').map(symbol).collect()
}

/// The earlier action that uses the same shortcut as `action`: the first keeps it, the others are flagged.
pub fn conflict(shortcuts: &Shortcuts, action: Action) -> Option<Action> {
    let id = |a| shortcuts.get(a).parse::<HotKey>().ok().map(|k| k.id());
    ACTIONS
        .into_iter()
        .take_while(|&other| other != action)
        .find(|&other| id(other).is_some() && id(other) == id(action))
}

/// Owns the registrations. Must live on the thread that runs the window event loop.
pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    /// While the user types a new shortcut, the old ones must not fire.
    suspended: bool,
    actions: Arc<Mutex<HashMap<u32, Action>>>,
}

impl Hotkeys {
    /// `on` runs on the event loop thread for every key press.
    pub fn new(on: impl Fn(Action) + Send + Sync + 'static) -> Result<Self, String> {
        let actions: Arc<Mutex<HashMap<u32, Action>>> = Arc::default();
        let lookup = actions.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            let action = lookup.lock().ok().and_then(|a| a.get(&e.id).copied());
            if let (HotKeyState::Pressed, Some(action)) = (e.state, action) {
                on(action);
            }
        }));
        let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        Ok(Self { manager, registered: Vec::new(), suspended: false, actions })
    }

    /// Drops every registration while `yes`; `apply` registers again afterwards.
    pub fn suspend(&mut self, yes: bool) {
        self.suspended = yes;
        if yes {
            self.release();
        }
    }

    fn release(&mut self) {
        for key in self.registered.drain(..) {
            let _ = self.manager.unregister(key);
        }
        self.actions.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Replaces all registrations and says, per action, why one could not be made.
    pub fn apply(&mut self, shortcuts: &Shortcuts) -> Vec<(Action, String)> {
        self.release();
        let mut problems = Vec::new();
        if self.suspended {
            return problems;
        }
        let mut map = self.actions.lock().unwrap_or_else(|e| e.into_inner());
        for action in ACTIONS {
            if conflict(shortcuts, action).is_some() {
                problems.push((action, "Used above. Pick another.".into()));
                continue;
            }
            let Ok(key) = shortcuts.get(action).parse::<HotKey>() else {
                problems.push((action, "Not a valid key combination.".into()));
                continue;
            };
            match self.manager.register(key) {
                Ok(()) => {
                    map.insert(key.id(), action);
                    self.registered.push(key);
                }
                Err(_) => problems.push((action, "In use elsewhere. Pick another.".into())),
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_presses_become_shortcut_text() {
        assert_eq!(chord(true, true, false, false, "r").as_deref(), Some("Ctrl+Alt+R"));
        assert_eq!(chord(true, false, false, false, "\u{12}").as_deref(), Some("Ctrl+R"));
        assert_eq!(chord(false, true, true, false, "7").as_deref(), Some("Alt+Shift+7"));
        assert_eq!(chord(false, false, false, false, "\u{f704}").as_deref(), Some("F1"));
        assert_eq!(chord(true, false, false, false, " ").as_deref(), Some("Ctrl+Space"));
    }

    #[test]
    fn shortcuts_are_written_for_the_desktop_portal() {
        assert_eq!(xdg_trigger("Ctrl+Alt+R").as_deref(), Some("CTRL+ALT+r"));
        assert_eq!(xdg_trigger("control+shift+7").as_deref(), Some("CTRL+SHIFT+7"));
        assert_eq!(xdg_trigger("Super+F12").as_deref(), Some("LOGO+F12"));
        assert_eq!(xdg_trigger("Ctrl+Space").as_deref(), Some("CTRL+space"));
        assert_eq!(xdg_trigger("Ctrl+Escape"), None);
        assert_eq!(xdg_trigger("Ctrl+F25"), None);
        assert_eq!(xdg_trigger("R+Ctrl"), None);
        assert_eq!(xdg_trigger(""), None);
    }

    #[test]
    fn a_mac_shows_shortcuts_with_its_symbols() {
        assert_eq!(symbols("Ctrl+Alt+R"), "\u{2303}\u{2325}R");
        assert_eq!(symbols("Shift+Super+F5"), "\u{21e7}\u{2318}F5");
    }

    #[test]
    fn plain_and_unknown_keys_are_refused() {
        assert_eq!(chord(false, false, false, false, "r"), None);
        assert_eq!(chord(true, false, false, false, "\u{1b}"), None); // Escape
        assert_eq!(chord(true, true, false, false, ""), None);
    }

    #[test]
    fn the_shortcuts_the_text_describes_compare_equal_whatever_the_spelling() {
        let mut s = Shortcuts::default();
        assert_eq!(conflict(&s, Action::Record), None);
        s.pause = "control+alt+r".into();
        assert_eq!(conflict(&s, Action::Record), None, "the first action keeps the shortcut");
        assert_eq!(conflict(&s, Action::Pause), Some(Action::Record));
        assert_eq!(conflict(&s, Action::Camera), None);
        s.camera = "nonsense".into();
        s.pause = "nonsense".into();
        assert_eq!(conflict(&s, Action::Camera), None, "invalid text is not a conflict, it is invalid");
    }
}
