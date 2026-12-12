#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod device;
mod eq;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};

use device::{Event, Snapshot};
use eq::{BANDS, Band, Preset};

const ACCENT: Color32 = Color32::from_rgb(155, 140, 255);
const ACCENT_SOFT: Color32 = Color32::from_rgb(201, 192, 255);
const BG: Color32 = Color32::from_rgb(17, 16, 24);
const CARD: Color32 = Color32::from_rgb(30, 28, 42);
const RING_BG: Color32 = Color32::from_rgb(43, 37, 64);
/// Preset tiles are grouped: (first index, title). Indexes follow eq::builtins().
const PRESET_GROUPS: [(usize, &str); 6] = [
    (0, "Пресеты Maono"),
    (8, "Речь и стрим"),
    (12, "Под ваш голос"),
    (18, "Творчество"),
    (22, "Исправить проблему"),
    (28, "Особые условия"),
];
const RED: Color32 = Color32::from_rgb(222, 62, 62);
const GREEN: Color32 = Color32::from_rgb(70, 200, 110);
const YELLOW: Color32 = Color32::from_rgb(235, 200, 60);
const DIM: Color32 = Color32::from_gray(140);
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
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> App {
        let ctx = &cc.egui_ctx;
        ctx.set_theme(egui::Theme::Dark);
        ctx.all_styles_mut(|s| {
            let v = &mut s.visuals;
            v.panel_fill = BG;
            v.window_fill = CARD;
            v.extreme_bg_color = Color32::from_rgb(14, 14, 17);
            v.selection.bg_fill = ACCENT;
            v.selection.stroke = Stroke::new(1.0, Color32::BLACK);
            v.slider_trailing_fill = true;
            v.widgets.inactive.bg_fill = Color32::from_rgb(46, 42, 64);
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(46, 42, 64);
            v.widgets.hovered.weak_bg_fill = Color32::from_rgb(62, 56, 88);
            v.widgets.inactive.corner_radius = 8.into();
            v.widgets.hovered.corner_radius = 8.into();
            v.widgets.active.corner_radius = 8.into();
            s.spacing.item_spacing = Vec2::new(10.0, 8.0);
            s.spacing.button_padding = Vec2::new(12.0, 6.0);
            s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.5));
            s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.5));
        });
        App {
            dev: device::spawn(ctx.clone()),
            s: None,
            status: "Ищу микрофон…".into(),
            tab: Tab::Basics,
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
        }
        .with_monitor()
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
                ui.add_sized([150.0, 20.0], egui::Label::new("Слышать себя"));
                if toggle(ui, &mut self.cfg.soft_monitor).changed() {
                    restart = true;
                    save = true;
                }
            });
            ui.horizontal(|ui| {
                ui.add_sized([150.0, 20.0], egui::Label::new("Наушники"));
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

    fn tick(&mut self) {
        while let Ok(ev) = self.dev.events.try_recv() {
            match ev {
                Event::Connected(s) => {
                    self.s = Some(*s);
                    self.status = "PD200X подключён".into();
                }
                Event::Disconnected(e) => {
                    self.s = None;
                    self.status = format!("Микрофон не найден ({e})");
                }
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
    egui::Frame::new().fill(CARD).corner_radius(12).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).strong().size(16.0).color(Color32::WHITE));
            if !help.is_empty() {
                ui.label(RichText::new("(?)").color(DIM)).on_hover_text(help);
            }
        });
        ui.add_space(6.0);
        add(ui);
    });
    ui.add_space(12.0);
}

fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(42.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, 11.0, if *on { ACCENT } else { Color32::from_gray(70) });
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    p.circle_filled(Pos2::new(x, rect.center().y), 8.0, Color32::WHITE);
    resp
}

/// Label on the left, slider filling the row.
fn slider_row<N: egui::emath::Numeric>(ui: &mut egui::Ui, label: &str, v: &mut N, r: std::ops::RangeInclusive<N>, suffix: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_sized([150.0, 20.0], egui::Label::new(label));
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
    p.line_segment([Pos2::new(rect.left(), y0), Pos2::new(rect.right(), y0)], Stroke::new(1.0, Color32::from_gray(60)));
    p.add(egui::Shape::line(pts, Stroke::new(2.0, color)));
}

