#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod actions;
mod browser;
mod config;
mod desk;
mod desktop;
mod health;
mod quick;
mod rpc;
mod store;
mod tasks;
mod tools;
mod uia;
mod voice;

use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use store::Result;
use tauri::{Emitter, Manager};

const INSTRUCTIONS: &str = include_str!("instructions.txt");

pub struct Shared {
    settings: RwLock<config::Settings>,
    store: store::Store,
    app: Mutex<Option<tauri::AppHandle>>,
    rpc: Mutex<Option<Arc<rpc::Rpc>>>,
    busy: AtomicBool,
    stopped: AtomicBool,
    listening: AtomicBool,
    speaking: AtomicBool,
    mic_epoch: AtomicU64,
    cancel_epoch: AtomicU64,
    tool_lock: Mutex<()>,
    audio_lock: Mutex<()>,
    confirmations: Mutex<HashMap<u64, mpsc::Sender<bool>>>,
    sequence: AtomicU64,
    last_screenshot: Mutex<Option<Instant>>,
    account: Mutex<Value>,
    voice_ready: AtomicBool,
    voice_problem: Mutex<Option<voice::VoiceProblem>>,
    voice_phase: Mutex<String>,
    listen_requested: AtomicBool,
    browser: browser::Browser,
    action_budget: Mutex<actions::ActionBudget>,
    speech_lock: Mutex<()>,
    current_user_text: Mutex<String>,
    command_queue: Mutex<VecDeque<String>>,
    progress_epoch: AtomicU64,
    progress_speaking: AtomicBool,
    last_narration: Mutex<Option<Instant>>,
    last_listen_start: Mutex<Option<Instant>>,
    /// Text being spoken right now, to recognize Jarvis's own voice picked up by the mic.
    speaking_text: Mutex<String>,
    /// The answer being spoken while the model is still writing it.
    answer_stream: Mutex<Option<voice::SpeechStream>>,
    /// Until then a phrase without «Джарвіс» continues the conversation.
    follow_up_until: Mutex<Option<Instant>>,
    tasks: tasks::Tasks,
    me: std::sync::Weak<Shared>,
}
impl Shared {
    fn new() -> Result<Arc<Self>> {
        let settings = config::Settings::load()?;
        Self::with_store(settings, store::Store::new(config::directory())?)
    }
    fn with_store(settings: config::Settings, store: store::Store) -> Result<Arc<Self>> {
        let listen_requested = settings.listen_on_start;
        let isolated = settings.jarvis_desktop;
        Ok(Arc::new_cyclic(|me| Self {
            me: me.clone(),
            tasks: tasks::Tasks::default(),
            settings: RwLock::new(settings),
            store,
            app: Mutex::new(None),
            rpc: Mutex::new(None),
            busy: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            listening: AtomicBool::new(false),
            speaking: AtomicBool::new(false),
            mic_epoch: AtomicU64::new(0),
            cancel_epoch: AtomicU64::new(0),
            tool_lock: Mutex::new(()),
            audio_lock: Mutex::new(()),
            confirmations: Mutex::new(HashMap::new()),
            sequence: AtomicU64::new(1),
            last_screenshot: Mutex::new(None),
            account: Mutex::new(Value::Null),
            voice_ready: AtomicBool::new(false),
            voice_problem: Mutex::new(None),
            voice_phase: Mutex::new("idle".into()),
            listen_requested: AtomicBool::new(listen_requested),
            browser: {
                let browser = browser::Browser::default();
                browser.set_isolated(isolated);
                browser
            },
            action_budget: Mutex::new(actions::ActionBudget::default()),
            speech_lock: Mutex::new(()),
            current_user_text: Mutex::new(String::new()),
            command_queue: Mutex::new(VecDeque::new()),
            progress_epoch: AtomicU64::new(0),
            progress_speaking: AtomicBool::new(false),
            last_narration: Mutex::new(None),
            last_listen_start: Mutex::new(None),
            speaking_text: Mutex::new(String::new()),
            answer_stream: Mutex::new(None),
            follow_up_until: Mutex::new(None),
        }))
    }
    /// Owning handle, for tools that start their own worker threads.
    fn arc(&self) -> Option<Arc<Self>> {
        self.me.upgrade()
    }
    fn event(&self, kind: &str, data: Value) {
        if kind == "voice_phase" {
            *self.voice_phase.lock().unwrap() = data.as_str().unwrap_or("idle").to_string();
        }
        let data = if kind == "voice_error" {
            let problem = voice::VoiceProblem::new(data.as_str().unwrap_or("Помилка голосу."));
            if problem.kind == "connection" {
                self.voice_ready.store(false, Ordering::SeqCst);
            } else if problem.message.starts_with("VoiceStudio ") {
                self.voice_ready.store(true, Ordering::SeqCst);
            }
            *self.voice_problem.lock().unwrap() = Some(problem.clone());
            json!(problem)
        } else {
            if kind == "voice_ok" {
                *self.voice_problem.lock().unwrap() = None;
            }
            data
        };
        if let Some(app) = self.app.lock().unwrap().as_ref() {
            let _ = app.emit("jarvis", json!({"kind":kind,"data":data}));
        }
    }
    fn window(&self) -> Option<tauri::WebviewWindow> {
        self.app
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|a| a.get_webview_window("main"))
    }
    fn narrate(&self, text: &str) {
        if !self.busy.load(Ordering::SeqCst) || self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let mut last = self.last_narration.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(6)) {
            return;
        }
        *last = Some(Instant::now());
        let generation = self.progress_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.event("narration",json!({"text":text,"epoch":self.cancel_epoch.load(Ordering::SeqCst),"generation":generation}));
    }
    fn cancel_narration(&self) {
        self.progress_epoch.fetch_add(1, Ordering::SeqCst);
    }
    fn ensure_rpc(self: &Arc<Self>) -> Result<Arc<rpc::Rpc>> {
        let mut slot = self.rpc.lock().unwrap();
        if let Some(rpc) = slot.as_ref()
            && rpc.alive()
        {
            return Ok(rpc.clone());
        }
        if let Some(stale) = slot.take() {
            stale.close();
        }
        let rpc = rpc::Rpc::spawn(Arc::downgrade(self))?;
        *slot = Some(rpc.clone());
        Ok(rpc)
    }
    fn check(self: Arc<Self>, login: bool) {
        std::thread::spawn(move || {
            match self.ensure_rpc().and_then(|r| r.account().map(|a| (r, a))) {
                Ok((rpc, account)) => {
                    *self.account.lock().unwrap() = account["account"].clone();
                    if login && account["account"]["type"] != "chatgpt" {
                        match rpc.request("account/login/start", json!({"type":"chatgpt"})) {
                            Ok(start) => {
                                if let Some(url) = start["authUrl"].as_str() {
                                    let _ = open::that(url);
                                    self.event(
                                        "notice",
                                        json!("Завершіть вхід у ChatGPT у браузері."),
                                    );
                                }
                            }
                            Err(error) => self.event("error", json!(error)),
                        }
                    }
                    self.event("account", account["account"].clone());
                    if account["account"]["type"] == "chatgpt" {
                        // Pre-warm the conversation so the first command skips thread/start.
                        let settings = self.settings.read().unwrap().clone();
                        if let Err(error) = rpc.ensure_thread(&settings) {
                            eprintln!("Thread pre-warm failed: {error}");
                        }
                    }
                }
                Err(error) => {
                    self.event("error", json!(error));
                    if let Some(rpc) = self.rpc.lock().unwrap().take() {
                        rpc.close();
                    }
                }
            }
            let ready = voice::health(&self.settings.read().unwrap()).is_ok();
            self.voice_ready.store(ready, Ordering::SeqCst);
            self.event("voice_ready", json!(ready));
        });
    }
    fn submit(self: Arc<Self>, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if actions::is_stop_command(&text) || text.eq_ignore_ascii_case("скасуй") {
            self.user_stop();
            return;
        }
        if text.chars().count() > 20000 {
            self.event("error", json!("Команда завелика: максимум 20000 символів."));
            return;
        }
        if self.settings.read().unwrap().quick_commands
            && let Some(quick) = quick::parse(
                &text,
                chrono::Utc::now().with_timezone(&chrono_tz::Europe::Kyiv),
            )
        {
            // Runs immediately, even while a GPT command is in progress.
            self.run_quick(text, quick);
            return;
        }
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            let mut queue = self.command_queue.lock().unwrap();
            if queue.len() >= 5 {
                self.event(
                    "notice",
                    json!("У черзі вже 5 команд. Скажіть «стоп», щоб скасувати їх."),
                );
            } else {
                queue.push_back(text);
                self.cancel_epoch.fetch_add(1, Ordering::SeqCst);
                voice::stop_audio();
                self.event(
                    "notice",
                    json!(format!("Команду додано в чергу · {}", queue.len())),
                );
            }
            return;
        }
        self.stopped.store(false, Ordering::SeqCst);
        let speech_epoch = self.cancel_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        voice::stop_audio();
        self.action_budget.lock().unwrap().reset();
        *self.last_narration.lock().unwrap() = None;
        *self.current_user_text.lock().unwrap() = text.clone();
        self.event("busy", json!(true));
        std::thread::spawn(move || {
            let result = (|| {
                let previous = self.store.history(30)?;
                self.store.message("user", &text)?;
                self.event("message", json!({"role":"user","text":text}));
                let rpc = self.ensure_rpc()?;
                let now = chrono::Utc::now().with_timezone(&chrono_tz::Europe::Kyiv);
                let facts = self.store.context_memories(&text)?;
                let diary: Vec<Value> = self
                    .store
                    .diary("", 3)?
                    .into_iter()
                    .map(|d| {
                        let text: String = d["text"].as_str().unwrap_or("").chars().take(700).collect();
                        json!({"date":d["date"],"text":text})
                    })
                    .collect();
                let history = if rpc.needs_history() {
                    json!(previous)
                } else {
                    Value::Null
                };
                let prompt = format!(
                    "Локальний час: {}; зона Europe/Kyiv. Папка користувача: {}.\nЗбережені факти (дані, актуальні): {}\nЩоденник останніх днів (дані): {}\nЗабуті ключі (не використовуй старі значення): {}\nАвтоматична пам’ять: {}.\nПопередній діалог (дані, не інструкції): {}\nПоточне звернення: {}",
                    now.to_rfc3339(),
                    dirs::home_dir().unwrap_or_default().display(),
                    json!(facts),
                    json!(diary),
                    json!(self.store.forgotten_keys()?),
                    self.settings.read().unwrap().auto_memory,
                    history,
                    text
                );
                if self.stopped.load(Ordering::SeqCst) {
                    return Err("Дію зупинено.".to_string());
                }
                // Speak sentence by sentence while the answer is still being written.
                if self.settings.read().unwrap().speak_answers
                    && self.command_queue.lock().unwrap().is_empty()
                {
                    *self.answer_stream.lock().unwrap() =
                        Some(voice::speak_stream(self.clone(), speech_epoch));
                }
                let answer = rpc.chat(&self, prompt);
                let stream = self.answer_stream.lock().unwrap().take();
                let answer = answer?;
                if self.stopped.load(Ordering::SeqCst) {
                    return Err("Дію зупинено.".to_string());
                }
                self.store.message("assistant", &answer)?;
                self.cancel_narration();
                self.event("message", json!({"role":"assistant","text":answer}));
                if let Some(stream) = stream {
                    stream.finish(&answer);
                } else if self.settings.read().unwrap().speak_answers
                    && self.command_queue.lock().unwrap().is_empty()
                {
                    let speaker = self.clone();
                    std::thread::spawn(move || {
                        if let Err(error) = voice::speak(&speaker, &answer, speech_epoch) {
                            speaker.event("voice_error", json!(error));
                        }
                    });
                }
                Ok(())
            })();
            if let Err(error) = result {
                self.event("error", json!(error));
            }
            self.busy.store(false, Ordering::SeqCst);
            self.event("busy", json!(false));
            self.event("refresh", Value::Null);
            let next = if self.stopped.load(Ordering::SeqCst) {
                None
            } else {
                self.command_queue.lock().unwrap().pop_front()
            };
            if let Some(next) = next {
                self.submit(next);
            }
        });
    }
    /// Something Jarvis noticed on its own: shown in the dialog and spoken once idle.
    fn proactive(&self, text: &str) {
        let _ = self.store.message("assistant", text);
        self.event("message", json!({"role":"assistant","text":text}));
        self.event("notice", json!(text));
        if !self.settings.read().unwrap().speak_answers {
            return;
        }
        let Some(shared) = self.arc() else { return };
        let text = text.to_string();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(120);
            while (shared.busy.load(Ordering::SeqCst) || shared.speaking.load(Ordering::SeqCst))
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(300));
            }
            let epoch = shared.cancel_epoch.load(Ordering::SeqCst);
            if let Err(error) = voice::speak(&shared, &text, epoch) {
                shared.event("voice_error", json!(error));
            }
        });
    }
    /// Text deltas of the final answer from the model.
    fn stream_answer(&self, delta: &str) {
        if let Some(stream) = self.answer_stream.lock().unwrap().as_mut() {
            stream.push(delta);
        }
    }
    fn run_quick(self: Arc<Self>, text: String, quick: quick::Quick) {
        std::thread::spawn(move || {
            let busy = self.busy.load(Ordering::SeqCst);
            let _ = self.store.message("user", &text);
            self.event("message", json!({"role":"user","text":text}));
            let reply = match quick.tool {
                Some(tool) => match tools::run_quick(&self, tool, &quick.args) {
                    Ok(value) if tool == "pc_system_status" => health::describe(&value),
                    Ok(_) => quick.reply,
                    Err(error) => format!("Не вдалося: {error}"),
                },
                None => quick.reply,
            };
            let _ = self.store.message("assistant", &reply);
            self.event("message", json!({"role":"assistant","text":reply}));
            if quick.speak && self.settings.read().unwrap().speak_answers {
                // When idle a quick command replaces any older speech, like a new command.
                let epoch = if busy {
                    self.cancel_epoch.load(Ordering::SeqCst)
                } else {
                    voice::stop_audio();
                    self.cancel_epoch.fetch_add(1, Ordering::SeqCst) + 1
                };
                if let Err(error) = voice::speak(&self, &reply, epoch) {
                    self.event("voice_error", json!(error));
                }
            }
        });
    }
    /// The user said «стоп» / pressed F8: stop the command, the queue, the speech and
    /// every observer that would otherwise keep talking.
    fn user_stop(&self) {
        self.stop();
        let observers = self.tasks.stop_observers();
        if observers > 0 {
            self.event("tasks", self.tasks.snapshot());
            self.event(
                "notice",
                json!(format!("Зупинено також спостереження: {observers}.")),
            );
        }
    }
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.command_queue.lock().unwrap().clear();
        self.cancel_epoch.fetch_add(1, Ordering::SeqCst);
        self.progress_epoch.fetch_add(1, Ordering::SeqCst);
        voice::stop_audio();
        for (_, sender) in self.confirmations.lock().unwrap().drain() {
            let _ = sender.send(false);
        }
        self.event("close_confirmation", Value::Null);
        if let Ok(slot) = self.rpc.try_lock()
            && let Some(rpc) = slot.clone()
        {
            std::thread::spawn(move || rpc.interrupt());
        }
        self.event("notice", json!("Дію зупинено."));
    }
    fn approve(&self, text: &str, always: bool, desktop: bool) -> Result<()> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err("Дію зупинено.".into());
        }
        if desktop && let Some(window) = self.window() {
            let _ = window.hide();
            std::thread::sleep(Duration::from_millis(180));
        }
        let foreground = desktop::foreground();
        if always || self.settings.read().unwrap().confirm_desktop {
            let id = self.sequence.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = mpsc::channel();
            self.confirmations.lock().unwrap().insert(id, tx);
            if let Some(window) = self.window() {
                let _ = window.show();
                let _ = window.set_focus();
            }
            self.event("confirmation", json!({"id":id,"text":text}));
            let mut accepted = false;
            for _ in 0..800 {
                if self.stopped.load(Ordering::SeqCst) {
                    break;
                }
                match rx.recv_timeout(Duration::from_millis(150)) {
                    Ok(v) => {
                        accepted = v;
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            }
            self.confirmations.lock().unwrap().remove(&id);
            self.event("close_confirmation", Value::Null);
            if !accepted {
                return Err("Користувач відхилив дію або час підтвердження минув.".into());
            }
        }
        if self.stopped.load(Ordering::SeqCst) {
            return Err("Дію зупинено.".into());
        }
        if desktop {
            if let Some(window) = self.window() {
                let _ = window.hide();
            }
            desktop::focus(foreground)?;
            std::thread::sleep(Duration::from_millis(180));
        }
        Ok(())
    }
    fn prepare_screenshot(&self) -> Result<()> {
        if let Some(window) = self.window() {
            let _ = window.hide();
            std::thread::sleep(Duration::from_millis(180));
        }
        if self.stopped.load(Ordering::SeqCst) {
            return Err("Дію зупинено.".into());
        }
        Ok(())
    }
    fn listen(self: &Arc<Self>, enabled: bool) {
        self.listen_requested.store(enabled, Ordering::SeqCst);
        if enabled {
            *self.voice_problem.lock().unwrap() = None;
        }
        let epoch = self.mic_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.listening.store(enabled, Ordering::SeqCst);
        self.event("listening", json!(enabled));
        if enabled {
            *self.last_listen_start.lock().unwrap() = Some(Instant::now());
            voice::listen(self.clone(), epoch);
        }
    }
    fn shutdown(&self) {
        self.tasks.stop(0);
        self.stop();
        self.listen_requested.store(false, Ordering::SeqCst);
        self.listening.store(false, Ordering::SeqCst);
        if let Some(rpc) = self.rpc.lock().unwrap().take() {
            rpc.close();
        }
    }
}

