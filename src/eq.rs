//! EQ bands as the app keeps them, the built-in presets, and the frequency response for drawing.

use pd200x::{EqBand, EqBandParams, FilterType, presets};
use serde::{Deserialize, Serialize};

pub const BANDS: [EqBand; 7] =
    [EqBand::Band1, EqBand::Band2, EqBand::Band3, EqBand::Band4, EqBand::Band5, EqBand::Hpf, EqBand::Lpf];

/// Filter kinds as the firmware numbers them.
pub const KINDS: [&str; 5] = ["Колокол", "Low-pass", "High-pass", "Low shelf", "High shelf"];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub on: bool,
    pub kind: u16,
    pub freq: u16,
    pub gain: f32,
    pub q: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub bands: [Band; 7],
}

fn filter_type(kind: u16) -> FilterType {
    match kind {
        1 => FilterType::LowPass,
        2 => FilterType::HighPass,
        3 => FilterType::LowShelf,
        4 => FilterType::HighShelf,
        _ => FilterType::Peaking,
    }
}

impl Band {
    pub fn params(self) -> EqBandParams {
        EqBandParams { enabled: self.on, filter_type: filter_type(self.kind), frequency: self.freq, gain_db: self.gain, q: self.q }
    }
    fn from_params(p: &EqBandParams) -> Band {
        Band { on: p.enabled, kind: p.filter_type as u16, freq: p.frequency, gain: p.gain_db, q: p.q }
    }
}

pub fn builtins() -> Vec<Preset> {
    let list: [(&str, &presets::Preset); 8] = [
        ("Deep", &presets::DEEP),
        ("Bright", &presets::BRIGHT),
        ("Natural", &presets::NATURAL),
        ("Classic", &presets::CLASSIC),
        ("Flat", &presets::FLAT),
        ("Low cut", &presets::LOW_CUT),
        ("Mid boost", &presets::MID_BOOST),
        ("Low cut + Mid", &presets::LOW_CUT_MID_BOOST),
    ];
    let mut all: Vec<Preset> = list
        .iter()
        .map(|(name, p)| Preset { name: name.to_string(), bands: std::array::from_fn(|i| Band::from_params(&p[i].1)) })
        .collect();
    all.extend(VOICE.iter().map(|(name, bands, hpf, lpf)| voice(name, bands, *hpf, *lpf)));
    all
}

const P: u16 = 0;
const LS: u16 = 3;
const HS: u16 = 4;

