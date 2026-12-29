mod cli;
mod http;
mod popup;
#[path = "usage_settings.rs"]
pub mod settings;

use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::Time::SystemTimeToFileTime};

// Monochrome marks from the original UsageBar (CodexBar, MIT).
struct Service {
    id: &'static str,
    name: &'static str,
    logo: &'static str,
    dashboard: &'static str,
}
const SERVICES: [Service; 6] = [
    Service {
        id: "claude",
        name: "Claude",
        logo: include_str!("usage/claude.path"),
        dashboard: "https://claude.ai/settings/usage",
    },
    Service {
        id: "codex",
        name: "ChatGPT",
        logo: include_str!("usage/codex.path"),
        dashboard: "https://chatgpt.com/codex/settings/usage",
    },
    Service {
        id: "grok",
        name: "Grok",
        logo: include_str!("usage/grok.path"),
        dashboard: "https://grok.com/?_s=usage",
    },
    Service {
        id: "opencode",
        name: "OpenCode",
        logo: include_str!("usage/opencode.path"),
        dashboard: "https://opencode.ai/auth",
    },
    Service {
        id: "agy",
        name: "Antigravity",
        logo: include_str!("usage/antigravity.path"),
        dashboard: "https://antigravity.google/",
    },
    Service {
        id: "gemini",
        name: "Gemini",
        logo: "M50 0C54 29 71 46 100 50C71 54 54 71 50 100C46 71 29 54 0 50C29 46 46 29 50 0Z",
        dashboard: "https://antigravity.google/",
    },
];

