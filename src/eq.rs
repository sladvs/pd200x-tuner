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
    list.iter()
        .map(|(name, p)| Preset { name: name.to_string(), bands: std::array::from_fn(|i| Band::from_params(&p[i].1)) })
        .collect()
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
        assert!(same(&p[0].bands, &p[0].bands));
        assert!(!same(&p[4].bands, &p[5].bands));
    }
}
