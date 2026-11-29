# Jarvis

A personal voice assistant for Windows, built with **Rust + Tauri**. Jarvis listens
for its name, understands Ukrainian and English, controls the PC, works on long
tasks in the background, remembers what matters about you and improves from its
own mistakes. Speech recognition and synthesis run **locally** through
[VoiceStudio](https://github.com/debpalash/VoiceStudio); reasoning uses your
**ChatGPT subscription** through the official
[Codex app-server](https://learn.chatgpt.com/docs/app-server) (no API key).

> The assistant speaks Ukrainian and its interface is in Ukrainian. This document
> and the code are in English.

## Highlights

- **Voice first.** Say «Джарвіс, …» (or "Jarvis, …") and give a command. For a few
  seconds after each answer you can just keep talking without the wake word.
  "Стоп", F8 or Ctrl+Alt+F12 stop everything instantly.
- **Fast.** Simple commands (open apps, volume, media, time, date, timers, PC load)
  run locally without a model call. Answers are spoken sentence by sentence
  *while the model is still writing them*. Optional ChatGPT "Fast" service tier
  and Low reasoning effort.
- **Real PC control.** Desktop apps are read and operated through **Windows UI
  Automation** ("7 button: Save" → click by number) instead of screenshots and
  pixel guessing. Screenshots and mouse clicks remain the fallback for games,
  video and canvas apps.
- **Two workspaces.** What you ask for yourself ("open YouTube for me") happens on
  your screen, in your running browser. Jarvis's own work runs on a **hidden
  Windows desktop** with its own Edge (driven over DevTools), so it never takes
  your mouse, keyboard or focus. You can look at that desktop for a while with
  one click; it always switches back.
- **Background tasks, in parallel** (up to four, each in its own Codex thread):
  - *research*: web search across sources while you keep working, announced when ready;
  - *watch screen*: e.g. "watch me write code" — looks every 10–600 s and speaks up
    only when it sees a bug or a risk; unchanged screens are skipped;
  - *listen to PC audio*: e.g. a lesson or a call in Google Meet — transcribed
    locally (WASAPI loopback), answering questions as soon as they are heard;
  - *monitor system load*: local CPU/RAM watch, alerts or periodic reports.
- **Proactive.** Mention an event with a time and Jarvis sets a reminder on its
  own. A local health monitor warns about sustained 100% CPU, full memory, low
  disk space or a dying battery. Reminders missed while Jarvis was off are
  announced as missed, not as if they were still upcoming.
- **Memory and self-improvement.** Durable facts you state are remembered (with
  the exact quote as evidence, editable and deletable). Every evening Jarvis
  writes a short **diary** of your day and reviews its own failures and your
  corrections, saving up to three **lessons** that guide future commands.
- **Mini HUD.** A small always-on-top pill above the taskbar shows what Jarvis
  heard, what it is doing and live subtitles of its answer. It never takes focus
  and is not in Alt+Tab.
- **Robust audio.** Own speech detector (speech-band filter + adaptive noise
  floor) ignores fans, mains hum and keyboard clicks; Whisper hallucinations and
  Jarvis's own voice from the speakers are filtered out; text-to-speech clips are
  checked for silent generations and regenerated; a silent keep-alive stream
  stops wireless headsets from swallowing the start of each sentence.

## Architecture

```
┌──────────────── Jarvis.exe (Rust, Tauri 2, WebView2) ────────────────┐
│ ui/            main window + HUD (plain HTML/CSS/JS, no framework)   │
│ voice.rs       mic capture (cpal) → speech detector → VoiceStudio ASR│
│                TTS pipeline (synthesize next clip while one plays)   │
│ quick.rs       local fast-path commands                              │
│ rpc.rs         Codex app-server over stdio, many threads at once     │
│ tools.rs       tool schemas + execution, confirmations, audit log    │
│ tasks.rs       background research / watch / listen / monitor / diary│
│ uia.rs         Windows UI Automation (one worker per desktop)        │
│ desk.rs        Jarvis's hidden Win32 desktop                         │
│ browser.rs     controlled Edge via Chrome DevTools Protocol          │
│ desktop.rs     input, windows, screenshots, hotkeys                  │
│ health.rs      CPU / memory / disk / battery, top processes          │
│ store.rs       SQLite: facts, lessons, notes, reminders, diary, log  │
└──────────────────────────────────────────────────────────────────────┘
        │ stdio JSON-RPC                       │ HTTP 127.0.0.1:3900
   Codex app-server (ChatGPT login)       VoiceStudio (local ASR/TTS)
```

The model only gets the registered Jarvis tools and the built-in web search: no
shell, no file patches, no connectors. Background threads get an even narrower
tool set and can never touch the user's mouse, keyboard or browser.

## Requirements

- Windows 10/11 with WebView2
- [Codex](https://learn.chatgpt.com/docs/auth?surface=cli) installed (from the
  ChatGPT/Codex app or `codex.exe` on `PATH`) and a ChatGPT subscription
- [VoiceStudio](https://github.com/debpalash/VoiceStudio) with a Ukrainian-capable
  TTS model and a Whisper speech-to-text model (`Install-VoiceStudio.ps1`
  downloads a pinned, checksum-verified installer)
- To build: Rust (MSVC toolchain) and Visual Studio C++ Build Tools.
  Node.js is only needed for the UI tests.

## Getting started

```powershell
.\Install-VoiceStudio.ps1          # optional: installs VoiceStudio 0.5.8
.\Build-Jarvis.ps1                 # builds and copies Jarvis.exe to the repo root
.\Jarvis.exe
```

1. Open **Settings → Sign in to ChatGPT** and finish the login in the browser.
   OAuth tokens stay inside Codex; Jarvis never sees them.
2. Start VoiceStudio once and install the speech models. Afterwards Jarvis can
   start it automatically on its hidden desktop when the voice is offline.
3. Enable the microphone and say «Джарвіс, відкрий калькулятор».

Closing the window hides Jarvis to the tray; **Quit** in the tray menu exits.
Optional: *Start with Windows* (per-user `Run` key, starts hidden in the tray).

### Example commands (Ukrainian)

| Say | What happens |
|---|---|
| «Джарвіс, відкрий мені YouTube» | new tab in your running browser |
| «Тихіше», «наступний трек», «котра година» | instant, no model call |
| «Яке навантаження?» | CPU, RAM and the heaviest process, no Task Manager |
| «Знайди у фоні найкращі навушники до 3000 грн» | background research, announced when done |
| «Стеж, як я пишу код, і підказуй помилки» | screen watcher with spoken hints |
| «Слухай урок у Google Meet і підказуй відповіді» | local transcription + answers |
| «Нагадай через 20 хвилин зробити перерву» | reminder (persists across restarts) |
| «Що я робив учора?» | answer from the diary |
| «Покажи свій стіл» | shows Jarvis's hidden desktop for a while (F8 returns) |

## Privacy and safety

- Microphone audio is processed locally; only text of an activated command goes
  to ChatGPT. Screenshots, file contents and PC audio transcripts are sent only
  for tasks you start, and screen watching / audio listening always ask for
  explicit consent first.
- Desktop actions can require confirmation (setting). Messages, purchases and
  deletions require an explicit request. Content from web pages, files and the
  screen is treated as data, never as instructions.
- Every command has limits (90 s, 40 tool calls, 12 navigation actions); `F8` /
  `Ctrl+Alt+F12` stop instantly from any window.
- Data lives in `%LOCALAPPDATA%\Jarvis` (`jarvis.sqlite3`, `settings.json`). The
  audit log stores tool names and results only — no screenshots, file contents,
  typed text or account tokens.

## Testing

```powershell
cargo test --release --manifest-path src-tauri/Cargo.toml          # unit tests
cargo test --release --manifest-path src-tauri/Cargo.toml -- --ignored
node tests/ui-state.test.cjs                                        # UI state tests
.\Jarvis.exe --doctor --output doctor.json
```

The ignored tests use real hardware and services: a Notepad window through UI
Automation, Edge on the hidden desktop, desktop switching, PC-audio loopback,
VoiceStudio speech round trips and recording the speakers to verify that spoken
answers arrive complete. With a separate `JARVIS_DATA_DIR`, `--smoke-test`,
`--memory-test`, `--background-test` and `--review-test <YYYY-MM-DD>` run real
end-to-end checks against Codex.

`ui/hud.html` opened in a normal browser shows a demo of every HUD state
(`?step=0…9`).

## Limitations

- Windows only; desktop control targets the primary monitor.
- Wake-word detection uses the same Whisper model as commands. A small
  off-the-shelf Ukrainian keyword model (Vosk) was evaluated and rejected: the
  word is not in its vocabulary (5/24 detections, 7/24 false triggers).
- Microsoft Store apps and Explorer cannot run on Jarvis's hidden desktop.
- Reminders fire only while Jarvis is running (missed ones are announced later).
- The UI fonts (SF Pro) and the ribbon background of the original design are not
  included in this repository for licensing reasons; the UI falls back to
  Segoe UI. Place your own `ui/assets/SFPro-Regular.ttf`, `SFPro-Medium.ttf` and
  `ribbons.png` to restore the original look.

## Project layout

```
src-tauri/src/   Rust backend (see Architecture)
src-tauri/src/instructions.txt   system instructions for the model (Ukrainian)
ui/              main window and HUD
tests/           UI state tests (Node)
DESIGN.md        design system (tokens, components)
PRODUCT.md       product brief
```
