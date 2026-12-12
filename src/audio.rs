//! Test recording from the PD200X input, playback on the default output, WAV export.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};

/// Five minutes is plenty for a test take and caps memory at ~60 MB.
const MAX_SECONDS: usize = 300;

#[derive(Default)]
pub struct Recorder {
    input: Option<Stream>,
    output: Option<Stream>,
    samples: Arc<Mutex<Vec<f32>>>,
    play_pos: Arc<AtomicUsize>,
    pub rate: u32,
    pub started: Option<Instant>,
}

fn mic_device() -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    let devices = host.input_devices().map_err(|e| e.to_string())?;
    for d in devices {
        if d.description().map(|n| n.to_string().contains("PD200X")).unwrap_or(false) {
            return Ok(d);
        }
    }
    Err("PD200X не найден среди устройств записи Windows".into())
}

impl Recorder {
    pub fn recording(&self) -> bool {
        self.input.is_some()
    }
    pub fn playing(&self) -> bool {
        self.output.is_some() && self.play_pos.load(Ordering::Relaxed) < self.len()
    }
    pub fn len(&self) -> usize {
        self.samples.lock().unwrap().len()
    }
    pub fn seconds(&self) -> f32 {
        if self.rate == 0 { 0.0 } else { self.len() as f32 / self.rate as f32 }
    }
    pub fn play_seconds(&self) -> f32 {
        if self.rate == 0 { 0.0 } else { self.play_pos.load(Ordering::Relaxed) as f32 / self.rate as f32 }
    }

