//! Text-based control of ordinary Windows apps through UI Automation.
//!
//! `pc_ui_read` lists the interactive controls of a window ("7 button: Зберегти"),
//! `pc_ui_act` presses/fills/toggles one by number — the same model as the controlled
//! browser. This replaces most screenshot + percentage-click round trips: it is faster,
//! cheaper and precise, and screenshots remain the fallback for canvas-like apps.
//!
//! COM objects live on one dedicated MTA thread; tool calls talk to it over a channel.

use crate::store::Result;
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock, mpsc};
use uiautomation::{
    UIAutomation, UIElement,
    patterns::{
        UIExpandCollapsePattern, UIInvokePattern, UISelectionItemPattern, UITogglePattern,
        UIValuePattern,
    },
    types::{ControlType, Handle, TreeScope, UIProperty},
};

const MAX_ELEMENTS: usize = 160;

enum Request {
    Read {
        handle: isize,
        reply: mpsc::Sender<Result<Value>>,
    },
    Act {
        snapshot: u64,
        element: usize,
        action: String,
        text: String,
        reply: mpsc::Sender<Result<Value>>,
    },
}

struct Snapshot {
    id: u64,
    handle: isize,
    elements: Vec<UIElement>,
}

/// One worker per desktop: UI Automation only sees the desktop its thread lives on.
/// On Jarvis's hidden desktop real mouse/keyboard input is impossible (Windows routes
/// it to the user's screen), so only semantic patterns are used there.
fn worker(desk: bool) -> &'static Mutex<mpsc::Sender<Request>> {
    static USER: OnceLock<Mutex<mpsc::Sender<Request>>> = OnceLock::new();
    static DESK: OnceLock<Mutex<mpsc::Sender<Request>>> = OnceLock::new();
    (if desk { &DESK } else { &USER }).get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Request>();
        std::thread::spawn(move || {
            let entered = if desk {
                crate::desk::enter_current_thread()
            } else {
                Ok(())
            };
            let automation = entered.and_then(|_| UIAutomation::new().map_err(|e| e.to_string()));
            let mut snapshot: Option<Snapshot> = None;
            let mut sequence = 0u64;
            for request in rx {
                let automation = match &automation {
                    Ok(a) => a,
                    Err(e) => {
                        let error = format!("UI Automation недоступна: {e}");
                        match request {
                            Request::Read { reply, .. } | Request::Act { reply, .. } => {
                                let _ = reply.send(Err(error));
                            }
                        }
                        continue;
                    }
                };
                match request {
                    Request::Read { handle, reply } => {
                        sequence += 1;
                        let result = read(automation, handle, sequence).map(|(value, elements)| {
                            snapshot = Some(Snapshot {
                                id: sequence,
                                handle,
                                elements,
                            });
                            value
                        });
                        let _ = reply.send(result);
                    }
                    Request::Act {
                        snapshot: id,
                        element,
                        action,
                        text,
                        reply,
                    } => {
                        let result = match &snapshot {
                            Some(s) if s.id == id => match s.elements.get(element) {
                                Some(e) => act(e, s.handle, &action, &text, !desk),
                                None => Err("Немає елемента з таким номером.".into()),
                            },
                            _ => Err("Список елементів застарів. Викличте pc_ui_read знову.".into()),
                        };
                        let _ = reply.send(result);
                    }
                }
            }
        });
        Mutex::new(tx)
    })
}

fn ask(desk: bool, build: impl FnOnce(mpsc::Sender<Result<Value>>) -> Request) -> Result<Value> {
    let (tx, rx) = mpsc::channel();
    worker(desk)
        .lock()
        .unwrap()
        .send(build(tx))
        .map_err(|_| "UI Automation зупинилась.".to_string())?;
    rx.recv_timeout(std::time::Duration::from_secs(25))
        .map_err(|_| "Вікно не відповіло UI Automation за 25 с.".to_string())?
}

pub fn read_window(handle: isize) -> Result<Value> {
    ask(false, |reply| Request::Read { handle, reply })
}
pub fn act_element(snapshot: u64, element: usize, action: &str, text: &str) -> Result<Value> {
    act_on(false, snapshot, element, action, text)
}
/// Same on Jarvis's hidden desktop.
pub fn desk_read_window(handle: isize) -> Result<Value> {
    ask(true, |reply| Request::Read { handle, reply })
}
pub fn desk_act_element(snapshot: u64, element: usize, action: &str, text: &str) -> Result<Value> {
    act_on(true, snapshot, element, action, text)
}
fn act_on(desk: bool, snapshot: u64, element: usize, action: &str, text: &str) -> Result<Value> {
    let action = action.to_string();
    let text = text.to_string();
    ask(desk, |reply| Request::Act {
        snapshot,
        element,
        action,
        text,
        reply,
    })
}

