use crate::{config, store::Result, tools::validate_url};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

// An isolated Edge profile keeps remote debugging out of the user's ordinary
// browser. Discover its random localhost port through DevToolsActivePort.
pub struct Browser {
    profile: PathBuf,
    headless: bool,
    /// Launch Edge on Jarvis's hidden desktop: DevTools control needs no screen.
    isolated: std::sync::atomic::AtomicBool,
}
impl Default for Browser {
    fn default() -> Self {
        Self {
            profile: config::directory().join("Browser"),
            headless: false,
            isolated: std::sync::atomic::AtomicBool::new(true),
        }
    }
}

struct Connection {
    socket: WebSocket<TcpStream>,
    sequence: u64,
}
impl Connection {
    fn open(address: &str, port: u16) -> Result<Self> {
        let url = url::Url::parse(address).map_err(|e| e.to_string())?;
        if url.scheme() != "ws"
            || !matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
            || url.port() != Some(port)
        {
            return Err("Неприпустима адреса керованого браузера.".into());
        }
        let stream = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_secs(3),
        )
        .map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let (socket, _) = tungstenite::client(address, stream).map_err(|e| e.to_string())?;
        Ok(Self {
            socket,
            sequence: 0,
        })
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.sequence += 1;
        let id = self.sequence;
        self.socket
            .send(Message::Text(
                json!({"id":id,"method":method,"params":params})
                    .to_string()
                    .into(),
            ))
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Message::Text(text) = self.socket.read().map_err(|e| e.to_string())? {
                let response: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                if response["id"] == id {
                    if !response["error"].is_null() {
                        return Err(format!("Браузер: {}", response["error"]));
                    }
                    return Ok(response["result"].clone());
                }
            }
        }
        Err("Браузер не відповів вчасно.".into())
    }
    fn evaluate(&mut self, expression: String) -> Result<Value> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        let world = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId":tree["frameTree"]["frame"]["id"],"worldName":"Jarvis"}),
        )?;
        let result = self.call("Runtime.evaluate", json!({"expression":expression,"contextId":world["executionContextId"],"returnByValue":true,"awaitPromise":true,"timeout":8000}))?;
        if !result["exceptionDetails"].is_null() {
            return Err(format!(
                "Сторінка: {}",
                result["exceptionDetails"]["exception"]["description"]
                    .as_str()
                    .unwrap_or("не вдалося виконати дію")
            ));
        }
        Ok(result["result"]["value"].clone())
    }
}

