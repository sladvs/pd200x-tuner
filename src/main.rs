#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod device;
mod drivers;
mod tray;
mod hotkeys;
mod eq;
mod updates;

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};

use device::{Event, Snapshot};
use eq::{BANDS, Band, Preset};

// ---------- design tokens: every colour, radius and gap comes from here ----------
const ACCENT: Color32 = Color32::from_rgb(255, 168, 38);
const ACCENT_SOFT: Color32 = Color32::from_rgb(255, 196, 110);
/// Text on an ACCENT fill.
const ON_ACCENT: Color32 = Color32::from_rgb(42, 26, 0);
const BG: Color32 = Color32::from_rgb(27, 27, 31);
/// The left column with the meter.
const SIDE: Color32 = Color32::from_rgb(21, 21, 24);
/// Popups and the few filled surfaces.
const CARD: Color32 = Color32::from_rgb(34, 34, 39);
/// Buttons, value boxes, tracks.
const RAISED: Color32 = Color32::from_rgb(40, 40, 46);
const RAISED_HOVER: Color32 = Color32::from_rgb(52, 52, 60);
/// Sunken wells: EQ graph and preset thumbnails.
const WELL: Color32 = Color32::from_rgb(19, 19, 22);
/// Hairlines between rows and sections.
const LINE: Color32 = Color32::from_rgb(46, 46, 53);
const TEXT: Color32 = Color32::from_rgb(233, 233, 236);
const R_SM: u8 = 8;
const R_MD: u8 = 14;
const R_PILL: u8 = 255;
const GAP: f32 = 12.0;
/// Preset tiles are grouped: (first index, title). Indexes follow eq::builtins().
const PRESET_GROUPS: [(usize, &str); 6] = [
    (0, "Пресеты Maono"),
    (8, "Речь и стрим"),
    (12, "Под ваш голос"),
    (18, "Творчество"),
    (22, "Исправить проблему"),
    (28, "Особые условия"),
];
const RED: Color32 = Color32::from_rgb(240, 92, 112);
const GREEN: Color32 = Color32::from_rgb(92, 200, 130);
const YELLOW: Color32 = Color32::from_rgb(235, 200, 60);
const DIM: Color32 = Color32::from_rgb(139, 139, 147);
const TILE_COLORS: [Color32; 8] = [
    Color32::from_rgb(110, 200, 150),
    Color32::from_rgb(200, 90, 220),
    Color32::from_rgb(180, 220, 40),
    Color32::from_rgb(230, 170, 190),
    Color32::from_rgb(90, 190, 110),
    Color32::from_rgb(200, 80, 230),
    Color32::from_rgb(70, 90, 255),
    Color32::from_rgb(230, 40, 110),
];
const RGB_NAMES: [(&str, Color32); 8] = [
    ("Белый", Color32::from_rgb(230, 230, 230)),
    ("Красный", Color32::from_rgb(200, 30, 30)),
    ("Оранжевый", Color32::from_rgb(230, 110, 20)),
    ("Жёлтый", Color32::from_rgb(220, 200, 30)),
    ("Зелёный", Color32::from_rgb(40, 180, 60)),
    ("Голубой", Color32::from_rgb(30, 180, 190)),
    ("Синий", Color32::from_rgb(40, 70, 220)),
    ("Фиолетовый", Color32::from_rgb(140, 50, 200)),
];

/// Light colour index as the app stores it (0–8) to the library's enum.
fn rgb_hw(i: u16) -> pd200x::RgbColor {
    use pd200x::RgbColor::*;
    [White, Red, Orange, Yellow, Green, Cyan, Blue, Purple, Rainbow][(i as usize).min(8)]
}

/// Where normal speech peaks should land, in dBFS.
const TARGET_PEAK: f32 = -9.0;
/// The preamp spans about 42 dB over its 100 steps.
const DB_PER_STEP: f32 = 0.42;
const SILENCE_SECS: f32 = 3.0;
const SPEECH_SECS: f32 = 6.0;

#[derive(Default, Serialize, Deserialize)]
struct Config {
    presets: Vec<Preset>,
    /// The linkage register does not read back reliably, so the app remembers it.
    linkage: bool,
    /// Software monitoring into a computer output (USB headset etc.).
    #[serde(default)]
    soft_monitor: bool,
    #[serde(default)]
    monitor_out: Option<String>,
    #[serde(default)]
    monitor_vol: Option<f32>,
    #[serde(default)]
    scenes: Vec<Scene>,
    #[serde(default)]
    active_scene: Option<usize>,
    /// The window's ✕ quits instead of hiding to the tray.
    #[serde(default)]
    quit_on_close: bool,
    #[serde(default)]
    hotkeys_off: bool,
    /// Shortcuts: Mute, then scenes 1…9; "" = not set, empty list = defaults.
    #[serde(default)]
    hotkey_keys: Vec<String>,
}

/// Everything one click on a scene card sets: sound, gain, dynamics, lights, hearing yourself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Scene {
    name: String,
    eq: [Band; 7],
    gain: u8,
    nc: bool,
    nc_strength: u8,
    comp_on: bool,
    comp_db: f32,
    lim_on: bool,
    lim_db: f32,
    rgb_on: bool,
    rgb_color: u16,
    rgb_bright: u8,
    soft_monitor: bool,
}

impl Scene {
    fn capture(name: &str, s: &Snapshot, soft_monitor: bool) -> Scene {
        Scene {
            name: name.into(),
            eq: s.eq,
            gain: s.gain,
            nc: s.nc,
            nc_strength: s.nc_strength,
            comp_on: s.comp_on,
            comp_db: s.comp_db,
            lim_on: s.lim_on,
            lim_db: s.lim_db,
            rgb_on: s.rgb_on,
            rgb_color: s.rgb_color,
            rgb_bright: s.rgb_bright,
            soft_monitor,
        }
    }

    /// The mic is set exactly as this scene says (EQ compared by sound, not by unused fields).
    fn matches(&self, s: &Snapshot, soft_monitor: bool) -> bool {
        let now = Scene { eq: self.eq, ..Scene::capture(&self.name, s, soft_monitor) };
        eq::same(&self.eq, &s.eq) && now == *self
    }

    fn put_into(&self, s: &mut Snapshot) {
        s.eq = self.eq;
        s.gain = self.gain;
        s.nc = self.nc;
        s.nc_strength = self.nc_strength;
        s.comp_on = self.comp_on;
        s.comp_db = self.comp_db;
        s.lim_on = self.lim_on;
        s.lim_db = self.lim_db;
        s.rgb_on = self.rgb_on;
        s.rgb_color = self.rgb_color;
        s.rgb_bright = self.rgb_bright;
    }
}

/// First-run scenes; gain and lights stay as the mic has them, since they depend on the desk.
fn default_scenes(s: &Snapshot, presets: &[Preset], soft_monitor: bool) -> Vec<Scene> {
    let list: [(&str, &str, u8, Option<f32>, f32); 4] = [
        ("Стрим", "Стрим", 10, Some(-16.0), -3.0),
        ("Discord", "Discord / игры", 20, Some(-18.0), -3.0),
        ("Запись", "Подкаст", 5, Some(-14.0), -2.0),
        ("Ночь", "ASMR", 15, None, -6.0),
    ];
    list.iter()
        .map(|&(name, preset, nc, comp, lim)| {
            let mut sc = Scene::capture(name, s, soft_monitor);
            if let Some(p) = presets.iter().find(|p| p.name == preset) {
                sc.eq = p.bands;
            }
            sc.nc = true;
            sc.nc_strength = nc;
            sc.comp_on = comp.is_some();
            sc.comp_db = comp.unwrap_or(sc.comp_db);
            sc.lim_on = true;
            sc.lim_db = lim;
            sc
        })
        .collect()
}

fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("PD200X Tuner").join("config.json"))
}

impl Config {
    fn load() -> Config {
        config_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }
    fn save(&self) -> Result<(), String> {
        let p = config_path().ok_or("нет %APPDATA%")?;
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(p, serde_json::to_string_pretty(self).unwrap()).map_err(|e| e.to_string())
    }
}

/// Gain and noise-cancellation strength that put speech peaks near the target.
/// `None` for NC means the room is quiet enough to leave it as is.
fn propose(gain: u8, noise_db: f32, peak_db: f32) -> (u8, Option<u8>) {
    let new_gain = (gain as f32 + (TARGET_PEAK - peak_db) / DB_PER_STEP).round().clamp(0.0, 100.0) as u8;
    let noise_after = noise_db + (new_gain as f32 - gain as f32) * DB_PER_STEP;
    let nc = (noise_after > -55.0).then(|| ((noise_after + 55.0) * 1.5).round().clamp(8.0, 40.0) as u8);
    (new_gain, nc)
}