fn kind(t: ControlType) -> Option<&'static str> {
    Some(match t {
        ControlType::Button | ControlType::SplitButton => "button",
        ControlType::CheckBox => "checkbox",
        ControlType::RadioButton => "radio",
        ControlType::ComboBox => "combobox",
        ControlType::Edit => "edit",
        ControlType::Document => "document",
        ControlType::Hyperlink => "link",
        ControlType::ListItem => "item",
        ControlType::MenuItem => "menuitem",
        ControlType::TabItem => "tab",
        ControlType::TreeItem => "treeitem",
        ControlType::DataItem => "row",
        ControlType::Slider => "slider",
        ControlType::Spinner => "spinner",
        ControlType::Text => "text",
        ControlType::Header | ControlType::HeaderItem => "header",
        _ => return None,
    })
}

fn read(automation: &UIAutomation, handle: isize, id: u64) -> Result<(Value, Vec<UIElement>)> {
    let e = |e: uiautomation::Error| e.to_string();
    let window = automation
        .element_from_handle(Handle::from(handle))
        .map_err(e)?;
    let cache = automation.create_cache_request().map_err(e)?;
    for property in [
        UIProperty::Name,
        UIProperty::ControlType,
        UIProperty::IsEnabled,
        UIProperty::IsOffscreen,
    ] {
        cache.add_property(property).map_err(e)?;
    }
    let condition = automation.get_control_view_condition().map_err(e)?;
    let all = window
        .find_all_build_cache(TreeScope::Descendants, &condition, &cache)
        .map_err(e)?;
    let mut lines = Vec::new();
    let mut texts = Vec::new();
    let mut kept = Vec::new();
    let mut total = 0;
    for element in all {
        let Ok(control) = element.get_cached_control_type() else {
            continue;
        };
        let Some(kind) = kind(control) else { continue };
        if element.is_cached_offscreen().unwrap_or(false)
            || !element.is_cached_enabled().unwrap_or(true)
        {
            continue;
        }
        let name: String = element
            .get_cached_name()
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if kind == "text" {
            // Static labels give context but cannot be acted on; keep a few of them.
            if !name.is_empty() && texts.len() < 25 {
                texts.push(name.chars().take(80).collect::<String>());
            }
            continue;
        }
        if name.is_empty() && !matches!(kind, "edit" | "document" | "combobox") {
            continue;
        }
        total += 1;
        if kept.len() >= MAX_ELEMENTS {
            continue;
        }
        let mut line = format!("{} {kind}: {}", kept.len(), name.chars().take(90).collect::<String>());
        if matches!(kind, "edit" | "combobox")
            && let Ok(pattern) = element.get_pattern::<UIValuePattern>()
            && let Ok(value) = pattern.get_value()
            && !value.is_empty()
            && !element.is_password().unwrap_or(false)
        {
            line.push_str(&format!(" = «{}»", value.chars().take(60).collect::<String>()));
        }
        if matches!(kind, "checkbox")
            && let Ok(pattern) = element.get_pattern::<UITogglePattern>()
            && let Ok(state) = pattern.get_toggle_state()
        {
            line.push_str(&format!(" [{state:?}]"));
        }
        lines.push(line);
        kept.push(element);
    }
    let title = window.get_name().unwrap_or_default();
    if kept.is_empty() {
        return Err(format!(
            "Вікно «{title}» не надає елементів UI Automation. Скористайтеся pc_screenshot."
        ));
    }
    Ok((
        json!({
            "window": title,
            "snapshot": id.to_string(),
            "elements": lines.join("\n"),
            "labels": texts,
            "truncated": total > kept.len(),
            "hint": "Act with pc_ui_act(snapshot, element, action). Numbers expire on the next read."
        }),
        kept,
    ))
}