// Both Google pools share one agy login and quota request.
fn source(i: usize) -> usize {
    if SERVICES[i].id == "gemini" {
        SERVICES.iter().position(|s| s.id == "agy").unwrap()
    } else {
        i
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Window {
    minutes: Option<u64>,
    label: String,
    used: f64,
    reset: Option<u64>,
}
#[derive(Default)]
struct Usage {
    plan: String,
    windows: Vec<Window>,
    gemini: Vec<Window>,
}
impl settings::Period {
    fn remaining(self, windows: &[Window]) -> String {
        windows
            .iter()
            .filter(|w| match self {
                Self::Auto => true,
                Self::FiveHour => w.minutes == Some(300),
                Self::Weekly => w.minutes == Some(10080),
            })
            .map(|w| w.used)
            .filter(|n| n.is_finite())
            .reduce(f64::max)
            .map_or_else(
                || "–".into(),
                |used| format!("{:.0}%", (100. - used).clamp(0., 100.)),
            )
    }
}

fn date(value: &str) -> Option<u64> {
    let (day, time) = value.split_once('T')?;
    let mut d = day.split('-');
    let (clock, offset) = if let Some(t) = time.strip_suffix('Z') {
        (t, 0)
    } else {
        let i = time.find(['+', '-'])?;
        let (h, m) = time[i + 1..].split_once(':')?;
        let h = h.parse::<u16>().ok()?;
        let m = m.parse::<u16>().ok()?;
        if h > 23 || m > 59 {
            return None;
        }
        (
            &time[..i],
            i64::from(h * 60 + m) * if time.as_bytes()[i] == b'+' { 60 } else { -60 },
        )
    };
    let mut t = clock.split('.');
    let mut parts = t.next()?.split(':');
    if t.next()
        .is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
        || t.next().is_some()
    {
        return None;
    }
    let st = SYSTEMTIME {
        wYear: d.next()?.parse().ok()?,
        wMonth: d.next()?.parse().ok()?,
        wDay: d.next()?.parse().ok()?,
        wHour: parts.next()?.parse().ok()?,
        wMinute: parts.next()?.parse().ok()?,
        wSecond: parts.next()?.parse().ok()?,
        ..Default::default()
    };
    let mut ft = FILETIME::default();
    if d.next().is_some()
        || parts.next().is_some()
        || unsafe { SystemTimeToFileTime(&st, &mut ft) } == 0
    {
        return None;
    }
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    ((ticks / 10_000_000) as i64 - 11_644_473_600 - offset)
        .try_into()
        .ok()
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Default)]
struct Record {
    usage: Usage,
    updated: Option<u64>,
    error: String,
    installed: bool,
    available: bool,
    refreshing: bool,
    logging_in: bool,
    pending: bool,
}
impl Record {
    fn finish(&mut self, result: Result<Usage, String>) {
        match result {
            Ok(usage) => {
                self.usage = usage;
                self.updated = Some(now());
                self.error.clear();
            }
            Err(error) => self.error = error,
        }
    }
}
static RECORDS: LazyLock<Mutex<[Record; SERVICES.len()]>> =
    LazyLock::new(|| Mutex::new(Default::default()));
static CHANGED: AtomicBool = AtomicBool::new(true);
thread_local! {
 static LAST:Cell<Option<Instant>>=const{Cell::new(None)};
 static ONLINE:Cell<bool>=const{Cell::new(false)};
}

fn start(i: usize, login: bool) -> bool {
    let i = source(i);
    let id = SERVICES[i].id;
    {
        let mut records = RECORDS.lock().unwrap();
        let record = &mut records[i];
        if login {
            if record.logging_in {
                return false;
            }
            record.logging_in = true;
        } else {
            if record.logging_in || record.refreshing {
                record.pending = true;
                return true;
            }
            record.pending = false;
            record.refreshing = true;
        }
    }
    let worker = std::thread::Builder::new()
        .name(format!("usage-{id}"))
        .spawn(move || {
            if login {
                let result = cli::login(id);
                let mut records = RECORDS.lock().unwrap();
                records[i].logging_in = false;
                if let Err(error) = result {
                    records[i].error = error;
                    CHANGED.store(true, Ordering::Release);
                    return;
                }
                drop(records);
                start(i, false);
                return;
            }
            loop {
                let installed = cli::find(id).is_some();
                let available = if id == "claude" {
                    std::env::var_os("USERPROFILE").is_some_and(|p| {
                        std::path::PathBuf::from(p)
                            .join(r".claude\.credentials.json")
                            .is_file()
                    })
                } else {
                    installed
                };
                {
                    let mut records = RECORDS.lock().unwrap();
                    records[i].installed = installed;
                    records[i].available = available;
                }
                let result = available.then(|| match id {
                    "claude" | "opencode" => http::fetch(id),
                    _ => cli::fetch(id),
                });
                let mut records = RECORDS.lock().unwrap();
                let r = &mut records[i];
                if let Some(result) = result {
                    r.finish(result)
                } else {
                    r.usage = Usage::default();
                    r.updated = None;
                    r.error.clear();
                }
                r.refreshing = std::mem::take(&mut r.pending) && !r.logging_in;
                CHANGED.store(true, Ordering::Release);
                if !r.refreshing {
                    break;
                }
            }
        });
    if worker.is_err() {
        let mut records = RECORDS.lock().unwrap();
        if login {
            records[i].logging_in = false
        } else {
            records[i].refreshing = false
        }
        records[i].error = "작업을 시작하지 못했습니다.".into();
        CHANGED.store(true, Ordering::Release);
        return false;
    }
    true
}

fn refresh(id: &str) {
    if let Some(i) = SERVICES.iter().position(|s| s.id == id) {
        start(i, false);
    }
}

pub unsafe fn tick(online: bool) -> Option<Vec<Item>> {
    let reconnected = !ONLINE.replace(online) && online;
    if reconnected
        || LAST
            .get()
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
    {
        LAST.set(Some(Instant::now()));
        for i in 0..SERVICES.len() {
            if source(i) == i {
                start(i, false);
            }
        }
    }
    popup::update();
    if !CHANGED.swap(false, Ordering::AcqRel) {
        return None;
    }
    let state = settings::load()?;
    Some(items(&state))
}
pub unsafe fn close() {
    popup::close()
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Item {
    label: Vec<u16>,
    pub failed: bool,
    pub id: String,
    pub left: String,
    pub logo: &'static str,
    pub tip: String,
}

fn items(state: &settings::State) -> Vec<Item> {
    let any = state.providers.iter().any(|p| p.available && p.shown);
    state
        .providers
        .iter()
        .filter(|p| p.available && (p.shown || !any))
        .map(|p| {
            let tip = if !p.error.is_empty() {
                p.error.clone()
            } else if p.left == "–" {
                "사용량 없음".into()
            } else {
                format!("{} 남음", p.left)
            };
            Item {
                label: format!("{:.4} {}", p.name, p.left).encode_utf16().collect(),
                failed: !p.error.is_empty(),
                id: p.id.clone(),
                left: p.left.clone(),
                logo: p.logo,
                tip: format!("{}: {tip}", p.name),
            }
        })
        .collect()
}
impl Item {
    pub unsafe fn draw(&self, dc: HDC, x: i32, width: i32, height: i32) {
        let mut rect = RECT {
            left: x,
            top: 0,
            right: x + width,
            bottom: height,
        };
        let color = if self.failed {
            COLOR_GRAYTEXT
        } else {
            COLOR_WINDOWTEXT
        };
        let old = SetTextColor(dc, GetSysColor(color));
        let bg = SetBkColor(dc, GetSysColor(COLOR_WINDOW));
        DrawTextW(
            dc,
            self.label.as_ptr(),
            self.label.len() as i32,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SetBkColor(dc, bg);
        SetTextColor(dc, old);
    }

    pub unsafe fn click(&self, p: POINT) {
        popup::show(&self.id, p);
    }
}

#[test]
fn popup_target_survives_missing_and_hidden_providers() {
    let mut state = settings::load().unwrap();
    for p in &mut state.providers {
        p.available = true;
        p.shown = false;
    }
    state.providers[1].shown = true;
    state.providers[1].left = "43%".into();
    state.providers[2].shown = true;
    state.providers[2].error = "offline".into();
    let list = items(&state);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "codex");
    assert_eq!(String::from_utf16(&list[0].label).unwrap(), "Chat 43%");
    assert!(list[1].failed);
}

#[test]
fn stale_usage_and_reset_time() {
    let mut r = Record::default();
    r.finish(Ok(Usage {
        plan: "Pro".into(),
        windows: [24.0, 57.2]
            .map(|used| Window {
                minutes: None,
                label: String::new(),
                used,
                reset: None,
            })
            .into(),
        ..Default::default()
    }));
    r.finish(Err("offline".into()));
    assert_eq!(settings::Period::Auto.remaining(&r.usage.windows), "43%");
    assert_eq!(r.error, "offline");
    assert_eq!(date("2025-01-01T09:00:00.500+09:00"), Some(1735689600));
    assert_eq!(
        date("2024-12-31T19:00:00-05:00"),
        date("2025-01-01T00:00:00Z")
    );
    assert_eq!(date("2025-02-30T00:00:00Z"), None);
}

#[test]
#[ignore = "uses installed service CLIs and their current accounts"]
fn installed_usage_providers() {
    crate::config::init(true);
    unsafe {
        tick(true);
    }
    let deadline = Instant::now() + Duration::from_secs(95);
    while RECORDS.lock().unwrap().iter().any(|r| r.refreshing) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    let state = settings::load().unwrap();
    for p in &state.providers {
        eprintln!(
            "{} available={} windows={} resets={} shown={} error={}",
            p.id,
            p.available,
            p.windows.len(),
            p.windows.iter().filter(|w| w.reset.is_some()).count(),
            p.shown,
            p.error
        );
    }
    assert!(state.providers.iter().any(|p| p.available));
    let order = crate::config::get()["UsageOrder"].clone();
    let index = |id| state.providers.iter().position(|p| p.id == id).unwrap();
    let gemini = index("gemini");
    let agy = index("agy");
    use settings::{Action, Period};
    assert!(state.send(Action::Period(gemini, Period::Weekly)));
    assert!(state.send(Action::Period(agy, Period::FiveHour)));
    let updated = settings::load().unwrap();
    assert_eq!(updated.providers[gemini].period, Period::Weekly);
    assert_eq!(updated.providers[agy].period, Period::FiveHour);
    assert_eq!(crate::config::get()["UsageOrder"], order);
    assert!(state
        .providers
        .iter()
        .all(|p| !p.refreshing && (!p.available || p.error.is_empty() && p.updated != "–")));
    let list = items(&state);
    assert!(!list.is_empty());
    assert!(list.iter().all(|item| state
        .providers
        .iter()
        .any(|p| p.id == item.id && p.available)));
    // Exercise real popup actions without switching the user's input desktop.
    std::thread::spawn(move || unsafe {
        use std::ptr::null;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
        use windows_sys::{
            core::w,
            Win32::{
                System::{StationsAndDesktops::*, Threading::GetCurrentThreadId},
                UI::WindowsAndMessaging::*,
            },
        };
        let original = GetThreadDesktop(GetCurrentThreadId());
        let name: Vec<_> = format!("MindowsUsage-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        let desktop = CreateDesktopW(
            name.as_ptr(),
            null(),
            null(),
            0,
            DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS,
            null(),
        );
        assert!(!desktop.is_null());
        assert_ne!(SetThreadDesktop(desktop), 0);
        {
            let _gdi = crate::icons::GdiPlus::start().unwrap();
            for item in &list {
                item.click(POINT { x: 150, y: 40 });
                let h = FindWindowW(w!("Mindows.Usage"), null());
                assert_ne!(IsWindowVisible(h), 0);
                assert_ne!(IsWindowEnabled(GetDlgItem(h, 1)), 0);
                if item.id == list[0].id {
                    SendMessageW(GetDlgItem(h, 3), BM_CLICK, 0, 0);
                    let settings = FindWindowW(w!("Mindows.Settings"), null());
                    assert_ne!(IsWindowVisible(settings), 0);
                    windows_sys::Win32::Graphics::Gdi::UpdateWindow(settings);
                    assert_eq!(SendMessageW(GetDlgItem(settings, 5), BM_GETCHECK, 0, 0), 1);
                    crate::settings::stop();
                } else {
                    close();
                }
                assert_eq!(IsWindow(h), 0);
            }
        }
        assert_ne!(SetThreadDesktop(original), 0);
        CloseDesktop(desktop);
    })
    .join()
    .unwrap();
}
