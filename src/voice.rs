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
use transcribe_cpp::{Model, RunOptions, SessionOptions};

const MODEL_FILE: &str = "parakeet-tdt-0.6b-v3-Q8_0.gguf";
const MODEL_URL: &str = "https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf/resolve/main/parakeet-tdt-0.6b-v3-Q8_0.gguf";
const MODEL_BYTES_ESTIMATE: u64 = 685_000_000;
const TARGET_RATE: u32 = 16_000;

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

pub struct Speaker {
    child: Option<std::process::Child>,
}

impl Speaker {
    pub fn new() -> Self {
        Self { child: None }
    }

    pub fn is_speaking(&mut self) -> bool {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(None) => return true,
                _ => self.child = None,
            }
        }
        false
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn speak(&mut self, raw: &str) -> Result<(), String> {
        self.stop();
        let text = clean_for_speech(raw);
        if text.is_empty() {
            return Err("nothing to read aloud".into());
        }

        let is_pt = looks_portuguese(&text);

        #[cfg(target_os = "macos")]
        let child = {
            let mut cmd = Command::new("say");
            if is_pt && let Some(voice) = detect_macos_pt_voice() {
                cmd.args(["-v", &voice]);
            }
            cmd.arg(&text)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("say failed: {e}"))?
        };

        #[cfg(target_os = "linux")]
        let child = {
            let mut cmd = Command::new("espeak-ng");
            if is_pt {
                cmd.args(["-v", "pt-br"]);
            }
            cmd.arg(&text)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .or_else(|_| {
                    Command::new("spd-say")
                        .arg(&text)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                })
                .map_err(|e| format!("no TTS command found (install espeak-ng): {e}"))?
        };

        #[cfg(target_os = "windows")]
        let child = return Err("read aloud is not supported on Windows yet".into());

        self.child = Some(child);
        Ok(())
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn looks_portuguese(text: &str) -> bool {
    let pt_chars = text
        .chars()
        .filter(|c| matches!(c, 'ã' | 'õ' | 'ç' | 'á' | 'é' | 'í' | 'ó' | 'ú' | 'â' | 'ê' | 'ô' | 'Ã' | 'Õ' | 'Ç'))
        .count();
    if pt_chars >= 2 {
        return true;
    }
    let low = text.to_ascii_lowercase();
    let pt_words = [
        " não ", " nao ", " para ", " você ", " voce ", " está ", " esta ", " com ", " uma ",
        " que ", " isso ", " agora ", " aqui ", " pode ", " fazer ", " projeto ", " erro ",
    ];
    let hits = pt_words.iter().filter(|w| low.contains(*w)).count();
    hits >= 2
}

#[cfg(target_os = "macos")]
fn detect_macos_pt_voice() -> Option<String> {
    let out = Command::new("say").args(["-v", "?"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut fallback: Option<String> = None;
    for line in stdout.lines() {
        if !line.contains("pt_BR") {
            continue;
        }
        let name = line.split("pt_BR").next()?.trim().to_string();
        if name.eq_ignore_ascii_case("Luciana") {
            return Some(name);
        }
        if fallback.is_none() && !name.is_empty() {
            fallback = Some(name);
        }
    }
    fallback
}

fn clean_for_speech(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches(['#', '-', '*', '>', ' '])
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        if !cleaned.is_empty() {
            if !out.is_empty() {
                out.push_str(". ");
            }
            out.push_str(&cleaned);
        }
        if out.len() > 4000 {
            break;
        }
    }
    out
}

pub enum DictateEvent {
    Status(String),
    Level(f32),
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

    if !DOWNLOADING.swap(true, Ordering::SeqCst) {
        thread::spawn(|| {
            let _ = download_model_file();
            DOWNLOADING.store(false, Ordering::SeqCst);
        });
    }

    let tmp = dst.with_extension("gguf.part");
    while DOWNLOADING.load(Ordering::SeqCst) {
        if stop.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let downloaded = fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        let pct = ((downloaded as f64 / MODEL_BYTES_ESTIMATE as f64) * 100.0).clamp(0.0, 99.0) as u8;
        let filled = (pct as usize * 20) / 100;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(20 - filled));
        let mb = downloaded / (1024 * 1024);
        let _ = tx.send(DictateEvent::Status(format!(
            "Downloading PT/EN model [{bar}] {pct}% ({mb} MB)"
        )));
        thread::sleep(Duration::from_millis(200));
    }

    if dst.is_file() {
        Ok(dst)
    } else {
        Err("failed to download speech model from Hugging Face".into())
    }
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

    let _ = tx.send(DictateEvent::Status("Loading Parakeet v3 (PT/EN)...".into()));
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

    let (audio_tx, audio_rx) = mpsc::channel::<Vec<f32>>();
    let mic = open_microphone(audio_tx)?;
    let _ = tx.send(DictateEvent::Status("Listening (PT/EN) — press Enter to transcribe".into()));

    let mut all_samples: Vec<f32> = Vec::new();
    let mut last_level = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        match audio_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(samples) => {
                let rms = rms_level(&samples);
                if last_level.elapsed() >= Duration::from_millis(75) {
                    let _ = tx.send(DictateEvent::Level(rms));
                    last_level = Instant::now();
                }
                all_samples.extend(samples);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    drop(mic);
    for samples in audio_rx.try_iter() {
        all_samples.extend(samples);
    }

    if all_samples.len() < 1_600 {
        return Err("recording too short".into());
    }

    let _ = tx.send(DictateEvent::Status("Transcribing...".into()));
    let result = session
        .run(&all_samples, &RunOptions::default())
        .map_err(|e| format!("transcription failed: {e}"))?;

    let text = result.text.trim().to_string();
    if text.is_empty() {
        return Err("no speech detected".into());
    }
    let _ = tx.send(DictateEvent::Done(text));
    Ok(())
}

/// Transcribes raw 16 kHz mono signed 16-bit little-endian PCM.
pub fn transcribe_pcm16_file(path: &std::path::Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let samples: Vec<f32> = bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
        .collect();
    if samples.len() < 1_600 {
        return Err("recording too short".into());
    }
    let model_file = model_path();
    if !model_file.is_file() {
        download_model_file()?;
    }
    transcribe_cpp::disable_logging();
    let model = Model::load(&model_file)
        .map_err(|e| format!("failed to load model {}: {e}", model_file.display()))?;
    let threads = thread::available_parallelism().map_or(2, usize::from).min(4);
    let mut session = model
        .session_with(&SessionOptions {
            n_threads: threads as i32,
            ..SessionOptions::default()
        })
        .map_err(|e| format!("speech session failed: {e}"))?;
    let result = session
        .run(&samples, &RunOptions::default())
        .map_err(|e| format!("transcription failed: {e}"))?;
    let text = result.text.trim().to_string();
    if text.is_empty() {
        return Err("no speech detected".into());
    }
    Ok(text)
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