fn act(
    element: &UIElement,
    handle: isize,
    action: &str,
    text: &str,
    allow_input: bool,
) -> Result<Value> {
    // Physical fallbacks would land on the user's screen when acting on Jarvis's desktop.
    let physical = |what: &str| -> Result<()> {
        if allow_input {
            Ok(())
        } else {
            Err(format!(
                "На столі Джарвіса доступні лише дії без миші, а {what} не підтримує цей елемент."
            ))
        }
    };
    let e = |e: uiautomation::Error| e.to_string();
    let name = element.get_name().unwrap_or_default();
    match action {
        "click" => {
            // Prefer semantic patterns: they work even if the window is covered.
            if let Ok(p) = element.get_pattern::<UIInvokePattern>()
                && p.invoke().is_ok()
            {
                return Ok(json!({"done":"invoked","element":name}));
            }
            if let Ok(p) = element.get_pattern::<UISelectionItemPattern>()
                && p.select().is_ok()
            {
                return Ok(json!({"done":"selected","element":name}));
            }
            if let Ok(p) = element.get_pattern::<UITogglePattern>()
                && p.toggle().is_ok()
            {
                return Ok(json!({"done":"toggled","element":name}));
            }
            if let Ok(p) = element.get_pattern::<UIExpandCollapsePattern>()
                && p.expand().is_ok()
            {
                return Ok(json!({"done":"expanded","element":name}));
            }
            physical("клік")?;
            physical_click(element, handle)?;
            Ok(json!({"done":"clicked","element":name}))
        }
        "double_click" => {
            physical("подвійний клік")?;
            physical_click(element, handle)?;
            std::thread::sleep(std::time::Duration::from_millis(60));
            physical_click(element, handle)?;
            Ok(json!({"done":"double_clicked","element":name}))
        }
        "set_text" => {
            if let Ok(p) = element.get_pattern::<UIValuePattern>()
                && !p.is_readonly().unwrap_or(true)
                && p.set_value(text).is_ok()
            {
                return Ok(json!({"done":"text_set","element":name}));
            }
            // Editors without ValuePattern (e.g. code editors): focus and type.
            physical("введення з клавіатури")?;
            crate::desktop::focus(handle)?;
            element.set_focus().map_err(e)?;
            std::thread::sleep(std::time::Duration::from_millis(80));
            crate::desktop::type_unicode(text)?;
            Ok(json!({"done":"typed","element":name}))
        }
        "focus" => {
            if allow_input {
                crate::desktop::focus(handle)?;
            }
            element.set_focus().map_err(e)?;
            Ok(json!({"done":"focused","element":name}))
        }
        "toggle" => {
            element
                .get_pattern::<UITogglePattern>()
                .and_then(|p| p.toggle())
                .map_err(|_| "Елемент не перемикається.".to_string())?;
            Ok(json!({"done":"toggled","element":name}))
        }
        "expand" | "collapse" => {
            let p = element
                .get_pattern::<UIExpandCollapsePattern>()
                .map_err(|_| "Елемент не розгортається.".to_string())?;
            if action == "expand" { p.expand() } else { p.collapse() }.map_err(e)?;
            Ok(json!({"done":action,"element":name}))
        }
        _ => Err(format!("Невідома дія: {action}")),
    }
}

fn physical_click(element: &UIElement, handle: isize) -> Result<()> {
    let rect = element
        .get_bounding_rectangle()
        .map_err(|e| e.to_string())?;
    if rect.get_width() <= 0 {
        return Err("Елемент не має видимої області.".into());
    }
    crate::desktop::focus(handle)?;
    crate::desktop::click_at(
        (rect.get_left() + rect.get_right()) / 2,
        (rect.get_top() + rect.get_bottom()) / 2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "opens a real Notepad window to verify UI Automation end to end"]
    fn reads_and_fills_a_real_notepad_window() {
        let before: Vec<i64> = crate::desktop::windows()
            .iter()
            .filter_map(|w| w["handle"].as_i64())
            .collect();
        // A dedicated temp file becomes the active tab, so the user's own restored
        // Notepad tabs are never the target.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("jarvis-uia-test.txt");
        std::fs::write(&file, "").unwrap();
        std::process::Command::new("notepad.exe").arg(&file).spawn().unwrap();
        let mut handle = 0;
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if let Some(w) = crate::desktop::windows().into_iter().find(|w| {
                let t = w["title"].as_str().unwrap_or("");
                !before.contains(&w["handle"].as_i64().unwrap())
                    && t.contains("jarvis-uia-test")
            }) {
                handle = w["handle"].as_i64().unwrap() as isize;
                break;
            }
        }
        assert!(handle != 0, "Notepad window not found");
        std::thread::sleep(std::time::Duration::from_millis(800));
        let started = std::time::Instant::now();
        let snapshot = read_window(handle).unwrap();
        println!("read in {:?}\n{}", started.elapsed(), snapshot["elements"].as_str().unwrap());
        let id: u64 = snapshot["snapshot"].as_str().unwrap().parse().unwrap();
        let lines = snapshot["elements"].as_str().unwrap();
        let editor = lines
            .lines()
            .find(|l| l.contains(" document:") || l.contains(" edit:"))
            .and_then(|l| l.split(' ').next())
            .and_then(|n| n.parse::<usize>().ok())
            .expect("no editor element");
        let result = act_element(id, editor, "set_text", "Привіт від Jarvis").unwrap();
        println!("{result}");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let again = read_window(handle).unwrap();
        println!("{}", again["elements"].as_str().unwrap());
        assert!(act_element(id, editor, "focus", "").is_err(), "old snapshot must expire");
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                handle as _,
                windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                0,
                0,
            );
        }
    }
}
