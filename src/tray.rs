//! Icon next to the clock (open, Mute, quit) and start with Windows.
//! The window is hidden and shown with Win32 directly: tray events arrive even while
//! eframe draws nothing, so they cannot wait for the next UI frame.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::mpsc::Sender;

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_RESTORE, SetForegroundWindow, ShowWindow};

use crate::device::Cmd;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "PD200X Tuner";
/// Command-line flag the autostart entry passes: start hidden in the tray.
pub const HIDDEN_FLAG: &str = "--tray";

/// The main window handle, filled in on the first frame; 0 until then.
pub static HWND: AtomicIsize = AtomicIsize::new(0);

pub fn show_window() {
    let h = HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            ShowWindow(h as _, SW_RESTORE);
            SetForegroundWindow(h as _);
        }
    }
}

pub fn hide_window() {
    let h = HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe { ShowWindow(h as _, SW_HIDE) };
    }
}

pub struct Tray {
    icon: TrayIcon,
    mute: CheckMenuItem,
    /// Set by «Выход»: the app closes instead of hiding.
    pub quit: Arc<AtomicBool>,
    shown_muted: std::cell::Cell<bool>,
}

impl Tray {
    /// `hw_mute` and `cmd` are the device worker's mute state and command queue, so Mute
    /// works from the tray even while the window is hidden and the UI is not running.
    pub fn new(ctx: eframe::egui::Context, hw_mute: Arc<AtomicU8>, cmd: Sender<Cmd>) -> Result<Tray, String> {
        let open = MenuItem::new("Открыть PD200X Tuner", true, None);
        let mute = CheckMenuItem::new("Mute", true, false, None);
        let exit = MenuItem::new("Выход", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &mute, &PredefinedMenuItem::separator(), &exit]).map_err(|e| e.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("PD200X Tuner")
            .with_icon(icon(false))
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| e.to_string())?;

        let quit = Arc::new(AtomicBool::new(false));
        let (open_id, mute_id, exit_id) = (open.id().clone(), mute.id().clone(), exit.id().clone());
        let q = quit.clone();
        let c = ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if e.id == open_id {
                show_window();
            } else if e.id == mute_id {
                let m = hw_mute.load(Ordering::Relaxed);
                if m < 2 {
                    let on = m == 0;
                    hw_mute.store(on as u8, Ordering::Relaxed); // the UI picks it up as a change
                    let _ = cmd.send(Box::new(move |d| d.set_mute(on)));
                }
            } else if e.id == exit_id {
                q.store(true, Ordering::Relaxed);
                show_window(); // the UI must run once to close cleanly (recordings, config)
            }
            c.request_repaint();
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_window();
                ctx.request_repaint();
            }
        }));
        Ok(Tray { icon, mute, quit, shown_muted: Default::default() })
    }

    /// Check mark in the menu, red icon and tooltip while the mic is muted.
    pub fn set_mute(&self, on: bool) {
        if self.mute.is_checked() != on {
            self.mute.set_checked(on);
        }
        if self.shown_muted.replace(on) != on {
            let _ = self.icon.set_icon(Some(icon(on)));
            let _ = self.icon.set_tooltip(Some(if on { "PD200X Tuner: микрофон выключен" } else { "PD200X Tuner" }));
        }
    }
}

/// Orange disc with a dark microphone capsule, red while muted; drawn in code (no image files).
fn icon(muted: bool) -> Icon {
    let (r, g, b) = if muted { (240.0, 92.0, 112.0) } else { (255.0, 168.0, 38.0) };
    const N: usize = 32;
    let mut px = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let a = (15.5 - (fx * fx + fy * fy).sqrt()).clamp(0.0, 1.0);
            // capsule: rounded rectangle 8 wide, from y −9 to +4
            let cy = fy.clamp(-5.0, 0.0);
            let capsule = ((fx * fx + (fy - cy) * (fy - cy)).sqrt() < 4.0) as u8 as f32;
            let stand = (fx.abs() < 1.0 && (5.0..9.0).contains(&fy)) || (fx.abs() < 4.5 && (8.0..9.5).contains(&fy));
            let dark = capsule.max(stand as u8 as f32);
            let mix = |o: f32, d: f32| (o * (1.0 - dark) + d * dark) as u8;
            let i = (y * N + x) * 4;
            px[i..i + 4].copy_from_slice(&[mix(r, 42.0), mix(g, 26.0), mix(b, 0.0), (a * 255.0) as u8]);
        }
    }
    Icon::from_rgba(px, N as u32, N as u32).expect("32×32 RGBA")
}

fn reg(args: &[&str]) -> bool {
    Command::new("reg").args(args).creation_flags(CREATE_NO_WINDOW).output().is_ok_and(|o| o.status.success())
}

pub fn autostart_enabled() -> bool {
    reg(&["query", RUN_KEY, "/v", RUN_NAME])
}

/// Adds or removes the entry in the user's Run key (no admin rights needed).
pub fn set_autostart(on: bool) -> Result<(), String> {
    let ok = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = format!("\"{}\" {HIDDEN_FLAG}", exe.display());
        reg(&["add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d", &cmd, "/f"])
    } else {
        reg(&["delete", RUN_KEY, "/v", RUN_NAME, "/f"])
    };
    if ok { Ok(()) } else { Err("Windows не дала изменить автозапуск".into()) }
}