/// Gauge arc: t runs 0..1 over 270°, starting bottom-left and going clockwise.
fn arc(p: &egui::Painter, c: Pos2, r: f32, t0: f32, t1: f32, stroke: Stroke) {
    let n = ((t1 - t0) * 90.0).ceil().max(2.0) as usize;
    let pts = (0..=n)
        .map(|i| {
            let a = (135.0 + 270.0 * (t0 + (t1 - t0) * i as f32 / n as f32)).to_radians();
            c + r * Vec2::new(a.cos(), a.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, stroke));
}

fn x_of_freq(rect: Rect, f: f32) -> f32 {
    rect.left() + rect.width() * (f / 20.0).max(1.0).log10() / 3.0
}

// ---------- the app ----------

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.tick();
        if self.rec.recording() || self.rec.playing() || self.wizard.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        }

        egui::Panel::left("meter").exact_size(200.0).resizable(false).show(ui, |ui| self.side(ui));

        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (t, name) in [(Tab::Basics, "Основное"), (Tab::Tuning, "Звук"), (Tab::Lights, "Подсветка"), (Tab::Wizard, "Мастер уровня")] {
                    let sel = self.tab == t;
                    let txt = RichText::new(name).size(15.5).color(if sel { ACCENT_SOFT } else { DIM });
                    let fill = if sel { RING_BG } else { Color32::TRANSPARENT };
                    let r = ui.add(egui::Button::new(txt).fill(fill).stroke(Stroke::NONE).corner_radius(18).min_size(Vec2::new(0.0, 34.0)));
                    if r.clicked() {
                        self.tab = t;
                    }
                }
            });
            ui.add_space(12.0);

            if let Some(m) = self.msg.clone() {
                ui.horizontal(|ui| {
                    ui.colored_label(RED, m);
                    if ui.small_button("✕").clicked() {
                        self.msg = None;
                    }
                });
            }

            if self.s.is_none() {
                ui.add_space(80.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Микрофон не найден").size(22.0).color(Color32::WHITE));
                    ui.add_space(6.0);
                    ui.label(RichText::new("Подключите PD200X по USB. Приложение подхватит его само.").color(DIM));
                });
                return;
            }

            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.tab {
                Tab::Basics => self.basics(ui),
                Tab::Tuning => self.tuning(ui),
                Tab::Lights => self.lights(ui),
                Tab::Wizard => self.wizard_ui(ui),
            });
        });
    }
}

impl App {
    fn side(&mut self, ui: &mut egui::Ui) {
        ui.add_space(14.0);
        ui.label(RichText::new("PD200X Tuner").size(19.0).strong().color(ACCENT));
        ui.horizontal(|ui| {
            let c = if self.s.is_some() { GREEN } else { RED };
            let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.5, c);
            ui.label(RichText::new(&self.status).size(12.5).color(DIM));
        });
        ui.add_space(14.0);

