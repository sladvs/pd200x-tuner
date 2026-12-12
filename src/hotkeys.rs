//! System-wide shortcuts: Ctrl+Alt+M toggles Mute, Ctrl+Alt+1…9 switch scenes.
//! They work while the window is hidden in the tray: the UI keeps running there.

use std::sync::mpsc::{self, Receiver};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Mute,
    Scene(usize),
}

const DIGITS: [Code; 9] = [Code::Digit1, Code::Digit2, Code::Digit3, Code::Digit4, Code::Digit5, Code::Digit6, Code::Digit7, Code::Digit8, Code::Digit9];

/// Every shortcut with what it does. Ctrl+Alt, not Ctrl+Shift: Discord uses Ctrl+Shift+M.
fn table() -> Vec<(HotKey, Action)> {
    let m = Some(Modifiers::CONTROL | Modifiers::ALT);
    std::iter::once((HotKey::new(m, Code::KeyM), Action::Mute)).chain(DIGITS.iter().enumerate().map(|(i, &d)| (HotKey::new(m, d), Action::Scene(i)))).collect()
}

pub struct Hotkeys {
    mgr: GlobalHotKeyManager,
    keys: Vec<HotKey>,
    pub rx: Receiver<Action>,
    /// Shortcuts another program already holds, shown to the user.
    pub taken: Vec<String>,
}

impl Hotkeys {
    pub fn new(ctx: eframe::egui::Context) -> Result<Hotkeys, String> {
        let mgr = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        let t = table();
        let (tx, rx) = mpsc::channel();
        let ids: Vec<(u32, Action)> = t.iter().map(|(k, a)| (k.id(), *a)).collect();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                if let Some((_, a)) = ids.iter().find(|(id, _)| *id == e.id) {
                    let _ = tx.send(*a);
                    ctx.request_repaint();
                }
            }
        }));
        Ok(Hotkeys { mgr, keys: t.into_iter().map(|(k, _)| k).collect(), rx, taken: Vec::new() })
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.taken.clear();
        for k in &self.keys {
            if on {
                if self.mgr.register(*k).is_err() {
                    self.taken.push(k.to_string());
                }
            } else {
                let _ = self.mgr.unregister(*k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mute_and_nine_scenes_without_clashes() {
        let t = super::table();
        assert_eq!(t.len(), 10);
        let mut ids: Vec<u32> = t.iter().map(|(k, _)| k.id()).collect();
        ids.dedup();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 10);
        assert_eq!(t[3].1, super::Action::Scene(2));
    }
}