    pub fn start(&mut self) -> Result<(), String> {
        self.stop();
        let dev = mic_device()?;
        let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
        self.rate = cfg.sample_rate();
        self.samples.lock().unwrap().clear();
        let max = self.rate as usize * MAX_SECONDS;
        let (fmt, cfg): (SampleFormat, StreamConfig) = (cfg.sample_format(), cfg.into());
        let s = self.samples.clone();
        let stream = match fmt {
            SampleFormat::F32 => input::<f32>(&dev, &cfg, s, max),
            SampleFormat::I16 => input::<i16>(&dev, &cfg, s, max),
            SampleFormat::I32 => input::<i32>(&dev, &cfg, s, max),
            other => return Err(format!("формат {other} не поддерживается")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        self.input = Some(stream);
        self.started = Some(Instant::now());
        Ok(())
    }

    pub fn stop(&mut self) {
        self.input = None;
        self.output = None;
        self.started = None;
    }

    pub fn play(&mut self) -> Result<(), String> {
        self.stop();
        let dev = cpal::default_host().default_output_device().ok_or("нет устройства вывода")?;
        let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
        let (fmt, cfg): (SampleFormat, StreamConfig) = (cfg.sample_format(), cfg.into());
        self.play_pos.store(0, Ordering::Relaxed);
        let src = (self.samples.clone(), self.play_pos.clone(), self.rate);
        let stream = match fmt {
            SampleFormat::F32 => output::<f32>(&dev, &cfg, src),
            SampleFormat::I16 => output::<i16>(&dev, &cfg, src),
            SampleFormat::I32 => output::<i32>(&dev, &cfg, src),
            other => return Err(format!("формат {other} не поддерживается")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        self.output = Some(stream);
        Ok(())
    }

    pub fn export(&self, path: &Path) -> Result<(), String> {
        let spec = hound::WavSpec { channels: 1, sample_rate: self.rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
        for &s in self.samples.lock().unwrap().iter() {
            w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).map_err(|e| e.to_string())?;
        }
        w.finalize().map_err(|e| e.to_string())
    }
}

fn input<T>(dev: &cpal::Device, cfg: &StreamConfig, buf: Arc<Mutex<Vec<f32>>>, max: usize) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    dev.build_input_stream(
        cfg.clone(),
        move |data: &[T], _: &_| {
            let mut b = buf.lock().unwrap();
            // The mic is mono: the first channel carries it.
            for frame in data.chunks(ch) {
                if b.len() < max {
                    b.push(f32::from_sample(frame[0]));
                }
            }
        },
        |e| eprintln!("input: {e}"),
        None,
    )
    .map_err(|e| e.to_string())
}

fn output<T>(dev: &cpal::Device, cfg: &StreamConfig, (buf, pos, rate): (Arc<Mutex<Vec<f32>>>, Arc<AtomicUsize>, u32)) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = cfg.channels as usize;
    // shortcut: nearest-sample resampling, fine for listening to a test take.
    let step = rate as f64 / cfg.sample_rate as f64;
    let mut t = 0.0f64;
    dev.build_output_stream(
        cfg.clone(),
        move |data: &mut [T], _: &_| {
            let b = buf.lock().unwrap();
            for frame in data.chunks_mut(ch) {
                let i = t as usize;
                let s = b.get(i).copied().unwrap_or(0.0);
                if i < b.len() {
                    t += step;
                }
                pos.store(i.min(b.len()), Ordering::Relaxed);
                frame.fill(T::from_sample(s));
            }
        },
        |e| eprintln!("output: {e}"),
        None,
    )
    .map_err(|e| e.to_string())
}


/// Names of Windows playback devices, for choosing where to hear yourself.
pub fn output_names() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .map(|ds| ds.filter_map(|d| d.description().ok().map(|n| n.to_string())).collect())
        .unwrap_or_default()
}

/// Software monitoring: PD200X input played live on any output (USB headset etc.).
pub struct Monitor {
    _input: Stream,
    _output: Stream,
}

/// Queue between the two streams; anything beyond this is dropped to keep latency low.
const MONITOR_MAX_MS: u32 = 60;

impl Monitor {
    /// `output`: device name from [`output_names`], `None` = Windows default. `volume` is f32 bits.
    pub fn start(output: Option<&str>, volume: Arc<std::sync::atomic::AtomicU32>) -> Result<Monitor, String> {
        let host = cpal::default_host();
        let out_dev = match output {
            Some(name) => host
                .output_devices()
                .map_err(|e| e.to_string())?
                .find(|d| d.description().map(|n| n.to_string() == name).unwrap_or(false))
                .ok_or(format!("устройство «{name}» не найдено"))?,
            None => host.default_output_device().ok_or("нет устройства вывода")?,
        };
        let in_dev = mic_device()?;
        let in_cfg = in_dev.default_input_config().map_err(|e| e.to_string())?;
        let out_cfg = out_dev.default_output_config().map_err(|e| e.to_string())?;
        let in_rate = in_cfg.sample_rate();
        let queue = Arc::new(Mutex::new(std::collections::VecDeque::<f32>::new()));
        let max = (in_rate * MONITOR_MAX_MS / 1000) as usize;

        let (fmt, cfg): (SampleFormat, StreamConfig) = (in_cfg.sample_format(), in_cfg.into());
        let q = queue.clone();
        let input = match fmt {
            SampleFormat::F32 => mon_in::<f32>(&in_dev, &cfg, q, max),
            SampleFormat::I16 => mon_in::<i16>(&in_dev, &cfg, q, max),
            SampleFormat::I32 => mon_in::<i32>(&in_dev, &cfg, q, max),
            other => return Err(format!("формат {other} не поддерживается")),
        }?;
        let (fmt, cfg): (SampleFormat, StreamConfig) = (out_cfg.sample_format(), out_cfg.into());
        let step = in_rate as f64 / cfg.sample_rate as f64;
        let src = (queue, volume, step);
        let output = match fmt {
            SampleFormat::F32 => mon_out::<f32>(&out_dev, &cfg, src),
            SampleFormat::I16 => mon_out::<i16>(&out_dev, &cfg, src),
            SampleFormat::I32 => mon_out::<i32>(&out_dev, &cfg, src),
            other => return Err(format!("формат {other} не поддерживается")),
        }?;
        input.play().map_err(|e| e.to_string())?;
        output.play().map_err(|e| e.to_string())?;
        Ok(Monitor { _input: input, _output: output })
    }
}

type Queue = Arc<Mutex<std::collections::VecDeque<f32>>>;

fn mon_in<T>(dev: &cpal::Device, cfg: &StreamConfig, q: Queue, max: usize) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    dev.build_input_stream(
        cfg.clone(),
        move |data: &[T], _: &_| {
            let mut q = q.lock().unwrap();
            q.extend(data.chunks(ch).map(|f| f32::from_sample(f[0])));
            let excess = q.len().saturating_sub(max);
            q.drain(..excess);
        },
        |e| eprintln!("monitor input: {e}"),
        None,
    )
    .map_err(|e| e.to_string())
}