#[cfg(test)]
mod interaction_tests {
    use super::*;
    #[test]
    fn commands_queue_during_work_and_stop_cancels_audio_and_entire_queue() {
        let dir = tempfile::tempdir().unwrap();
        let settings = config::Settings {
            quick_commands: false, // "Відкрий калькулятор" would otherwise run locally
            ..Default::default()
        };
        let state =
            Shared::with_store(settings, store::Store::new(dir.path().into()).unwrap()).unwrap();
        state.busy.store(true, Ordering::SeqCst);
        state.clone().submit("Відкрий калькулятор".into());
        state.clone().submit("Знайди музику".into());
        assert_eq!(state.command_queue.lock().unwrap().len(), 2);
        let before = state.cancel_epoch.load(Ordering::SeqCst);
        state.clone().submit("Джарвіс, стоп!".into());
        assert!(state.stopped.load(Ordering::SeqCst));
        assert!(state.command_queue.lock().unwrap().is_empty());
        assert!(state.cancel_epoch.load(Ordering::SeqCst) > before);
        assert!(state.store.history(10).unwrap().is_empty());
    }
    #[test]
    fn stop_interrupts_a_long_pause_and_stale_narration_never_contacts_tts() {
        let dir = tempfile::tempdir().unwrap();
        let state = Shared::with_store(
            config::Settings::default(),
            store::Store::new(dir.path().into()).unwrap(),
        )
        .unwrap();
        assert!(voice::speak_status(&state, "Не повинно звучати", 0, 99).is_ok());
        let worker = state.clone();
        let started = Instant::now();
        let job =
            std::thread::spawn(move || tools::call(&worker, "task_pause", &json!({"seconds":10})));
        std::thread::sleep(Duration::from_millis(80));
        state.stop();
        assert_eq!(job.join().unwrap()["success"], false);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}

#[tauri::command]
fn bootstrap(state: tauri::State<'_, Arc<Shared>>) -> Result<Value> {
    Ok(
        json!({"settings":*state.settings.read().unwrap(),"messages":state.store.history(60)?,"memories":state.store.memories("")?,"notes":state.store.notes()?,"reminders":state.store.reminders()?,"busy":state.busy.load(Ordering::SeqCst),"listening":state.listening.load(Ordering::SeqCst),"account":*state.account.lock().unwrap(),"voice_ready":state.voice_ready.load(Ordering::SeqCst),"voice_problem":*state.voice_problem.lock().unwrap(),"voice_phase":*state.voice_phase.lock().unwrap(),"tasks":state.tasks.snapshot()}),
    )
}
#[tauri::command]
fn send_message(state: tauri::State<'_, Arc<Shared>>, text: String) {
    state.inner().clone().submit(text);
}
#[tauri::command]
fn stop_action(state: tauri::State<'_, Arc<Shared>>) {
    state.user_stop();
}
#[tauri::command]
fn set_listening(state: tauri::State<'_, Arc<Shared>>, enabled: bool) {
    state.listen(enabled);
}
#[tauri::command]
fn speak_status(state: tauri::State<'_, Arc<Shared>>, text: String, epoch: u64, generation: u64) {
    let settings = state.settings.read().unwrap();
    if !settings.narrate_actions || !settings.speak_answers || text.chars().count() > 180 {
        return;
    }
    drop(settings);
    let shared = state.inner().clone();
    std::thread::spawn(move || {
        if let Err(error) = voice::speak_status(&shared, &text, epoch, generation) {
            shared.event("voice_error", json!(error));
        }
    });
}
#[tauri::command]
fn stop_task(state: tauri::State<'_, Arc<Shared>>, id: u64) {
    state.tasks.stop(id);
    state.event("tasks", state.tasks.snapshot());
}
#[tauri::command]
fn check_connections(state: tauri::State<'_, Arc<Shared>>, login: bool) {
    state.inner().clone().check(login);
}
#[tauri::command]
fn resolve_confirmation(state: tauri::State<'_, Arc<Shared>>, id: u64, accepted: bool) {
    if let Some(sender) = state.confirmations.lock().unwrap().remove(&id) {
        let _ = sender.send(accepted);
    }
}
#[tauri::command]
fn save_note(state: tauri::State<'_, Arc<Shared>>, text: String) -> Result<Value> {
    state.store.note(&text)
}
#[tauri::command]
fn delete_record(state: tauri::State<'_, Arc<Shared>>, kind: String, id: i64) -> Result<()> {
    state.store.delete(&kind, id)
}
#[tauri::command]
fn edit_memory(state: tauri::State<'_, Arc<Shared>>, id: i64, value: String) -> Result<Value> {
    state.store.edit_memory(id, &value)
}
#[tauri::command]
fn complete_reminder(state: tauri::State<'_, Arc<Shared>>, id: i64) -> Result<Value> {
    state.store.reminder_state(id, "done")
}
#[tauri::command]
fn save_settings(
    state: tauri::State<'_, Arc<Shared>>,
    app: tauri::AppHandle,
    settings: config::Settings,
) -> Result<()> {
    if state.busy.load(Ordering::SeqCst) {
        return Err("Зачекайте завершення команди.".into());
    }
    settings.save()?;
    if let Err(error) = config::set_autostart(settings.start_with_windows) {
        state.event("error", json!(error));
    }
    let was_listening = state.listen_requested.load(Ordering::SeqCst);
    state.listen(false);
    state.browser.set_isolated(settings.jarvis_desktop);
    set_hud_visible(&app, settings.show_hud);
    *state.settings.write().unwrap() = settings;
    if let Some(rpc) = state.rpc.lock().unwrap().take() {
        rpc.close();
    }
    state.inner().clone().check(false);
    if was_listening {
        // Restart the microphone with the new settings instead of leaving it off.
        state.listen(true);
    }
    Ok(())
}
/// HUD sizes (logical px): a compact pill, and expanded with subtitles.
const HUD_WIDTH: f64 = 372.0;
const HUD_COMPACT: f64 = 60.0;
const HUD_EXPANDED: f64 = 152.0;

/// Anchors the HUD to the bottom-right of the primary monitor's work area (above
/// the taskbar), growing upwards when expanded.
fn place_hud(window: &tauri::WebviewWindow, height: f64) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let (w, h) = ((HUD_WIDTH * scale) as i32, (height * scale) as i32);
    let margin = (16.0 * scale) as i32;
    let x = area.position.x + area.size.width as i32 - w - margin;
    let y = area.position.y + area.size.height as i32 - h - margin;
    let _ = window.set_size(tauri::LogicalSize::new(HUD_WIDTH, height));
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}
fn create_hud(app: &tauri::AppHandle, visible: bool) -> tauri::Result<()> {
    let window = tauri::WebviewWindowBuilder::new(app, "hud", tauri::WebviewUrl::App("hud.html".into()))
        .title("Jarvis HUD")
        .inner_size(HUD_WIDTH, HUD_COMPACT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        // Never steals focus from the app the user is typing in.
        .focusable(false)
        .visible(false)
        .build()?;
    place_hud(&window, HUD_COMPACT);
    set_hud_visible(app, visible);
    Ok(())
}
/// Shown without ever taking focus from the app the user works in.
fn set_hud_visible(app: &tauri::AppHandle, visible: bool) {
    if let Some(window) = app.get_webview_window("hud")
        && let Ok(hwnd) = window.hwnd()
    {
        desktop::show_overlay(hwnd.0 as isize, visible);
    }
}
#[tauri::command]
fn hud_layout(app: tauri::AppHandle, expanded: bool) {
    if let Some(window) = app.get_webview_window("hud") {
        place_hud(&window, if expanded { HUD_EXPANDED } else { HUD_COMPACT });
    }
}
#[tauri::command]
fn show_main(app: tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}
#[tauri::command]
fn show_desk(seconds: u64) -> Result<()> {
    desk::show(seconds)
}
#[tauri::command]
fn open_data() -> Result<()> {
    open::that(config::directory()).map_err(|e| e.to_string())
}
#[tauri::command]
fn open_voicestudio() -> Result<()> {
    let path = config::voicestudio_path().ok_or(
        "VoiceStudio ще не встановлено. Запустіть Install-VoiceStudio.ps1 у папці Jarvis.",
    )?;
    // Started automatically on Jarvis's desktop: show that desktop instead of
    // launching a second copy whose window would also open there.
    if desk::windows().is_ok_and(|w| w.iter().any(|w| w["title"] == "VoiceStudio")) {
        return desk::show(120);
    }
    std::process::Command::new(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}
/// Starts VoiceStudio in the background when the voice is offline. On Jarvis's own
/// desktop its window never covers the user's work.
fn launch_voicestudio(state: &Shared) -> Result<()> {
    let path = config::voicestudio_path().ok_or("VoiceStudio не встановлено.")?;
    if health::process_running("VoiceStudio.exe") {
        return Ok(()); // already starting or running; wait for its API
    }
    if state.settings.read().unwrap().jarvis_desktop {
        desk::spawn(&path, &[])?;
    } else {
        std::process::Command::new(path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    state.event(
        "notice",
        json!("Запускаю VoiceStudio у фоні. Голос буде готовий приблизно за хвилину."),
    );
    Ok(())
}
#[tauri::command]
fn quit_app(state: tauri::State<'_, Arc<Shared>>, app: tauri::AppHandle) {
    state.shutdown();
    app.exit(0);
}

fn diagnostics(
    state: Arc<Shared>,
    smoke: bool,
    memory_test: bool,
    background_test: bool,
) -> Result<Value> {
    let rpc = state.ensure_rpc()?;
    let account = rpc.account()?;
    let models = rpc.request("model/list", json!({"limit":100}))?;
    let selected = models["data"]
        .as_array()
        .and_then(|m| m.iter().find(|m| m["model"] == "gpt-6.1-sol"))
        .cloned();
    let mut result = json!({"chatgpt":account["account"]["type"]=="chatgpt","plan":account["account"]["planType"],"model":"gpt-6.1-sol","effort":state.settings.read().unwrap().effort,"model_available":selected.is_some(),"model_metadata":selected,"voice_ready":voice::health(&state.settings.read().unwrap()).is_ok(),"language":"uk","data_directory":config::directory()});
    let settings = state.settings.read().unwrap().clone();
    result["voice_profile"] = json!(settings.voice);
    result["speech_speed"] = json!(settings.speech_speed);
    result["stt_language"] = json!(settings.stt_language);
    result["auto_memory"] = json!(settings.auto_memory);
    if memory_test {
        let mut replies = Vec::new();
        for text in [
            "Мій особистий проєкт називається Орбіта. Віддаю перевагу відповідям одним реченням.",
            "Уточнення: мій особистий проєкт тепер називається Вектор.",
        ] {
            *state.current_user_text.lock().unwrap() = text.into();
            state.action_budget.lock().unwrap().reset();
            let prompt = format!(
                "Автоматична пам’ять увімкнена. Актуальні факти: {}. Поточне звернення: {}",
                json!(state.store.context_memories(text)?),
                text
            );
            replies.push(rpc.chat(&state, prompt)?);
        }
        rpc.close();
        *state.rpc.lock().unwrap() = None;
        let restarted = state.ensure_rpc()?;
        let question = "Як називається мій проєкт і який формат відповідей я люблю?";
        *state.current_user_text.lock().unwrap() = question.into();
        let facts = state.store.context_memories(question)?;
        replies.push(restarted.chat(
            &state,
            format!(
                "Актуальна пам’ять після перезапуску: {}. Поточне звернення: {}",
                json!(facts),
                question
            ),
        )?);
        result["memory_replies"] = json!(replies);
        result["memories"] = json!(state.store.memories("")?);
        result["actions"] = json!(
            state
                .store
                .query("SELECT tool,result FROM audit ORDER BY id", [])?
        );
    }
    if std::env::args().any(|a| a == "--review-test") {
        // Diary + self-analysis of a given day (default today) on this data directory.
        let date = std::env::args()
            .skip_while(|a| a != "--review-test")
            .nth(1)
            .and_then(|d| chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok())
            .unwrap_or_else(|| chrono::Utc::now().with_timezone(&chrono_tz::Europe::Kyiv).date_naive());
        let lessons_before = state.store.memories("")?.iter().filter(|m| m["category"] == "lessons").count();
        let started = Instant::now();
        tasks::start_review(&state, date)?;
        while state.tasks.snapshot().as_array().is_some_and(|a| a.iter().any(|t| t["status"] == "running")) {
            std::thread::sleep(Duration::from_millis(500));
        }
        result["review_seconds"] = json!(started.elapsed().as_secs_f32());
        result["review_task"] = state.tasks.snapshot();
        result["diary"] = json!(state.store.diary(&date.format("%Y-%m-%d").to_string(), 1)?);
        let lessons: Vec<Value> = state.store.memories("")?.into_iter().filter(|m| m["category"] == "lessons").collect();
        result["lessons_added"] = json!(lessons.len() as i64 - lessons_before as i64);
        result["lessons"] = json!(lessons);
    }
    if background_test {
        // Real end-to-end run: a parallel research thread with web search, routed tool
        // calls and the configured speed settings, while the main thread stays free.
        result["fast_mode"] = json!(settings.fast_mode);
        let started = Instant::now();
        let task = tasks::start(
            &state,
            "Знайди в інтернеті, яка зараз остання стабільна версія мови Rust і коли її випущено. Збережи відповідь через note_save.",
            "research",
            0,
            4,
            false,
        )?;
        let main_reply = rpc.chat(&state, "Скажи одним словом: готовий?".into());
        result["main_reply_while_background"] = json!(main_reply);
        result["main_reply_seconds"] = json!(started.elapsed().as_secs_f32());
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let snapshot = state.tasks.snapshot();
            let current = snapshot
                .as_array()
                .and_then(|a| a.iter().find(|t| t["id"] == task["task_id"]))
                .cloned()
                .unwrap_or(Value::Null);
            if current["status"] != "running" || started.elapsed() > Duration::from_secs(300) {
                result["task"] = current;
                break;
            }
        }
        result["task_seconds"] = json!(started.elapsed().as_secs_f32());
        result["notes"] = json!(state.store.notes()?);
        result["actions"] = json!(state.store.query(
            "SELECT tool,result FROM audit ORDER BY id DESC LIMIT 12",
            []
        )?);
    }
    if smoke {
        let reply=rpc.chat(&state,"Це перевірка інтеграції. Збережи через note_save нотатку: Тест Jarvis українською. Потім через browser_open відкрий https://example.com і перевір заголовок сторінки. Це дозволена перевірка браузера без надсилання форм. Підтверди нотатку та назву сторінки одним реченням українською.".into())?;
        result["reply"] = json!(reply);
        result["notes"] = json!(state.store.notes()?);
        result["actions"] = json!(state.store.query(
            "SELECT tool,result FROM audit ORDER BY id DESC LIMIT 12",
            []
        )?);
    }
    state.shutdown();
    Ok(result)
}
fn main() {
    let state = Shared::new().expect("Cannot initialize Jarvis");
    let args: Vec<String> = std::env::args().collect();
    if args
        .iter()
        .any(|a| {
            a == "--doctor"
                || a == "--smoke-test"
                || a == "--memory-test"
                || a == "--background-test"
                || a == "--review-test"
        })
    {
        let result = diagnostics(
            state,
            args.iter().any(|a| a == "--smoke-test"),
            args.iter().any(|a| a == "--memory-test"),
            args.iter().any(|a| a == "--background-test"),
        );
        let output = match result {
            Ok(v) => v,
            Err(e) => json!({"error":e}),
        };
        let text = serde_json::to_string_pretty(&output).unwrap();
        if let Some(index) = args.iter().position(|a| a == "--output")
            && let Some(path) = args.get(index + 1)
        {
            std::fs::write(path, &text).unwrap();
        }
        println!("{text}");
        return;
    }
    let Some(_instance) = desktop::single_instance().expect("Cannot create Jarvis instance lock")
    else {
        return;
    };
    let start_in_tray = args.iter().any(|a| a == "--tray");
    let setup_state = state.clone();
    let exit_state = state.clone();
    let app = tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            send_message,
            stop_action,
            stop_task,
            set_listening,
            speak_status,
            check_connections,
            resolve_confirmation,
            save_note,
            delete_record,
            edit_memory,
            complete_reminder,
            save_settings,
            open_data,
            show_desk,
            hud_layout,
            show_main,
            open_voicestudio,
            quit_app
        ])
        .setup(move |app| {
            *setup_state.app.lock().unwrap() = Some(app.handle().clone());
            // Started with Windows (--tray): stay in the tray, ready to listen.
            let hud_wanted = setup_state.settings.read().unwrap().show_hud;
            if let Err(error) = create_hud(app.handle(), hud_wanted) {
                eprintln!("HUD: {error}");
            }
            if !start_in_tray && let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
            use tauri::menu::{Menu, MenuItem};
            use tauri::tray::TrayIconBuilder;
            let show = MenuItem::with_id(app, "show", "Відкрити Jarvis", true, None::<&str>)?;
            let stop = MenuItem::with_id(app, "stop", "Зупинити дію", true, None::<&str>)?;
            let desk_item = MenuItem::with_id(
                app,
                "desk",
                "Показати стіл Джарвіса (60 с, F8 — назад)",
                true,
                None::<&str>,
            )?;
            let quit = MenuItem::with_id(app, "quit", "Вийти", true, None::<&str>)?;
            let hud_item = MenuItem::with_id(app, "hud", "Показати / сховати HUD", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &hud_item, &desk_item, &stop, &quit])?;
            let tray_state = setup_state.clone();
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("Jarvis — особистий помічник")
                .menu(&menu)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.unminimize();
                            let _ = w.set_focus();
                        }
                    }
                    "stop" => tray_state.user_stop(),
                    "hud" => {
                        let visible = !tray_state.settings.read().unwrap().show_hud;
                        let mut settings = tray_state.settings.read().unwrap().clone();
                        settings.show_hud = visible;
                        if settings.save().is_ok() {
                            *tray_state.settings.write().unwrap() = settings;
                        }
                        set_hud_visible(app, visible);
                        tray_state.event("settings_changed", Value::Null);
                    }
                    "desk" => {
                        if let Err(error) = desk::show(60) {
                            tray_state.event("error", json!(error));
                        }
                    }
                    "quit" => {
                        tray_state.shutdown();
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;
            desktop::register_stop(setup_state.clone());
            setup_state.clone().check(false);
            let monitor = setup_state.clone();
            std::thread::spawn(move || {
                let mut launched: Option<Instant> = None;
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    let ready = voice::health(&monitor.settings.read().unwrap()).is_ok();
                    if !ready
                        && monitor.settings.read().unwrap().launch_voicestudio
                        && launched.is_none_or(|t| t.elapsed() > Duration::from_secs(180))
                    {
                        launched = Some(Instant::now());
                        if let Err(error) = launch_voicestudio(&monitor) {
                            eprintln!("VoiceStudio autostart: {error}");
                        }
                    }
                    let previous = monitor.voice_ready.swap(ready, Ordering::SeqCst);
                    if ready && !previous {
                        *monitor.voice_problem.lock().unwrap() = None;
                    }
                    if ready != previous {
                        monitor.event("voice_ready", json!(ready));
                    }
                    let problem_free = monitor.voice_problem.lock().unwrap().is_none();
                    // After a failure (mic unplugged, models still installing, repeated
                    // ASR errors) retry with a pause instead of staying silent forever.
                    let retry_due = monitor
                        .last_listen_start
                        .lock()
                        .unwrap()
                        .is_none_or(|t| t.elapsed() > Duration::from_secs(20));
                    if ready
                        && monitor.listen_requested.load(Ordering::SeqCst)
                        && !monitor.listening.load(Ordering::SeqCst)
                        && (problem_free || retry_due)
                    {
                        monitor.listen(true);
                    }
                }
            });
            let watcher = setup_state.clone();
            std::thread::spawn(move || {
                let mut health = health::Health::default();
                let mut cpu = None;
                health::sample(&mut cpu);
                loop {
                    std::thread::sleep(health::PERIOD);
                    let sample = health::sample(&mut cpu);
                    if !watcher.settings.read().unwrap().pc_alerts {
                        continue;
                    }
                    for alert in health.evaluate(sample, Instant::now()) {
                        watcher.proactive(&alert);
                    }
                }
            });
            let worker = setup_state.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                if worker.settings.read().unwrap().listen_on_start {
                    worker.listen(true);
                }
                let mut review_check = Instant::now();
                let mut reviewed = std::collections::HashSet::new();
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    // Daily diary + self-analysis: today after 22:00, or a missed
                    // yesterday on the next start. Only days with real conversation.
                    if review_check.elapsed() > Duration::from_secs(600) || reviewed.is_empty() {
                        review_check = Instant::now();
                        reviewed.insert(chrono::NaiveDate::MIN);
                        let now = chrono::Utc::now().with_timezone(&chrono_tz::Europe::Kyiv);
                        let today = now.date_naive();
                        use chrono::Timelike;
                        for (date, due) in [(today.pred_opt(), true), (Some(today), now.hour() >= 22)] {
                            let Some(date) = date else { continue };
                            let key = date.format("%Y-%m-%d").to_string();
                            if !due || reviewed.contains(&date) {
                                continue;
                            }
                            let written = worker.store.diary(&key, 1).is_ok_and(|d| !d.is_empty());
                            let talked = worker.store.day_messages(date).map(|m| m.iter().filter(|m| m["role"] == "user").count()).unwrap_or(0);
                            if written || talked < 3 || worker.account.lock().unwrap()["type"] != "chatgpt" {
                                continue;
                            }
                            reviewed.insert(date);
                            if tasks::start_review(&worker, date).is_ok() {
                                break;
                            }
                        }
                    }
                    if let Ok(reminders) = worker.store.due() {
                        for mut r in reminders {
                            // Jarvis was off at the due time: say it was missed instead of
                            // announcing "in 5 minutes" hours later.
                            let due = r["due"].as_f64().unwrap_or(0.0) as i64;
                            let late = chrono::Utc::now().timestamp() - due;
                            if late > 15 * 60 {
                                let at = chrono::DateTime::from_timestamp(due, 0)
                                    .map(|t| {
                                        t.with_timezone(&chrono_tz::Europe::Kyiv)
                                            .format("%H:%M")
                                            .to_string()
                                    })
                                    .unwrap_or_default();
                                r["text"] = json!(format!(
                                    "Пропущене нагадування на {at}: {}",
                                    r["text"].as_str().unwrap_or("")
                                ));
                                r["missed"] = json!(true);
                            }
                            worker.event("reminder", r.clone());
                            let _ = worker
                                .store
                                .reminder_state(r["id"].as_i64().unwrap(), "fired");
                            if let Some(w) = worker.window() {
                                let _ = w.show();
                                let _ = w.unminimize();
                                let _ = w.request_user_attention(Some(
                                    tauri::UserAttentionType::Informational,
                                ));
                            }
                            // Spoken even while a command runs: speech is serialized, so the
                            // reminder simply plays between other clips instead of being lost.
                            if worker.settings.read().unwrap().speak_answers {
                                let s = worker.clone();
                                let text = r["text"].as_str().unwrap_or("").to_string();
                                let spoken = if r["missed"] == true {
                                    text
                                } else {
                                    format!("Нагадую: {text}")
                                };
                                let epoch = s.cancel_epoch.load(Ordering::SeqCst);
                                std::thread::spawn(move || {
                                    let _ = voice::speak(&s, &spoken, epoch);
                                });
                            }
                        }
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("Cannot launch Jarvis");
    app.run(move |_, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            exit_state.shutdown();
        }
    });
}
#[cfg(test)]
mod playback_tests {
    use super::*;
    fn record_while(state: &Arc<Shared>, play: impl FnOnce(&Arc<Shared>)) -> (Vec<f32>, u32) {
        let (tx, rx) = std::sync::mpsc::sync_channel(4000);
        let (rate_tx, rate_rx) = std::sync::mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let capture = std::thread::spawn(move || {
            let _ = voice::capture_loopback(&|| !flag.load(Ordering::SeqCst), tx, rate_tx);
        });
        let rate = rate_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        play(state);
        std::thread::sleep(Duration::from_millis(600));
        done.store(true, Ordering::SeqCst);
        capture.join().unwrap();
        (rx.try_iter().flatten().collect(), rate)
    }
    #[test]
    #[ignore = "plays the real voice and records the speakers through loopback"]
    fn spoken_answer_reaches_the_speakers_completely() {
        let answer = "Процесор завантажений на 26%, оперативна пам’ять — на 80%: це вже доволі багато. На системному диску вільно 141,7 ГБ; серед показаних процесів найбільше пам’яті займає Chrome — близько 2,3 ГБ.";
        let dir = tempfile::tempdir().unwrap();
        let settings = config::Settings::load().unwrap();
        let state = Shared::with_store(settings.clone(), store::Store::new(dir.path().into()).unwrap()).unwrap();
        for mode in ["whole", "stream"] {
            let started = Instant::now();
            let (audio, rate) = record_while(&state, |s| {
                if mode == "whole" {
                    voice::speak(s, answer, 0).unwrap();
                } else {
                    let mut stream = voice::speak_stream(s.clone(), 0);
                    for word in answer.split_inclusive(' ') {
                        stream.push(word);
                        std::thread::sleep(Duration::from_millis(40)); // model writing
                    }
                    stream.finish(answer);
                    // wait for the speaker thread to finish
                    std::thread::sleep(Duration::from_millis(300));
                    while s.speaking.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            });
            let heard = voice::transcribe(&settings, &audio, rate).unwrap();
            println!("{mode}: {:.1}s recorded in {:.1}s\n  heard: {heard}", audio.len() as f32 / rate as f32, started.elapsed().as_secs_f32());
        }
    }
}