/// Our voice presets for a dynamic mic: name, up to 5 bands (kind, Hz, dB, Q), HPF Hz, LPF Hz (0 = off).
#[allow(clippy::type_complexity)]
const VOICE: &[(&str, &[(u16, u16, f32, f32)], u16, u16)] = &[
    ("Стрим", &[(P, 250, -2.0, 1.0), (P, 3500, 3.0, 1.0), (HS, 10000, 2.0, 0.7)], 90, 0),
    ("Подкаст", &[(P, 120, 2.0, 0.8), (P, 400, -2.0, 1.2), (P, 3000, 2.0, 1.0), (HS, 9000, 1.5, 0.7)], 80, 0),
    ("Радиодиктор", &[(LS, 120, 3.0, 0.7), (P, 350, -3.0, 1.5), (P, 2500, 3.0, 1.0), (P, 6500, -2.0, 3.0)], 70, 0),
    ("Discord / игры", &[(P, 300, -3.0, 1.0), (P, 2500, 4.0, 1.0)], 120, 12000),
    ("Тёплый", &[(LS, 180, 3.0, 0.7), (P, 3000, -1.0, 1.0), (HS, 9000, -2.0, 0.7)], 70, 0),
    ("Чистый голос", &[(P, 250, -3.0, 1.2), (P, 4000, 2.0, 1.0), (HS, 12000, 2.0, 0.7)], 100, 0),
    ("Яркий", &[(P, 300, -2.0, 1.0), (HS, 6000, 4.0, 0.7)], 100, 0),
    ("Мягкий", &[(P, 200, 1.0, 1.0), (P, 3500, -2.0, 1.0), (HS, 8000, -3.0, 0.7)], 80, 0),
    ("Низкий голос", &[(LS, 100, 2.0, 0.7), (P, 400, -2.0, 1.5), (P, 3000, 3.0, 1.0)], 60, 0),
    ("Высокий голос", &[(P, 250, 2.0, 1.0), (P, 2500, -1.5, 1.5), (HS, 8000, -1.0, 0.7)], 120, 0),
    ("Пение", &[(P, 200, -1.5, 1.0), (P, 3000, 2.0, 0.8), (HS, 12000, 3.0, 0.7)], 80, 0),
    ("Рэп", &[(LS, 120, 3.0, 0.7), (P, 500, -2.0, 1.5), (P, 4500, 3.0, 1.2)], 90, 0),
    ("ASMR", &[(LS, 150, 2.0, 0.7), (P, 3000, -1.0, 1.0), (HS, 9000, 4.0, 0.7)], 40, 0),
    ("Аудиокнига", &[(P, 150, 1.5, 0.8), (P, 350, -2.0, 1.2), (P, 5000, -1.0, 2.0), (HS, 10000, 1.0, 0.7)], 70, 0),
    ("Против шипящих", &[(P, 6500, -5.0, 4.0), (P, 8500, -3.0, 3.0)], 80, 0),
    ("Против гула", &[(P, 120, -4.0, 2.0), (P, 250, -3.0, 1.5)], 130, 0),
    ("Против бубнения", &[(P, 400, -4.0, 1.2), (P, 3000, 2.0, 1.0)], 90, 0),
    ("Против гнусавости", &[(P, 1000, -4.0, 1.5), (P, 3500, 2.0, 1.0)], 90, 0),
    ("Близко к микрофону", &[(LS, 200, -4.0, 0.7), (P, 4000, 1.5, 1.0)], 100, 0),
    ("Далеко от микрофона", &[(LS, 150, 4.0, 0.7), (P, 3000, 3.0, 1.0), (HS, 10000, 2.0, 0.7)], 70, 0),
    ("Шумная комната", &[(P, 3000, 3.0, 1.0)], 150, 10000),
    ("Телефон", &[(P, 1500, 4.0, 1.0)], 300, 3400),
    ("Рация", &[(P, 1200, 6.0, 2.0)], 500, 2800),
];

/// What a built-in preset is for, in plain words. User presets have none.
pub fn about(name: &str) -> Option<&'static str> {
    ABOUT.iter().find(|(n, _)| *n == name).map(|(_, d)| *d)
}

