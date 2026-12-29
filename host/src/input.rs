//! Mouse and keyboard. One thread owns all input so events keep their order and
//! the thread can follow the desktop that has focus (normal, sign-in, UAC).

use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde::Deserialize;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::desktop::{self, InputDesktop};
use crate::util::log;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mod {
    Ctrl,
    Alt,
    Shift,
    Win,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Move(i16, i16),
    /// A place on the main monitor; 0 to 65535 is one edge to the other.
    Place(u16, u16),
    /// Vertical and horizontal wheel, 120 per notch.
    Scroll(i16, i16),
    Button(Button, bool),
    Key(VIRTUAL_KEY, Vec<Mod>),
    Text(String),
    /// The phone is gone: let go of anything it was holding.
    ReleaseAll,
}

pub fn start(log_only: bool) -> Sender<Event> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        if log_only {
            for e in rx {
                println!("input {e:?}");
            }
        } else {
            work(rx)
        }
    });
    tx
}

fn work(rx: Receiver<Event>) {
    let mut desk: Option<InputDesktop> = None;
    let mut checked = Instant::now();
    let mut held: HashSet<Button> = HashSet::new();
    loop {
        let event = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if desk.is_none() || checked.elapsed() > Duration::from_millis(150) {
            checked = Instant::now();
            follow(&mut desk);
        }
        let inputs = match event {
            Event::Button(b, down) => {
                if down {
                    held.insert(b);
                } else {
                    held.remove(&b);
                }
                vec![button(b, down)]
            }
            Event::ReleaseAll => held.drain().map(|b| button(b, false)).collect(),
            e => build(&e),
        };
        if !send(&inputs) {
            // Usually the desktop changed under us: attach again and retry once.
            desk = None;
            follow(&mut desk);
            if !send(&inputs) {
                log("agent.log", "Windows refused an input event");
            }
        }
    }
}

fn follow(desk: &mut Option<InputDesktop>) {
    let now = desktop::current_name();
    if desk.as_ref().map(|d| &d.name) == now.as_ref() && now.is_some() {
        return;
    }
    // Detach from the old one first, only then attach to the new one.
    *desk = None;
    match InputDesktop::attach() {
        Ok(d) => *desk = Some(d),
        Err(e) => log("agent.log", &format!("input desktop: {e:#}")),
    }
}

fn send(inputs: &[INPUT]) -> bool {
    inputs.is_empty()
        || unsafe { SendInput(inputs, size_of::<INPUT>() as i32) } as usize == inputs.len()
}

fn build(e: &Event) -> Vec<INPUT> {
    match e {
        Event::Move(dx, dy) => vec![mouse(*dx as i32, *dy as i32, 0, MOUSEEVENTF_MOVE)],
        Event::Place(x, y) => {
            vec![mouse(*x as i32, *y as i32, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE)]
        }
        Event::Scroll(v, h) => {
            let mut out = Vec::new();
            if *v != 0 {
                out.push(mouse(0, 0, *v as i32, MOUSEEVENTF_WHEEL));
            }
            if *h != 0 {
                out.push(mouse(0, 0, *h as i32, MOUSEEVENTF_HWHEEL));
            }
            out
        }
        Event::Key(vk, mods) => {
            let mods: Vec<VIRTUAL_KEY> = mods
                .iter()
                .map(|m| match m {
                    Mod::Ctrl => VK_LCONTROL,
                    Mod::Alt => VK_LMENU,
                    Mod::Shift => VK_LSHIFT,
                    Mod::Win => VK_LWIN,
                })
                .collect();
            let mut out: Vec<INPUT> = mods.iter().map(|m| key(*m, true)).collect();
            out.push(key(*vk, true));
            out.push(key(*vk, false));
            out.extend(mods.iter().rev().map(|m| key(*m, false)));
            out
        }
        // Unicode input: works for Arabic whatever keyboard layout the PC is on.
        Event::Text(s) => s
            .encode_utf16()
            .flat_map(|u| match u {
                10 => [key(VK_RETURN, true), key(VK_RETURN, false)],
                9 => [key(VK_TAB, true), key(VK_TAB, false)],
                _ => [unicode(u, true), unicode(u, false)],
            })
            .collect(),
        Event::Button(..) | Event::ReleaseAll => Vec::new(),
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, ..Default::default() },
        },
    }
}

fn button(b: Button, down: bool) -> INPUT {
    let flags = match (b, down) {
        (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (Button::Left, false) => MOUSEEVENTF_LEFTUP,
        (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
        (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    };
    mouse(0, 0, 0, flags)
}

fn key(vk: VIRTUAL_KEY, down: bool) -> INPUT {
    let mut flags = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
    if EXTENDED.contains(&vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, ..Default::default() },
        },
    }
}

fn unicode(unit: u16, down: bool) -> INPUT {
    let up = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wScan: unit, dwFlags: KEYEVENTF_UNICODE | up, ..Default::default() },
        },
    }
}

const EXTENDED: &[VIRTUAL_KEY] = &[
    VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_INSERT, VK_DELETE,
    VK_LWIN, VK_APPS, VK_SNAPSHOT, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK,
    VK_VOLUME_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE,
];

/// Key names used by the phone.
pub fn key_by_name(name: &str) -> Option<VIRTUAL_KEY> {
    let mut c = name.chars();
    if let (Some(ch), None) = (c.next(), c.next()) {
        let up = ch.to_ascii_uppercase();
        return up.is_ascii_alphanumeric().then_some(VIRTUAL_KEY(up as u16));
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=12).contains(&n).then(|| VIRTUAL_KEY(VK_F1.0 + n - 1));
    }
    Some(match name {
        "enter" => VK_RETURN,
        "backspace" => VK_BACK,
        "tab" => VK_TAB,
        "esc" => VK_ESCAPE,
        "space" => VK_SPACE,
        "delete" => VK_DELETE,
        "insert" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "win" => VK_LWIN,
        "menu" => VK_APPS,
        "printscreen" => VK_SNAPSHOT,
        "play" => VK_MEDIA_PLAY_PAUSE,
        "next" => VK_MEDIA_NEXT_TRACK,
        "prev" => VK_MEDIA_PREV_TRACK,
        "volup" => VK_VOLUME_UP,
        "voldown" => VK_VOLUME_DOWN,
        "mute" => VK_VOLUME_MUTE,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        assert_eq!(key_by_name("c"), Some(VIRTUAL_KEY(b'C' as u16)));
        assert_eq!(key_by_name("f12"), Some(VK_F12));
        assert_eq!(key_by_name("f13"), None);
        assert_eq!(key_by_name("ع"), None);
        assert_eq!(key_by_name("nope"), None);
        assert_eq!(key_by_name(""), None);
    }

    #[test]
    fn text_is_two_events_per_unit() {
        assert_eq!(build(&Event::Text("سلام".into())).len(), 8);
        assert_eq!(build(&Event::Text("😀\n".into())).len(), 6);
    }

    #[test]
    fn modifiers_wrap_the_key() {
        let e = Event::Key(key_by_name("c").unwrap(), vec![Mod::Ctrl, Mod::Shift]);
        let vks: Vec<u16> = build(&e).iter().map(|i| unsafe { i.Anonymous.ki.wVk.0 }).collect();
        let (c, s) = (VK_LCONTROL.0, VK_LSHIFT.0);
        assert_eq!(vks, [c, s, b'C' as u16, b'C' as u16, s, c]);
    }
}
