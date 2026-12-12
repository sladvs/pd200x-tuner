//! A worker thread owns the microphone: it applies commands from the UI, polls the
//! level meter and reconnects when the mic is replugged. The UI never waits on USB.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use pd200x::PD200X;

use crate::eq::Band;

pub type Cmd = Box<dyn FnOnce(&PD200X) -> pd200x::Result<()> + Send>;

const COMP_ON: u16 = 0x2026;
const COMP_TH: u16 = 0x2027;
const LIM_ON: u16 = 0x202C;
const LIM_TH: u16 = 0x202D;
const LEVEL: u16 = 0x2034;
const RGB_ON: u16 = 0x2036;
const RGB_BRIGHT: u16 = 0x2037;
const RGB_COLOR: u16 = 0x2038;
const NC_STRENGTH: u16 = 0x203B;
const EQ_BASE: u16 = 0x204D;

/// Thresholds, EQ gains and the level are all `2000 + dB × 10` on the wire.
pub fn db(raw: u16) -> f32 {
    (raw as f32 - 2000.0) / 10.0
}
pub fn raw_db(db: f32) -> u16 {
    (2000.0 + db * 10.0).round().max(0.0) as u16
}

#[derive(Clone)]
pub struct Snapshot {
    pub mute: bool,
    pub gain: u8,
    pub monitor: bool,
    pub headphone: u8,
    pub nc: bool,
    pub nc_strength: u8,
    pub comp_on: bool,
    pub comp_db: f32,
    pub lim_on: bool,
    pub lim_db: f32,
    pub rgb_on: bool,
    pub rgb_bright: u8,
    pub rgb_color: u16,
    pub eq: [Band; 7],
    /// USB bcdDevice (0x0100 = 1.00); None if the OS did not report it.
    pub fw: Option<u16>,
}

fn read(mic: &PD200X) -> pd200x::Result<Snapshot> {
    let mut eq = [Band { on: false, kind: 0, freq: 1000, gain: 0.0, q: 1.0 }; 7];
    for (i, b) in eq.iter_mut().enumerate() {
        let base = EQ_BASE + i as u16 * 5;
        *b = Band {
            on: mic.query(base)? != 0,
            kind: mic.query(base + 1)?,
            freq: mic.query(base + 2)?,
            gain: db(mic.query(base + 3)?),
            q: mic.query(base + 4)? as f32 / 100.0,
        };
    }
    Ok(Snapshot {
        mute: mic.get_mute()?,
        gain: mic.get_mic_gain()?.min(100),
        monitor: mic.get_mic_monitor()?,
        headphone: mic.get_headphone_volume()?.min(100),
        nc: mic.get_noise_cancellation()?,
        nc_strength: ((mic.query(NC_STRENGTH)? / 10).saturating_sub(120)).min(40) as u8,
        comp_on: mic.query(COMP_ON)? != 0,
        comp_db: db(mic.query(COMP_TH)?).clamp(-80.0, 0.0),
        lim_on: mic.query(LIM_ON)? != 0,
        lim_db: db(mic.query(LIM_TH)?).clamp(-40.0, 0.0),
        rgb_on: mic.query(RGB_ON)? != 0,
        rgb_bright: mic.query(RGB_BRIGHT)?.min(100) as u8,
        rgb_color: mic.query(RGB_COLOR)?.min(8),
        eq,
        fw: firmware_release(),
    })
}

/// Read-only: the firmware version is the USB descriptor's bcdDevice, nothing is sent to the mic.
fn firmware_release() -> Option<u16> {
    let api = hidapi::HidApi::new().ok()?;
    let r = api.device_list().find(|d| d.vendor_id() == 0x352F && d.product_id() == 0x0104)?.release_number();
    Some(r)
}

/// bcdDevice → "1.00" (BCD digits, so 0x0123 → "1.23").
pub fn fw_text(bcd: u16) -> String {
    format!("{:x}.{:02x}", bcd >> 8, bcd & 0xFF)
}

/// Compares dotted numeric versions: ignores a leading "v" and trailing ".0"s; a "-suffix" ranks below the plain release.
pub fn is_newer(latest: &str, current: &str) -> bool {
    let n = |s: &str| {
        let mut v: Vec<u32> = s.trim().trim_start_matches(['v', 'V']).split('-').next().unwrap_or("").split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect();
        while v.last() == Some(&0) {
            v.pop();
        }
        (v, !s.contains('-'))
    };
    n(latest) > n(current)
}

pub enum Event {
    Connected(Box<Snapshot>),
    Disconnected(String),
}