const ABOUT: &[(&str, &str)] = &[
    ("Deep", "Глубокий, бархатный голос с плотным низом. Хорош для спокойной речи и ночных стримов."),
    ("Bright", "Звонкий и разборчивый голос с подчёркнутым верхом. Слова слышно даже в шумной игре."),
    ("Natural", "Голос как в жизни, без окраски. Хорошая отправная точка, если не знаете, с чего начать."),
    ("Classic", "Сбалансированный «радийный» звук: немного низа и немного ясности сверху."),
    ("Flat", "Эквалайзер выключен: чистый сигнал микрофона. Для тех, кто обрабатывает звук в OBS или DAW."),
    ("Low cut", "Срезает гул ниже 80–100 Гц: стук по столу, вибрации, шум кондиционера. Голос не меняется."),
    ("Mid boost", "Выдвигает голос вперёд за счёт середины. Помогает пробиться сквозь музыку и игру."),
    ("Low cut + Mid", "Убирает гул и выдвигает голос вперёд. Надёжный универсальный вариант для общения."),
    ("Стрим", "Чёткий голос с лёгким «воздухом», без бубнения. Слышно поверх игры и музыки."),
    ("Подкаст", "Тёплый и разборчивый, комфортный для долгого прослушивания. Как в хороших подкастах."),
    ("Радиодиктор", "Густой низ, убранная «картонность» и яркая подача. Солидно, как в эфире радио."),
    ("Discord / игры", "Максимальная разборчивость в голосовом чате: лишний низ и верх срезаны, слова на первом плане."),
    ("Тёплый", "Мягкий, уютный, обволакивающий голос. Убирает резкость и добавляет тела."),
    ("Чистый голос", "Убирает гулкость и «коробку», добавляет ясности. Звучит аккуратно и опрятно."),
    ("Яркий", "Много верха и блеска. Для тусклого или глухого голоса, который «не слышно»."),
    ("Мягкий", "Приглушает резкость и колючие верха. Если ваш голос режет уши или микрофон звучит жёстко."),
    ("Низкий голос", "Для басовитых голосов: сохраняет глубину, но убирает бубнение и добавляет разборчивости."),
    ("Высокий голос", "Для высоких и звонких голосов: добавляет теплоты и снимает пронзительность."),
    ("Пение", "Открытый, воздушный вокал с блеском сверху. Для караоке, каверов и стримов с пением."),
    ("Рэп", "Плотный низ и острая атака согласных. Читка звучит мощно и чётко."),
    ("ASMR", "Тёплый низ и много деталей сверху: шёпот, дыхание и мелкие звуки. Гул срезан мягко."),
    ("Аудиокнига", "Ровный, спокойный голос, который не утомляет. Для долгого чтения вслух."),
    ("Против шипящих", "Приглушает резкие «с», «ш», «щ». Если в записи свистит или шипит."),
    ("Против гула", "Убирает гудение и низкочастотный шум: компьютер, холодильник, наводки от сети."),
    ("Против бубнения", "Если голос звучит «из бочки» или как из-под одеяла. Убирает муть, возвращает ясность."),
    ("Против гнусавости", "Если голос звучит в нос или как из трубы. Убирает «носовую» частоту."),
    ("Близко к микрофону", "Говорите вплотную? Убирает лишний бас, который появляется вблизи (эффект близости)."),
    ("Далеко от микрофона", "Микрофон стоит далеко? Возвращает голосу тело и чёткость, которые теряются на расстоянии."),
    ("Шумная комната", "Узкая полоса только для голоса: шум улицы, вентилятора и соседей остаётся за бортом."),
    ("Телефон", "Эффект телефонного звонка. Для роликов, сценок и розыгрышей."),
    ("Рация", "Эффект рации или переговорного устройства. Для ролевых игр и атмосферы."),
];

fn voice(name: &str, bands: &[(u16, u16, f32, f32)], hpf: u16, lpf: u16) -> Preset {
    let off = Band { on: false, kind: P, freq: 1000, gain: 0.0, q: 1.0 };
    let mut b = [off; 7];
    for (slot, &(kind, freq, gain, q)) in b.iter_mut().zip(bands) {
        *slot = Band { on: true, kind, freq, gain, q };
    }
    b[5] = Band { on: hpf > 0, kind: 2, freq: if hpf > 0 { hpf } else { 80 }, gain: 0.0, q: 1.0 };
    b[6] = Band { on: lpf > 0, kind: 1, freq: if lpf > 0 { lpf } else { 22000 }, gain: 0.0, q: 1.0 };
    Preset { name: name.into(), bands: b }
}

/// Same sound: disabled bands only need to be off; HPF/LPF gain and Q are firmware constants.
pub fn same(a: &[Band; 7], b: &[Band; 7]) -> bool {
    a.iter().zip(b).enumerate().all(|(i, (x, y))| {
        if x.on != y.on {
            return false;
        }
        if !x.on {
            return true;
        }
        let shape = x.kind == y.kind && x.freq == y.freq;
        shape && (i >= 5 || ((x.gain - y.gain).abs() < 0.05 && (x.q - y.q).abs() < 0.015))
    })
}

const FS: f64 = 48_000.0;