fn percentile(values: &[f32], p: f32) -> f32 {
    let mut v = values.to_vec();
    v.sort_by(f32::total_cmp);
    v.get(((v.len().max(1) - 1) as f32 * p).round() as usize).copied().unwrap_or(-100.0)
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Basics,
    Tuning,
    Lights,
    Wizard,
    Updates,
}

enum Phase {
    Silence,
    Speech { noise: f32 },
    Done { noise: f32, peak: f32, gain: u8 },
}

struct Wizard {
    phase: Phase,
    since: Instant,
    values: Vec<f32>,
}

struct App {
    dev: device::Handle,
    s: Option<Snapshot>,
    status: String,
    tab: Tab,
    cfg: Config,
    builtins: Vec<Preset>,
    new_name: String,
    band: usize,
    rec: audio::Recorder,
    msg: Option<String>,
    peak: f32,
    peak_at: Instant,
    clip_at: Option<Instant>,
    wizard: Option<Wizard>,
    monitor: Option<audio::Monitor>,
    /// Monitor volume as f32 bits, read by the audio thread.
    mon_vol: std::sync::Arc<std::sync::atomic::AtomicU32>,
    outputs: Vec<String>,
    spectrum: Option<audio::Spectrum>,
    /// Last mute value seen from the mic; only a change is applied, so a click in the app
    /// is not undone by a poll that ran before the mic got the command.
    hw_mute: u8,
    /// Scene being renamed: index and the text typed so far.
    renaming: Option<(usize, String)>,
    check: updates::Check,
    drv: drivers::Job<drivers::Report>,
    reinstall: drivers::Job<()>,
    confirm_reinstall: bool,
    tray: Option<tray::Tray>,
    hotkeys: Option<hotkeys::Hotkeys>,
    /// Shortcut slot waiting for the user to press new keys.
    picking_key: Option<usize>,
    autostart: bool,
    /// Started by Windows at login: hide to the tray once the window is up.
    start_hidden: bool,
    frames: u32,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> App {
        let ctx = &cc.egui_ctx;
        ctx.set_theme(egui::Theme::Dark);
        ctx.all_styles_mut(|s| {
            let v = &mut s.visuals;
            v.panel_fill = BG;
            v.window_fill = CARD;
            v.window_stroke = Stroke::new(1.0, LINE);
            v.window_corner_radius = R_SM.into();
            v.menu_corner_radius = R_SM.into();
            v.extreme_bg_color = WELL;
            v.override_text_color = Some(TEXT);
            v.selection.bg_fill = ACCENT;
            v.selection.stroke = Stroke::new(1.0, ACCENT_SOFT);
            v.slider_trailing_fill = true;
            v.handle_shape = egui::style::HandleShape::Circle;
            let w = &mut v.widgets;
            w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
            for (st, fill) in [(&mut w.inactive, RAISED), (&mut w.hovered, RAISED_HOVER), (&mut w.active, RAISED_HOVER), (&mut w.open, RAISED)] {
                st.weak_bg_fill = fill;
                st.bg_fill = Color32::from_gray(215); // slider knob
                st.bg_stroke = Stroke::NONE;
                st.corner_radius = R_SM.into();
                st.expansion = 0.0;
            }
            w.hovered.bg_fill = Color32::WHITE;
            w.active.bg_fill = Color32::WHITE;
            w.hovered.bg_stroke = Stroke::NONE;
            w.active.bg_stroke = Stroke::NONE;
            w.hovered.fg_stroke.color = TEXT;
            s.spacing.item_spacing = Vec2::new(10.0, 8.0);
            s.spacing.button_padding = Vec2::new(14.0, 7.0);
            s.spacing.interact_size.y = 30.0;
            s.spacing.slider_rail_height = 4.0;
            s.spacing.scroll = egui::style::ScrollStyle::floating();
            s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.5));
            s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.5));
        });
        App {
            dev: device::spawn(ctx.clone()),
            s: None,
            status: "Ищу микрофон…".into(),
            tab: Tab::Tuning,
            cfg: Config::load(),
            builtins: eq::builtins(),
            new_name: String::new(),
            band: 0,
            rec: audio::Recorder::default(),
            msg: None,
            peak: -100.0,
            peak_at: Instant::now(),
            clip_at: None,
            wizard: None,
            monitor: None,
            mon_vol: Default::default(),
            outputs: audio::output_names(),
            spectrum: audio::Spectrum::start().ok(),
            hw_mute: 2,
            check: updates::Check::Idle,
            drv: drivers::Job::Idle,
            reinstall: drivers::Job::Idle,
            confirm_reinstall: false,
            renaming: None,
            tray: None,
            hotkeys: None,
            picking_key: None,
            autostart: tray::autostart_enabled(),
            start_hidden: std::env::args().any(|a| a == tray::HIDDEN_FLAG),
            frames: 0,
        }
        .with_monitor()
        .with_tray(cc.egui_ctx.clone())
    }

    fn with_tray(mut self, ctx: egui::Context) -> App {
        match hotkeys::Hotkeys::new(ctx.clone(), &self.cfg.hotkey_keys) {
            Ok(mut h) => {
                h.set_enabled(!self.cfg.hotkeys_off);
                self.hotkeys = Some(h);
            }
            Err(e) => self.msg = Some(format!("Горячие клавиши не работают: {e}")),
        }
        match tray::Tray::new(ctx, self.dev.mute.clone(), self.dev.commands()) {
            Ok(t) => self.tray = Some(t),
            Err(e) => self.msg = Some(format!("Значок в трее не создан: {e}")),
        }
        if self.autostart {
            let _ = tray::set_autostart(true); // keep the path current if the exe was moved
        }
        self
    }

    fn with_monitor(mut self) -> App {
        self.mon_vol.store(self.cfg.monitor_vol.unwrap_or(1.0).to_bits(), std::sync::atomic::Ordering::Relaxed);
        if self.cfg.soft_monitor {
            self.restart_monitor();
        }
        self
    }

    fn restart_monitor(&mut self) {
        self.monitor = None;
        if !self.cfg.soft_monitor {
            return;
        }
        match audio::Monitor::start(self.cfg.monitor_out.as_deref(), self.mon_vol.clone()) {
            Ok(m) => self.monitor = Some(m),
            Err(e) => {
                self.cfg.soft_monitor = false;
                self.msg = Some(format!("Не удалось включить прослушивание: {e}"));
            }
        }
    }

    fn soft_monitor_card(&mut self, ui: &mut egui::Ui) {
        let mut restart = false;
        let mut save = false;
        card(ui, "Слышать себя через наушники компьютера", "Для наушников, подключённых к компьютеру (USB, Bluetooth, материнская плата). Программа выводит звук PD200X в выбранное устройство уже после всех настроек микрофона: EQ, шумодава, компрессора. Задержка около 20–60 мс. Работает, пока программа открыта (её можно свернуть). Если наушники воткнуты в сам микрофон, используйте переключатель выше, он без задержки.", |ui| {
            ui.horizontal(|ui| {
                row_label(ui, "Слышать себя");
                if toggle(ui, &mut self.cfg.soft_monitor).changed() {
                    restart = true;
                    save = true;
                }
            });
            ui.horizontal(|ui| {
                row_label(ui, "Наушники");
                let current = self.cfg.monitor_out.clone().unwrap_or_else(|| "По умолчанию в Windows".into());
                egui::ComboBox::from_id_salt("mon_out").width(320.0).selected_text(current).show_ui(ui, |ui| {
                    if ui.selectable_label(self.cfg.monitor_out.is_none(), "По умолчанию в Windows").clicked() {
                        self.cfg.monitor_out = None;
                        restart = true;
                        save = true;
                    }
                    for name in &self.outputs {
                        if ui.selectable_label(self.cfg.monitor_out.as_ref() == Some(name), name).clicked() {
                            self.cfg.monitor_out = Some(name.clone());
                            restart = true;
                            save = true;
                        }
                    }
                });
                if ui.button("Обновить").on_hover_text("Перечитать список устройств, если подключили новые наушники").clicked() {
                    self.outputs = audio::output_names();
                }
            });
            let mut vol = (self.cfg.monitor_vol.unwrap_or(1.0) * 100.0).round() as u32;
            let r = slider_row(ui, "Громкость", &mut vol, 0..=200, " %");
            if r.changed() {
                let v = vol as f32 / 100.0;
                self.cfg.monitor_vol = Some(v);
                self.mon_vol.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
            }
            save |= r.drag_stopped() || (r.changed() && !r.dragged());
        });
        if restart {
            self.restart_monitor();
        }
        if save {
            if let Err(e) = self.cfg.save() {
                self.msg = Some(e);
            }
        }
    }

    fn window_and_tray(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use std::sync::atomic::Ordering::Relaxed;
        if tray::HWND.load(Relaxed) == 0 {
            if let Ok(RawWindowHandle::Win32(w)) = frame.window_handle().map(|h| h.as_raw()) {
                tray::HWND.store(w.hwnd.get(), Relaxed);
            }
        }
        let Some(t) = &self.tray else { return };
        self.frames += 1;
        // eframe shows the window after the first frames, so hiding earlier would be undone.
        if self.start_hidden && self.frames == 3 {
            tray::hide_window();
        }
        if t.quit.load(Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if ctx.input(|i| i.viewport().close_requested()) && !self.cfg.quit_on_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::hide_window();
        }
        if let Some(s) = &self.s {
            t.set_mute(s.mute);
        }
    }

    fn tick(&mut self) {
        let actions = self.hotkeys.as_ref().map(|h| h.actions()).unwrap_or_default();
        for a in actions {
            match a {
                hotkeys::Action::Mute => self.toggle_mute(),
                hotkeys::Action::Scene(i) if self.s.is_some() => self.apply_scene(i),
                hotkeys::Action::Scene(_) => {}
            }
        }
        self.drv.poll();
        let was = self.reinstall.running();
        self.reinstall.poll();
        if was && !self.reinstall.running() {
            self.drv = drivers::Job::Idle; // re-check right after a reinstall
        }
        if let updates::Check::Running(rx) = &self.check {
            match rx.try_recv() {
                Ok(r) => self.check = updates::Check::Done(r),
                Err(mpsc::TryRecvError::Disconnected) => self.check = updates::Check::Done(Err("проверка прервалась".into())),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        while let Ok(ev) = self.dev.events.try_recv() {
            match ev {
                Event::Connected(s) => {
                    if self.cfg.scenes.is_empty() {
                        self.cfg.scenes = default_scenes(&s, &self.builtins, self.cfg.soft_monitor);
                        let _ = self.cfg.save();
                    }
                    if self.spectrum.is_none() {
                        self.spectrum = audio::Spectrum::start().ok();
                    }
                    self.s = Some(*s);
                    self.status = "PD200X подключён".into();
                }
                Event::Disconnected(e) => {
                    self.s = None;
                    self.status = format!("Микрофон не найден ({e})");
                }
            }
        }
        let m = self.dev.mute.load(std::sync::atomic::Ordering::Relaxed);
        if m != self.hw_mute {
            self.hw_mute = m;
            if let (Some(s), true) = (self.s.as_mut(), m < 2) {
                s.mute = m == 1;
            }
        }
        let lvl = self.dev.level_db();
        if lvl >= self.peak || self.peak_at.elapsed() > Duration::from_millis(1500) {
            self.peak = lvl;
            self.peak_at = Instant::now();
        }
        if lvl > -1.0 {
            self.clip_at = Some(Instant::now());
        }
        if let Some(w) = &mut self.wizard {
            let t = w.since.elapsed().as_secs_f32();
            match w.phase {
                Phase::Silence => {
                    w.values.push(lvl);
                    if t >= SILENCE_SECS {
                        w.phase = Phase::Speech { noise: percentile(&w.values, 0.5) };
                        w.values.clear();
                        w.since = Instant::now();
                    }
                }
                Phase::Speech { noise } => {
                    w.values.push(lvl);
                    if t >= SPEECH_SECS {
                        let gain = self.s.as_ref().map_or(0, |s| s.gain);
                        w.phase = Phase::Done { noise, peak: percentile(&w.values, 0.98), gain };
                    }
                }
                Phase::Done { .. } => {}
            }
        }
    }
}

// ---------- small widgets ----------

fn card(ui: &mut egui::Ui, title: &str, help: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(15.0).color(TEXT));
        if !help.is_empty() {
            help_badge(ui, help);
        }
    });
    ui.add_space(6.0);
    add(ui);
    ui.add_space(GAP);
    hairline(ui);
    ui.add_space(GAP);
}

