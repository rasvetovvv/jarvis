use crate::{Shared, config::Settings, store::Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use reqwest::blocking::{Client, multipart};
use std::{
    io::Cursor,
    sync::{Arc, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

#[derive(Clone, serde::Serialize)]
pub struct VoiceProblem {
    pub kind: &'static str,
    pub message: String,
}
impl VoiceProblem {
    pub fn new(message: &str) -> Self {
        let lower = message.to_lowercase();
        let kind = if lower.contains("licens")
            || lower.contains("licenc")
            || lower.contains("ліценз")
        {
            "license"
        } else if lower.contains("409") && (lower.contains("model") || lower.contains("install")) {
            "models"
        } else if lower.contains("error sending request")
            || lower.contains("10061")
            || lower.contains("connection refused")
        {
            "connection"
        } else {
            "service"
        };
        Self {
            kind,
            message: message.to_string(),
        }
    }
}

fn client(settings: &Settings, seconds: u64) -> Result<Client> {
    settings.validate()?;
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(seconds))
        .build()
        .map_err(|e| e.to_string())
}
fn checked(response: reqwest::blocking::Response) -> Result<reqwest::blocking::Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let body = response.text().unwrap_or_default();
    let parsed = serde_json::from_str::<serde_json::Value>(&body).unwrap_or_default();
    Err(format!(
        "VoiceStudio {status}: {}",
        parsed["error"]["message"]
            .as_str()
            .or(parsed["detail"].as_str())
            .unwrap_or("Перевірте запущені моделі VoiceStudio.")
    ))
}
pub fn health(settings: &Settings) -> Result<()> {
    checked(
        client(settings, 3)?
            .get(format!(
                "{}/health",
                settings.voice_url.trim_end_matches('/')
            ))
            .send()
            .map_err(|e| e.to_string())?,
    )?;
    Ok(())
}
/// Whisper's native format. Sending it directly avoids a lossy server-side resample
/// and makes uploads 3x smaller than 48 kHz.
const ASR_RATE: u32 = 16_000;

/// Removes DC offset, low-pass + resamples to 16 kHz and normalizes loudness, so a
/// quiet or distant microphone reaches the recognizer at a usable level.
pub fn prepare_audio(audio: &[f32], rate: u32) -> Vec<f32> {
    if audio.is_empty() || rate == 0 {
        return Vec::new();
    }
    let mean = audio.iter().sum::<f32>() / audio.len() as f32;
    let centered: Vec<f32> = audio.iter().map(|v| v - mean).collect();
    let resampled = if rate == ASR_RATE {
        centered
    } else {
        let ratio = rate as f64 / ASR_RATE as f64;
        let out_len = (centered.len() as f64 / ratio) as usize;
        // Box filter over the source span of each output sample (anti-aliasing when
        // downsampling), linear interpolation when upsampling.
        let half = (ratio / 2.0).max(0.5);
        (0..out_len)
            .map(|i| {
                let center = i as f64 * ratio;
                if ratio > 1.0 {
                    let start = (center - half).max(0.0) as usize;
                    let end = ((center + half) as usize + 1).min(centered.len());
                    let span = &centered[start..end.max(start + 1).min(centered.len())];
                    span.iter().sum::<f32>() / span.len().max(1) as f32
                } else {
                    let j = center as usize;
                    let t = (center - j as f64) as f32;
                    let a = centered[j.min(centered.len() - 1)];
                    let b = centered[(j + 1).min(centered.len() - 1)];
                    a + (b - a) * t
                }
            })
            .collect()
    };
    let peak = resampled.iter().fold(0f32, |m, v| m.max(v.abs()));
    let gain = if peak > 1e-4 { (0.9 / peak).clamp(1.0, 12.0) } else { 1.0 };
    resampled.iter().map(|v| (v * gain).clamp(-1.0, 1.0)).collect()
}

/// True when most words of a transcript come from what Jarvis is saying: the mic
/// picked up the speakers. A real interruption ("Джарвіс, стоп") has its own words.
/// Whisper on silence or noise often "transcribes" its own prompt (the vocabulary
/// list: "Steam, Discord, Instagram, Instagram, Instagram…") or loops one word.
/// Such text is not something the user said.
pub fn is_prompt_echo(text: &str, vocabulary: &str) -> bool {
    let words = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 2)
            .map(str::to_string)
            .collect()
    };
    let heard = words(text);
    if heard.len() < 3 {
        return false;
    }
    let mut counts = std::collections::HashMap::new();
    for w in &heard {
        *counts.entry(w.as_str()).or_insert(0usize) += 1;
    }
    let top = counts.values().copied().max().unwrap_or(0);
    if top >= 4 && top * 2 >= heard.len() {
        return true; // a looped word
    }
    let vocab = words(vocabulary);
    let from_prompt = heard.iter().filter(|w| vocab.contains(w)).count();
    from_prompt * 10 >= heard.len() * 7
}

pub fn is_echo(heard: &str, spoken: &str) -> bool {
    let words = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() > 2)
            .map(str::to_string)
            .collect()
    };
    let heard = words(heard);
    if heard.is_empty() || crate::actions::is_stop_command(&heard.join(" ")) {
        return false;
    }
    let spoken = words(spoken);
    let shared = heard.iter().filter(|w| spoken.contains(w)).count();
    shared * 10 >= heard.len() * 6
}

/// Short reactions that end a conversation rather than continue it.
pub fn is_acknowledgement(text: &str) -> bool {
    let t: String = text
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    [
        "ага", "ок", "окей", "добре", "зрозумів", "зрозуміла", "ясно", "так", "угу",
        "дякую", "спасибі", "супер", "клас", "топ", "ok", "okay", "thanks", "thank you",
        "спасибо", "понятно", "хорошо",
    ]
    .contains(&t.as_str())
}

/// Phrases Whisper invents on silence, breathing or background noise.
pub fn is_hallucination(text: &str) -> bool {
    let t: String = text
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    // Whole-utterance matches only: a real command that merely starts with «дякую»
    // continues with more words and is kept.
    t.is_empty()
        || [
            "дякую за перегляд",
            "дякую за увагу",
            "дякую",
            "продовження буде",
            "спасибо за просмотр",
            "продолжение следует",
            "thank you",
            "thanks for watching",
            "you",
            "bye",
        ]
        .contains(&t.as_str())
        || ["субтитр", "редактор субтитр", "subtitles by", "корректор "]
            .iter()
            .any(|p| t.starts_with(p))
}