        let lvl = self.dev.level_db();
        let clipping = self.clip_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 200.0), Sense::hover());
        let p = ui.painter();
        let c = rect.center();
        let t_of = |db: f32| ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let r = 78.0;
        arc(p, c, r, 0.0, 1.0, Stroke::new(12.0, RING_BG));
        // Target zone for speech peaks, as a thin outer band.
        arc(p, c, r + 11.0, t_of(-18.0), t_of(-6.0), Stroke::new(3.0, ACCENT.gamma_multiply(0.6)));
        let level_color = if lvl >= -6.0 { RED } else if lvl >= -18.0 { ACCENT } else { ACCENT.gamma_multiply(0.7) };
        if lvl > -60.0 {
            arc(p, c, r, 0.0, t_of(lvl), Stroke::new(12.0, level_color));
        }
        if self.peak > -60.0 {
            let tp = t_of(self.peak);
            arc(p, c, r, (tp - 0.008).max(0.0), tp, Stroke::new(12.0, Color32::WHITE));
        }
        let (word, word_c) = if lvl <= -99.0 {
            ("нет сигнала", DIM)
        } else if clipping {
            ("перегруз!", RED)
        } else if self.peak >= -18.0 {
            ("отлично", ACCENT_SOFT)
        } else {
            ("тихо", DIM)
        };
        p.text(c + Vec2::new(0.0, -14.0), Align2::CENTER_CENTER, if lvl <= -99.0 { "—".to_string() } else { format!("{lvl:.0}") }, FontId::proportional(34.0), Color32::WHITE);
        p.text(c + Vec2::new(0.0, 14.0), Align2::CENTER_CENTER, "dB", FontId::proportional(12.0), DIM);
        p.text(c + Vec2::new(0.0, 58.0), Align2::CENTER_CENTER, word, FontId::proportional(13.0), word_c);

        ui.add_space(4.0);
        ui.vertical_centered(|ui| {
            if clipping {
                ui.colored_label(RED, "Уменьшите gain");
            } else {
                ui.label(RichText::new("Пики голоса — в фиолетовой\nполосе снаружи кольца").size(12.0).color(DIM));
            }
        });
        ui.add_space(10.0);

        let Some(s) = self.s.as_mut() else { return };
        let (txt, fill, txt_c) = if s.mute { ("Микрофон выключен", RED, Color32::WHITE) } else { ("Микрофон включён", RING_BG, ACCENT_SOFT) };
        if ui.add_sized([ui.available_width(), 40.0], egui::Button::new(RichText::new(txt).color(txt_c)).fill(fill).corner_radius(20)).clicked() {
            s.mute = !s.mute;
            let m = s.mute;
            self.dev.send(move |d| d.set_mute(m));
        }
    }

    fn current_preset(&self, s: &Snapshot) -> Option<&Preset> {
        self.builtins.iter().chain(self.cfg.presets.iter()).find(|p| eq::same(&p.bands, &s.eq))
    }

    /// Glanceable tiles with the current state; a click opens the matching tab.
    fn overview(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.s.as_ref() else { return };
        let preset = self.current_preset(s).map_or("Свой".to_string(), |p| p.name.clone());
        let on_off = |on: bool| if on { "Вкл" } else { "Выкл" }.to_string();
        let color = if !s.rgb_on { "Выкл".into() } else { RGB_NAMES.get(s.rgb_color as usize).map_or("Радуга", |c| c.0).to_string() };
        let tiles: [(&str, String, Option<Tab>); 6] = [
            ("Gain", s.gain.to_string(), Some(Tab::Wizard)),
            ("Пресет", preset, Some(Tab::Tuning)),
            ("Шумодав", if s.nc { s.nc_strength.to_string() } else { "Выкл".into() }, None),
            ("Компрессор", if s.comp_on { format!("{:.0} dB", s.comp_db) } else { "Выкл".into() }, Some(Tab::Tuning)),
            ("Слышать себя", on_off(self.cfg.soft_monitor || s.monitor), None),
            ("Подсветка", color, Some(Tab::Lights)),
        ];
        let mut go = None;
        for row in tiles.chunks(3) {
            ui.columns(3, |cols| {
                for (col, (label, value, tab)) in cols.iter_mut().zip(row) {
                    let r = egui::Frame::new().fill(CARD).corner_radius(14).inner_margin(egui::Margin::symmetric(14, 10)).show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(*label).size(12.5).color(DIM));
                        ui.label(RichText::new(value).size(20.0).color(ACCENT_SOFT));
                    });
                    if let Some(t) = tab {
                        let resp = col.interact(r.response.rect, col.scope_id().with(label), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.hovered() {
                            col.painter().rect_stroke(r.response.rect, 14.0, Stroke::new(1.0, ACCENT.gamma_multiply(0.6)), egui::StrokeKind::Inside);
                        }
                        if resp.clicked() {
                            go = Some(*t);
                        }
                    }
                }
            });
            ui.add_space(4.0);
        }
        if let Some(t) = go {
            self.tab = t;
        }
        ui.add_space(8.0);
    }

    fn basics(&mut self, ui: &mut egui::Ui) {
        self.overview(ui);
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
            ui.label(RichText::new("Только для наушников в разъёме 3.5 мм на микрофоне. Наушники в компьютере — см. (?)").size(12.5).color(DIM));
            if slider_row(ui, "Громкость", &mut s.headphone, 0..=100, "").changed() {
                let v = s.headphone;
                dev.send(move |d| d.set_headphone_volume(v));
            }
            ui.horizontal(|ui| {
                ui.add_sized([150.0, 20.0], egui::Label::new("Слышать себя"));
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
                let fill = if busy { RED } else { Color32::from_rgb(48, 48, 56) };
                if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(fill).min_size(Vec2::new(110.0, 34.0))).clicked() {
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
            egui::Frame::new().fill(RING_BG).corner_radius(12).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("Сейчас: {cur_name}")).size(16.0).color(ACCENT_SOFT));
                ui.label(RichText::new(cur_about).color(Color32::from_gray(200)));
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
                    painter.rect_filled(thumb, 8.0, Color32::from_rgb(16, 16, 20));
                    paint_curve(painter, thumb.shrink(6.0), &p.bands, TILE_COLORS[i % 8], 15.0);
                    let border = if active { Stroke::new(2.0, ACCENT) } else if resp.hovered() { Stroke::new(1.0, Color32::from_gray(110)) } else { Stroke::new(1.0, Color32::from_gray(55)) };
                    painter.rect_stroke(thumb, 8.0, border, egui::StrokeKind::Inside);
                    painter.text(Pos2::new(rect.center().x, rect.bottom() - 12.0), Align2::CENTER_CENTER, &p.name, FontId::proportional(13.0), if active { Color32::WHITE } else { DIM });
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
        card(ui, "Ручная настройка EQ", "5 полос с регулируемой формой и частотой, срез низов (HPF) и срез верхов (LPF). Изменения сразу применяются в микрофоне.", |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 170.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 8.0, Color32::from_rgb(16, 16, 20));
            let plot = rect.shrink2(Vec2::new(10.0, 14.0));
            for f in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
                let x = x_of_freq(plot, f);
                painter.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.0, Color32::from_gray(38)));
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
                painter.circle(Pos2::new(x, y), 7.0, Color32::from_rgb(16, 16, 20), Stroke::new(2.0, c));
                painter.text(Pos2::new(x, y), Align2::CENTER_CENTER, ["1", "2", "3", "4", "5", "H", "L"][i], FontId::proportional(9.0), c);
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (i, name) in ["1", "2", "3", "4", "5", "HPF", "LPF"].iter().enumerate() {
                    let on = s.eq[i].on;
                    let txt = RichText::new(*name).color(if on { Color32::WHITE } else { DIM });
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
                ui.add_sized([150.0, 20.0], egui::Label::new("Включена"));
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
                    ui.add_sized([150.0, 20.0], egui::Label::new(name));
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
                ui.add_sized([150.0, 20.0], egui::Label::new("Включена"));
                if toggle(ui, &mut s.rgb_on).changed() {
                    let v = s.rgb_on;
                    dev.send(move |d| d.set_rgb_enabled(v));
                }
            });
            ui.horizontal(|ui| {
                ui.add_sized([150.0, 20.0], egui::Label::new("Реагировать на mute"));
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
                    ui.add_sized([150.0, 20.0], egui::Label::new("Цвет"));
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
                            let c = [pd200x::RgbColor::White, pd200x::RgbColor::Red, pd200x::RgbColor::Orange, pd200x::RgbColor::Yellow, pd200x::RgbColor::Green, pd200x::RgbColor::Cyan, pd200x::RgbColor::Blue, pd200x::RgbColor::Purple, pd200x::RgbColor::Rainbow][i as usize];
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
                    if ui.add(egui::Button::new(RichText::new("Начать").color(Color32::BLACK)).fill(ACCENT).min_size(Vec2::new(140.0, 36.0))).clicked() {
                        next = Some(Some(fresh()));
                    }
                }
                Some(w) => {
                    let t = w.since.elapsed().as_secs_f32();
                    match w.phase {
                        Phase::Silence => {
                            ui.label(RichText::new("1/2  Помолчите…").size(18.0).color(Color32::WHITE));
                            ui.add(egui::ProgressBar::new(t / SILENCE_SECS).fill(ACCENT));
                        }
                        Phase::Speech { .. } => {
                            ui.label(RichText::new("2/2  Говорите обычным голосом, как на стриме").size(18.0).color(Color32::WHITE));
                            ui.label(RichText::new("Например: «Всем привет, сегодня проверяем звук. Раз, два, три, четыре, пять».").color(DIM));
                            ui.add(egui::ProgressBar::new(t / SPEECH_SECS).fill(ACCENT));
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
                                ui.label(RichText::new(format!("Рекомендую gain {new_gain}")).size(17.0).color(Color32::WHITE));
                                if new_gain == 100 && peak + (100.0 - gain as f32) * DB_PER_STEP < TARGET_PEAK - 3.0 {
                                    ui.colored_label(YELLOW, "Даже на максимуме будет тихо: придвиньтесь ближе к микрофону.");
                                }
                                match nc {
                                    Some(v) => ui.label(format!("Шум заметный: рекомендую шумоподавление {v}")),
                                    None => ui.label("Комната тихая: шумоподавление можно не включать или оставить слабым."),
                                };
                                ui.add_space(8.0);
                                if ui.add(egui::Button::new(RichText::new("Применить").color(Color32::BLACK)).fill(ACCENT).min_size(Vec2::new(140.0, 34.0))).clicked() {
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
