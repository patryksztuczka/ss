//! Rune key events as [`Keystroke`]s. [`keystroke`] names the physical key,
//! for the Settings shortcut recorder:
//! `accelerator_from_keystroke(&keys::keystroke(event, tx)?)`. [`shortcut`]
//! names the key as the layout has it, for a window's own shortcuts.

use rune::{Key, KeyEvent, PhysicalKeyCode, Tx};

use crate::accelerator::{Keystroke, Modifiers};

/// The key press being handled. `None` for keys no accelerator can hold.
pub fn keystroke(event: &KeyEvent, tx: &Tx) -> Option<Keystroke> {
    keystroke_from(event, tx.physical_key())
}

/// The physical key decides, as Electron's `event.code` did, so ⇧⌘4 is "4"
/// on any layout. Events without one (headless scripts) fall back to the
/// character.
fn keystroke_from(event: &KeyEvent, physical: Option<PhysicalKeyCode>) -> Option<Keystroke> {
    let key = physical
        .and_then(physical_name)
        .map(str::to_owned)
        .or_else(|| logical_name(&event.key))?;
    Some(Keystroke {
        key,
        modifiers: modifiers(event),
    })
}

/// The key press as a window matches its own shortcuts (the editor's ⌘C, R,
/// H): by the character the layout types, so ⌘C is the key marked C on
/// Dvorak too. A layout whose keys type no ASCII (Cyrillic, Greek) falls
/// back to the physical key, so its shortcuts sit where QWERTY's do.
pub fn shortcut(event: &KeyEvent, tx: &Tx) -> Option<Keystroke> {
    shortcut_from(event, tx.physical_key())
}

fn shortcut_from(event: &KeyEvent, physical: Option<PhysicalKeyCode>) -> Option<Keystroke> {
    let typed = logical_name(&event.key);
    let key = match typed {
        Some(key) if key.is_ascii() => key,
        typed => physical
            .and_then(physical_name)
            .map(str::to_owned)
            .or(typed)?,
    };
    Some(Keystroke {
        key,
        modifiers: modifiers(event),
    })
}

fn modifiers(event: &KeyEvent) -> Modifiers {
    Modifiers {
        command: event.mods.cmd,
        control: event.mods.ctrl,
        option: event.mods.alt,
        shift: event.mods.shift,
    }
}

fn physical_name(code: PhysicalKeyCode) -> Option<&'static str> {
    use PhysicalKeyCode::*;
    Some(match code {
        KeyA => "a",
        KeyB => "b",
        KeyC => "c",
        KeyD => "d",
        KeyE => "e",
        KeyF => "f",
        KeyG => "g",
        KeyH => "h",
        KeyI => "i",
        KeyJ => "j",
        KeyK => "k",
        KeyL => "l",
        KeyM => "m",
        KeyN => "n",
        KeyO => "o",
        KeyP => "p",
        KeyQ => "q",
        KeyR => "r",
        KeyS => "s",
        KeyT => "t",
        KeyU => "u",
        KeyV => "v",
        KeyW => "w",
        KeyX => "x",
        KeyY => "y",
        KeyZ => "z",
        Digit0 => "0",
        Digit1 => "1",
        Digit2 => "2",
        Digit3 => "3",
        Digit4 => "4",
        Digit5 => "5",
        Digit6 => "6",
        Digit7 => "7",
        Digit8 => "8",
        Digit9 => "9",
        Minus => "-",
        Equal => "=",
        BracketLeft => "[",
        BracketRight => "]",
        Backslash => "\\",
        Semicolon => ";",
        Quote => "'",
        Comma => ",",
        Period => ".",
        Slash => "/",
        Backquote => "`",
        Space => "space",
        Enter => "enter",
        Backspace => "backspace",
        Delete => "delete",
        Tab => "tab",
        ArrowUp => "up",
        ArrowDown => "down",
        ArrowLeft => "left",
        ArrowRight => "right",
        F1 => "f1",
        F2 => "f2",
        F3 => "f3",
        F4 => "f4",
        F5 => "f5",
        F6 => "f6",
        F7 => "f7",
        F8 => "f8",
        F9 => "f9",
        F10 => "f10",
        F11 => "f11",
        F12 => "f12",
        F13 => "f13",
        F14 => "f14",
        F15 => "f15",
        F16 => "f16",
        F17 => "f17",
        F18 => "f18",
        F19 => "f19",
        F20 => "f20",
        F21 => "f21",
        F22 => "f22",
        F23 => "f23",
        F24 => "f24",
        _ => return None,
    })
}