fn mon_out<T>(dev: &cpal::Device, cfg: &StreamConfig, (q, vol, step): (Queue, Arc<std::sync::atomic::AtomicU32>, f64)) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = cfg.channels as usize;
    let (mut acc, mut last) = (0.0f64, 0.0f32);
    dev.build_output_stream(
        cfg.clone(),
        move |data: &mut [T], _: &_| {
            let v = f32::from_bits(vol.load(Ordering::Relaxed));
            let mut q = q.lock().unwrap();
            for frame in data.chunks_mut(ch) {
                // shortcut: nearest-sample rate conversion; fine for hearing yourself.
                acc += step;
                while acc >= 1.0 {
                    if let Some(s) = q.pop_front() {
                        last = s;
                    }
                    acc -= 1.0;
                }
                frame.fill(T::from_sample((last * v).clamp(-1.0, 1.0)));
            }
        },
        |e| eprintln!("monitor output: {e}"),
        None,
    )
    .map_err(|e| e.to_string())
}

/// Bars in the live spectrum, log-spaced from SPEC_LO to SPEC_HI Hz.
pub const SPEC_BINS: usize = 48;
pub const SPEC_LO: f32 = 50.0;
pub const SPEC_HI: f32 = 16000.0;
const SPEC_WINDOW: usize = 2048;

pub fn spec_freq(i: usize) -> f32 {
    SPEC_LO * (SPEC_HI / SPEC_LO).powf(i as f32 / (SPEC_BINS - 1) as f32)
}

/// Level in dBFS at each frequency (Goertzel over a Hann window), for drawing only.
pub fn spectrum_db(x: &[f32], rate: f32, freqs: impl Iterator<Item = f32>) -> Vec<f32> {
    let n = x.len() as f32;
    freqs
        .map(|f| {
            let w = 2.0 * std::f32::consts::PI * f / rate;
            let k = 2.0 * w.cos();
            let (mut s1, mut s2) = (0.0f32, 0.0f32);
            for (i, &v) in x.iter().enumerate() {
                let hann = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n).cos();
                let s0 = v * hann + k * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - k * s1 * s2).max(0.0);
            // A full-scale sine gives power (n/4)^2 under a Hann window.
            20.0 * (power.sqrt() / (n / 4.0)).max(1e-6).log10()
        })
        .collect()
}

/// Live spectrum of the PD200X input; `bins` holds dBFS per bar, falling back slowly.
pub struct Spectrum {
    _input: Stream,
    pub bins: Arc<Mutex<Vec<f32>>>,
}

impl Spectrum {
    pub fn start() -> Result<Spectrum, String> {
        let dev = mic_device()?;
        let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
        let rate = cfg.sample_rate() as f32;
        let bins = Arc::new(Mutex::new(vec![-120.0; SPEC_BINS]));
        let (fmt, cfg): (SampleFormat, StreamConfig) = (cfg.sample_format(), cfg.into());
        let b = bins.clone();
        let input = match fmt {
            SampleFormat::F32 => spec_in::<f32>(&dev, &cfg, b, rate),
            SampleFormat::I16 => spec_in::<i16>(&dev, &cfg, b, rate),
            SampleFormat::I32 => spec_in::<i32>(&dev, &cfg, b, rate),
            other => return Err(format!("формат {other} не поддерживается")),
        }?;
        input.play().map_err(|e| e.to_string())?;
        Ok(Spectrum { _input: input, bins })
    }
}

fn spec_in<T>(dev: &cpal::Device, cfg: &StreamConfig, bins: Arc<Mutex<Vec<f32>>>, rate: f32) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    let mut buf: Vec<f32> = Vec::with_capacity(SPEC_WINDOW * 2);
    dev.build_input_stream(
        cfg.clone(),
        move |data: &[T], _: &_| {
            buf.extend(data.chunks(ch).map(|f| f32::from_sample(f[0])));
            while buf.len() >= SPEC_WINDOW {
                let now = spectrum_db(&buf[..SPEC_WINDOW], rate, (0..SPEC_BINS).map(spec_freq));
                let mut b = bins.lock().unwrap();
                for (old, new) in b.iter_mut().zip(now) {
                    // Rise at once, fall by 4 dB per frame: easy on the eyes.
                    *old = new.max(*old - 4.0);
                }
                buf.drain(..SPEC_WINDOW / 2);
            }
        },
        |e| eprintln!("spectrum input: {e}"),
        None,
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_peaks_at_the_tone() {
        let rate = 48000.0;
        let tone: Vec<f32> = (0..SPEC_WINDOW).map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate).sin() * 0.5).collect();
        let freqs = [250.0, 1000.0, 4000.0];
        let db = spectrum_db(&tone, rate, freqs.into_iter());
        assert!((db[1] + 6.0).abs() < 1.0, "0.5 amplitude should read about -6 dBFS, got {}", db[1]);
        assert!(db[0] < db[1] - 30.0 && db[2] < db[1] - 30.0, "{db:?}");
    }
}