pub fn transcribe(settings: &Settings, audio: &[f32], rate: u32) -> Result<String> {
    let audio = prepare_audio(audio, rate);
    let rate = ASR_RATE;
    let mut wav = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(
            &mut wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .map_err(|e| e.to_string())?;
        for &sample in &audio {
            writer
                .write_sample((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
                .map_err(|e| e.to_string())?;
        }
        writer.finalize().map_err(|e| e.to_string())?;
    }
    let bytes = wav.into_inner();
    let http = client(settings, 120)?;
    for attempt in 0..2 {
        let part = multipart::Part::bytes(bytes.clone())
            .file_name("command.wav")
            .mime_str("audio/wav")
            .map_err(|e| e.to_string())?;
        let mut form = multipart::Form::new()
            .part("file", part)
            .text("model", settings.stt_model.clone())
            .text("temperature", "0")
            .text("response_format", "verbose_json")
            .text("prompt", settings.speech_vocabulary.clone());
        if settings.stt_language != "auto" {
            form = form.text("language", settings.stt_language.clone());
        } else if attempt == 1 {
            form = form.text("language", "uk");
        }
        let response = checked(
            http.post(format!(
                "{}/v1/audio/transcriptions",
                settings.voice_url.trim_end_matches('/')
            ))
            .multipart(form)
            .send()
            .map_err(|e| e.to_string())?,
        )?;
        let value: serde_json::Value = response.json().map_err(|e| e.to_string())?;
        // Drop segments the model itself marks as probably-not-speech.
        let text = match value["segments"].as_array() {
            Some(segments) if !segments.is_empty() => segments
                .iter()
                .filter(|s| {
                    !(s["no_speech_prob"].as_f64().unwrap_or(0.0) > 0.6
                        && s["avg_logprob"].as_f64().unwrap_or(0.0) < -0.8)
                })
                .filter_map(|s| s["text"].as_str())
                .collect::<Vec<_>>()
                .join(" ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            _ => value["text"].as_str().unwrap_or("").trim().to_string(),
        };
        let language = value["language"].as_str().unwrap_or("").to_lowercase();
        if attempt == 0
            && settings.stt_language == "auto"
            && !text.is_empty()
            && !["uk", "en", "ukrainian", "english", ""].contains(&language.as_str())
        {
            continue;
        }
        return Ok(text);
    }
    Ok(String::new())
}
/// Longest clip sent to TTS. Local TTS models cap the generated duration, and longer
/// inputs come back with the last words missing, so clips stay short.
const MAX_CLIP_CHARS: usize = 200;
/// Very short clips are the least reliable for the local TTS model, so a short first
/// sentence is joined with the next one instead of being sent alone.
const MIN_FIRST_CLIP_CHARS: usize = 40;

/// Seconds of audible speech in a WAV (100 ms windows above a low RMS floor).
fn voiced_seconds(bytes: &[u8]) -> f32 {
    let Ok(mut reader) = hound::WavReader::new(Cursor::new(bytes)) else {
        return 0.0;
    };
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(|s| s.ok()).collect(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample.max(1) - 1)) as f32;
            reader
                .samples::<i32>()
                .filter_map(|s| s.ok())
                .map(|v| v as f32 / scale)
                .collect()
        }
    };
    let window = (spec.sample_rate as usize * spec.channels as usize / 10).max(1);
    let voiced = samples
        .chunks(window)
        .filter(|w| (w.iter().map(|v| v * v).sum::<f32>() / w.len() as f32).sqrt() > 0.02)
        .count();
    voiced as f32 / 10.0
}
/// A clip is usable when it contains roughly as much speech as the text needs
/// (a broken generation is near-silent).
fn speech_complete(bytes: &[u8], text: &str) -> bool {
    let needed = (text.chars().filter(|c| c.is_alphanumeric()).count() as f32 * 0.03).max(0.3);
    voiced_seconds(bytes) >= needed
}

fn speech_chunks(text: &str) -> Vec<String> {
    let cleaned = regex::Regex::new(r"https?://\S+|[`*#]")
        .unwrap()
        .replace_all(text, "");
    let normalized = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut remaining = normalized.as_str();
    let mut chunks = Vec::new();
    while !remaining.is_empty() {
        let limit = remaining
            .char_indices()
            .nth(MAX_CLIP_CHARS)
            .map(|(i, _)| i);
        // The first clip is only the first sentence: it is synthesized quickly, so the
        // voice starts sooner while the rest is prepared during playback.
        let first_sentence = chunks.is_empty().then(|| {
            remaining
                .char_indices()
                .filter(|(_, c)| ".!?…".contains(*c))
                .map(|(i, c)| i + c.len_utf8())
                .find(|&i| remaining[..i].chars().count() >= MIN_FIRST_CLIP_CHARS)
                .filter(|&i| i < remaining.len() && limit.is_none_or(|l| i <= l))
        });
        let end = if let Some(Some(end)) = first_sentence {
            end
        } else if let Some(limit) = limit {
            let prefix = &remaining[..limit];
            prefix
                .char_indices()
                .filter(|(_, c)| ".!?…".contains(*c))
                .map(|(i, c)| i + c.len_utf8())
                .rfind(|&i| i >= limit / 3)
                .or_else(|| {
                    // No sentence end: split after a comma/semicolon/dash, then at a space.
                    prefix
                        .char_indices()
                        .filter(|(_, c)| ",;:—".contains(*c))
                        .map(|(i, c)| i + c.len_utf8())
                        .rfind(|&i| i >= limit / 3)
                })
                .or_else(|| prefix.rfind(char::is_whitespace))
                .filter(|&i| i > 0)
                .unwrap_or(limit)
        } else {
            remaining.len()
        };
        chunks.push(remaining[..end].trim().to_string());
        remaining = remaining[end..].trim_start();
    }
    chunks
}

