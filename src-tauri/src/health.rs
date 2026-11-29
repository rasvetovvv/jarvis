//! Local PC health watcher: notices problems on its own and tells the user, without
//! any GPT request. Every rule has hysteresis (must persist) and a cooldown, so a
//! short spike never produces chatter.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    pub cpu_percent: Option<f32>,
    pub memory_percent: Option<u32>,
    pub disk_free_gb: Option<f64>,
    pub disk_free_percent: Option<f64>,
    /// Battery percent while running on battery; None when charging or no battery.
    pub battery_on_battery: Option<u8>,
}

pub struct Health {
    cpu_high: u32,
    memory_high: u32,
    last: std::collections::HashMap<&'static str, Instant>,
}
impl Default for Health {
    fn default() -> Self {
        Self {
            cpu_high: 0,
            memory_high: 0,
            last: Default::default(),
        }
    }
}

pub const PERIOD: Duration = Duration::from_secs(30);

impl Health {
    fn due(&mut self, kind: &'static str, cooldown: Duration, now: Instant) -> bool {
        if self.last.get(kind).is_some_and(|t| now.duration_since(*t) < cooldown) {
            return false;
        }
        self.last.insert(kind, now);
        true
    }
    /// One evaluation per PERIOD; returns the alerts to say.
    pub fn evaluate(&mut self, s: Sample, now: Instant) -> Vec<String> {
        let mut alerts = Vec::new();
        match s.cpu_percent {
            Some(cpu) if cpu >= 92.0 => self.cpu_high += 1,
            _ => self.cpu_high = 0,
        }
        // 4 samples × 30 s: busy for two minutes, not a compile or an update spike.
        if self.cpu_high >= 4 && self.due("cpu", Duration::from_secs(30 * 60), now) {
            alerts.push(format!(
                "Процесор уже дві хвилини завантажений на {:.0}%. Можливо, якась програма зависла — перевірте Диспетчер завдань.",
                s.cpu_percent.unwrap_or(100.0)
            ));
        }
        match s.memory_percent {
            Some(m) if m >= 92 => self.memory_high += 1,
            _ => self.memory_high = 0,
        }
        if self.memory_high >= 2 && self.due("memory", Duration::from_secs(30 * 60), now) {
            alerts.push(format!(
                "Оперативна пам’ять заповнена на {}%. Закрийте зайві програми чи вкладки, щоб ПК не гальмував.",
                s.memory_percent.unwrap_or(100)
            ));
        }
        if let (Some(gb), Some(percent)) = (s.disk_free_gb, s.disk_free_percent)
            && (gb < 5.0 || percent < 5.0)
            && self.due("disk", Duration::from_secs(6 * 3600), now)
        {
            alerts.push(format!(
                "На системному диску лишилося лише {gb:.1} ГБ. Варто звільнити місце."
            ));
        }
        match s.battery_on_battery {
            Some(b) if b <= 7 => {
                if self.due("battery_critical", Duration::from_secs(5 * 60), now) {
                    alerts.push(format!("Батарея майже сіла: {b}%. Підключіть зарядку зараз."));
                }
            }
            Some(b) if b <= 15 => {
                if self.due("battery", Duration::from_secs(20 * 60), now) {
                    alerts.push(format!("Заряд батареї {b}%. Підключіть зарядку."));
                }
            }
            None => {
                // Charging again: the next discharge may warn immediately.
                self.last.remove("battery");
                self.last.remove("battery_critical");
            }
            _ => {}
        }
        alerts
    }
}

