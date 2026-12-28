use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::{
    core::w,
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pid: u32,
    window: HWND,
    pub launch_at_login: bool,
    pub providers: Vec<Provider>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub left: String,
    pub logo: String,
    pub error: String,
    pub plan: String,
    pub updated: String,
    pub shown: bool,
    pub available: bool,
    pub installed: bool,
    pub refreshing: bool,
    pub can_hide: bool,
}

#[derive(Clone, Copy)]
pub enum Action {
    Login(usize),
    Refresh(usize),
    Shown(usize, bool),
    LaunchAtLogin(bool),
}

pub fn load() -> Option<State> {
    let (data, pid, window) = super::status()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    parse(&data, pid, window, now)
}

fn parse(data: &Value, pid: u32, window: HWND, now: u64) -> Option<State> {
    let all = data["allProviders"].as_array()?;
    let items = super::items(all, pid, window);
    // Commands use the original allProviders index. Never compact malformed rows.
    if items.is_empty() || items.len() != all.len() {
        return None;
    }
    let mut providers = Vec::with_capacity(items.len());
    for (item, p) in items.into_iter().zip(all) {
        let updated = match p["updatedUnix"].as_u64().map(|t| now.saturating_sub(t)) {
            None => "–".into(),
            Some(0..60) => "방금".into(),
            Some(s @ 60..3600) => format!("{}분 전", s / 60),
            Some(s @ 3600..86400) => format!("{}시간 전", s / 3600),
            Some(s) => format!("{}일 전", s / 86400),
        };
        providers.push(Provider {
            id: item.id,
            name: p["name"].as_str()?.trim().to_owned(),
            left: item.left,
            logo: item.logo,
            error: p["error"].as_str().unwrap_or_default().to_owned(),
            plan: p["plan"].as_str().unwrap_or_default().to_owned(),
            updated,
            shown: p["shown"].as_bool()?,
            available: p["available"].as_bool()?,
            installed: p["installed"].as_bool()?,
            refreshing: p["refreshing"].as_bool()?,
            can_hide: p["canHide"].as_bool()?,
        });
    }
    Some(State {
        pid,
        window,
        providers,
        launch_at_login: data["launchAtLogin"].as_bool()?,
    })
}

impl State {
    pub fn send(&self, action: Action) -> bool {
        let (command, index) = match action {
            Action::Login(i) => (1, i),
            Action::Refresh(i) => (2, i),
            Action::Shown(i, true) => (3, i),
            Action::Shown(i, false) => (4, i),
            Action::LaunchAtLogin(true) => (5, 0),
            Action::LaunchAtLogin(false) => (6, 0),
        };
        if index >= self.providers.len() || !super::valid(self.pid, self.window) {
            return false;
        }
        unsafe {
            let msg = RegisterWindowMessageW(w!("UsageBar.Settings.v1"));
            if msg == 0 {
                return false;
            }
            if matches!(action, Action::Login(_)) {
                AllowSetForegroundWindow(self.pid);
            }
            let mut result = 0;
            SendMessageTimeoutW(
                self.window,
                msg,
                command,
                index as isize,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                2000,
                &mut result,
            ) != 0
                && result == 1
        }
    }
}

#[test]
fn settings_include_hidden_services_without_shifting_command_indices() {
    use serde_json::json;
    let mut data = json!({"launchAtLogin":true, "providers":[], "allProviders":[
        {"id":"claude","name":"Claude","installed":true,"available":false,
         "shown":false,"canHide":true,"refreshing":false},
        {"id":"codex","name":"ChatGPT","installed":true,"available":true,
         "shown":true,"canHide":false,"refreshing":false,"updatedUnix":380,
         "remainingPercent":81.6,"plan":"Plus"}
    ]});
    let read = |d: &Value| parse(d, 0, std::ptr::null_mut(), 500);
    let state = read(&data).unwrap();
    assert!(!state.providers[0].shown);
    assert_eq!(state.providers[1].updated, "2분 전");
    assert_eq!(state.providers[1].left, "82%");
    data["allProviders"][0] = Value::Null;
    assert!(read(&data).is_none());
}