/// RBJ audio-EQ-cookbook biquad: (b0, b1, b2, a0, a1, a2).
fn biquad(b: &Band, index: usize) -> [f64; 6] {
    let f = (b.freq as f64).clamp(10.0, FS * 0.49);
    let w0 = 2.0 * std::f64::consts::PI * f / FS;
    let (sn, cs) = w0.sin_cos();
    // HPF/LPF: the firmware ignores gain and Q there.
    let (gain, q) = if index >= 5 { (0.0, 0.707) } else { (b.gain as f64, (b.q as f64).max(0.05)) };
    let a = 10f64.powf(gain / 40.0);
    let al = sn / (2.0 * q);
    let sa = 2.0 * a.sqrt() * al;
    match b.kind {
        1 => [(1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + al, -2.0 * cs, 1.0 - al],
        2 => [(1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + al, -2.0 * cs, 1.0 - al],
        3 => [
            a * ((a + 1.0) - (a - 1.0) * cs + sa),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
            a * ((a + 1.0) - (a - 1.0) * cs - sa),
            (a + 1.0) + (a - 1.0) * cs + sa,
            -2.0 * ((a - 1.0) + (a + 1.0) * cs),
            (a + 1.0) + (a - 1.0) * cs - sa,
        ],
        4 => [
            a * ((a + 1.0) + (a - 1.0) * cs + sa),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
            a * ((a + 1.0) + (a - 1.0) * cs - sa),
            (a + 1.0) - (a - 1.0) * cs + sa,
            2.0 * ((a - 1.0) - (a + 1.0) * cs),
            (a + 1.0) - (a - 1.0) * cs - sa,
        ],
        _ => [1.0 + al * a, -2.0 * cs, 1.0 - al * a, 1.0 + al / a, -2.0 * cs, 1.0 - al / a],
    }
}

/// Response of all enabled bands at `freq` Hz, in dB.
pub fn response_db(bands: &[Band; 7], freq: f32) -> f32 {
    let w = 2.0 * std::f64::consts::PI * freq as f64 / FS;
    let (z1r, z1i) = (w.cos(), -w.sin());
    let (z2r, z2i) = ((2.0 * w).cos(), -(2.0 * w).sin());
    let mut db = 0.0;
    for (i, b) in bands.iter().enumerate().filter(|(_, b)| b.on) {
        let [b0, b1, b2, a0, a1, a2] = biquad(b, i);
        let (nr, ni) = (b0 + b1 * z1r + b2 * z2r, b1 * z1i + b2 * z2i);
        let (dr, di) = (a0 + a1 * z1r + a2 * z2r, a1 * z1i + a2 * z2i);
        db += 10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10();
    }
    db as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaking_band_hits_its_gain_at_centre() {
        let mut bands = builtins()[4].bands; // Flat: all off
        bands[0] = Band { on: true, kind: 0, freq: 1000, gain: 6.0, q: 1.0 };
        assert!((response_db(&bands, 1000.0) - 6.0).abs() < 0.01);
        assert!(response_db(&bands, 100.0).abs() < 0.5);
    }

    #[test]
    fn high_pass_cuts_lows() {
        let low_cut = &builtins()[5];
        assert!(response_db(&low_cut.bands, 30.0) < -10.0);
        assert!(response_db(&low_cut.bands, 2000.0).abs() < 0.5);
    }

    #[test]
    fn presets_match_themselves_and_not_each_other() {
        let p = builtins();
        assert!(p.len() >= 30);
        for (i, a) in p.iter().enumerate() {
            assert!(about(&a.name).is_some(), "no description for {}", a.name);
            assert!(same(&a.bands, &a.bands));
            for b in &p[i + 1..] {
                assert!(!same(&a.bands, &b.bands), "{} == {}", a.name, b.name);
            }
        }
    }

    #[test]
    fn presets_stay_in_safe_ranges() {
        for p in builtins() {
            for b in p.bands.iter().filter(|b| b.on) {
                assert!((20..=22000).contains(&b.freq), "{}", p.name);
                assert!(b.gain.abs() <= 8.0 && (0.1..=10.0).contains(&b.q), "{}", p.name);
            }
            // Nothing should boost the voice by more than ~9 dB overall (clipping risk).
            for f in [100.0, 300.0, 1000.0, 3000.0, 8000.0] {
                assert!(response_db(&p.bands, f) < 9.0, "{} at {f}", p.name);
            }
        }
    }
}
