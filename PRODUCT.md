# Jarvis

<!-- impeccable:product-schema 1 -->

## Platform

Native Windows desktop, background tray process. Rust backend and Tauri WebView2 UI.

## Users

One personal computer owner. The user speaks Ukrainian and wants a personal assistant.

## Product Purpose

Control the PC by speech; save facts and notes; deliver reminders.

## Capabilities and Constraints

Confirmed: continuous listening for “Джарвіс”; applications, websites, files, mouse,
keyboard and screen; VoiceStudio replaces ElevenLabs; ChatGPT subscription OAuth.
Speech recognition and generation run locally in VoiceStudio. ChatGPT receives
commands after activation and screenshots/files approved for the requested task.
Reminders require Jarvis to run; overdue entries survive restart and sleep.
The first version controls the primary monitor, allowlisted apps and user text files.

## Implementation assumptions

Confirmed stack: Rust. Confirmed model: gpt-6.1-sol with medium reasoning effort,
changed by the user from high for faster responses. Ukrainian and English input.
Confirmed design reference: the author's Zenith launcher (Rust/Tauri),
which is a Rust/Tauri launcher with a black surface, white controls, SF Pro type
and an abstract dark ribbon background. Adapt this identity to an assistant.
Local SQLite stores persistent state outside the OneDrive source directory.
Confirmations are enabled for desktop input; screenshots need separate consent by default.
No automatic Windows login startup is configured.
