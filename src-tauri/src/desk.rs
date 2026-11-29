//! Jarvis's own hidden desktop (a separate Win32 desktop, like Sysinternals Desktops).
//!
//! Programs Jarvis starts for its own work — its controlled Edge and classic apps —
//! run here, invisible, and are driven only through DevTools and UI Automation
//! patterns. Windows delivers the real mouse and keyboard only to the desktop the
//! user is looking at, so nothing Jarvis does here can touch the user's windows.
//! The user can look at it for a while with `show`; it always switches back.
//!
//! Limits: Microsoft Store apps (Calculator, the new Notepad, Settings) and Explorer
//! always open on the user's desktop; they cannot run here.

use crate::store::Result;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    System::{
        StationsAndDesktops::{
            CreateDesktopW, EnumDesktopWindows, HDESK, OpenDesktopW, SetThreadDesktop,
            SwitchDesktop,
        },
        Threading::{CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW},
    },
    UI::{
        Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, VK_F8, VK_F12},
        WindowsAndMessaging::{
            GetWindow, GetWindowTextW, GW_OWNER, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW,
            WM_HOTKEY,
        },
    },
};

pub const NAME: &str = "JarvisDesk";
const GENERIC_ALL: u32 = 0x1000_0000;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The desktop handle, created on first use and kept for the life of Jarvis.
pub fn handle() -> Result<isize> {
    static DESK: OnceLock<Mutex<isize>> = OnceLock::new();
    let slot = DESK.get_or_init(|| Mutex::new(0));
    let mut desk = slot.lock().unwrap();
    if *desk != 0 {
        return Ok(*desk);
    }
    let name = wide(NAME);
    let created = unsafe {
        let open = OpenDesktopW(name.as_ptr(), 0, 0, GENERIC_ALL);
        if open.is_null() {
            CreateDesktopW(
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                GENERIC_ALL,
                std::ptr::null(),
            )
        } else {
            open
        }
    };
    if created.is_null() {
        return Err(format!(
            "Windows не створила робочий стіл Джарвіса: {}",
            std::io::Error::last_os_error()
        ));
    }
    *desk = created as isize;
    Ok(*desk)
}

/// Moves the calling thread onto Jarvis's desktop. Only for fresh worker threads
/// that own no windows yet (UI Automation worker, hotkey watcher).
pub fn enter_current_thread() -> Result<()> {
    let desk = handle()?;
    if unsafe { SetThreadDesktop(desk as HDESK) } == 0 {
        return Err(format!(
            "Потік не перейшов на стіл Джарвіса: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    format!("\"{}\"", arg.replace('"', "\\\""))
}

/// Starts a program on Jarvis's desktop and returns its process id.
pub fn spawn(executable: &Path, args: &[String]) -> Result<u32> {
    handle()?;
    let mut command = quote(&executable.display().to_string());
    for arg in args {
        command.push(' ');
        command.push_str(&quote(arg));
    }
    let mut command = wide(&command);
    let mut desktop = wide(&format!("WinSta0\\{NAME}"));
    let mut info: STARTUPINFOW = unsafe { std::mem::zeroed() };
    info.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    info.lpDesktop = desktop.as_mut_ptr();
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessW(
            std::ptr::null(),
            command.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            0,
            std::ptr::null(),
            std::ptr::null(),
            &info,
            &mut process,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Не вдалося запустити програму на столі Джарвіса: {}",
            std::io::Error::last_os_error()
        ));
    }
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(process.dwProcessId)
}

/// Visible top-level windows on Jarvis's desktop.
pub fn windows() -> Result<Vec<Value>> {
    unsafe extern "system" fn collect(handle: HWND, data: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(handle) == 0 || !GetWindow(handle, GW_OWNER).is_null() {
                return 1;
            }
            let mut title = [0u16; 512];
            let length = GetWindowTextW(handle, title.as_mut_ptr(), title.len() as i32);
            if length > 0 {
                let rows = &mut *(data as *mut Vec<Value>);
                rows.push(json!({"handle":handle as i64,"title":String::from_utf16_lossy(&title[..length as usize])}));
            }
            1
        }
    }
    let desk = handle()?;
    let mut rows: Vec<Value> = Vec::new();
    unsafe {
        EnumDesktopWindows(
            desk as HDESK,
            Some(collect),
            &mut rows as *mut Vec<Value> as LPARAM,
        );
    }
    Ok(rows)
}