pub struct Handle {
    tx: Sender<Cmd>,
    pub events: Receiver<Event>,
    /// Latest level in tenths of a dB (dBFS × 10); −1000 = silence.
    pub level: Arc<AtomicI32>,
    /// Mute as the mic reports it, re-read a few times a second so the button on the mic
    /// shows up in the app: 0 = on air, 1 = muted, 2 = unknown.
    pub mute: Arc<AtomicU8>,
}

impl Handle {
    pub fn send(&self, cmd: impl FnOnce(&PD200X) -> pd200x::Result<()> + Send + 'static) {
        let _ = self.tx.send(Box::new(cmd));
    }
    /// A second way into the command queue, for the tray menu.
    pub fn commands(&self) -> Sender<Cmd> {
        self.tx.clone()
    }
    pub fn level_db(&self) -> f32 {
        self.level.load(Ordering::Relaxed) as f32 / 10.0
    }
}

pub fn spawn(ctx: eframe::egui::Context) -> Handle {
    let (tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (ev_tx, events) = mpsc::channel();
    let level = Arc::new(AtomicI32::new(-1000));
    let lvl = level.clone();
    let mute = Arc::new(AtomicU8::new(2));
    let hw_mute = mute.clone();
    thread::spawn(move || {
        let mut told_missing = false;
        loop {
            let mic = match PD200X::open().and_then(|m| read(&m).map(|s| (m, s))) {
                Ok((m, snap)) => {
                    told_missing = false;
                    hw_mute.store(snap.mute as u8, Ordering::Relaxed);
                    let _ = ev_tx.send(Event::Connected(Box::new(snap)));
                    ctx.request_repaint();
                    m
                }
                Err(e) => {
                    if !told_missing {
                        told_missing = true;
                        let _ = ev_tx.send(Event::Disconnected(e.to_string()));
                        ctx.request_repaint();
                    }
                    // Commands for an absent mic are dropped; the UI re-reads on reconnect.
                    match cmd_rx.recv_timeout(Duration::from_secs(1)) {
                        Err(RecvTimeoutError::Disconnected) => return,
                        _ => while cmd_rx.try_recv().is_ok() {},
                    }
                    continue;
                }
            };
            let mut tick = 0u32;
            let err = loop {
                let first = match cmd_rx.recv_timeout(Duration::from_millis(40)) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if let Some(e) = first.into_iter().chain(cmd_rx.try_iter()).find_map(|c| c(&mic).err()) {
                    break e;
                }
                match mic.query(LEVEL) {
                    Ok(v) => lvl.store(v as i32 - 2000, Ordering::Relaxed),
                    Err(e) => break e,
                }
                tick = tick.wrapping_add(1);
                if tick % 6 == 0 {
                    match mic.get_mute() {
                        Ok(m) => hw_mute.store(m as u8, Ordering::Relaxed),
                        Err(e) => break e,
                    }
                }
                ctx.request_repaint();
            };
            lvl.store(-1000, Ordering::Relaxed);
            hw_mute.store(2, Ordering::Relaxed);
            let _ = ev_tx.send(Event::Disconnected(err.to_string()));
            ctx.request_repaint();
            thread::sleep(Duration::from_millis(500));
        }
    });
    Handle { tx, events, level, mute }
}

/// Compressor / limiter: enable flag and threshold registers.
pub fn dynamics(mic: &PD200X, limiter: bool, on: bool, db_val: f32) -> pd200x::Result<()> {
    let (en, th) = if limiter { (LIM_ON, LIM_TH) } else { (COMP_ON, COMP_TH) };
    mic.send_command(en, on as u16)?;
    mic.send_command(th, raw_db(db_val))
}

#[cfg(test)]
mod tests {
    #[test]
    fn firmware_and_app_versions() {
        assert_eq!(super::fw_text(0x0100), "1.00");
        assert_eq!(super::fw_text(0x0123), "1.23");
        assert!(super::is_newer("v0.2.0", "0.1.9"));
        assert!(super::is_newer("0.10.0", "0.9.0"));
        assert!(!super::is_newer("v0.1.0", "0.1.0"));
        assert!(!super::is_newer("1.0.0", "1.0"));
        assert!(super::is_newer("0.2.1-beta", "0.2.0"));
        assert!(super::is_newer("V1.0.0", "0.9.0"));
        assert!(super::is_newer("0.2.0", "0.2.0-beta"));
        assert!(!super::is_newer("0.2.0-beta", "0.2.0"));
        assert!(super::is_newer("0.2.1rc1", "0.2.0"));
    }

    #[test]
    fn db_round_trips_with_values_seen_on_the_device() {
        assert_eq!(super::db(1873), -12.7);
        assert_eq!(super::db(1950), -5.0);
        assert_eq!(super::raw_db(-12.7), 1873);
        assert_eq!(super::db(1000), -100.0);
    }
}
