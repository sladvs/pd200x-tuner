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

