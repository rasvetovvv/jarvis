use crate::store::Result;
use std::{
    mem::{size_of, zeroed},
    os::windows::io::AsRawHandle,
    process::Child,
    ptr::null_mut,
    sync::{Arc, atomic::Ordering},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::JobObjects::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub fn child_job(child: &Child) -> Result<isize> {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err("Не вдалося створити ізольовану групу процесів Codex.".into());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as _,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
            || AssignProcessToJobObject(job, child.as_raw_handle()) == 0
        {
            CloseHandle(job);
            return Err(format!(
                "Windows не дозволила групування процесів Codex: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(job as isize)
    }
}

fn send(events: &[INPUT]) -> Result<()> {
    if unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    } != events.len() as u32
    {
        return Err("Windows заблокувала введення. Перевірте активне вікно та його права.".into());
    }
    Ok(())
}
fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
/// Unicode typing without a stop check, for short UI Automation fallbacks.
pub fn type_unicode(text: &str) -> Result<()> {
    if text.chars().count() > 5000 || text.chars().any(|c| c.is_control() && c != '\n') {
        return Err("До 5000 символів, без керівних символів.".into());
    }
    for unit in text.encode_utf16() {
        send(&[
            key(0, unit, KEYEVENTF_UNICODE),
            key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        ])?;
    }
    Ok(())
}
/// Left click at absolute screen pixels (UI Automation bounding rectangles).
pub fn click_at(x: i32, y: i32) -> Result<()> {
    unsafe {
        if SetCursorPos(x, y) == 0 {
            return Err("Не вдалося перемістити курсор.".into());
        }
    }
    send(&[mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)])
}
/// The window the user is working in: the foreground one, or — when Jarvis itself is
/// in front — the next visible app window in z-order.
pub fn target_window() -> Result<isize> {
    let front = foreground();
    let is_jarvis = |handle: isize| {
        windows()
            .iter()
            .any(|w| w["handle"].as_i64() == Some(handle as i64) && w["title"] == "Jarvis")
    };
    if front != 0 && !is_jarvis(front) {
        return Ok(front);
    }
    windows()
        .iter()
        .filter(|w| w["title"] != "Jarvis" && w["minimized"] == false)
        .filter_map(|w| w["handle"].as_i64())
        .map(|h| h as isize)
        .next()
        .ok_or_else(|| "Немає відкритого вікна програми.".into())
}
pub fn type_text(text: &str, state: &crate::Shared) -> Result<()> {
    if text.chars().count() > 5000 || text.chars().any(char::is_control) {
        return Err("До 5000 символів, без переносів рядка та керівних символів.".into());
    }
    for unit in text.encode_utf16() {
        if state.stopped.load(Ordering::SeqCst) {
            return Err("Введення зупинено.".into());
        }
        send(&[
            key(0, unit, KEYEVENTF_UNICODE),
            key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        ])?;
    }
    Ok(())
}
pub fn hotkey(keys: &[String]) -> Result<()> {
    if keys.is_empty() || keys.len() > 4 {
        return Err("Від 1 до 4 клавіш.".into());
    }
    let mut values = Vec::new();
    for k in keys {
        let value = match k.to_lowercase().as_str() {
            "ctrl" | "control" => VK_CONTROL,
            "alt" => VK_MENU,
            "shift" => VK_SHIFT,
            "win" => VK_LWIN,
            "enter" => VK_RETURN,
            "tab" => VK_TAB,
            "esc" | "escape" => VK_ESCAPE,
            "space" => VK_SPACE,
            "backspace" => VK_BACK,
            "delete" => VK_DELETE,
            "up" => VK_UP,
            "down" => VK_DOWN,
            "left" => VK_LEFT,
            "right" => VK_RIGHT,
            "home" => VK_HOME,
            "end" => VK_END,
            "pageup" => VK_PRIOR,
            "pagedown" => VK_NEXT,
            s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => {
                s.as_bytes()[0].to_ascii_uppercase() as u16
            }
            s if s.starts_with('f') => {
                let n = s[1..].parse::<u16>().map_err(|_| "Невідома клавіша")?;
                if !(1..=12).contains(&n) {
                    return Err("F1–F12.".into());
                }
                VK_F1 + n - 1
            }
            _ => return Err(format!("Невідома клавіша: {k}")),
        };
        values.push(value);
    }
    let mut events: Vec<INPUT> = values.iter().map(|v| key(*v, 0, 0)).collect();
    events.extend(values.iter().rev().map(|v| key(*v, 0, KEYEVENTF_KEYUP)));
    send(&events)
}
/// System media and volume keys. They go to whatever player Windows routes media
/// keys to, so no window needs focus and nothing is typed into the active app.
pub fn media(action: &str, steps: u32) -> Result<()> {
    let vk = match action {
        "play_pause" => VK_MEDIA_PLAY_PAUSE,
        "next" => VK_MEDIA_NEXT_TRACK,
        "previous" => VK_MEDIA_PREV_TRACK,
        "stop" => VK_MEDIA_STOP,
        "volume_up" => VK_VOLUME_UP,
        "volume_down" => VK_VOLUME_DOWN,
        "mute" => VK_VOLUME_MUTE,
        _ => return Err(format!("Невідома медіадія: {action}")),
    };
    let repeat = if action.starts_with("volume_") {
        steps.clamp(1, 25)
    } else {
        1
    };
    for _ in 0..repeat {
        send(&[
            key(vk, 0, KEYEVENTF_EXTENDEDKEY),
            key(vk, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
        ])?;
    }
    Ok(())
}
pub fn click(x: f64, y: f64, right: bool) -> Result<()> {
    if !x.is_finite()
        || !y.is_finite()
        || !(0.0..=100.0).contains(&x)
        || !(0.0..=100.0).contains(&y)
    {
        return Err("Координати: 0–100 відсотків.".into());
    }
    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if SetCursorPos(
            ((x / 100.0 * width as f64) as i32).min(width - 1),
            ((y / 100.0 * height as f64) as i32).min(height - 1),
        ) == 0
        {
            return Err("Не вдалося перемістити курсор.".into());
        }
    }
    let down = if right {
        MOUSEEVENTF_RIGHTDOWN
    } else {
        MOUSEEVENTF_LEFTDOWN
    };
    let up = if right {
        MOUSEEVENTF_RIGHTUP
    } else {
        MOUSEEVENTF_LEFTUP
    };
    send(&[mouse(down, 0), mouse(up, 0)])
}
fn mouse(flags: u32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
pub fn scroll(amount: i32) -> Result<()> {
    if !(-10..=10).contains(&amount) {
        return Err("Прокручування: -10–10.".into());
    }
    send(&[mouse(MOUSEEVENTF_WHEEL, (amount * 120) as u32)])
}

pub fn screenshot() -> Result<Vec<u8>> {
    capture().map(|(jpeg, _)| jpeg)
}
/// True when two screen signatures differ in less than 0.3% of their pixels.
pub fn similar(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let changed = a
        .iter()
        .zip(b)
        .filter(|(x, y)| x.abs_diff(**y) > 10)
        .count();
    (changed as f64) < a.len() as f64 * 0.003
}
/// Primary monitor as JPEG plus a small grayscale signature for change detection.
pub fn capture() -> Result<(Vec<u8>, Vec<u8>)> {
    unsafe {
        let screen = GetDC(null_mut());
        let memory = CreateCompatibleDC(screen);
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if screen.is_null() || memory.is_null() || width <= 0 || height <= 0 {
            return Err("Екран недоступний.".into());
        }
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap);
        let copied = BitBlt(
            memory,
            0,
            0,
            width,
            height,
            screen,
            0,
            0,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(memory, previous);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        let rows = if copied != 0 {
            GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                bgra.as_mut_ptr() as _,
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(null_mut(), screen);
        if rows == 0 {
            return Err("Не вдалося зробити знімок екрана.".into());
        }
        let rgb: Vec<u8> = bgra
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0]])
            .collect();
        let image = image::RgbImage::from_raw(width as u32, height as u32, rgb)
            .ok_or("Невірний формат знімка.")?;
        let resized = image::DynamicImage::ImageRgb8(image).thumbnail(1440, 1000);
        let mut output = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 85)
            .encode_image(&resized)
            .map_err(|e| e.to_string())?;
        let signature = resized.thumbnail_exact(240, 135).to_luma8().into_raw();
        Ok((output, signature))
    }
}
/// Shows a window without activating it and keeps it out of Alt+Tab (the HUD).
pub fn show_overlay(handle: isize, visible: bool) {
    unsafe {
        let ex = GetWindowLongPtrW(handle as _, GWL_EXSTYLE);
        SetWindowLongPtrW(
            handle as _,
            GWL_EXSTYLE,
            ex | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST) as isize,
        );
        ShowWindow(handle as _, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}
pub fn foreground() -> isize {
    unsafe { GetForegroundWindow() as isize }
}
pub fn windows() -> Vec<serde_json::Value> {
    unsafe extern "system" fn collect(handle: HWND, data: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(handle) == 0 || !GetWindow(handle, GW_OWNER).is_null() {
                return 1;
            }
            let mut title = [0u16; 512];
            let length = GetWindowTextW(handle, title.as_mut_ptr(), title.len() as i32);
            if length > 0 {
                let rows = &mut *(data as *mut Vec<serde_json::Value>);
                rows.push(serde_json::json!({"handle":handle as i64,"title":String::from_utf16_lossy(&title[..length as usize]),"minimized":IsIconic(handle)!=0}));
            }
            1
        }
    }
    let mut rows = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect),
            &mut rows as *mut Vec<serde_json::Value> as LPARAM,
        );
    }
    rows
}
pub fn focus(handle: isize) -> Result<()> {
    if handle == 0 {
        return Err("Немає активного цільового вікна.".into());
    }
    unsafe {
        if IsWindow(handle as _) == 0 {
            return Err("Цільове вікно вже закрито.".into());
        }
        if IsIconic(handle as _) != 0 {
            ShowWindow(handle as _, SW_RESTORE);
        }
        if foreground() != handle {
            // Tool calls run on worker threads. Temporarily join input queues
            // while activating a real window, then always detach them again.
            use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
            let mut message: MSG = zeroed();
            PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
            let current = GetCurrentThreadId();
            let front = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
            let target = GetWindowThreadProcessId(handle as _, null_mut());
            let mut attached = Vec::new();
            for thread in [front, target] {
                if thread != 0
                    && thread != current
                    && !attached.contains(&thread)
                    && AttachThreadInput(current, thread, 1) != 0
                {
                    attached.push(thread);
                }
            }
            BringWindowToTop(handle as _);
            SetForegroundWindow(handle as _);
            for thread in attached {
                AttachThreadInput(current, thread, 0);
            }
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    if foreground() != handle {
        return Err("Не вдалося активувати цільове вікно. Дію скасовано.".into());
    }
    Ok(())
}

pub struct InstanceGuard(isize);
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0 as _);
        }
    }
}
pub fn single_instance() -> Result<Option<InstanceGuard>> {
    let name: Vec<u16> = "Local\\JarvisPersonalAssistantRustV1"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe {
        let handle =
            windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return Err("Не вдалося перевірити запущений Jarvis.".into());
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            let title: Vec<u16> = "Jarvis".encode_utf16().chain(Some(0)).collect();
            let window = FindWindowW(std::ptr::null(), title.as_ptr());
            if !window.is_null() {
                ShowWindow(window, SW_RESTORE);
                SetForegroundWindow(window);
            }
            return Ok(None);
        }
        Ok(Some(InstanceGuard(handle as isize)))
    }
}

pub fn register_stop(state: Arc<crate::Shared>) {
    std::thread::spawn(move || unsafe {
        let legacy = RegisterHotKey(
            null_mut(),
            0x4a56,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_F12 as u32,
        ) != 0;
        let simple = RegisterHotKey(null_mut(), 0x4a57, MOD_NOREPEAT, VK_F8 as u32) != 0;
        if !legacy && !simple {
            state.event(
                "notice",
                serde_json::json!("F8 та Ctrl+Alt+F12 зайняті іншими програмами. Скористайтеся кнопкою «Зупинити» або меню трею."),
            );
            return;
        }
        let mut message: MSG = zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            if message.message == WM_HOTKEY {
                state.user_stop();
            }
        }
        UnregisterHotKey(null_mut(), 0x4a56);
        UnregisterHotKey(null_mut(), 0x4a57);
    });
}