// Keep short silence around the clip in the actual WAV: a lead-in, because many
// output devices (Bluetooth, power-saving codecs) wake up and swallow the first
// syllable, and a tail so the device finishes the last syllable before the next
// clip starts. The buffer stays alive for the entire synchronous PlaySound call.
fn pad_wav(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    let mut output = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut output, spec).map_err(|e| e.to_string())?;
    let tail = spec.sample_rate as usize * spec.channels as usize / 4;
    let lead = spec.sample_rate as usize * spec.channels as usize / 5; // 200 ms
    match spec.sample_format {
        hound::SampleFormat::Float => {
            for _ in 0..lead {
                writer.write_sample(0f32).map_err(|e| e.to_string())?;
            }
            for sample in reader.samples::<f32>() {
                writer
                    .write_sample(sample.map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            }
            for _ in 0..tail {
                writer.write_sample(0f32).map_err(|e| e.to_string())?;
            }
        }
        hound::SampleFormat::Int => {
            for _ in 0..lead {
                writer.write_sample(0i32).map_err(|e| e.to_string())?;
            }
            for sample in reader.samples::<i32>() {
                writer
                    .write_sample(sample.map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            }
            for _ in 0..tail {
                writer.write_sample(0i32).map_err(|e| e.to_string())?;
            }
        }
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok(output.into_inner())
}

/// Wireless headsets (this PC: Logitech G733) and many laptop codecs power down the
/// moment audio stops and wake up late, swallowing the start of the next clip. Each
/// sentence is a separate clip with a pause while the next one is synthesized, so
/// every sentence lost its beginning. While Jarvis speaks (and shortly after), a
/// silent output stream keeps the device awake.
fn keep_output_awake(for_how_long: Duration) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    static UNTIL: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    {
        let mut until = UNTIL.lock().unwrap();
        let wanted = Instant::now() + for_how_long;
        if until.is_none_or(|u| u < wanted) {
            *until = Some(wanted);
        }
    }
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let mut stream: Option<cpal::Stream> = None;
        loop {
            let awake = UNTIL.lock().unwrap().is_some_and(|u| Instant::now() < u);
            if awake && stream.is_none() {
                stream = (|| {
                    let device = cpal::default_host().default_output_device()?;
                    let config = device.default_output_config().ok()?;
                    let error = |e| eprintln!("Keep-awake stream: {e}");
                    let s = match config.sample_format() {
                        cpal::SampleFormat::F32 => device.build_output_stream(
                            &config.into(),
                            |data: &mut [f32], _| data.fill(0.0),
                            error,
                            None,
                        ),
                        cpal::SampleFormat::I16 => device.build_output_stream(
                            &config.into(),
                            |data: &mut [i16], _| data.fill(0),
                            error,
                            None,
                        ),
                        cpal::SampleFormat::U16 => device.build_output_stream(
                            &config.into(),
                            |data: &mut [u16], _| data.fill(32768),
                            error,
                            None,
                        ),
                        _ => return None,
                    }
                    .ok()?;
                    s.play().ok()?;
                    Some(s)
                })();
            } else if !awake && stream.is_some() {
                stream = None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

pub fn speak(state: &Shared, text: &str, epoch: u64) -> Result<()> {
    speak_inner(state, Box::new(speech_chunks(text).into_iter()), text, epoch, None)
}
pub fn speak_status(state: &Shared, text: &str, epoch: u64, generation: u64) -> Result<()> {
    speak_inner(
        state,
        Box::new(speech_chunks(text).into_iter()),
        text,
        epoch,
        Some(generation),
    )
}

/// Cuts streamed model text into speakable pieces: at a sentence end (or a line
/// break) once at least 40 characters are collected, so speech can start while the
/// model is still writing the rest of the answer.
#[derive(Default)]
pub struct SentenceBuffer {
    text: String,
}
impl SentenceBuffer {
    pub fn push(&mut self, delta: &str) -> Option<String> {
        self.text.push_str(delta);
        let mut cut = None;
        for (i, c) in self.text.char_indices() {
            if !(".!?…".contains(c) || c == '\n') {
                continue;
            }
            let end = i + c.len_utf8();
            let next = self.text[end..].chars().next();
            if (c == '\n' || next.is_some_and(char::is_whitespace))
                && self.text[..end].trim().chars().count() >= MIN_FIRST_CLIP_CHARS
            {
                cut = Some(end);
            }
        }
        let end = cut?;
        let piece: String = self.text.drain(..end).collect();
        Some(piece)
    }
    pub fn finish(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.text);
        (!rest.trim().is_empty()).then_some(rest)
    }
}

/// The final answer spoken while it is being generated.
pub struct SpeechStream {
    tx: mpsc::Sender<String>,
    buffer: SentenceBuffer,
    pushed: bool,
}
impl SpeechStream {
    pub fn push(&mut self, delta: &str) {
        self.pushed = true;
        if let Some(piece) = self.buffer.push(delta) {
            let _ = self.tx.send(piece);
        }
    }
    /// Sends what is left. If the model sent no deltas, the whole answer is spoken.
    pub fn finish(mut self, answer: &str) {
        if !self.pushed {
            let _ = self.tx.send(answer.to_string());
        } else if let Some(rest) = self.buffer.finish() {
            let _ = self.tx.send(rest);
        }
    }
}
pub fn speak_stream(state: Arc<Shared>, epoch: u64) -> SpeechStream {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let reader = state.clone();
        // Pieces arrive while the model writes; stop waiting once cancelled.
        let pieces = std::iter::from_fn(move || {
            loop {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(piece) => {
                        reader.speaking_text.lock().unwrap().push_str(&piece);
                        return Some(piece);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if reader.cancel_epoch.load(Ordering::SeqCst) != epoch {
                            return None;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                }
            }
        })
        .flat_map(|piece| speech_chunks(&piece));
        if let Err(error) = speak_inner(&state, Box::new(pieces), "", epoch, None) {
            state.event("voice_error", serde_json::json!(error));
        }
    });
    SpeechStream {
        tx,
        buffer: SentenceBuffer::default(),
        pushed: false,
    }
}

fn speak_inner(
    state: &Shared,
    chunks: Box<dyn Iterator<Item = String> + Send + '_>,
    text: &str,
    epoch: u64,
    status: Option<u64>,
) -> Result<()> {
    let current = || {
        state.cancel_epoch.load(Ordering::SeqCst) == epoch
            && status.is_none_or(|g| state.progress_epoch.load(Ordering::SeqCst) == g)
    };
    let _serial = state.speech_lock.lock().unwrap();
    if !current() {
        return Ok(());
    }
    state
        .progress_speaking
        .store(status.is_some(), Ordering::SeqCst);
    state.speaking.store(true, Ordering::SeqCst);
    keep_output_awake(Duration::from_secs(5));
    *state.speaking_text.lock().unwrap() = text.to_string();
    state.event("voice_phase", serde_json::json!("preparing"));
    let result = (|| {
        let settings = state.settings.read().unwrap().clone();
        let http = client(&settings, 180)?;
        // Pipeline: the producer synthesizes clip N+1 while clip N plays. The channel
        // holds at most one finished clip, so cancellation never leaves a long backlog.
        let (tx, rx) = mpsc::sync_channel::<Result<Vec<u8>>>(1);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                for chunk in chunks {
                    if !current() {
                        break;
                    }
                    let clip = (|| -> Result<Option<Vec<u8>>> {
                        let _inference = state.audio_lock.lock().unwrap();
                        if !current() {
                            return Ok(None);
                        }
                        // Same quality for comments and answers: 8 steps garbled short
                        // phrases. The local model sometimes returns near-silence for a
                        // short phrase with one seed and speaks it fine with another, so
                        // a silent clip is regenerated instead of played.
                        let mut fallback = None;
                        for seed in [42, 7, 1234] {
                            if !current() {
                                return Ok(None);
                            }
                            let response = checked(http.post(format!("{}/v1/audio/speech", settings.voice_url.trim_end_matches('/')))
                                .json(&serde_json::json!({"model":settings.tts_model,"voice":settings.voice,"input":chunk,"language":"uk","response_format":"wav","speed":settings.speech_speed,"seed":seed,"num_step":16}))
                                .send().map_err(|e|e.to_string())?)?;
                            let bytes = response.bytes().map_err(|e| e.to_string())?;
                            if speech_complete(&bytes, &chunk) {
                                return Ok(Some(pad_wav(&bytes)?));
                            }
                            fallback.get_or_insert(bytes);
                        }
                        // Never play a broken clip: an empty status comment is skipped,
                        // an answer clip is played as the model gave it.
                        match (status, fallback) {
                            (None, Some(bytes)) => Ok(Some(pad_wav(&bytes)?)),
                            // Empty clip = skip it and continue with the next one.
                            _ => Ok(Some(Vec::new())),
                        }
                    })();
                    match clip {
                        Ok(Some(bytes)) => {
                            if tx.send(Ok(bytes)).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(error) => {
                            let _ = tx.send(Err(error));
                            break;
                        }
                    }
                }
            });
            for clip in rx {
                let bytes = clip?;
                if !current() {
                    break;
                }
                if bytes.is_empty() {
                    continue;
                }
                state.event("voice_phase", serde_json::json!("playing"));
                // Covers this clip plus the pause while the next one is synthesized.
                keep_output_awake(Duration::from_secs(15));
                let ok = unsafe {
                    windows_sys::Win32::Media::Audio::PlaySoundW(
                        bytes.as_ptr().cast(),
                        std::ptr::null_mut(),
                        windows_sys::Win32::Media::Audio::SND_MEMORY
                            | windows_sys::Win32::Media::Audio::SND_NODEFAULT,
                    )
                };
                if ok == 0 && state.cancel_epoch.load(Ordering::SeqCst) == epoch {
                    return Err("Windows не змогла відтворити аудіо VoiceStudio.".into());
                }
            }
            Ok(())
        })
    })();
    std::thread::sleep(Duration::from_millis(120));
    // Stay awake a little after the answer too: follow-ups and the next sentence.
    keep_output_awake(Duration::from_millis(1500));
    state.speaking.store(false, Ordering::SeqCst);
    state.progress_speaking.store(false, Ordering::SeqCst);
    state.event("voice_phase", serde_json::json!("idle"));
    // A finished (not interrupted) answer opens a short window to just keep talking.
    let seconds = state.settings.read().unwrap().follow_up_seconds;
    if result.is_ok()
        && status.is_none()
        && seconds > 0
        && state.cancel_epoch.load(Ordering::SeqCst) == epoch
    {
        *state.follow_up_until.lock().unwrap() =
            Some(Instant::now() + Duration::from_secs(seconds as u64));
        if state.listening.load(Ordering::SeqCst) {
            state.event("mic_status", serde_json::json!("Слухаю продовження…"));
        }
    }
    if result.is_ok() {
        state.event("voice_ok", serde_json::Value::Null);
    }
    result
}
pub fn stop_audio() {
    unsafe {
        windows_sys::Win32::Media::Audio::PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
    }
}