pub fn owns_window(handle: isize) -> bool {
    windows().is_ok_and(|w| w.iter().any(|w| w["handle"].as_i64() == Some(handle as i64)))
}

static SHOWING: AtomicBool = AtomicBool::new(false);

/// Lets the user look at (and use) Jarvis's desktop for `seconds`, then always switches
/// back to the normal desktop. F8 or Ctrl+Alt+F12 returns earlier. If anything fails,
/// Ctrl+Alt+Del → Cancel also returns to the normal desktop.
pub fn show(seconds: u64) -> Result<()> {
    let seconds = seconds.clamp(5, 600);
    if SHOWING.swap(true, Ordering::SeqCst) {
        return Err("Стіл Джарвіса вже показано.".into());
    }
    let desk = match handle() {
        Ok(d) => d,
        Err(e) => {
            SHOWING.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    let default = unsafe { OpenDesktopW(wide("Default").as_ptr(), 0, 0, GENERIC_ALL) };
    if default.is_null() {
        SHOWING.store(false, Ordering::SeqCst);
        return Err("Не вдалося відкрити звичайний робочий стіл.".into());
    }
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let default_handle = default as isize;
    std::thread::spawn(move || {
        let default = default_handle as HDESK;
        // Hotkeys belong to a desktop: register them from a thread living on Jarvis's.
        let on_desk = unsafe { SetThreadDesktop(desk as HDESK) } != 0;
        if on_desk {
            unsafe {
                RegisterHotKey(std::ptr::null_mut(), 0x4a60, MOD_NOREPEAT, VK_F8 as u32);
                RegisterHotKey(
                    std::ptr::null_mut(),
                    0x4a61,
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    VK_F12 as u32,
                );
            }
        }
        let switched = unsafe { SwitchDesktop(desk as HDESK) } != 0;
        let _ = ready_tx.send(switched);
        if switched {
            let until = Instant::now() + Duration::from_secs(seconds);
            let mut message: MSG = unsafe { std::mem::zeroed() };
            while Instant::now() < until {
                let pressed = unsafe {
                    PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0
                        && message.message == WM_HOTKEY
                };
                if pressed || !SHOWING.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // Retry: switching back must never be skipped.
            for _ in 0..20 {
                if unsafe { SwitchDesktop(default) } != 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        unsafe {
            windows_sys::Win32::System::StationsAndDesktops::CloseDesktop(default);
        }
        SHOWING.store(false, Ordering::SeqCst);
    });
    match ready_rx.recv_timeout(Duration::from_secs(3)) {
        Ok(true) => Ok(()),
        _ => Err("Windows не дозволила перемкнутися на стіл Джарвіса.".into()),
    }
}
/// Resolves a Start-menu shortcut to its target and arguments (classic apps only).
pub fn resolve_shortcut(path: &Path) -> Result<(std::path::PathBuf, Vec<String>)> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
    {
        return Ok((path.to_path_buf(), Vec::new()));
    }
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath; $s.Arguments",
        path.display().to_string().replace('\'', "''")
    );
    let output = crate::config::hidden(std::process::Command::new("powershell.exe").args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &script,
    ]))
    .output()
    .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let target = lines.next().unwrap_or("").trim().to_string();
    let args = lines.next().unwrap_or("").trim().to_string();
    let target = std::path::PathBuf::from(target);
    if !target
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        || !target.is_file()
    {
        return Err("Це програма з Microsoft Store або системний ярлик: вона відкривається лише на вашому столі.".into());
    }
    let args = if args.is_empty() {
        Vec::new()
    } else {
        // Shortcut arguments are one command-line string; pass simple ones through.
        args.split_whitespace().map(str::to_string).collect()
    };
    Ok((target, args))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_line_arguments_are_quoted() {
        assert_eq!(quote("C:\\Program Files\\x.exe"), "\"C:\\Program Files\\x.exe\"");
        assert_eq!(quote("--flag"), "--flag");
        assert_eq!(quote(""), "\"\"");
    }
    #[test]
    #[ignore = "creates the hidden desktop and runs a real program on it"]
    fn programs_run_on_the_hidden_desktop_and_stay_off_the_users_screen() {
        // Character Map is a classic Win32 app (Store apps cannot run here).
        let app = std::path::PathBuf::from(std::env::var("WINDIR").unwrap())
            .join("System32")
            .join("charmap.exe");
        let before = windows().unwrap().len();
        let pid = spawn(&app, &[]).unwrap();
        let mut found = None;
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(150));
            let now = windows().unwrap();
            if now.len() > before {
                found = now.last().cloned();
                break;
            }
        }
        println!("pid {pid}, window on Jarvis desktop: {found:?}");
        let title = found
            .as_ref()
            .and_then(|w| w["title"].as_str())
            .unwrap_or("-")
            .to_string();
        let user_side = crate::desktop::windows()
            .iter()
            .any(|w| w["title"].as_str() == Some(title.as_str()));
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output();
        assert!(found.is_some(), "window exists on the hidden desktop");
        assert!(!user_side, "and is not on the user's desktop");
    }
}