impl Browser {
    pub fn set_isolated(&self, isolated: bool) {
        self.isolated
            .store(isolated, std::sync::atomic::Ordering::SeqCst);
    }
    fn http() -> Result<Client> {
        Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| e.to_string())
    }
    fn endpoint(&self) -> Result<(u16, String)> {
        let active = std::fs::read_to_string(self.profile.join("DevToolsActivePort"))
            .map_err(|e| e.to_string())?;
        let mut lines = active.lines();
        let port: u16 = lines
            .next()
            .unwrap_or("")
            .parse()
            .map_err(|_| "Немає порту браузера.")?;
        let path = lines.next().unwrap_or("");
        if !path.starts_with("/devtools/browser/") || path.len() > 120 {
            return Err("Неприпустимий профіль браузера.".into());
        }
        let version: Value = Self::http()?
            .get(format!("http://127.0.0.1:{port}/json/version"))
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json())
            .map_err(|e| e.to_string())?;
        let address = format!("ws://127.0.0.1:{port}{path}");
        if version["webSocketDebuggerUrl"] != address {
            return Err("Браузер змінив підключення.".into());
        }
        Ok((port, address))
    }
    fn ensure(&self) -> Result<(u16, String)> {
        if let Ok(endpoint) = self.endpoint() {
            return Ok(endpoint);
        }
        let executable = ["PROGRAMFILES(X86)", "PROGRAMFILES", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .map(|p| p.join("Microsoft/Edge/Application/msedge.exe"))
            .find(|p| p.is_file())
            .ok_or("Для керування сайтами потрібен Microsoft Edge.")?;
        std::fs::create_dir_all(&self.profile).map_err(|e| e.to_string())?;
        let mut args: Vec<String> = [
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--remote-debugging-address=127.0.0.1",
            "--remote-debugging-port=0",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        args.push(format!("--user-data-dir={}", self.profile.display()));
        if self.headless {
            args.push("--headless=new".into());
        }
        args.push("about:blank".into());
        if self.isolated.load(std::sync::atomic::Ordering::SeqCst) && !self.headless {
            crate::desk::spawn(&executable, &args)?;
        } else {
            Command::new(executable)
                .args(&args)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(150));
            if let Ok(endpoint) = self.endpoint() {
                return Ok(endpoint);
            }
        }
        Err("Не вдалося запустити керований Edge. Закрийте його вікно й повторіть команду.".into())
    }
    fn targets(&self) -> Result<(u16, Vec<Value>)> {
        let (port, _) = self.ensure()?;
        let targets: Vec<Value> = Self::http()?
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json())
            .map_err(|e| e.to_string())?;
        Ok((
            port,
            targets
                .into_iter()
                .filter(|v| v["type"] == "page")
                .collect(),
        ))
    }
    fn page(&self, tab: &str) -> Result<Connection> {
        let (port, targets) = self.targets()?;
        let page = targets
            .iter()
            .find(|t| t["id"] == tab)
            .ok_or("Вкладку закрито. Спочатку browser_tabs.")?;
        let url = page["url"].as_str().unwrap_or("");
        if url != "about:blank" {
            validate_url(url)?;
        }
        Connection::open(
            page["webSocketDebuggerUrl"]
                .as_str()
                .ok_or("Вкладка недоступна.")?,
            port,
        )
    }
    pub fn tabs(&self) -> Result<Value> {
        let (_, targets) = self.targets()?;
        Ok(json!(
            targets
                .iter()
                .map(|t| json!({"tab_id":t["id"],"title":t["title"],"url":t["url"]}))
                .collect::<Vec<_>>()
        ))
    }
    pub fn open(&self, url: &str) -> Result<Value> {
        validate_url(url)?;
        let (port, address) = self.ensure()?;
        let mut root = Connection::open(&address, port)?;
        let created = root.call("Target.createTarget", json!({"url":"about:blank"}))?;
        let tab = created["targetId"]
            .as_str()
            .ok_or("Не вдалося відкрити вкладку.")?;
        root.call("Target.activateTarget", json!({"targetId":tab}))?;
        self.navigate(tab, url)
    }
    pub fn read(&self, tab: &str) -> Result<Value> {
        let mut page = self.page(tab)?;
        // Navigation may still be loading. A bounded wait handles ordinary
        // pages without waiting forever on analytics or streaming requests.
        for _ in 0..20 {
            match page.evaluate("document.readyState".into()) {
                Ok(v) if v != "loading" => break,
                _ => std::thread::sleep(Duration::from_millis(150)),
            }
        }
        let mut snapshot = page.evaluate(include_str!("browser_snapshot.js").into())?;
        snapshot["tab_id"] = json!(tab);
        Ok(snapshot)
    }
    pub fn navigate(&self, tab: &str, url: &str) -> Result<Value> {
        validate_url(url)?;
        let result = self.page(tab)?.call("Page.navigate", json!({"url":url}))?;
        if let Some(error) = result["errorText"].as_str() {
            return Err(error.into());
        }
        std::thread::sleep(Duration::from_millis(250));
        self.read(tab)
    }
    pub fn element(
        &self,
        tab: &str,
        snapshot: &str,
        element: u64,
        text: Option<&str>,
    ) -> Result<Value> {
        if text.is_some_and(|s| s.chars().count() > 5000 || s.contains('\0')) {
            return Err("Поле: максимум 5000 символів.".into());
        }
        let mut page = self.page(tab)?;
        let prepare = format!(
            r#"(() => {{
            const refs=globalThis.__jarvisRefs;
            if(!refs || refs.snapshot!=={} ) throw Error('Знімок сторінки застарів. Викличте browser_read.');
            const el=refs.nodes[{}];
            if(!el || !el.isConnected || el.disabled) throw Error('Елемент більше недоступний. Викличте browser_read.');
            el.scrollIntoView({{block:'center',inline:'center'}}); el.focus();
            if({}!==null) {{
                const text={};
                if(el.matches('input[type=password],input[type=file]')) throw Error('Це поле заповнює користувач у браузері.');
                if(el.readOnly) throw Error('Поле лише для читання.');
                const proto=el instanceof HTMLTextAreaElement?HTMLTextAreaElement.prototype:el instanceof HTMLSelectElement?HTMLSelectElement.prototype:HTMLInputElement.prototype;
                if(el.isContentEditable) {{el.textContent=text;}}
                else {{const set=Object.getOwnPropertyDescriptor(proto,'value').set;set.call(el,text);}}
                el.dispatchEvent(new Event('input',{{bubbles:true}}));el.dispatchEvent(new Event('change',{{bubbles:true}}));
                return {{filled:true}};
            }}
            const r=el.getBoundingClientRect(), x=r.x+r.width/2, y=r.y+r.height/2, hit=document.elementFromPoint(x,y);
            if(!r.width || !r.height || !(hit===el || el.contains(hit))) throw Error('Елемент перекрито. Викличте browser_read.');
            return {{x,y}};
        }})()"#,
            json!(snapshot),
            element,
            json!(text),
            json!(text)
        );
        let target = page.evaluate(prepare)?;
        if text.is_none() {
            page.call("Input.dispatchMouseEvent",json!({"type":"mousePressed","x":target["x"],"y":target["y"],"button":"left","clickCount":1}))?;
            page.call("Input.dispatchMouseEvent",json!({"type":"mouseReleased","x":target["x"],"y":target["y"],"button":"left","clickCount":1}))?;
        }
        std::thread::sleep(Duration::from_millis(250));
        self.read(tab)
    }
    pub fn press(&self, tab: &str, key: &str) -> Result<Value> {
        let code =
            match key {
                "Enter" => 13,
                "Tab" => 9,
                "Escape" => 27,
                "ArrowDown" => 40,
                "ArrowUp" => 38,
                "PageDown" => 34,
                "PageUp" => 33,
                _ => return Err(
                    "Клавіші браузера: Enter, Tab, Escape, ArrowUp, ArrowDown, PageUp, PageDown."
                        .into(),
                ),
            };
        let mut page = self.page(tab)?;
        page.call("Input.dispatchKeyEvent",json!({"type":"keyDown","key":key,"windowsVirtualKeyCode":code,"text":if key=="Enter" {"\r"}else{""}}))?;
        page.call(
            "Input.dispatchKeyEvent",
            json!({"type":"keyUp","key":key,"windowsVirtualKeyCode":code}),
        )?;
        std::thread::sleep(Duration::from_millis(250));
        self.read(tab)
    }
    pub fn scroll(&self, tab: &str, pixels: i64) -> Result<Value> {
        if !(-2000..=2000).contains(&pixels) {
            return Err("Прокручування: -2000–2000 пікселів.".into());
        }
        self.page(tab)?
            .evaluate(format!("scrollBy(0,{pixels});true"))?;
        self.read(tab)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    #[test]
    #[ignore = "launches an isolated headless Edge to verify real browser interaction"]
    fn real_browser_read_fill_click_navigation_and_stale_refs() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in server.incoming().flatten() {
                let mut buffer = [0; 4096];
                let _ = stream.read(&mut buffer);
                let html = "<!doctype html><meta charset=utf-8><title>Jarvis browser check</title><h1>Тест браузера</h1><input aria-label='Пошук'><button onclick=\"document.querySelector('output').textContent=document.querySelector('input').value\">Застосувати</button><output></output><a href='/next'>Далі</a>";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html.len(),
                    html
                );
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let browser = Browser {
            profile: directory.path().join("browser"),
            headless: true,
            isolated: std::sync::atomic::AtomicBool::new(false),
        };
        let result = (|| -> Result<()> {
            let snapshot = browser.open(&url)?;
            let tab = snapshot["tab_id"].as_str().unwrap();
            assert!(snapshot["text"].as_str().unwrap().contains("Тест браузера"));
            let find = |s: &Value, label: &str| {
                s["elements"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|e| e["name"] == label)
                    .unwrap()["id"]
                    .as_u64()
                    .unwrap()
            };
            let filled = browser.element(
                tab,
                snapshot["snapshot"].as_str().unwrap(),
                find(&snapshot, "Пошук"),
                Some("Джарвіс українською"),
            )?;
            assert!(
                browser
                    .element(tab, snapshot["snapshot"].as_str().unwrap(), 0, None)
                    .is_err()
            );
            let clicked = browser.element(
                tab,
                filled["snapshot"].as_str().unwrap(),
                find(&filled, "Застосувати"),
                None,
            )?;
            assert!(
                clicked["text"]
                    .as_str()
                    .unwrap()
                    .contains("Джарвіс українською")
            );
            let next = browser.element(
                tab,
                clicked["snapshot"].as_str().unwrap(),
                find(&clicked, "Далі"),
                None,
            )?;
            assert!(next["url"].as_str().unwrap().ends_with("/next"));
            assert!(browser.navigate(tab, "file:///C:/Windows").is_err());
            assert!(!browser.tabs()?.as_array().unwrap().is_empty());
            Ok(())
        })();
        if let Ok((port, address)) = browser.endpoint() {
            let _ = Connection::open(&address, port)
                .and_then(|mut c| c.call("Browser.close", json!({})));
        }
        std::thread::sleep(Duration::from_millis(500));
        result.unwrap();
    }
    #[test]
    #[ignore = "starts a visible-mode Edge on Jarvis's hidden desktop and drives it"]
    fn edge_on_the_hidden_desktop_is_controlled_without_the_users_screen() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in server.incoming().flatten() {
                let mut buffer = [0; 4096];
                let _ = stream.read(&mut buffer);
                let html = "<!doctype html><meta charset=utf-8><title>Jarvis desk check</title><h1>Стіл Джарвіса</h1><input aria-label='Поле'><button onclick=\"document.querySelector('output').textContent='OK '+document.querySelector('input').value\">Перевірити</button><output></output>";
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", html.len(), html);
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path().join("browser");
        let browser = Browser {
            profile: profile.clone(),
            headless: false,
            isolated: std::sync::atomic::AtomicBool::new(true),
        };
        let started = Instant::now();
        let result = (|| -> Result<()> {
            let snapshot = browser.open(&url)?;
            println!("opened on hidden desktop in {:?}", started.elapsed());
            let tab = snapshot["tab_id"].as_str().unwrap().to_string();
            let id = |s: &Value, label: &str| s["elements"].as_array().unwrap().iter().find(|e| e["name"] == label).unwrap()["id"].as_u64().unwrap();
            let filled = browser.element(&tab, snapshot["snapshot"].as_str().unwrap(), id(&snapshot, "Поле"), Some("працює"))?;
            let clicked = browser.element(&tab, filled["snapshot"].as_str().unwrap(), id(&filled, "Перевірити"), None)?;
            assert!(clicked["text"].as_str().unwrap().contains("OK працює"));
            std::thread::sleep(Duration::from_millis(800));
            let desk_windows = crate::desk::windows()?;
            println!("Jarvis desktop windows: {desk_windows:?}");
            let edge = desk_windows.iter().find(|w| w["title"].as_str().unwrap_or("").contains("Jarvis desk check")).cloned();
            assert!(edge.is_some(), "Edge window lives on Jarvis's desktop");
            let on_user = crate::desktop::windows().iter().any(|w| w["title"].as_str().unwrap_or("").contains("Jarvis desk check"));
            assert!(!on_user, "nothing appeared on the user's desktop");
            let ui = crate::uia::desk_read_window(edge.unwrap()["handle"].as_i64().unwrap() as isize)?;
            println!("UIA on Jarvis desktop: {} lines", ui["elements"].as_str().unwrap_or("").lines().count());
            Ok(())
        })();
        let _ = std::process::Command::new("powershell.exe").args(["-NoProfile","-Command",&format!("Get-CimInstance Win32_Process -Filter \"Name='msedge.exe'\" | Where-Object {{ $_.CommandLine -like '*{}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}", profile.display())]).output();
        result.unwrap();
    }
}