pub fn extract_command(text: &str, words: &[String], armed: bool) -> (Option<String>, bool) {
    let pattern = format!(
        r"(?i)(?:^|[^\p{{L}}\p{{N}}_])({})(?:$|[^\p{{L}}\p{{N}}_])",
        words
            .iter()
            .map(|s| regex::escape(s.trim()))
            .collect::<Vec<_>>()
            .join("|")
    );
    if let Ok(regex) = regex::Regex::new(&pattern)
        && let Some(m) = regex.captures(text).and_then(|c| c.get(1))
    {
        let command = text[m.end()..]
            .trim_matches(|c: char| c.is_whitespace() || ",.!?:;—-".contains(c))
            .to_string();
        return if command.is_empty() {
            (None, true)
        } else {
            (Some(command), false)
        };
    }
    if armed && !text.trim().is_empty() {
        (Some(text.trim().to_string()), false)
    } else {
        (None, false)
    }
}

/// Speech detector without external models. Plain loudness let fans, mains hum,
/// music and keyboard clicks start phrases (Whisper then "hears" its vocabulary on
/// noise) and cut quiet word endings. Here:
/// * a 250–3500 Hz band-pass keeps the speech band and drops hum and rumble;
/// * an adaptive noise floor turns steady background (fan, cooler) into "silence",
///   so speech must stand out from the room, not only exceed a fixed level;
/// * a phrase starts after 2 of the last 4 frames (≈60 ms) are speech, so a single
///   click does not open one; inside a phrase softer speech still counts.
pub struct SpeechDetector {
    rate: f32,
    high_pass: (f32, f32),
    low_pass: f32,
    noise: f32,
    recent: std::collections::VecDeque<bool>,
}
impl SpeechDetector {
    /// 30 ms frames.
    pub fn frame_len(rate: u32) -> usize {
        (rate as usize * 30 / 1000).max(1)
    }
    pub fn new(rate: u32) -> Self {
        Self {
            rate: rate.max(8000) as f32,
            high_pass: (0.0, 0.0),
            low_pass: 0.0,
            noise: 0.0,
            recent: std::collections::VecDeque::new(),
        }
    }
    /// RMS of the frame inside the speech band.
    fn band_rms(&mut self, frame: &[f32]) -> f32 {
        let dt = 1.0 / self.rate;
        let rc_high = 1.0 / (std::f32::consts::TAU * 250.0);
        let rc_low = 1.0 / (std::f32::consts::TAU * 3500.0);
        let a_high = rc_high / (rc_high + dt);
        let a_low = dt / (rc_low + dt);
        let mut sum = 0.0;
        for &x in frame {
            // Two cascaded one-pole high-pass filters (steeper hum rejection).
            let (prev_x, prev_y) = self.high_pass;
            let y1 = a_high * (prev_y + x - prev_x);
            self.high_pass = (x, y1);
            self.low_pass += a_low * (y1 - self.low_pass);
            sum += self.low_pass * self.low_pass;
        }
        (sum / frame.len().max(1) as f32).sqrt()
    }
    pub fn is_speech(&mut self, frame: &[f32], threshold: f32, in_phrase: bool) -> bool {
        if frame.is_empty() {
            return false;
        }
        let level = self.band_rms(frame);
        // Noise floor: follows quiet levels quickly, rises slowly (~3 s), and does not
        // learn from loud speech frames.
        if self.noise == 0.0 {
            self.noise = level.min(threshold * 0.5);
        } else if level < self.noise {
            self.noise += (level - self.noise) * 0.3;
        } else if level < self.noise * 4.0 || level < threshold * 0.5 {
            self.noise += (level - self.noise) * 0.01;
        }
        let floor = self.noise * if in_phrase { 2.0 } else { 3.0 };
        let absolute = threshold * if in_phrase { 0.35 } else { 0.6 };
        let speech = level >= floor.max(absolute);
        self.recent.push_back(speech);
        if self.recent.len() > 4 {
            self.recent.pop_front();
        }
        if in_phrase {
            speech
        } else {
            self.recent.iter().filter(|v| **v).count() >= 2
        }
    }
}

