use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use transcribe_cpp::{Model, RunOptions, SessionOptions, StreamOptions};

const MODEL_FILE: &str = "parakeet-unified-en-0.6b-Q8_0.gguf";
const MODEL_URL: &str = "https://huggingface.co/handy-computer/parakeet-unified-en-0.6b-gguf/resolve/7e948f21b7bdbac698d3318db9d350f1096f3b6c/parakeet-unified-en-0.6b-Q8_0.gguf";
const TARGET_RATE: u32 = 16_000;
const BATCH_SAMPLES: usize = 3_200; // 200ms at 16kHz

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

pub fn ensure_model_background() {
    if model_path().is_file() {
        return;
    }
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(|| {
        let _ = download_model_file();
        DOWNLOADING.store(false, Ordering::SeqCst);
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DictateTarget {
    Terminal,
    Ask,
}

pub enum DictateEvent {
    Status(String),
    Level(f32),
    Words(String),
    Done(String),
    Error(String),
}

pub struct Dictation {
    pub target: DictateTarget,
    pub started: Instant,
    pub status: String,
    pub level: f32,
    pub words: String,
    pub finished: Option<Result<String, String>>,
    stop_flag: Arc<AtomicBool>,
    rx: Receiver<DictateEvent>,
}

impl Dictation {
    pub fn start(target: DictateTarget) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let stop_bg = Arc::clone(&stop_flag);

        thread::spawn(move || {
            if let Err(err) = run_dictation(stop_bg, &tx) {
                let _ = tx.send(DictateEvent::Error(err));
            }
        });

        Self {
            target,
            started: Instant::now(),
            status: "Starting microphone...".into(),
            level: 0.0,
            words: String::new(),
            finished: None,
            stop_flag,
            rx,
        }
    }

    pub fn request_stop(&mut self) {
        self.status = "Finalizing...".into();
        self.stop_flag.store(true, Ordering::Relaxed);
    }

    pub fn cancel(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }

    pub fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                DictateEvent::Status(s) => self.status = s,
                DictateEvent::Level(l) => self.level = l,
                DictateEvent::Words(w) => self.words = w,
                DictateEvent::Done(text) => self.finished = Some(Ok(text)),
                DictateEvent::Error(err) => self.finished = Some(Err(err)),
            }
        }
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

pub fn model_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("models").join(MODEL_FILE)
}

fn ensure_model(stop: &AtomicBool, tx: &Sender<DictateEvent>) -> Result<PathBuf, String> {
    let dst = model_path();
    if dst.is_file() {
        return Ok(dst);
    }

    let _ = tx.send(DictateEvent::Status(
        "Downloading parakeet-unified-en-0.6b-Q8_0.gguf (~650 MB)...".into(),
    ));

    if DOWNLOADING.load(Ordering::SeqCst) {
        while DOWNLOADING.load(Ordering::SeqCst) {
            if stop.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            thread::sleep(Duration::from_millis(150));
        }
        if dst.is_file() {
            return Ok(dst);
        }
    }

    if !DOWNLOADING.swap(true, Ordering::SeqCst) {
        let res = download_model_file();
        DOWNLOADING.store(false, Ordering::SeqCst);
        res?;
    }
    Ok(dst)
}

fn download_model_file() -> Result<(), String> {
    let dst = model_path();
    if dst.is_file() {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = dst.with_extension("gguf.part");
    let status = Command::new("curl")
        .args(["-fSL", "-o"])
        .arg(&tmp)
        .arg(MODEL_URL)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("curl failed: {e}"))?;

    if !status.success() {
        let _ = fs::remove_file(&tmp);
        return Err("failed to download speech model from Hugging Face".into());
    }
    fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
    Ok(())
}

fn run_dictation(stop: Arc<AtomicBool>, tx: &Sender<DictateEvent>) -> Result<(), String> {
    let path = ensure_model(&stop, tx)?;
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }

    let _ = tx.send(DictateEvent::Status("Loading speech model...".into()));
    transcribe_cpp::disable_logging();
    let model = Model::load(&path)
        .map_err(|e| format!("failed to load model {}: {e}", path.display()))?;
    let threads = thread::available_parallelism()
        .map_or(2, usize::from)
        .min(4);
    let mut session = model
        .session_with(&SessionOptions {
            n_threads: threads as i32,
            ..SessionOptions::default()
        })
        .map_err(|e| format!("speech session failed: {e}"))?;
    let mut stream = session
        .stream(&RunOptions::default(), &StreamOptions::default())
        .map_err(|e| format!("speech stream failed: {e}"))?;

    let (audio_tx, audio_rx) = mpsc::channel::<Vec<f32>>();
    let mic = open_microphone(audio_tx)?;
    let _ = tx.send(DictateEvent::Status("Listening — press Enter to insert".into()));

    let mut batch: Vec<f32> = Vec::new();
    let mut loudest: f32 = 0.0;
    let mut last_level = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        match audio_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(samples) => {
                let rms = rms_level(&samples);
                loudest = loudest.max(rms);
                if last_level.elapsed() >= Duration::from_millis(75) {
                    let _ = tx.send(DictateEvent::Level(rms));
                    last_level = Instant::now();
                }
                batch.extend(samples);
                if batch.len() >= BATCH_SAMPLES {
                    let update = stream
                        .feed(&batch)
                        .map_err(|e| format!("speech decode failed: {e}"))?;
                    if update.committed_changed || update.tentative_changed {
                        let _ = tx.send(DictateEvent::Words(stream.text().display()));
                    }
                    batch.clear();
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    drop(mic);
    for samples in audio_rx.try_iter() {
        batch.extend(samples);
    }
    if !batch.is_empty() {
        let _ = stream.feed(&batch);
    }
    stream
        .finalize()
        .map_err(|e| format!("speech finalize failed: {e}"))?;

    let text = stream.text().full.trim().to_string();
    if text.is_empty() {
        return Err("no speech detected".into());
    }
    let _ = tx.send(DictateEvent::Done(text));
    Ok(())
}

fn open_microphone(audio_tx: Sender<Vec<f32>>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "no microphone input device found".to_string())?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("microphone config error: {e}"))?;

    let channels = supported.channels() as usize;
    let in_rate = supported.sample_rate();
    let config: cpal::StreamConfig = supported.clone().into();
    let err_fn = |_| {};

    let stream = match supported.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _| {
                let mono = downmix_and_resample(data, channels, in_rate);
                if !mono.is_empty() {
                    let _ = audio_tx.send(mono);
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _| {
                let floats: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                let mono = downmix_and_resample(&floats, channels, in_rate);
                if !mono.is_empty() {
                    let _ = audio_tx.send(mono);
                }
            },
            err_fn,
            None,
        ),
        other => return Err(format!("unsupported mic sample format: {other:?}")),
    }
    .map_err(|e| format!("microphone open failed: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("microphone start failed: {e}"))?;
    Ok(stream)
}

fn downmix_and_resample(interleaved: &[f32], channels: usize, in_rate: u32) -> Vec<f32> {
    let channels = channels.max(1);
    let mono: Vec<f32> = interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();

    if in_rate == TARGET_RATE || mono.is_empty() {
        return mono;
    }

    let ratio = in_rate as f64 / TARGET_RATE as f64;
    let out_len = ((mono.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos as usize;
        let frac = (pos - idx as f64) as f32;
        let a = mono[idx];
        let b = mono.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

fn rms_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt().min(1.0)
}