fn hairline(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, LINE);
}

/// A small round "?" that shows the help text on hover.
fn help_badge(ui: &mut egui::Ui, help: &str) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    let fill = if resp.hovered() { RAISED_HOVER } else { RAISED };
    ui.painter().circle_filled(rect.center(), 9.0, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, "?", FontId::proportional(12.0), if resp.hovered() { TEXT } else { DIM });
    resp.on_hover_text(help);
}

/// The one main action on a screen: accent pill.
fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(ON_ACCENT)).fill(ACCENT).corner_radius(R_SM).min_size(Vec2::new(140.0, 34.0)))
}

fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(42.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, 11.0, if *on { ACCENT } else { RAISED_HOVER });
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    p.circle_filled(Pos2::new(x, rect.center().y), 8.0, if *on { Color32::WHITE } else { DIM });
    resp
}

/// Left-aligned label column shared by every settings row.
fn row_label(ui: &mut egui::Ui, text: &str) {
    ui.allocate_ui_with_layout(Vec2::new(150.0, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(150.0);
        ui.label(RichText::new(text).color(DIM));
    });
}

/// Label on the left, slider filling the row.
fn slider_row<N: egui::emath::Numeric>(ui: &mut egui::Ui, label: &str, v: &mut N, r: std::ops::RangeInclusive<N>, suffix: &str) -> egui::Response {
    ui.horizontal(|ui| {
        row_label(ui, label);
        ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(80.0);
        ui.add(egui::Slider::new(v, r).suffix(suffix))
    })
    .inner
}

fn paint_curve(p: &egui::Painter, rect: Rect, bands: &[Band; 7], color: Color32, range_db: f32) {
    let n = (rect.width() / 2.0) as usize;
    let y0 = rect.center().y;
    let to_y = |db: f32| y0 - (db / range_db).clamp(-1.0, 1.0) * rect.height() * 0.5;
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let x = rect.left() + rect.width() * i as f32 / n as f32;
        let f = 20.0 * 1000f32.powf(i as f32 / n as f32);
        let y = to_y(eq::response_db(bands, f));
        p.line_segment([Pos2::new(x, y0), Pos2::new(x, y)], Stroke::new(2.2, color.gamma_multiply(0.25)));
        pts.push(Pos2::new(x, y));
    }
    p.line_segment([Pos2::new(rect.left(), y0), Pos2::new(rect.right(), y0)], Stroke::new(1.0, LINE));
    p.add(egui::Shape::line(pts, Stroke::new(2.0, color)));
}

fn x_of_freq(rect: Rect, f: f32) -> f32 {
    rect.left() + rect.width() * (f / 20.0).max(1.0).log10() / 3.0
}

// ---------- the app ----------

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.tick();
        self.window_and_tray(ui.ctx(), frame);
        if self.rec.recording() || self.rec.playing() || self.wizard.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        }

        egui::Panel::left("meter")
            .exact_size(170.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(SIDE).inner_margin(egui::Margin::symmetric(16, 18)))
            .show(ui, |ui| self.side(ui));

        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 28, right: 28, top: 14, bottom: 0 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 26.0;
                for (t, name) in [(Tab::Tuning, "Звук"), (Tab::Basics, "Микрофон"), (Tab::Lights, "Подсветка"), (Tab::Wizard, "Мастер уровня"), (Tab::Updates, "Система")] {
                    let sel = self.tab == t;
                    let r = ui.add(egui::Label::new(RichText::new(name).size(15.5).color(if sel { TEXT } else { DIM })).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if sel {
                        let b = r.rect;
                        ui.painter().line_segment([b.left_bottom() + Vec2::new(0.0, 7.0), b.right_bottom() + Vec2::new(0.0, 7.0)], Stroke::new(2.0, ACCENT));
                    }
                    if r.clicked() {
                        self.tab = t;
                    }
                }
            });
            ui.add_space(10.0);
            hairline(ui);
            ui.add_space(10.0);

            if let Some(m) = self.msg.clone() {
                ui.horizontal(|ui| {
                    ui.colored_label(RED, m);
                    if ui.add(egui::Button::new("×").frame(false)).on_hover_text("Скрыть").clicked() {
                        self.msg = None;
                    }
                });
                ui.add_space(8.0);
            }

            if self.s.is_none() && self.tab != Tab::Updates {
                ui.add_space(120.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Микрофон не найден").size(20.0).color(TEXT));
                    ui.add_space(6.0);
                    ui.label(RichText::new("Подключите PD200X по USB. Приложение подхватит его само.").color(DIM));
                });
                return;
            }

            self.scenes_line(ui);
            ui.add_space(6.0);
            egui::ScrollArea::vertical().id_salt(self.tab as u8).auto_shrink(false).show(ui, |ui| {
                ui.add_space(8.0);
                match self.tab {
                    Tab::Basics => self.basics(ui),
                    Tab::Tuning => self.tuning(ui),
                    Tab::Lights => self.lights(ui),
                    Tab::Wizard => self.wizard_ui(ui),
                    Tab::Updates => self.updates_ui(ui),
                }
            });
        });
    }
}

