use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, process::Command};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub model: String,
    pub effort: String,
    pub codex_path: String,
    pub voice_url: String,
    pub voice: String,
    pub speech_speed: f32,
    pub tts_model: String,
    pub stt_model: String,
    pub language: String,
    pub stt_language: String,
    pub speech_pause_ms: u32,
    pub auto_memory: bool,
    pub narrate_actions: bool,
    pub speech_vocabulary: String,
    pub wake_words: Vec<String>,
    pub listen_on_start: bool,
    pub speak_answers: bool,
    pub confirm_desktop: bool,
    pub allow_screenshots: bool,
    pub voice_threshold: f32,
    /// ChatGPT "Fast" service tier (priority): roughly 2× faster, uses more of the plan limit.
    pub fast_mode: bool,
    /// Simple commands (open calculator, volume, time, timers) run locally without GPT.
    pub quick_commands: bool,
    /// Built-in Codex web search: answers questions without driving the browser.
    pub web_search: bool,
    /// Speak results and comments of background tasks aloud.
    pub speak_tasks: bool,
    /// Warn about PC problems on its own (CPU, memory, disk, battery).
    pub pc_alerts: bool,
    /// Jarvis's own work (its Edge, apps it opens for itself) runs on a hidden desktop.
    pub jarvis_desktop: bool,
    /// Start hidden in the tray when the user signs in to Windows.
    pub start_with_windows: bool,
    /// After an answer, listen this many seconds for a follow-up without «Джарвіс» (0 = off).
    pub follow_up_seconds: u32,
    /// Start VoiceStudio automatically (on Jarvis's desktop) when the voice is offline.
    pub launch_voicestudio: bool,
    /// Small always-on-top status pill with live subtitles.
    pub show_hud: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: "gpt-6.1-sol".into(),
            effort: "medium".into(),
            codex_path: String::new(),
            voice_url: "http://127.0.0.1:3900".into(),
            voice: "default".into(),
            speech_speed: 0.84,
            tts_model: "tts-1".into(),
            stt_model: "whisper-1".into(),
            language: "uk".into(),
            stt_language: "auto".into(),
            speech_pause_ms: 1300,
            auto_memory: true,
            narrate_actions: true,
            speech_vocabulary: "Джарвіс, Jarvis, Steam, Discord, YouTube, SoundCloud, Instagram, Google Chrome, Spotify".into(),
            wake_words: vec![
                "джарвіс".into(),
                "джарвісе".into(),
                "джарвис".into(),
                "джервіс".into(),
                "jarvis".into(),
            ],
            listen_on_start: true,
            speak_answers: true,
            confirm_desktop: true,
            allow_screenshots: false,
            voice_threshold: 0.012,
            fast_mode: false,
            quick_commands: true,
            web_search: true,
            speak_tasks: true,
            pc_alerts: true,
            jarvis_desktop: true,
            start_with_windows: false,
            follow_up_seconds: 6,
            launch_voicestudio: true,
            show_hud: true,
        }
    }
}

pub fn directory() -> PathBuf {
    let root = std::env::var_os("JARVIS_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::data_local_dir()
                .expect("LocalAppData unavailable")
                .join("Jarvis")
        });
    fs::create_dir_all(&root).expect("Cannot create Jarvis data directory");
    root
}

impl Settings {
    pub fn load() -> Result<Self, String> {
        let path = directory().join("settings.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let settings: Self =
            serde_json::from_str(&content).map_err(|e| format!("Налаштування: {e}"))?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&self) -> Result<(), String> {
        let url = url::Url::parse(&self.voice_url).map_err(|e| e.to_string())?;
        if url.scheme() != "http"
            || !matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err("Потрібен локальний VoiceStudio: http://127.0.0.1:3900".into());
        }
        if self.model != "gpt-6.1-sol"
            || !matches!(self.effort.as_str(), "low" | "medium" | "high")
        {
            return Err("Модель — gpt-6.1-sol, режим — low, medium або high.".into());
        }
        if self.language != "uk" {
            return Err("Мова відповідей має бути uk (українська).".into());
        }
        if !matches!(self.stt_language.as_str(), "auto" | "uk" | "en") {
            return Err("Мова розпізнавання: auto, uk або en.".into());
        }
        if self.follow_up_seconds > 20 {
            return Err("Продовження розмови: 0–20 секунд.".into());
        }
        if !(600..=3000).contains(&self.speech_pause_ms) {
            return Err("Пауза завершення фрази: 600–3000 мс.".into());
        }
        if self.speech_vocabulary.chars().count() > 800 {
            return Err("Словник розпізнавання: до 800 символів.".into());
        }
        if self.wake_words.is_empty() || self.wake_words.iter().any(|w| w.trim().is_empty()) {
            return Err("Вкажіть слово активації.".into());
        }
        if !self.voice_threshold.is_finite() || !(0.001..=0.5).contains(&self.voice_threshold) {
            return Err("Поріг мікрофона: 0.001–0.5.".into());
        }
        if !self.speech_speed.is_finite() || !(0.5..=1.5).contains(&self.speech_speed) {
            return Err("Темп мовлення: 0.5–1.5. Звичайний темп — 1.".into());
        }
        Ok(())
    }