pub const MIC_STALLED: &str =
    "Мікрофон перестав надсилати звук. Перепідключаю, перевірте пристрій Windows.";

pub fn listen(state: Arc<Shared>, epoch: u64) {
    let worker = state.clone();
    std::thread::spawn(move || {
        let result = listen_inner(worker.clone(), epoch);
        if worker.mic_epoch.load(Ordering::SeqCst) == epoch {
            worker.listening.store(false, Ordering::SeqCst);
            worker.event("listening", serde_json::json!(false));
            if let Err(error) = result {
                worker.event("voice_error", serde_json::json!(error));
            }
        }
    });
}
fn listen_inner(state: Arc<Shared>, epoch: u64) -> Result<()> {
    health(&state.settings.read().unwrap())?;
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(60);
    let (rate_tx, rate_rx) = mpsc::channel();
    let capture = state.clone();
    std::thread::spawn(move || {
        let result = capture_stream(&capture, epoch, tx, rate_tx);
        if let Err(error) = result {
            capture.event("voice_error", serde_json::json!(error));
        }
    });
    let rate = rate_rx
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "Мікрофон недоступний. Перевірте пристрій Windows та дозвіл на мікрофон.")?;
    state.event("mic_status", serde_json::json!("Слухаю «Джарвіс»"));
    let mut phrase: Vec<f32> = Vec::new();
    let mut pre_roll: Vec<f32> = Vec::new();
    let mut voiced = 0usize;
    let mut silence = 0usize;
    let mut armed_until = Instant::now();
    let mut last_audio = Instant::now();
    let mut failures = 0u32;
    let mut detector = SpeechDetector::new(rate);
    let frame_len = SpeechDetector::frame_len(rate);
    let mut pending: Vec<f32> = Vec::new();
    while state.listening.load(Ordering::SeqCst) && state.mic_epoch.load(Ordering::SeqCst) == epoch
    {
        // Device buffers have arbitrary sizes; the detector works on 30 ms frames.
        if pending.len() < frame_len {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(v) => {
                    last_audio = Instant::now();
                    pending.extend_from_slice(&v);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // A device that was unplugged or taken over stops calling back silently.
                    if last_audio.elapsed() > Duration::from_secs(8) {
                        return Err(MIC_STALLED.into());
                    }
                }
                Err(_) => return Err(MIC_STALLED.into()),
            }
            continue;
        }
        let samples: Vec<f32> = pending.drain(..frame_len).collect();
        if samples.is_empty() {
            continue;
        }
        let threshold = state.settings.read().unwrap().voice_threshold;
        // Hysteresis lives in the detector: once a phrase started, softer speech still
        // counts, so quiet word endings and short pauses do not end the phrase.
        let active = detector.is_speech(&samples, threshold, !phrase.is_empty());
        if phrase.is_empty() {
            pre_roll.extend_from_slice(&samples);
            let max = rate as usize / 2; // 500 ms: keeps the soft onset of «Джарвіс»
            if pre_roll.len() > max {
                pre_roll.drain(..pre_roll.len() - max);
            }
            if !active {
                continue;
            }
            phrase.append(&mut pre_roll);
        } else {
            phrase.extend_from_slice(&samples);
        }
        if active {
            voiced += samples.len();
            silence = 0;
        } else {
            silence += samples.len();
        }
        if silence
            < (rate as usize * state.settings.read().unwrap().speech_pause_ms as usize / 1000)
            && phrase.len() < rate as usize * 25
        {
            continue;
        }
        let settings = state.settings.read().unwrap().clone();
        if voiced > rate as usize / 4 {
            let was_speaking = state.speaking.load(Ordering::SeqCst);
            state.event("mic_status", serde_json::json!("Розпізнаю локально…"));
            let text = {
                let _serial = state.audio_lock.lock().unwrap();
                transcribe(&settings, &phrase, rate)
            };
            let text = match text {
                Ok(text) => {
                    failures = 0;
                    text
                }
                // One slow or failed request must not switch the microphone off:
                // drop this phrase and keep listening, give up only on repeated errors.
                Err(error) => {
                    failures += 1;
                    let fatal = failures >= 3 || VoiceProblem::new(&error).kind != "service";
                    if fatal {
                        return Err(error);
                    }
                    state.event(
                        "notice",
                        serde_json::json!("Не вдалося розпізнати фразу. Повторіть, будь ласка."),
                    );
                    state.event("mic_status", serde_json::json!("Слухаю «Джарвіс»"));
                    phrase.clear();
                    voiced = 0;
                    silence = 0;
                    while rx.try_recv().is_ok() {}
                    pending.clear();
                    continue;
                }
            };
            state.event("voice_ok", serde_json::Value::Null);
            if state.mic_epoch.load(Ordering::SeqCst) != epoch
                || !state.listening.load(Ordering::SeqCst)
            {
                break;
            }
            let addressed = {
                let (command, wake_only) = extract_command(&text, &settings.wake_words, false);
                command.is_some() || wake_only
            };
            let echo = was_speaking
                && !addressed
                && is_echo(&text, &state.speaking_text.lock().unwrap());
            if is_hallucination(&text) || is_prompt_echo(&text, &settings.speech_vocabulary) || echo {
                pending.clear();
                phrase.clear();
                voiced = 0;
                silence = 0;
                state.event(
                    "mic_status",
                    serde_json::json!(if Instant::now() < armed_until {
                        "Слухаю команду…"
                    } else {
                        "Слухаю «Джарвіс»"
                    }),
                );
                continue;
            }
            if crate::actions::is_stop_command(&text) {
                state.user_stop();
                phrase.clear();
                voiced = 0;
                silence = 0;
                while rx.try_recv().is_ok() {}
                pending.clear();
                continue;
            }
            let follow_up = !was_speaking
                && state
                    .follow_up_until
                    .lock()
                    .unwrap()
                    .is_some_and(|t| Instant::now() < t);
            let (mut command, armed) = extract_command(
                &text,
                &settings.wake_words,
                (!was_speaking && Instant::now() < armed_until) || follow_up,
            );
            // Without the wake word, "ага", "ок", "добре" are reactions, not commands.
            if follow_up
                && Instant::now() >= armed_until
                && command.as_deref().is_some_and(is_acknowledgement)
                && !extract_command(&text, &settings.wake_words, false).0.is_some()
            {
                command = None;
            }
            if command.is_some() {
                *state.follow_up_until.lock().unwrap() = None;
            }
            armed_until = if armed {
                Instant::now() + Duration::from_secs(15)
            } else {
                Instant::now()
            };
            if let Some(command) = command {
                state.event("heard", serde_json::json!(command));
                Shared::submit(state.clone(), command);
            }
            state.event(
                "mic_status",
                serde_json::json!(if armed {
                    "Слухаю команду…"
                } else {
                    "Слухаю «Джарвіс»"
                }),
            );
            while rx.try_recv().is_ok() {}
            pending.clear();
        }
        phrase.clear();
        voiced = 0;
        silence = 0;
    }
    Ok(())
}
/// Opens a device as a mono f32 stream into `tx`. For an output device this is WASAPI
/// loopback: it records what the PC is playing (a call, a lesson, a video).
fn mono_stream(
    device: &cpal::Device,
    format: cpal::SupportedStreamConfig,
    tx: mpsc::SyncSender<Vec<f32>>,
) -> Result<cpal::Stream> {
    let channels = format.channels() as usize;
    let error = |e| eprintln!("Audio stream: {e}");
    let stream = match format.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &format.into(),
            move |data: &[f32], _| {
                let mono = data
                    .chunks(channels)
                    .map(|f| f.iter().sum::<f32>() / channels as f32)
                    .collect();
                let _ = tx.try_send(mono);
            },
            error,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &format.into(),
            move |data: &[i16], _| {
                let mono = data
                    .chunks(channels)
                    .map(|f| f.iter().map(|v| *v as f32 / 32768.0).sum::<f32>() / channels as f32)
                    .collect();
                let _ = tx.try_send(mono);
            },
            error,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            &format.into(),
            move |data: &[u16], _| {
                let mono = data
                    .chunks(channels)
                    .map(|f| {
                        f.iter()
                            .map(|v| (*v as f32 - 32768.0) / 32768.0)
                            .sum::<f32>()
                            / channels as f32
                    })
                    .collect();
                let _ = tx.try_send(mono);
            },
            error,
            None,
        ),
        _ => return Err("Непідтримуваний формат аудіо.".into()),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}