impl App {
    /// Left column: device, vertical level meter with target zone and peak, Mute.
    fn side(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, if self.s.is_some() { GREEN } else { RED });
            ui.label(RichText::new("PD200X").size(15.0).color(TEXT));
        });
        ui.label(RichText::new(&self.status).size(11.5).color(DIM));
        ui.add_space(18.0);

        let lvl = self.dev.level_db();
        let clipping = self.clip_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        let h = (ui.available_height() - 120.0).max(160.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
        resp.on_hover_text("Уровень голоса. Пики речи держите в подсвеченной зоне.");
        let p = ui.painter();
        let bar = Rect::from_x_y_ranges(rect.center().x - 4.0..=rect.center().x + 4.0, rect.y_range());
        let y = |db: f32| bar.bottom() - bar.height() * ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        p.rect_filled(bar, 4.0, RAISED);
        p.rect_filled(Rect::from_x_y_ranges(bar.left() - 5.0..=bar.right() + 5.0, y(-6.0)..=y(-18.0)), 2.0, ACCENT.gamma_multiply(0.14));
        if lvl > -60.0 {
            let c = if lvl >= -6.0 { RED } else { ACCENT };
            p.rect_filled(Rect::from_x_y_ranges(bar.x_range(), y(lvl)..=bar.bottom()), 4.0, c);
        }
        if self.peak > -60.0 {
            let py = y(self.peak);
            p.line_segment([Pos2::new(bar.left() - 3.0, py), Pos2::new(bar.right() + 3.0, py)], Stroke::new(2.0, TEXT));
        }
        for db in [0.0, -12.0, -24.0, -36.0, -48.0] {
            p.text(Pos2::new(bar.right() + 12.0, y(db)), Align2::LEFT_CENTER, format!("{db:.0}"), FontId::proportional(10.0), DIM);
        }

        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(if lvl <= -99.0 { "— dB".to_string() } else { format!("{lvl:.0} dB") }).size(17.0).color(TEXT));
            let (word, c) = if lvl <= -99.0 {
                ("нет сигнала", DIM)
            } else if clipping {
                ("перегруз", RED)
            } else if self.peak >= -18.0 {
                ("хороший уровень", GREEN)
            } else {
                ("тихо", DIM)
            };
            ui.label(RichText::new(word).size(12.0).color(c));
        });
        ui.add_space(12.0);

        let Some(s) = self.s.as_mut() else { return };
        let (txt, fill) = if s.mute { ("Микрофон выключен", RED) } else { ("Mute", RAISED) };
        if ui.add_sized([ui.available_width(), 34.0], egui::Button::new(RichText::new(txt).color(TEXT)).fill(fill)).on_hover_text(self.hotkeys.as_ref().and_then(|h| h.text(0)).unwrap_or("").to_string()).clicked() {
            self.toggle_mute();
        }
    }

    fn toggle_mute(&mut self) {
        let Some(s) = self.s.as_mut() else { return };
        s.mute = !s.mute;
        let m = s.mute;
        self.dev.send(move |d| d.set_mute(m));
    }

    /// One line of scenes: click to switch, right-click to save, rename or delete.
    fn scenes_line(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.s.clone() else { return };
        let soft = self.cfg.soft_monitor;
        let n = self.cfg.scenes.len();
        let mut apply = None;
        let mut overwrite = None;
        let mut delete = None;
        let mut add = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.label(RichText::new("Сцена").color(DIM)).on_hover_text("Сцена хранит всё сразу: звук, gain, шумодав, компрессор, лимитер, подсветку и «Слышать себя». Правый клик по сцене: сохранить, переименовать, удалить.");
            for (i, sc) in self.cfg.scenes.iter().enumerate() {
                let active = self.cfg.active_scene == Some(i);
                let same = active && sc.matches(&s, soft);
                let label = if active && !same { format!("{} •", sc.name) } else { sc.name.clone() };
                let c = if active { ACCENT } else { DIM };
                let r = ui.add(egui::Label::new(RichText::new(label).color(c)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                let r = if active && !same { r.on_hover_text("Настройки изменены после выбора сцены") } else { r };
                if r.clicked() {
                    apply = Some(i);
                }
                r.context_menu(|ui| {
                    if ui.button("Сохранить текущие настройки сюда").clicked() {
                        overwrite = Some(i);
                        ui.close();
                    }
                    if ui.button("Переименовать").clicked() {
                        self.renaming = Some((i, sc.name.clone()));
                        ui.close();
                    }
                    if ui.button("Удалить").clicked() {
                        delete = Some(i);
                        ui.close();
                    }
                });
            }
            add = ui.add(egui::Label::new(RichText::new("+ сцена").color(DIM)).sense(Sense::click())).on_hover_text("Новая сцена из текущих настроек").clicked();
            if let Some(i) = self.cfg.active_scene.filter(|&i| i < n && !self.cfg.scenes[i].matches(&s, soft)) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Вернуть").clicked() {
                        apply = Some(i);
                    }
                    if ui.small_button("Сохранить в сцену").clicked() {
                        overwrite = Some(i);
                    }
                });
            }
        });

        if let Some((i, mut name)) = self.renaming.take() {
            let mut done = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Название сцены").color(DIM));
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(220.0));
                r.request_focus();
                done = ui.button("Готово").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            if done && !name.trim().is_empty() {
                if let Some(sc) = self.cfg.scenes.get_mut(i) {
                    sc.name = name.trim().to_string();
                }
                self.save_cfg();
            } else if !done {
                self.renaming = Some((i, name));
            }
        }

        if let Some(i) = overwrite {
            let name = self.cfg.scenes[i].name.clone();
            self.cfg.scenes[i] = Scene::capture(&name, &s, soft);
            self.cfg.active_scene = Some(i);
            self.save_cfg();
        }
        if add {
            let name = format!("Сцена {}", n + 1);
            self.cfg.scenes.push(Scene::capture(&name, &s, soft));
            self.cfg.active_scene = Some(n);
            self.renaming = Some((n, name));
            self.save_cfg();
        }
        if let Some(i) = delete {
            self.cfg.scenes.remove(i);
            self.cfg.active_scene = match self.cfg.active_scene {
                Some(a) if a == i => None,
                Some(a) if a > i => Some(a - 1),
                a => a,
            };
            self.save_cfg();
        }
        if let Some(i) = apply {
            self.apply_scene(i);
        }
    }

    fn apply_scene(&mut self, i: usize) {
        let Some(sc) = self.cfg.scenes.get(i).cloned() else { return };
        if let Some(s) = self.s.as_mut() {
            sc.put_into(s);
        }
        let hw = sc.clone();
        self.dev.send(move |d| {
            BANDS.iter().zip(hw.eq).try_for_each(|(b, p)| d.set_eq_band(*b, &p.params()))?;
            d.set_mic_gain(hw.gain)?;
            d.set_noise_cancellation(hw.nc)?;
            d.set_nc_strength(hw.nc_strength)?;
            device::dynamics(d, false, hw.comp_on, hw.comp_db)?;
            device::dynamics(d, true, hw.lim_on, hw.lim_db)?;
            d.set_rgb_enabled(hw.rgb_on)?;
            d.set_rgb_color(rgb_hw(hw.rgb_color))?;
            d.set_rgb_brightness(hw.rgb_bright)
        });
        if sc.soft_monitor != self.cfg.soft_monitor {
            self.cfg.soft_monitor = sc.soft_monitor;
            self.restart_monitor();
        }
        self.cfg.active_scene = Some(i);
        self.save_cfg();
    }

    fn save_cfg(&mut self) {
        if let Err(e) = self.cfg.save() {
            self.msg = Some(e);
        }
    }

    fn basics(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.s.as_mut() else { return };
        let dev = &self.dev;

        card(ui, "Микрофон", "Gain — усиление предусилителя. Чем дальше рот от микрофона, тем больше gain нужно. Проще всего подобрать во вкладке «Мастер уровня».", |ui| {
            ui.horizontal(|ui| {
                ui.add_space(160.0);
                let w = (ui.available_width() - 90.0).max(80.0);
                let (r, _) = ui.allocate_exact_size(Vec2::new(w, 16.0), Sense::hover());
                for (i, (txt, lo, hi)) in [("0–10 см", 0u8, 32u8), ("11–30 см", 33, 65), ("31–50 см", 66, 100)].iter().enumerate() {
                    let c = if (*lo..=*hi).contains(&s.gain) { ACCENT } else { DIM };
                    let x = r.left() + r.width() * (i as f32 * 2.0 + 1.0) / 6.0;
                    ui.painter().text(Pos2::new(x, r.center().y), Align2::CENTER_CENTER, *txt, FontId::proportional(12.0), c);
                }
            });
            if slider_row(ui, "Gain", &mut s.gain, 0..=100, "").changed() {
                let g = s.gain;
                dev.send(move |d| d.set_mic_gain(g));
            }
        });

        card(ui, "Наушники в разъёме микрофона", "Эти настройки работают только для наушников, подключённых в разъём 3.5 мм на самом PD200X. Мониторинг выводит туда ваш голос прямо из микрофона, без задержки.\n\nНаушники подключены к компьютеру (USB, Bluetooth, разъём на материнской плате)? Тогда включите прослушивание в Windows: Параметры звука → Другие параметры звука → Запись → PD200X → Свойства → Прослушать → «Прослушивать с данного устройства» и выберите свои наушники. Задержка будет небольшой, но заметной.", |ui| {
            ui.label(RichText::new("Только для наушников в разъёме 3.5 мм на микрофоне. Наушники в компьютере — наведите на «?».").size(12.5).color(DIM));
            if slider_row(ui, "Громкость", &mut s.headphone, 0..=100, "").changed() {
                let v = s.headphone;
                dev.send(move |d| d.set_headphone_volume(v));
            }
            ui.horizontal(|ui| {
                row_label(ui, "Слышать себя");
                if toggle(ui, &mut s.monitor).changed() {
                    let m = s.monitor;
                    dev.send(move |d| d.set_mic_monitor(m));
                }
            });
        });

        card(ui, "Шумоподавление", "Встроенное в микрофон подавление шума (вентилятор, клавиатура, улица). 0 — выключено. Сильное подавление может делать голос «подводным»: обычно хватает 10–20.", |ui| {
            let mut v = if s.nc { s.nc_strength } else { 0 };
            if slider_row(ui, "Сила", &mut v, 0..=40, "").changed() {
                s.nc = v > 0;
                s.nc_strength = v;
                dev.send(move |d| {
                    d.set_noise_cancellation(v > 0)?;
                    d.set_nc_strength(v)
                });
            }
        });

        self.soft_monitor_card(ui);

        let rec = &mut self.rec;
        let msg = &mut self.msg;
        card(ui, "Тестовая запись", "Запишите фразу, послушайте, поменяйте настройки и сравните. Запись идёт с PD200X так, как её услышат в OBS и Discord (с учётом громкости микрофона в Windows).", |ui| {
            ui.horizontal(|ui| {
                let busy = rec.recording();
                let label = if busy { "Стоп" } else { "Записать" };
                let fill = if busy { RED } else { RAISED };
                if ui.add(egui::Button::new(RichText::new(label).color(TEXT)).fill(fill).min_size(Vec2::new(110.0, 34.0))).clicked() {
                    if busy {
                        rec.stop();
                    } else if let Err(e) = rec.start() {
                        *msg = Some(e);
                    }
                }
                let has = rec.len() > 0 && !busy;
                let play_label = if rec.playing() { "Стоп" } else { "Слушать" };
                if ui.add_enabled(has, egui::Button::new(play_label).min_size(Vec2::new(100.0, 34.0))).clicked() {
                    if rec.playing() {
                        rec.stop();
                    } else if let Err(e) = rec.play() {
                        *msg = Some(e);
                    }
                }
                if ui.add_enabled(has, egui::Button::new("Сохранить WAV").min_size(Vec2::new(130.0, 34.0))).clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("WAV", &["wav"]).set_file_name("test.wav").save_file() {
                        if let Err(e) = rec.export(&p) {
                            *msg = Some(e);
                        }
                    }
                }
                let t = if rec.playing() { rec.play_seconds() } else { rec.seconds() };
                ui.label(RichText::new(format!("{:02}:{:02}", t as u32 / 60, t as u32 % 60)).size(16.0).monospace());
            });
        });
    }

    fn tuning(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.s.as_mut() else { return };
        let dev = &self.dev;

        let mut apply: Option<[Band; 7]> = None;
        let mut delete: Option<usize> = None;
        let current = self.builtins.iter().chain(self.cfg.presets.iter()).find(|p| eq::same(&p.bands, &s.eq));
        let (cur_name, cur_about) = match current {
            Some(p) => (p.name.clone(), eq::about(&p.name).unwrap_or("Ваш сохранённый пресет.")),
            None => ("Свои настройки".to_string(), "Эквалайзер настроен вручную. Сохраните, если нравится, чтобы не потерять."),
        };
        card(ui, "Эквалайзер", "Наведите на пресет, чтобы прочитать, для чего он. Клик — применить, звук меняется сразу. Правый клик по своему пресету — удалить.", |ui| {
            egui::Frame::new().fill(RAISED).corner_radius(R_MD).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("Сейчас: {cur_name}")).size(16.0).color(ACCENT_SOFT));
                ui.label(RichText::new(cur_about).color(DIM));
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let all = self.builtins.iter().chain(self.cfg.presets.iter()).enumerate();
                for (i, p) in all {
                    let group = PRESET_GROUPS.iter().find(|g| g.0 == i).map(|g| g.1).or((i == self.builtins.len()).then_some("Мои пресеты"));
                    if let Some(title) = group {
                        ui.end_row();
                        ui.add_space(4.0);
                        ui.label(RichText::new(title).size(14.0).strong().color(ACCENT_SOFT));
                        ui.end_row();
                    }
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(128.0, 98.0), Sense::click());
                    let resp = resp.on_hover_text(eq::about(&p.name).unwrap_or("Ваш пресет. Правый клик — удалить."));
                    let thumb = Rect::from_min_size(rect.min, Vec2::new(128.0, 72.0));
                    let active = eq::same(&p.bands, &s.eq);
                    let painter = ui.painter();
                    painter.rect_filled(thumb, R_MD as f32, WELL);
                    paint_curve(painter, thumb.shrink(6.0), &p.bands, TILE_COLORS[i % 8], 15.0);
                    let border = if active { Stroke::new(2.0, ACCENT) } else if resp.hovered() { Stroke::new(1.0, ACCENT.gamma_multiply(0.5)) } else { Stroke::new(1.0, LINE) };
                    painter.rect_stroke(thumb, R_MD as f32, border, egui::StrokeKind::Inside);
                    painter.text(Pos2::new(rect.center().x, rect.bottom() - 12.0), Align2::CENTER_CENTER, &p.name, FontId::proportional(13.0), if active { TEXT } else { DIM });
                    if resp.clicked() {
                        apply = Some(p.bands);
                    }
                    if i >= self.builtins.len() {
                        resp.context_menu(|ui| {
                            if ui.button("Удалить").clicked() {
                                delete = Some(i - self.builtins.len());
                                ui.close();
                            }
                        });
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text("Название пресета").desired_width(200.0));
                if ui.add_enabled(!self.new_name.trim().is_empty(), egui::Button::new("Сохранить текущий")).clicked() {
                    let name = self.new_name.trim().to_string();
                    self.cfg.presets.retain(|p| p.name != name);
                    self.cfg.presets.push(Preset { name, bands: s.eq });
                    self.new_name.clear();
                    if let Err(e) = self.cfg.save() {
                        self.msg = Some(e);
                    }
                }
                if ui.button("Импорт").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Пресет", &["json"]).pick_file() {
                        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Preset>(&t).map_err(|e| e.to_string())) {
                            Ok(p) => {
                                apply = Some(p.bands);
                                self.cfg.presets.retain(|x| x.name != p.name);
                                self.cfg.presets.push(p);
                                if let Err(e) = self.cfg.save() {
                                    self.msg = Some(e);
                                }
                            }
                            Err(e) => self.msg = Some(format!("Не удалось прочитать пресет: {e}")),
                        }
                    }
                }
                if ui.button("Экспорт").clicked() {
                    let name = if self.new_name.trim().is_empty() { "Мой пресет".to_string() } else { self.new_name.trim().to_string() };
                    if let Some(path) = rfd::FileDialog::new().add_filter("Пресет", &["json"]).set_file_name(format!("{name}.json")).save_file() {
                        let json = serde_json::to_string_pretty(&Preset { name, bands: s.eq }).unwrap();
                        if let Err(e) = std::fs::write(path, json) {
                            self.msg = Some(e.to_string());
                        }
                    }
                }
            });
        });
        if let Some(i) = delete {
            self.cfg.presets.remove(i);
            if let Err(e) = self.cfg.save() {
                self.msg = Some(e);
            }
        }
        if let Some(bands) = apply {
            s.eq = bands;
            dev.send(move |d| BANDS.iter().zip(bands).try_for_each(|(b, p)| d.set_eq_band(*b, &p.params())));
        }

        let band = &mut self.band;
        card(ui, "Ручная настройка EQ", "5 полос с регулируемой формой и частотой, срез низов (HPF) и срез верхов (LPF). Изменения сразу применяются в микрофоне. Серые столбики — живой спектр вашего голоса.", |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 170.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, R_SM as f32, WELL);
            let plot = rect.shrink2(Vec2::new(10.0, 14.0));
            // Live voice spectrum under the curve, so you see what the EQ acts on.
            if let Some(sp) = &self.spectrum {
                let bins = sp.bins.lock().unwrap().clone();
                let bw = (plot.width() / audio::SPEC_BINS as f32 * 0.55).max(3.0);
                for (i, db) in bins.iter().enumerate() {
                    let t = ((db + 100.0) / 85.0).clamp(0.0, 1.0);
                    if t > 0.02 {
                        let x = x_of_freq(plot, audio::spec_freq(i));
                        painter.rect_filled(Rect::from_x_y_ranges(x - bw / 2.0..=x + bw / 2.0, plot.bottom() - plot.height() * t..=plot.bottom()), 2.0, Color32::from_gray(70).gamma_multiply(0.6));
                    }
                }
            }
            for f in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
                let x = x_of_freq(plot, f);
                painter.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.0, LINE.gamma_multiply(0.6)));
                let label = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
                painter.text(Pos2::new(x + 3.0, plot.bottom() + 2.0), Align2::LEFT_CENTER, label, FontId::proportional(10.0), DIM);
            }
            for db in [-12.0f32, -6.0, 6.0, 12.0] {
                let y = plot.center().y - db / 15.0 * plot.height() * 0.5;
                painter.text(Pos2::new(plot.left(), y), Align2::LEFT_CENTER, format!("{db:+}"), FontId::proportional(10.0), DIM);
            }
            paint_curve(painter, plot, &s.eq, ACCENT, 15.0);
            for (i, b) in s.eq.iter().enumerate().filter(|(_, b)| b.on) {
                let x = x_of_freq(plot, b.freq as f32);
                let y = plot.center().y - (eq::response_db(&s.eq, b.freq as f32) / 15.0).clamp(-1.0, 1.0) * plot.height() * 0.5;
                let c = if i == *band { Color32::WHITE } else { ACCENT };
                painter.circle(Pos2::new(x, y), 7.0, WELL, Stroke::new(2.0, c));
                painter.text(Pos2::new(x, y), Align2::CENTER_CENTER, ["1", "2", "3", "4", "5", "H", "L"][i], FontId::proportional(9.0), c);
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (i, name) in ["1", "2", "3", "4", "5", "HPF", "LPF"].iter().enumerate() {
                    let on = s.eq[i].on;
                    let txt = RichText::new(*name).color(if on { TEXT } else { DIM });
                    if ui.add(egui::Button::selectable(*band == i, txt).min_size(Vec2::new(46.0, 28.0))).clicked() {
                        *band = i;
                    }
                }
            });
            ui.add_space(6.0);
            let i = *band;
            let b = &mut s.eq[i];
            let before = *b;
            ui.horizontal(|ui| {
                row_label(ui, "Включена");
                toggle(ui, &mut b.on);
                if i < 5 {
                    ui.add_space(20.0);
                    ui.label("Форма");
                    egui::ComboBox::from_id_salt("kind").selected_text(eq::KINDS[b.kind.min(4) as usize]).show_ui(ui, |ui| {
                        for k in [0u16, 3, 4] {
                            ui.selectable_value(&mut b.kind, k, eq::KINDS[k as usize]);
                        }
                    });
                }
            });
            let max_f = if i == 6 { 22000 } else { 20000 };
            slider_row(ui, "Частота", &mut b.freq, 20..=max_f, " Гц");
            if i < 5 {
                ui.add_enabled_ui(b.kind != 1 && b.kind != 2, |ui| {
                    slider_row(ui, "Усиление", &mut b.gain, -15.0..=15.0, " dB");
                });
                slider_row(ui, "Добротность Q", &mut b.q, 0.1..=10.0, "");
            }
            if *b != before {
                b.gain = (b.gain * 10.0).round() / 10.0;
                b.q = (b.q * 100.0).round() / 100.0;
                let (eb, params) = (BANDS[i], b.params());
                dev.send(move |d| d.set_eq_band(eb, &params));
            }
        });

        card(ui, "Динамика", "Компрессор выравнивает громкость: тихое громче, громкое тише. Чем ниже порог, тем сильнее он работает. Лимитер не даёт сигналу превысить порог и защищает от перегруза при смехе и крике. Для голоса обычно: компрессор −20…−12 dB, лимитер −3…−1 dB.", |ui| {
            for limiter in [false, true] {
                let (on, val, name, range) = if limiter { (&mut s.lim_on, &mut s.lim_db, "Лимитер", -40.0..=0.0) } else { (&mut s.comp_on, &mut s.comp_db, "Компрессор", -80.0..=0.0) };
                let mut changed = false;
                ui.horizontal(|ui| {
                    row_label(ui, name);
                    changed |= toggle(ui, on).changed();
                    ui.spacing_mut().slider_width = (ui.available_width() - 100.0).max(80.0);
                    changed |= ui.add_enabled(*on, egui::Slider::new(val, range).suffix(" dB").fixed_decimals(1)).changed();
                });
                if changed {
                    let (o, v) = (*on, *val);
                    dev.send(move |d| device::dynamics(d, limiter, o, v));
                }
            }
        });
    }

    fn lights(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.s.as_mut() else { return };
        let dev = &self.dev;
        let cfg = &mut self.cfg;
        let msg = &mut self.msg;
        card(ui, "Подсветка кольца", "«Реагировать на mute»: кольцо меняет цвет, когда микрофон выключен.", |ui| {
            ui.horizontal(|ui| {
                row_label(ui, "Включена");
                if toggle(ui, &mut s.rgb_on).changed() {
                    let v = s.rgb_on;
                    dev.send(move |d| d.set_rgb_enabled(v));
                }
            });
            ui.horizontal(|ui| {
                row_label(ui, "Реагировать на mute");
                if toggle(ui, &mut cfg.linkage).changed() {
                    let v = cfg.linkage;
                    dev.send(move |d| d.set_lighting_linkage(v));
                    if let Err(e) = cfg.save() {
                        *msg = Some(e);
                    }
                }
            });
            ui.add_space(8.0);
            ui.add_enabled_ui(s.rgb_on, |ui| {
                ui.horizontal(|ui| {
                    row_label(ui, "Цвет");
                    for i in 0..9u16 {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                        let p = ui.painter();
                        if i < 8 {
                            p.circle_filled(r.center(), 12.0, RGB_NAMES[i as usize].1);
                        } else {
                            for k in 0..8 {
                                let a0 = k as f32 / 8.0 * std::f32::consts::TAU;
                                let a1 = (k + 1) as f32 / 8.0 * std::f32::consts::TAU;
                                let pt = |a: f32| r.center() + Vec2::angled(a) * 12.0;
                                p.add(egui::Shape::convex_polygon(vec![r.center(), pt(a0), pt(a1)], TILE_COLORS[k], Stroke::NONE));
                            }
                        }
                        if s.rgb_color == i {
                            p.circle_stroke(r.center(), 14.5, Stroke::new(2.0, Color32::WHITE));
                        }
                        let tip = if i < 8 { RGB_NAMES[i as usize].0 } else { "Радуга" };
                        if resp.on_hover_text(tip).clicked() {
                            s.rgb_color = i;
                            let c = rgb_hw(i);
                            dev.send(move |d| d.set_rgb_color(c));
                        }
                    }
                });
                if slider_row(ui, "Яркость", &mut s.rgb_bright, 0..=100, "").changed() {
                    let v = s.rgb_bright;
                    dev.send(move |d| d.set_rgb_brightness(v));
                }
            });
        });
    }

    fn updates_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let has_tray = self.tray.is_some();
        let mut autostart = self.autostart;
        let mut keep = !self.cfg.quit_on_close;
        card(ui, "Запуск", "Программа может жить у часов: значок в трее открывает окно, там же Mute и выход. При автозапуске окно не появляется, программа сразу уходит в трей.", |ui| {
            ui.horizontal(|ui| {
                row_label(ui, "Запуск с Windows");
                if toggle(ui, &mut autostart).changed() {
                    match tray::set_autostart(autostart) {
                        Ok(()) => self.autostart = autostart,
                        Err(e) => self.msg = Some(e),
                    }
                }
            });
            ui.add_enabled_ui(has_tray, |ui| {
                ui.horizontal(|ui| {
                    row_label(ui, "Крестик прячет в трей");
                    if toggle(ui, &mut keep).changed() {
                        self.cfg.quit_on_close = !keep;
                        self.save_cfg();
                    }
                });
            });
        });
        self.hotkeys_card(ui);
        self.backup_card(ui);
        let fw = match &self.s {
            None => "микрофон не подключён".to_string(),
            Some(s) => s.fw.map_or("не удалось прочитать".to_string(), device::fw_text),
        };
        card(ui, "Прошивка микрофона", "Версия берётся из USB-дескриптора (только чтение). Публичного списка версий у Maono нет, поэтому сравнить с «последней» нельзя.", |ui| {
            ui.label(RichText::new(format!("Текущая версия: {fw}")).size(17.0).color(Color32::WHITE));
            ui.add_space(6.0);
            ui.label("Прошивка обновляется только через Maono Link (отдельного файла прошивки нет). Программа не прошивает микрофон — это риск «окирпичить» его.");
            ui.label("1. Установите Maono Link и подключите PD200X по USB-C.\n2. Меню в правом верхнем углу → «Firmware Upgrade».\n3. Если есть новая версия — нажмите «Firmware Upgrade» и не отключайте USB.\n4. После обновления переподключите микрофон.");
            if ui.button("Открыть страницу загрузок Maono").clicked() {
                ctx.open_url(egui::OpenUrl::new_tab("https://maono.com/pages/maono-link-software-download"));
            }
        });
        ui.add_space(12.0);
        self.drivers_card(ui);
        ui.add_space(12.0);
        card(ui, "PD200X Tuner", "Проверка идёт только по кнопке, через GitHub.", |ui| {
            ui.label(format!("Установлена версия: {}", env!("CARGO_PKG_VERSION")));
            let busy = matches!(self.check, updates::Check::Running(_));
            if ui.add_enabled(!busy, egui::Button::new(if busy { "Проверяю…" } else { "Проверить обновление PD200X Tuner" })).clicked() {
                self.check = updates::start(ctx.clone());
            }
            if let updates::Check::Done(r) = &self.check {
                match r {
                    Ok(tag) if device::is_newer(tag, env!("CARGO_PKG_VERSION")) => {
                        ui.colored_label(GREEN, format!("Доступна новая версия: {tag}"));
                        if ui.button("Открыть страницу загрузки").clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(updates::RELEASES_URL));
                        }
                    }
                    Ok(_) => {
                        ui.label("У вас последняя версия.");
                    }
                    Err(e) => {
                        ui.colored_label(RED, format!("Не удалось проверить: {e}"));
                    }
                }
            }
        });
    }

    fn hotkeys_card(&mut self, ui: &mut egui::Ui) {
        let Some(h) = self.hotkeys.as_ref() else { return };
        let mut on = !self.cfg.hotkeys_off;
        let mut changed = false;
        let mut pick = self.picking_key;
        let mut result: Option<(usize, Option<String>)> = None;
        let scenes: Vec<String> = self.cfg.scenes.iter().take(hotkeys::SLOTS - 1).map(|s| s.name.clone()).collect();
        card(ui, "Горячие клавиши", "Работают везде, даже когда программа свёрнута в трей. Нажмите «Изменить», затем нужное сочетание. Delete убирает сочетание, Esc отменяет.", |ui| {
            ui.horizontal(|ui| {
                row_label(ui, "Включены");
                changed = toggle(ui, &mut on).changed();
            });
            let rows = std::iter::once("Mute".to_string()).chain(scenes.iter().map(|n| format!("Сцена «{n}»")));
            for (slot, what) in rows.enumerate() {
                ui.horizontal(|ui| {
                    row_label(ui, &what);
                    if pick == Some(slot) {
                        ui.label(RichText::new("Нажмите сочетание…").color(ACCENT));
                        ui.input(|i| {
                            for e in &i.events {
                                if let egui::Event::Key { key, pressed: true, modifiers, .. } = e {
                                    match key {
                                        egui::Key::Escape => pick = None,
                                        egui::Key::Delete | egui::Key::Backspace => {
                                            result = Some((slot, None));
                                            pick = None;
                                        }
                                        _ => {
                                            if let Some(t) = hotkeys::describe(*key, *modifiers) {
                                                result = Some((slot, Some(t)));
                                                pick = None;
                                            }
                                        }
                                    }
                                }
                            }
                        });
                    } else {
                        let taken = on && h.taken.contains(&slot);
                        let text = h.text(slot).unwrap_or("не задано");
                        ui.add_sized([150.0, 20.0], egui::Label::new(RichText::new(text).color(if taken { RED } else { TEXT })));
                        if ui.small_button("Изменить").clicked() {
                            pick = Some(slot);
                        }
                        if taken {
                            ui.colored_label(RED, "занято другой программой");
                        }
                    }
                });
            }
        });
        self.picking_key = pick;
        let Some(h) = self.hotkeys.as_mut() else { return };
        if let Some((slot, text)) = result {
            match h.set(slot, text.as_deref()) {
                Ok(()) => {
                    self.cfg.hotkey_keys = h.texts();
                    self.save_cfg();
                }
                Err(e) => self.msg = Some(e),
            }
        }
        if changed {
            if let Some(h) = self.hotkeys.as_mut() {
                h.set_enabled(on);
            }
            self.cfg.hotkeys_off = !on;
            self.save_cfg();
        }
    }

    /// All scenes and presets to one file and back, e.g. to move to another PC.
    fn backup_card(&mut self, ui: &mut egui::Ui) {
        let mut export = false;
        let mut import = false;
        card(ui, "Резервная копия", "В файл попадают все сцены и ваши пресеты EQ. При загрузке они заменяют текущие.", |ui| {
            ui.horizontal(|ui| {
                export = ui.button("Сохранить в файл").clicked();
                import = ui.button("Загрузить из файла").clicked();
            });
        });
        if export {
            if let Some(path) = rfd::FileDialog::new().add_filter("Настройки PD200X Tuner", &["json"]).set_file_name("PD200X Tuner.json").save_file() {
                if let Err(e) = std::fs::write(path, serde_json::to_string_pretty(&self.cfg).unwrap()) {
                    self.msg = Some(format!("Не удалось сохранить: {e}"));
                }
            }
        }
        if import {
            let Some(path) = rfd::FileDialog::new().add_filter("Настройки PD200X Tuner", &["json"]).pick_file() else { return };
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Config>(&t).map_err(|e| e.to_string())) {
                Err(e) => self.msg = Some(format!("Это не файл настроек PD200X Tuner: {e}")),
                Ok(c) => {
                    let sure = rfd::MessageDialog::new()
                        .set_title("Загрузить настройки")
                        .set_description(format!("Заменить текущие сцены ({}) и пресеты ({}) на сцены ({}) и пресеты ({}) из файла?", self.cfg.scenes.len(), self.cfg.presets.len(), c.scenes.len(), c.presets.len()))
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show();
                    if sure == rfd::MessageDialogResult::Yes {
                        // Only scenes and presets: audio devices and startup options belong to this PC.
                        self.cfg.scenes = c.scenes;
                        self.cfg.presets = c.presets;
                        self.cfg.active_scene = None;
                        self.save_cfg();
                    }
                }
            }
        }
    }

    fn drivers_card(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if matches!(self.drv, drivers::Job::Idle) {
            self.drv = drivers::check(ctx.clone());
        }
        let mut recheck = false;
        let mut start_reinstall = None;
        card(ui, "Драйверы", "PD200X работает на стандартных драйверах Windows: звук через USB Audio, настройки через HID. Отдельный драйвер Maono не нужен. Если микрофон пропал или нет звука, помогает переустановка: Windows удалит устройство и сразу найдёт его заново.", |ui| {
            let line = |ui: &mut egui::Ui, ok: bool, text: &str| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.5, if ok { GREEN } else { RED });
                    ui.label(text);
                });
            };
            match &self.drv {
                drivers::Job::Running(_) | drivers::Job::Idle => {
                    ui.label(RichText::new("Проверяю…").color(DIM));
                }
                drivers::Job::Done(Err(e)) => {
                    ui.colored_label(RED, format!("Не удалось проверить: {e}"));
                }
                drivers::Job::Done(Ok(r)) => {
                    if r.devices.is_empty() {
                        line(ui, false, "Windows не видит PD200X. Проверьте кабель и другой USB-порт.");
                    } else {
                        line(ui, r.has("MEDIA"), if r.has("MEDIA") { "Звук: работает" } else { "Звук: ошибка драйвера" });
                        line(ui, r.has("HIDClass"), if r.has("HIDClass") { "Управление настройками: работает" } else { "Управление настройками: ошибка драйвера" });
                        if let Some(d) = r.devices.iter().find(|d| d.class.eq_ignore_ascii_case("MEDIA")) {
                            ui.label(RichText::new(format!("Драйвер звука: {} {}", d.provider, d.version)).color(DIM));
                        }
                    }
                    ui.horizontal(|ui| {
                        line(ui, r.default_input, if r.default_input { "PD200X — микрофон по умолчанию в Windows" } else { "PD200X не выбран микрофоном по умолчанию" });
                        if !r.default_input && ui.small_button("Открыть настройки звука").clicked() {
                            drivers::open_sound_settings();
                        }
                    });
                    if r.maono_ai {
                        ui.label(RichText::new("Установлен «Maono AI Microphone» от Maono Link. Он работает только вместе с Maono Link, этой программе не нужен.").color(DIM));
                    }
                }
            }
            ui.add_space(6.0);
            let busy = self.reinstall.running();
            if self.confirm_reinstall {
                ui.label("Микрофон пропадёт на несколько секунд, Windows спросит права администратора.");
                ui.horizontal(|ui| {
                    if primary_button(ui, "Переустановить").clicked() {
                        self.confirm_reinstall = false;
                        start_reinstall = Some(());
                    }
                    if ui.button("Отмена").clicked() {
                        self.confirm_reinstall = false;
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.drv.running() && !busy, egui::Button::new("Проверить снова")).clicked() {
                        recheck = true;
                    }
                    let can = matches!(&self.drv, drivers::Job::Done(Ok(r)) if r.root_id().is_some());
                    if ui.add_enabled(can && !busy, egui::Button::new(if busy { "Переустанавливаю…" } else { "Переустановить драйвер" })).on_disabled_hover_text("Сначала Windows должна увидеть микрофон").clicked() {
                        self.confirm_reinstall = true;
                    }
                });
            }
            match &self.reinstall {
                drivers::Job::Done(Ok(())) => {
                    ui.colored_label(GREEN, "Готово: драйвер переустановлен.");
                }
                drivers::Job::Done(Err(e)) => {
                    ui.colored_label(RED, format!("Не получилось: {e}"));
                }
                _ => {}
            }
        });
        if recheck {
            self.drv = drivers::check(ctx.clone());
        }
        if start_reinstall.is_some() {
            if let drivers::Job::Done(Ok(r)) = &self.drv {
                if let Some(id) = r.root_id() {
                    self.reinstall = drivers::reinstall(ctx, id.to_string());
                }
            }
        }
    }

    fn wizard_ui(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.s.as_mut() else { return };
        let dev = &self.dev;
        card(ui, "Мастер уровня", "", |ui| {
            ui.label("Подберёт gain так, чтобы обычная речь шла с пиками около −9 dB: громко, но с запасом до перегруза. Заодно измерит шум комнаты и подскажет силу шумоподавления.");
            ui.add_space(6.0);
            ui.label(RichText::new("Сядьте как обычно сидите на стриме. Динамическому микрофону лучше всего 5–15 см до рта.").color(DIM));
            ui.add_space(12.0);

            if s.mute {
                ui.colored_label(RED, "Микрофон выключен (mute). Включите его слева.");
                return;
            }
            // Some(x): replace the wizard with x after the borrow of it ends.
            let mut next: Option<Option<Wizard>> = None;
            let fresh = || Wizard { phase: Phase::Silence, since: Instant::now(), values: vec![] };
            match &self.wizard {
                None => {
                    if primary_button(ui, "Начать").clicked() {
                        next = Some(Some(fresh()));
                    }
                }
                Some(w) => {
                    let t = w.since.elapsed().as_secs_f32();
                    match w.phase {
                        Phase::Silence => {
                            ui.label(RichText::new("1/2  Помолчите…").size(18.0).color(TEXT));
                            ui.add(egui::ProgressBar::new(t / SILENCE_SECS).fill(ACCENT).corner_radius(R_PILL));
                        }
                        Phase::Speech { .. } => {
                            ui.label(RichText::new("2/2  Говорите обычным голосом, как на стриме").size(18.0).color(TEXT));
                            ui.label(RichText::new("Например: «Всем привет, сегодня проверяем звук. Раз, два, три, четыре, пять».").color(DIM));
                            ui.add(egui::ProgressBar::new(t / SPEECH_SECS).fill(ACCENT).corner_radius(R_PILL));
                        }
                        Phase::Done { noise, peak, gain } => {
                            let (new_gain, nc) = propose(gain, noise, peak);
                            ui.label(format!("Шум комнаты: {noise:.0} dB    Пики голоса: {peak:.0} dB    Gain был: {gain}"));
                            ui.add_space(6.0);
                            if peak < -50.0 {
                                ui.colored_label(YELLOW, "Голос почти не слышен. Проверьте, что говорите в торец микрофона, а не сбоку, и попробуйте ещё раз.");
                            } else {
                                if peak > -1.0 {
                                    ui.colored_label(RED, "Был перегруз: gain слишком высокий.");
                                }
                                ui.label(RichText::new(format!("Рекомендую gain {new_gain}")).size(17.0).color(TEXT));
                                if new_gain == 100 && peak + (100.0 - gain as f32) * DB_PER_STEP < TARGET_PEAK - 3.0 {
                                    ui.colored_label(YELLOW, "Даже на максимуме будет тихо: придвиньтесь ближе к микрофону.");
                                }
                                match nc {
                                    Some(v) => ui.label(format!("Шум заметный: рекомендую шумоподавление {v}")),
                                    None => ui.label("Комната тихая: шумоподавление можно не включать или оставить слабым."),
                                };
                                ui.add_space(8.0);
                                if primary_button(ui, "Применить").clicked() {
                                    s.gain = new_gain;
                                    dev.send(move |d| d.set_mic_gain(new_gain));
                                    if let Some(v) = nc {
                                        s.nc = true;
                                        s.nc_strength = v;
                                        dev.send(move |d| {
                                            d.set_noise_cancellation(true)?;
                                            d.set_nc_strength(v)
                                        });
                                    }
                                    next = Some(None);
                                }
                            }
                            if ui.button("Измерить заново").clicked() {
                                next = Some(Some(fresh()));
                            }
                        }
                    }
                    if !matches!(w.phase, Phase::Done { .. }) && ui.button("Отмена").clicked() {
                        next = Some(None);
                    }
                }
            }
            if let Some(n) = next {
                self.wizard = n;
            }
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("PD200X Tuner").with_inner_size([1040.0, 720.0]).with_min_inner_size([860.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("PD200X Tuner", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> Snapshot {
        Snapshot {
            mute: false,
            gain: 60,
            monitor: false,
            headphone: 80,
            nc: false,
            nc_strength: 0,
            comp_on: false,
            comp_db: -20.0,
            lim_on: false,
            lim_db: -5.0,
            rgb_on: true,
            rgb_bright: 50,
            rgb_color: 7,
            eq: eq::builtins()[4].bands,
            fw: None,
        }
    }

    #[test]
    fn scene_matches_after_applying_and_not_after_a_change() {
        let presets = eq::builtins();
        let scenes = default_scenes(&snap(), &presets, false);
        assert_eq!(scenes.len(), 4);
        let mut s = snap();
        assert!(!scenes[0].matches(&s, false));
        scenes[0].put_into(&mut s);
        assert!(scenes[0].matches(&s, false));
        assert!(!scenes[0].matches(&s, true), "hearing yourself is part of the scene");
        s.gain += 1;
        assert!(!scenes[0].matches(&s, false));
        assert_ne!(scenes[0].eq, scenes[1].eq, "Стрим and Discord sound different");
    }

    #[test]
    fn quiet_voice_raises_gain_by_the_missing_db() {
        // −30 dB peaks at gain 50: 21 dB short → +50 steps.
        assert_eq!(propose(50, -90.0, -30.0), (100, None));
        // Raising gain lifts the room noise too, so NC gets suggested.
        assert!(propose(50, -70.0, -30.0).1.is_some());
        assert_eq!(propose(50, -70.0, -21.6).0, 80);
    }

    #[test]
    fn loud_voice_lowers_gain_and_noisy_room_asks_for_nc() {
        let (g, nc) = propose(80, -40.0, -3.0);
        assert!(g < 80);
        assert!(nc.is_some());
    }

    #[test]
    fn percentile_ignores_a_single_spike() {
        let mut v = vec![-20.0; 99];
        v.push(0.0);
        assert_eq!(percentile(&v, 0.98), -20.0);
    }
}