    pub fn save(&self) -> Result<(), String> {
        self.validate()?;
        let path = directory().join("settings.json");
        let temporary = path.with_extension("tmp");
        fs::write(
            &temporary,
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::rename(&temporary, path).map_err(|e| e.to_string())
    }
}

pub fn voicestudio_path() -> Option<PathBuf> {
    let base = dirs::data_local_dir()?;
    [
        base.join("Programs/VoiceStudio/VoiceStudio.exe"),
        base.join("Programs/voicestudio/VoiceStudio.exe"),
        PathBuf::from("C:/Program Files/VoiceStudio/VoiceStudio.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Adds or removes Jarvis in HKCU\...\Run (per user, no admin rights needed).
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut command = Command::new("reg.exe");
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        command.args([
            "add",
            KEY,
            "/v",
            "Jarvis",
            "/t",
            "REG_SZ",
            "/d",
            &format!("\"{}\" --tray", exe.display()),
            "/f",
        ]);
    } else {
        command.args(["delete", KEY, "/v", "Jarvis", "/f"]);
    }
    let output = hidden(&mut command).output().map_err(|e| e.to_string())?;
    // Deleting a value that does not exist is fine.
    if output.status.success() || !enabled {
        Ok(())
    } else {
        Err("Не вдалося увімкнути автозапуск Jarvis.".into())
    }
}

pub fn hidden(command: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x08000000)
}

pub fn codex_path(settings: &Settings) -> Result<PathBuf, String> {
    if !settings.codex_path.trim().is_empty() {
        let path = PathBuf::from(&settings.codex_path);
        return if path.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        {
            Ok(path)
        } else {
            Err("Шлях Codex має вказувати на codex.exe.".into())
        };
    }
    let package = hidden(Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command",
        "(Get-AppxPackage -Name OpenAI.Codex | Sort-Object Version -Descending | Select-Object -First 1).InstallLocation"]))
        .output().map_err(|e| e.to_string())?;
    let root = String::from_utf8_lossy(&package.stdout).trim().to_string();
    let desktop = PathBuf::from(&root).join("app/resources/codex.exe");
    if !root.is_empty() && desktop.is_file() {
        return Ok(desktop);
    }
    let local = dirs::data_local_dir()
        .unwrap_or_default()
        .join("Programs/OpenAI/Codex/bin/codex.exe");
    if local.is_file() {
        return Ok(local);
    }
    for folder in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = folder.join("codex.exe");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err("Не знайдено Codex. Установіть Codex або вкажіть codex.exe у налаштуваннях.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_voice_and_explicit_model_only() {
        let mut s = Settings::default();
        assert!(s.validate().is_ok());
        for invalid in [
            "https://example.com",
            "http://127.0.0.1.evil.com",
            "http://user@localhost:3900",
        ] {
            s.voice_url = invalid.into();
            assert!(s.validate().is_err());
        }
        s = Settings::default();
        s.effort = "low".into();
        assert!(s.validate().is_ok());
        s.effort = "minimal".into();
        assert!(s.validate().is_err());
    }
    #[test]
    fn speech_speed_defaults_for_existing_settings_and_rejects_invalid_values() {
        let mut s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.speech_speed, 0.84);
        assert!(!s.fast_mode && s.quick_commands);
        for speed in [0.0, 2.0, f32::NAN] {
            s.speech_speed = speed;
            assert!(s.validate().is_err());
        }
    }
}
#[cfg(test)]
mod autostart_tests {
    #[test]
    #[ignore = "writes and removes the per-user Run registry value"]
    fn autostart_is_added_with_tray_flag_and_removed() {
        let query = || {
            let out = std::process::Command::new("reg.exe")
                .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Jarvis"])
                .output()
                .unwrap();
            (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string())
        };
        assert!(!query().0, "test needs autostart to be off before it starts");
        super::set_autostart(true).unwrap();
        let (exists, text) = query();
        println!("{text}");
        assert!(exists && text.contains("--tray") && text.contains(".exe\""));
        super::set_autostart(false).unwrap();
        assert!(!query().0, "removed again");
        super::set_autostart(false).unwrap();
    }
}