/// Reads the current sample from Windows. `previous` keeps CPU times between calls.
pub fn sample(previous: &mut Option<(u64, u64)>) -> Sample {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    };
    let mut result = Sample::default();
    unsafe {
        let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) =
            (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
        if GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0 {
            let value = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
            let total = value(kernel) + value(user); // kernel time includes idle
            let idle = value(idle);
            if let Some((last_total, last_idle)) = *previous {
                let dt = total.saturating_sub(last_total);
                if dt > 0 {
                    let busy = dt.saturating_sub(idle.saturating_sub(last_idle));
                    result.cpu_percent = Some(busy as f32 * 100.0 / dt as f32);
                }
            }
            *previous = Some((total, idle));
        }
        let mut memory: MEMORYSTATUSEX = std::mem::zeroed();
        memory.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut memory) != 0 {
            result.memory_percent = Some(memory.dwMemoryLoad);
        }
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\";
        let wide: Vec<u16> = drive.encode_utf16().chain(Some(0)).collect();
        let (mut free, mut total, mut _all) = (0u64, 0u64, 0u64);
        if GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut _all) != 0 && total > 0
        {
            result.disk_free_gb = Some(free as f64 / 1e9);
            result.disk_free_percent = Some(free as f64 * 100.0 / total as f64);
        }
        let mut power: SYSTEM_POWER_STATUS = std::mem::zeroed();
        // ACLineStatus 0 = offline (on battery); BatteryLifePercent 255 = unknown.
        if GetSystemPowerStatus(&mut power) != 0
            && power.ACLineStatus == 0
            && power.BatteryLifePercent <= 100
        {
            result.battery_on_battery = Some(power.BatteryLifePercent);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spikes_are_ignored_and_alerts_respect_cooldowns() {
        let mut h = Health::default();
        let t0 = Instant::now();
        let busy = Sample {
            cpu_percent: Some(99.0),
            ..Default::default()
        };
        for i in 0..3 {
            assert!(h.evaluate(busy, t0 + PERIOD * i).is_empty(), "short spike");
        }
        assert_eq!(h.evaluate(busy, t0 + PERIOD * 3).len(), 1, "two minutes busy");
        assert!(h.evaluate(busy, t0 + PERIOD * 4).is_empty(), "cooldown");
        let disk = Sample {
            disk_free_gb: Some(3.2),
            disk_free_percent: Some(1.4),
            ..Default::default()
        };
        assert!(h.evaluate(disk, t0)[0].contains("3.2 ГБ"));
        assert!(h.evaluate(disk, t0 + PERIOD).is_empty());
    }
    #[test]
    fn battery_warns_on_discharge_and_resets_after_charging() {
        let mut h = Health::default();
        let t0 = Instant::now();
        let low = Sample {
            battery_on_battery: Some(12),
            ..Default::default()
        };
        assert_eq!(h.evaluate(low, t0).len(), 1);
        assert!(h.evaluate(low, t0 + PERIOD).is_empty());
        assert!(h.evaluate(Sample::default(), t0 + PERIOD * 2).is_empty());
        assert_eq!(h.evaluate(low, t0 + PERIOD * 3).len(), 1, "new discharge");
        let mut first = None;
        assert!(!sample(&mut first).memory_percent.is_none_or(|m| m > 100));
    }
}