fn logical_name(key: &Key) -> Option<String> {
    Some(match key {
        Key::Command(' ') => "space".to_owned(),
        Key::Command(character) => character.to_string(),
        Key::Text(text) if text == " " => "space".to_owned(),
        Key::Text(text) if text.chars().count() == 1 => text.to_lowercase(),
        Key::Enter => "enter".to_owned(),
        Key::Backspace => "backspace".to_owned(),
        Key::Delete => "delete".to_owned(),
        Key::Tab => "tab".to_owned(),
        Key::Up => "up".to_owned(),
        Key::Down => "down".to_owned(),
        Key::Left => "left".to_owned(),
        Key::Right => "right".to_owned(),
        Key::Function(number) => format!("f{number}"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use rune::Mods;

    use super::*;
    use crate::accelerator::accelerator_from_keystroke;

    fn accelerator(key: Key, mods: Mods, physical: Option<PhysicalKeyCode>) -> Option<String> {
        accelerator_from_keystroke(&keystroke_from(&KeyEvent { key, mods }, physical)?)
    }

    fn mods(cmd: bool, shift: bool, alt: bool, ctrl: bool) -> Mods {
        Mods {
            cmd,
            shift,
            alt,
            ctrl,
            ..Mods::default()
        }
    }

    fn shortcut_key(key: Key, mods: Mods, physical: Option<PhysicalKeyCode>) -> Option<String> {
        shortcut_from(&KeyEvent { key, mods }, physical).map(|keystroke| keystroke.key)
    }

    #[test]
    fn a_windows_shortcut_follows_the_layout() {
        let command = mods(true, false, false, false);
        let plain = mods(false, false, false, false);
        // Dvorak: the key marked C is where QWERTY has I, and J is where
        // QWERTY has C.
        assert_eq!(
            shortcut_key(Key::Command('c'), command, Some(PhysicalKeyCode::KeyI)).as_deref(),
            Some("c")
        );
        assert_eq!(
            shortcut_key(Key::Command('j'), command, Some(PhysicalKeyCode::KeyC)).as_deref(),
            Some("j")
        );
        assert_eq!(
            shortcut_key(Key::Text("h".into()), plain, Some(PhysicalKeyCode::KeyJ)).as_deref(),
            Some("h")
        );
        // Shift types the capital; the key is the same.
        assert_eq!(
            shortcut_key(
                Key::Text("R".into()),
                mods(false, true, false, false),
                Some(PhysicalKeyCode::KeyR)
            )
            .as_deref(),
            Some("r")
        );
        // A layout that types no ASCII keeps QWERTY's places.
        assert_eq!(
            shortcut_key(Key::Command('с'), command, Some(PhysicalKeyCode::KeyC)).as_deref(),
            Some("c")
        );
        assert_eq!(
            shortcut_key(Key::Text("р".into()), plain, Some(PhysicalKeyCode::KeyH)).as_deref(),
            Some("h")
        );
        // Headless scripts send no physical key.
        assert_eq!(
            shortcut_key(Key::Command('s'), command, None).as_deref(),
            Some("s")
        );
        assert_eq!(shortcut_key(Key::Escape, plain, None), None);
    }

    #[test]
    fn the_physical_key_names_the_accelerator() {
        // ⇧⌘4 types "$"; ⌥⇧4 types "›". The key is still 4.
        assert_eq!(
            accelerator(
                Key::Command('$'),
                mods(true, true, false, false),
                Some(PhysicalKeyCode::Digit4)
            )
            .as_deref(),
            Some("Shift+Command+4")
        );
        assert_eq!(
            accelerator(
                Key::Text("›".into()),
                mods(false, true, true, false),
                Some(PhysicalKeyCode::Digit4)
            )
            .as_deref(),
            Some("Alt+Shift+4")
        );
        assert_eq!(
            accelerator(Key::Function(5), Mods::default(), Some(PhysicalKeyCode::F5)).as_deref(),
            Some("F5")
        );
    }

    #[test]
    fn events_without_a_physical_key_use_the_character() {
        assert_eq!(
            accelerator(Key::Command('a'), mods(true, true, false, false), None).as_deref(),
            Some("Shift+Command+A")
        );
        assert_eq!(
            accelerator(Key::Command('$'), mods(true, false, false, false), None).as_deref(),
            Some("Shift+Command+4")
        );
        assert_eq!(
            accelerator(Key::Text(" ".into()), mods(false, false, false, true), None).as_deref(),
            Some("Control+Space")
        );
        assert_eq!(
            accelerator(Key::Enter, mods(true, false, false, false), None).as_deref(),
            Some("Command+Return")
        );
    }

    #[test]
    fn keys_an_accelerator_cannot_hold_are_ignored() {
        assert_eq!(
            accelerator(Key::Escape, mods(true, false, false, false), None),
            None
        );
        assert_eq!(
            accelerator(
                Key::Escape,
                mods(true, false, false, false),
                Some(PhysicalKeyCode::Escape)
            ),
            None
        );
        assert_eq!(
            accelerator(Key::Text("a".into()), Mods::default(), None),
            None
        );
    }
}