fn capture_stream(
    state: &Shared,
    epoch: u64,
    tx: mpsc::SyncSender<Vec<f32>>,
    rate_tx: mpsc::Sender<u32>,
) -> Result<()> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("Не знайдено мікрофон.")?;
    let format = device.default_input_config().map_err(|e| e.to_string())?;
    let rate = format.sample_rate().0;
    let stream = mono_stream(&device, format, tx)?;
    let _ = rate_tx.send(rate);
    while state.listening.load(Ordering::SeqCst) && state.mic_epoch.load(Ordering::SeqCst) == epoch
    {
        std::thread::sleep(Duration::from_millis(80));
    }
    drop(stream);
    Ok(())
}
/// Records the PC's sound output until `running` returns false.
pub fn capture_loopback(
    running: &dyn Fn() -> bool,
    tx: mpsc::SyncSender<Vec<f32>>,
    rate_tx: mpsc::Sender<u32>,
) -> Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("Не знайдено пристрій виведення звуку.")?;
    let format = device.default_output_config().map_err(|e| e.to_string())?;
    let rate = format.sample_rate().0;
    let stream = mono_stream(&device, format, tx)?;
    let _ = rate_tx.send(rate);
    while running() {
        std::thread::sleep(Duration::from_millis(80));
    }
    drop(stream);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_ukrainian_reply_is_chunked_without_dropping_the_end() {
        let text = format!(
            "{}Контрольна остання фраза.",
            "Це довга відповідь українською. ".repeat(90)
        );
        let chunks = speech_chunks(&text);
        assert!(chunks.len() > 3);
        assert!(chunks.iter().all(|c| c.chars().count() <= MAX_CLIP_CHARS));
        assert_eq!(chunks.join(" "), text.trim());
        assert!(
            chunks
                .last()
                .unwrap()
                .ends_with("Контрольна остання фраза.")
        );
        assert!(speech_chunks("  **  https://example.com  ").is_empty());
    }
    fn wav(samples: &[f32]) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        let mut w = hound::WavWriter::new(&mut out, hound::WavSpec { channels: 1, sample_rate: 8000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
        for s in samples {
            w.write_sample((s * 32767.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        out.into_inner()
    }
    #[test]
    fn near_silent_generations_are_rejected() {
        let silent = wav(&vec![0.001; 8000 * 2]);
        let speech: Vec<f32> = (0..8000 * 2).map(|i| 0.2 * (i as f32 * 0.05).sin()).collect();
        assert!(!speech_complete(&silent, "Відкриваю калькулятор."));
        assert!(speech_complete(&wav(&speech), "Відкриваю калькулятор."));
    }
    #[test]
    fn audio_is_resampled_to_16k_centered_and_normalized() {
        let rate = 48_000;
        let quiet: Vec<f32> = (0..rate)
            .map(|i| 0.2 + 0.1 * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin())
            .collect();
        let out = prepare_audio(&quiet, rate as u32);
        assert!((out.len() as i64 - 16_000).abs() <= 1);
        let mean = out.iter().sum::<f32>() / out.len() as f32;
        assert!(mean.abs() < 0.01, "DC offset removed: {mean}");
        let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.5 && peak <= 1.0, "quiet input amplified: {peak}");
        assert!(prepare_audio(&[], 48_000).is_empty());
    }
    #[test]
    fn own_voice_from_speakers_is_ignored_but_interruptions_are_not() {
        let spoken = "Калькулятор відкрито. Можете рахувати, я поруч.";
        assert!(is_echo("калькулятор відкрито можете рахувати", spoken));
        assert!(!is_echo("відкрий браузер і знайди погоду", spoken));
        assert!(!is_echo("стоп", spoken));
    }
    #[test]
    fn vocabulary_echo_and_looped_words_are_not_commands() {
        let vocabulary = Settings::default().speech_vocabulary;
        assert!(is_prompt_echo(
            "Steam, Discord, Instagram, Google Chrome, Instagram, Instagram, Instagram, Instagram",
            &vocabulary
        ));
        assert!(is_prompt_echo("так так так так так", &vocabulary));
        assert!(!is_prompt_echo("Джарвіс, відкрий Steam", &vocabulary));
        assert!(!is_prompt_echo("відкрий Discord і Instagram у браузері", &vocabulary));
        assert!(!is_prompt_echo("Steam Discord", &vocabulary), "too short to judge");
    }
    #[test]
    fn follow_up_ignores_reactions_but_takes_real_requests() {
        assert!(is_acknowledgement("Ага."));
        assert!(is_acknowledgement("Дякую!"));
        assert!(!is_acknowledgement("а тепер відкрий браузер"));
        assert_eq!(
            extract_command("а скільки зараз градусів", &Settings::default().wake_words, true).0,
            Some("а скільки зараз градусів".into())
        );
    }
    #[test]
    fn whisper_noise_phrases_are_ignored_but_commands_are_not() {
        for text in ["Дякую за перегляд!", "Субтитри зроблені спільнотою", "Thank you.", "  "] {
            assert!(is_hallucination(text), "{text}");
        }
        for text in ["Джарвіс, дякую, відкрий браузер", "Дякую за допомогу з кодом, Джарвіс"] {
            assert!(!is_hallucination(text), "{text}");
        }
    }
    #[test]
    fn first_sentence_is_its_own_clip_for_a_faster_start() {
        let chunks = speech_chunks("Готово. Калькулятор відкрито, можна рахувати.");
        assert_eq!(chunks, ["Готово. Калькулятор відкрито, можна рахувати."]);
        let chunks = speech_chunks("Калькулятор відкрито. Можна рахувати далі.");
        assert_eq!(chunks, ["Калькулятор відкрито. Можна рахувати далі."], "short first sentence is joined");
        let chunks = speech_chunks("Процесор зараз завантажений на двадцять один відсоток. Пам’ять у нормі, диск вільний.");
        assert_eq!(chunks.len(), 2, "{chunks:?}");
        assert_eq!(speech_chunks("Одне речення."), ["Одне речення."]);
        let long = format!("{}, {}", "слово ".repeat(20).trim(), "інше ".repeat(40));
        let chunks = speech_chunks(&long);
        assert!(chunks[0].ends_with(','), "splits at a comma, not mid-phrase: {chunks:?}");
    }
    #[test]
    fn wav_padding_preserves_all_samples_and_adds_a_silent_tail() {
        let mut input = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(
            &mut input,
            hound::WavSpec {
                channels: 1,
                sample_rate: 8000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for value in [11i16, -22, 33] {
            writer.write_sample(value).unwrap();
        }
        writer.finalize().unwrap();
        let padded = pad_wav(input.get_ref()).unwrap();
        let mut reader = hound::WavReader::new(Cursor::new(padded)).unwrap();
        let samples: Vec<i16> = reader.samples().map(|s| s.unwrap()).collect();
        assert!(samples[..1600].iter().all(|&x| x == 0), "200 ms lead-in");
        assert_eq!(&samples[1600..1603], &[11, -22, 33]);
        assert_eq!(samples.len(), 1600 + 3 + 2000);
        assert!(samples[1603..].iter().all(|&x| x == 0));
    }
    #[test]
    fn model_and_license_errors_are_not_connection_failures() {
        assert_eq!(
            VoiceProblem::new("VoiceStudio 409 Conflict: No speech-to-text model is installed")
                .kind,
            "models"
        );
        assert_eq!(
            VoiceProblem::new("VoiceStudio 409 Conflict: model license acceptance required").kind,
            "license"
        );
        assert_eq!(
            VoiceProblem::new("error sending request for url (http://127.0.0.1:3900/health)").kind,
            "connection"
        );
        assert_eq!(
            VoiceProblem::new("VoiceStudio 429 Too Many Requests: capacity exhausted").kind,
            "service"
        );
    }
    #[test]
    fn ukrainian_wake_word_and_followup() {
        let words = Settings::default().wake_words;
        assert_eq!(
            extract_command("Джарвіс, відкрий браузер.", &words, false).0,
            Some("відкрий браузер".into())
        );
        assert_eq!(extract_command("Джарвіс", &words, false), (None, true));
        assert_eq!(
            extract_command("це звичайна розмова", &words, false),
            (None, false)
        );
        assert_eq!(
            extract_command("суперджарвіс", &words, false),
            (None, false)
        );
        assert_eq!(
            extract_command("нагадай про перерву", &words, true).0,
            Some("нагадай про перерву".into())
        );
    }
}
#[cfg(test)]
mod loopback_tests {
    #[test]
    #[ignore = "opens the real default output device in loopback mode"]
    fn loopback_capture_opens_on_the_default_output_device() {
        let (tx, rx) = std::sync::mpsc::sync_channel(400);
        let (rate_tx, rate_rx) = std::sync::mpsc::channel();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        let worker = std::thread::spawn(move || {
            super::capture_loopback(&|| std::time::Instant::now() < until, tx, rate_tx)
        });
        let rate = rate_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        worker.join().unwrap().unwrap();
        let buffers = rx.try_iter().count();
        println!("loopback rate {rate} Hz, buffers while idle/playing: {buffers}");
        assert!(rate >= 8000);
    }
}
#[cfg(test)]
mod roundtrip_tests {
    use super::*;
    #[test]
    #[ignore = "uses the real local VoiceStudio: TTS then ASR through Jarvis's pipeline"]
    fn speech_roundtrip_through_voicestudio() {
        let settings = Settings::load().unwrap();
        let phrase = "Джарвіс, відкрий калькулятор і постав таймер на п'ять хвилин.";
        let http = client(&settings, 180).unwrap();
        let started = Instant::now();
        let response = checked(
            http.post(format!("{}/v1/audio/speech", settings.voice_url.trim_end_matches('/')))
                .json(&serde_json::json!({"model":settings.tts_model,"voice":settings.voice,"input":phrase,"language":"uk","response_format":"wav","speed":settings.speech_speed,"seed":42,"num_step":16}))
                .send()
                .unwrap(),
        )
        .unwrap();
        let bytes = response.bytes().unwrap();
        println!("TTS {:?}", started.elapsed());
        let mut reader = hound::WavReader::new(Cursor::new(bytes.to_vec())).unwrap();
        let spec = reader.spec();
        let samples: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => reader.samples::<f32>().map(|s| s.unwrap()).collect(),
            hound::SampleFormat::Int => {
                let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
                reader.samples::<i32>().map(|s| s.unwrap() as f32 / scale).collect()
            }
        };
        let mono: Vec<f32> = samples
            .chunks(spec.channels as usize)
            .map(|f| f.iter().sum::<f32>() / f.len() as f32)
            .collect();
        println!("audio {:.2}s at {} Hz", mono.len() as f32 / spec.sample_rate as f32, spec.sample_rate);
        let started = Instant::now();
        let text = transcribe(&settings, &mono, spec.sample_rate).unwrap();
        println!("ASR {:?}: {text}", started.elapsed());
        let (command, _) = extract_command(&text, &settings.wake_words, false);
        println!("command: {command:?}");
        assert!(command.is_some(), "wake word recognized");
    }
}
#[cfg(test)]
mod vad_tests {
    use super::*;
    fn read(path: &str) -> (Vec<f32>, u32) {
        let mut reader = hound::WavReader::open(path).unwrap();
        let rate = reader.spec().sample_rate;
        (reader.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect(), rate)
    }
    fn speech_frames(samples: &[f32], rate: u32) -> (usize, usize) {
        let mut detector = SpeechDetector::new(rate);
        let len = SpeechDetector::frame_len(rate);
        let mut in_phrase = false;
        let mut speech = 0;
        let frames = samples.chunks_exact(len).count();
        for frame in samples.chunks_exact(len) {
            let s = detector.is_speech(frame, 0.012, in_phrase);
            in_phrase = s;
            speech += usize::from(s);
        }
        (speech, frames)
    }
    #[test]
    fn real_speech_is_detected_and_noise_or_hum_is_not() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../.cache/recognition-uk.wav");
        if !std::path::Path::new(path).exists() {
            return; // sample recordings are local-only
        }
        let (speech, rate) = read(path);
        let (voiced, frames) = speech_frames(&speech, rate);
        println!("speech: {voiced}/{frames} frames");
        assert!(voiced * 3 > frames, "most of a spoken phrase is speech");
        // Loud steady fan-like noise and a 50 Hz hum must not open a phrase.
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..rate * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                ((seed >> 16) as f32 / 32768.0 - 1.0) * 0.08
            })
            .collect();
        let hum: Vec<f32> = (0..rate * 3)
            .map(|i| 0.2 * (i as f32 * 50.0 * std::f32::consts::TAU / rate as f32).sin())
            .collect();
        let skip = rate as usize; // 1 s to learn a steady background
        let mut detector = SpeechDetector::new(rate);
        let len = SpeechDetector::frame_len(rate);
        let mut count = |signal: &[f32]| -> (usize, usize) {
            let mut on = 0;
            let mut total = 0;
            for (i, frame) in signal.chunks_exact(len).enumerate() {
                let s = detector.is_speech(frame, 0.012, false);
                if i * len >= skip {
                    on += usize::from(s);
                    total += 1;
                }
            }
            (on, total)
        };
        let (n, nf) = count(&noise);
        let (h, hf) = count(&hum);
        // Keyboard: 5 ms clicks every 150 ms on a quiet room.
        let clicks: Vec<f32> = (0..rate * 3)
            .map(|i| if (i % (rate * 15 / 100)) < rate / 200 { 0.3 * ((i * 7919 % 13) as f32 / 6.0 - 1.0) } else { 0.0005 })
            .collect();
        let (c, cf) = count(&clicks);
        println!("noise: {n}/{nf}, hum: {h}/{hf}, clicks: {c}/{cf}");
        assert!(c * 10 < cf, "keyboard clicks do not open a phrase");
        assert!(h * 10 < hf, "hum is not speech");
        // Speech right after the noise is still heard over that background.
        let mixed: Vec<f32> = speech.iter().zip(noise.iter().cycle()).map(|(s, n)| s + n * 0.3).collect();
        let (m, mf) = count(&mixed);
        println!("speech over noise: {m}/{mf}");
        assert!(m * 3 > mf);
    }
}
#[cfg(test)]
mod stream_tests {
    use super::*;
    #[test]
    fn streamed_text_is_cut_into_sentences_without_losing_anything() {
        let answer = "Процесор зараз завантажений на двадцять відсотків. Пам’ять у нормі, диск має достатньо місця. Можу стежити далі.";
        let mut buffer = SentenceBuffer::default();
        let mut pieces = Vec::new();
        // Model deltas arrive as small fragments.
        for delta in answer.split_inclusive(' ') {
            if let Some(piece) = buffer.push(delta) {
                pieces.push(piece);
            }
        }
        assert!(!pieces.is_empty(), "sentences go to speech before the answer ends");
        assert!(pieces[0].trim_end().ends_with("відсотків."));
        pieces.extend(buffer.finish());
        assert_eq!(pieces.concat(), answer);
        // A short first sentence waits for more text instead of becoming a fragile clip.
        let mut buffer = SentenceBuffer::default();
        assert_eq!(buffer.push("Готово. "), None);
        assert!(buffer.push("Калькулятор відкрито й можна рахувати. ").is_some());
    }
}
#[cfg(test)]
mod device_tests {
    use cpal::traits::{DeviceTrait, HostTrait};
    #[test]
    #[ignore = "prints the real default audio devices"]
    fn default_devices() {
        let host = cpal::default_host();
        let out = host.default_output_device().unwrap();
        let inp = host.default_input_device().unwrap();
        println!("output: {:?} {:?}", out.name(), out.default_output_config().map(|c| (c.sample_rate().0, c.channels())));
        println!("input: {:?} {:?}", inp.name(), inp.default_input_config().map(|c| (c.sample_rate().0, c.channels())));
    }
}