/// Heaviest processes by CPU over a short window, grouped by executable name
/// (a browser's many processes count as one). Read directly from Windows: nothing
/// is opened on screen.
pub fn top_processes(window: Duration, count: usize) -> Vec<serde_json::Value> {
    use std::collections::HashMap;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    fn snapshot() -> Vec<(u32, String)> {
        let mut list = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return list;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut entry) != 0;
            while ok {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                list.push((entry.th32ProcessID, String::from_utf16_lossy(&entry.szExeFile[..len])));
                ok = Process32NextW(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
        }
        list
    }
    // CPU time (100 ns units) and working set of one process.
    fn usage(pid: u32) -> Option<(u64, u64)> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let (mut a, mut b, mut kernel, mut user): (FILETIME, FILETIME, FILETIME, FILETIME) =
                (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
            let mut memory: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            memory.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let times = GetProcessTimes(handle, &mut a, &mut b, &mut kernel, &mut user) != 0;
            let mem = GetProcessMemoryInfo(handle, &mut memory, memory.cb) != 0;
            CloseHandle(handle);
            let value = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
            times.then(|| {
                (
                    value(kernel) + value(user),
                    if mem { memory.WorkingSetSize as u64 } else { 0 },
                )
            })
        }
    }
    let first: HashMap<u32, (String, u64)> = snapshot()
        .into_iter()
        .filter_map(|(pid, name)| usage(pid).map(|(cpu, _)| (pid, (name, cpu))))
        .collect();
    std::thread::sleep(window);
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
    let elapsed = window.as_secs_f64() * 1e7 * cores;
    let mut grouped: HashMap<String, (f64, u64)> = HashMap::new();
    for (pid, name) in snapshot() {
        let Some((cpu, memory)) = usage(pid) else { continue };
        let busy = first
            .get(&pid)
            .map(|(_, before)| cpu.saturating_sub(*before) as f64 * 100.0 / elapsed)
            .unwrap_or(0.0);
        let entry = grouped.entry(name).or_default();
        entry.0 += busy;
        entry.1 += memory;
    }
    let mut rows: Vec<(String, f64, u64)> = grouped
        .into_iter()
        .filter(|(name, _)| name != "System Idle Process")
        .map(|(n, (c, m))| (n, c, m))
        .collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.2.cmp(&a.2)));
    rows.into_iter()
        .take(count)
        .map(|(name, cpu, memory)| {
            serde_json::json!({"process":name,"cpu_percent":(cpu*10.0).round()/10.0,"memory_mb":memory/1_048_576})
        })
        .collect()
}

/// One or two spoken sentences from `status()`.
pub fn describe(status: &serde_json::Value) -> String {
    let mut text = format!(
        "Процесор завантажений на {}%, оперативна пам’ять — на {}%.",
        status["cpu_percent"].as_f64().unwrap_or(0.0).round(),
        status["memory_percent"].as_u64().unwrap_or(0)
    );
    if let Some(top) = status["top_processes_by_cpu"].as_array().and_then(|a| a.first())
        && top["cpu_percent"].as_f64().unwrap_or(0.0) >= 1.0
    {
        text.push_str(&format!(
            " Найбільше навантажує {} — {}% процесора.",
            top["process"].as_str().unwrap_or("?").trim_end_matches(".exe"),
            top["cpu_percent"].as_f64().unwrap_or(0.0).round()
        ));
    }
    if let Some(gb) = status["system_disk_free_gb"].as_f64()
        && gb < 10.0
    {
        text.push_str(&format!(" На диску лишилося {gb:.1} ГБ."));
    }
    text
}

/// True when a process with this executable name runs (case-insensitive).
pub fn process_running(name: &str) -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        let mut found = false;
        while ok && !found {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            found = String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(name);
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// Full status for the user's question "how loaded is my PC?".
pub fn status() -> serde_json::Value {
    let mut cpu = None;
    sample(&mut cpu);
    let processes = top_processes(Duration::from_millis(1000), 6);
    let s = sample(&mut cpu);
    serde_json::json!({
        "cpu_percent": s.cpu_percent.map(|c| c.round()),
        "memory_percent": s.memory_percent,
        "system_disk_free_gb": s.disk_free_gb.map(|g| (g * 10.0).round() / 10.0),
        "battery_percent_on_battery": s.battery_on_battery,
        "top_processes_by_cpu": processes,
    })
}

#[cfg(test)]
mod status_tests {
    #[test]
    fn status_reads_real_counters_without_opening_anything() {
        let started = std::time::Instant::now();
        let status = super::status();
        println!("{status:#}");
        assert!(status["memory_percent"].as_u64().is_some_and(|m| m <= 100));
        assert!(status["cpu_percent"].as_f64().is_some_and(|c| (0.0..=100.0).contains(&c)));
        assert!(!status["top_processes_by_cpu"].as_array().unwrap().is_empty());
        assert!(started.elapsed() < std::time::Duration::from_secs(4));
    }
}
