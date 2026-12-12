//! System-wide shortcuts, each one picked by the user: slot 0 is Mute, slots 1…9 are
//! scenes 1…9. They work while the window is hidden in the tray: the UI keeps running there.

use std::sync::mpsc::{self, Receiver};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Mute,
    Scene(usize),
}

pub const SLOTS: usize = 10;

/// Ctrl+Alt, not Ctrl+Shift: Discord uses Ctrl+Shift+M.
pub fn defaults() -> Vec<String> {
    std::iter::once("Ctrl+Alt+M".to_string()).chain((1..SLOTS).map(|i| format!("Ctrl+Alt+{i}"))).collect()
}

fn parse(text: &str) -> Option<HotKey> {
    text.parse::<HotKey>().ok()
}

pub struct Hotkeys {
    mgr: GlobalHotKeyManager,
    /// Per slot: the shortcut and how it is written; None = not set.
    slots: Vec<Option<(HotKey, String)>>,
    rx: Receiver<u32>,
    enabled: bool,
    /// Slots whose shortcut another program already holds.
    pub taken: Vec<usize>,
}

impl Hotkeys {
    /// `texts` as saved in the config; missing or broken entries fall back to the defaults.
    pub fn new(ctx: eframe::egui::Context, texts: &[String]) -> Result<Hotkeys, String> {
        let mgr = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::channel();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                let _ = tx.send(e.id);
                ctx.request_repaint();
            }
        }));
        let texts = if texts.len() == SLOTS { texts.to_vec() } else { defaults() };
        let slots = texts.iter().map(|t| parse(t).map(|k| (k, t.clone()))).collect();
        Ok(Hotkeys { mgr, slots, rx, enabled: false, taken: Vec::new() })
    }

    pub fn text(&self, slot: usize) -> Option<&str> {
        self.slots[slot].as_ref().map(|(_, t)| t.as_str())
    }

    /// What to save in the config: one entry per slot, "" = not set.
    pub fn texts(&self) -> Vec<String> {
        (0..SLOTS).map(|i| self.text(i).unwrap_or("").to_string()).collect()
    }

    /// Shortcuts pressed since the last call.
    pub fn actions(&self) -> Vec<Action> {
        self.rx
            .try_iter()
            .filter_map(|id| self.slots.iter().position(|s| s.as_ref().is_some_and(|(k, _)| k.id() == id)))
            .map(|i| if i == 0 { Action::Mute } else { Action::Scene(i - 1) })
            .collect()
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        self.taken.clear();
        for (i, s) in self.slots.iter().enumerate() {
            let Some((k, _)) = s else { continue };
            if on {
                if self.mgr.register(*k).is_err() {
                    self.taken.push(i);
                }
            } else {
                let _ = self.mgr.unregister(*k);
            }
        }
    }

    /// Sets or clears (None) one slot's shortcut; on error nothing changes.
    pub fn set(&mut self, slot: usize, text: Option<&str>) -> Result<(), String> {
        let new = match text {
            None => None,
            Some(t) => {
                let k = parse(t).ok_or(format!("{t}: такое сочетание Windows не поддерживает"))?;
                if let Some(other) = self.slots.iter().enumerate().position(|(i, s)| i != slot && s.as_ref().is_some_and(|(o, _)| o.id() == k.id())) {
                    return Err(format!("{t} уже назначено на «{}»", name(other)));
                }
                Some((k, t.to_string()))
            }
        };
        if self.enabled {
            let old = self.slots[slot].as_ref().map(|(k, _)| *k);
            if let Some(o) = old {
                let _ = self.mgr.unregister(o);
            }
            if let Some((k, t)) = &new {
                if self.mgr.register(*k).is_err() {
                    if let Some(o) = old {
                        let _ = self.mgr.register(o);
                    }
                    return Err(format!("{t} уже занято другой программой"));
                }
            }
            self.taken.retain(|&i| i != slot);
        }
        self.slots[slot] = new;
        Ok(())
    }
}

/// What a slot does, for messages.
pub fn name(slot: usize) -> String {
    if slot == 0 { "Mute".into() } else { format!("сцена {slot}") }
}

/// "Ctrl+Alt+M" from a key egui saw pressed; None for a key that needs a modifier but has none.
pub fn describe(key: eframe::egui::Key, m: eframe::egui::Modifiers) -> Option<String> {
    let name = key.name();
    let function_key = name.len() > 1 && name.starts_with('F') && name[1..].parse::<u8>().is_ok();
    if !(m.ctrl || m.alt || m.shift) && !function_key {
        return None;
    }
    let mut s = String::new();
    for (on, n) in [(m.ctrl, "Ctrl+"), (m.alt, "Alt+"), (m.shift, "Shift+")] {
        if on {
            s.push_str(n);
        }
    }
    s.push_str(name);
    parse(&s).map(|_| s)
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Key, Modifiers};

    #[test]
    fn shortcut_text_round_trips() {
        let d = super::defaults();
        assert_eq!(d.len(), super::SLOTS);
        assert_eq!(super::parse(&d[0]), super::parse("ctrl+alt+KeyM"));
        let ids: std::collections::HashSet<u32> = d.iter().map(|t| super::parse(t).unwrap().id()).collect();
        assert_eq!(ids.len(), super::SLOTS);
        let m = Modifiers { ctrl: true, alt: true, shift: true, ..Default::default() };
        assert_eq!(super::describe(Key::M, m).as_deref(), Some("Ctrl+Alt+Shift+M"));
        assert_eq!(super::describe(Key::F12, Modifiers::NONE).as_deref(), Some("F12"));
        assert_eq!(super::describe(Key::M, Modifiers::NONE), None);
    }
}