/// Name of the desktop that currently receives the user's input ("Default" normally).
#[cfg(test)]
pub fn input_desktop_name() -> Option<String> {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
    };
    unsafe {
        let input = OpenInputDesktop(0, 0, 0x0001); // DESKTOP_READOBJECTS
        if input.is_null() {
            return None;
        }
        let mut name = [0u16; 128];
        let mut needed = 0u32;
        let ok = GetUserObjectInformationW(
            input as _,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            (name.len() * 2) as u32,
            &mut needed,
        ) != 0;
        CloseDesktop(input);
        ok.then(|| {
            let len = name.iter().position(|&c| c == 0).unwrap_or(0);
            String::from_utf16_lossy(&name[..len])
        })
    }
}

#[cfg(test)]
mod show_tests {
    #[test]
    #[ignore = "switches the real screen to Jarvis's desktop for 5 seconds"]
    fn showing_the_desktop_always_switches_back() {
        assert_eq!(super::input_desktop_name().as_deref(), Some("Default"));
        super::show(5).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let during = super::input_desktop_name();
        std::thread::sleep(std::time::Duration::from_secs(6));
        let after = super::input_desktop_name();
        println!("during: {during:?}, after: {after:?}");
        assert_eq!(during.as_deref(), Some(super::NAME));
        assert_eq!(after.as_deref(), Some("Default"));
    }
}
#[cfg(test)]
mod voicestudio_tests {
    #[test]
    #[ignore = "starts the real VoiceStudio on Jarvis's hidden desktop"]
    fn voicestudio_serves_its_api_from_the_hidden_desktop() {
        let exe = dirs::data_local_dir().unwrap().join("Programs/VoiceStudio/VoiceStudio.exe");
        let started = std::time::Instant::now();
        super::spawn(&exe, &[]).unwrap();
        let client = reqwest::blocking::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(2)).build().unwrap();
        let mut ready = false;
        while started.elapsed() < std::time::Duration::from_secs(150) {
            if client.get("http://127.0.0.1:3900/health").send().is_ok_and(|r| r.status().is_success()) {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        println!("ready={ready} after {:?}; windows on Jarvis desktop: {:?}", started.elapsed(), super::windows().unwrap());
        let user_side = crate::desktop::windows().iter().any(|w| w["title"].as_str().unwrap_or("").contains("VoiceStudio"));
        println!("VoiceStudio window on the user's desktop: {user_side}");
        assert!(ready);
    }
}
