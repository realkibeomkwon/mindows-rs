use super::{now, start, Request, Window, CHANGED, RECORDS, SERVICES};
use crate::config;
use serde_json::json;
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    #[default]
    Auto,
    FiveHour,
    Weekly,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub providers: Vec<Provider>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub left: String,
    pub period: Period,
    pub supports_five_hour: bool,
    pub logo: &'static str,
    pub error: String,
    pub plan: String,
    pub updated: String,
    pub shown: bool,
    pub available: bool,
    pub installed: bool,
    pub refreshing: bool,
    pub can_hide: bool,
    pub(super) windows: Vec<Window>,
    pub dashboard: &'static str,
}

pub enum Action {
    Login(usize),
    Refresh(usize),
    Shown(usize, bool),
    Period(usize, Period),
}

fn ago(updated: Option<u64>, at: u64) -> String {
    match updated.map(|t| at.saturating_sub(t)) {
        None => "–".into(),
        Some(0..60) => "방금".into(),
        Some(s @ 60..3600) => format!("{}분 전", s / 60),
        Some(s @ 3600..86400) => format!("{}시간 전", s / 3600),
        Some(s) => format!("{}일 전", s / 86400),
    }
}
fn supports_five_hour(id: &str, windows: &[Window]) -> bool {
    id != "grok" || windows.iter().any(|w| w.minutes == Some(300))
}

pub fn load() -> Option<State> {
    let cfg = config::get();
    let hidden = cfg["HiddenUsage"].as_array()?;
    let records = RECORDS.lock().unwrap();
    let at = now();
    let mut providers = Vec::with_capacity(SERVICES.len());
    for (i, s) in SERVICES.iter().enumerate() {
        let r = &records[super::source(i)];
        let windows = if s.id == "gemini" {
            &r.usage.gemini
        } else {
            &r.usage.windows
        };
        let supports_five_hour = supports_five_hour(s.id, windows);
        let period = match cfg["UsagePeriods"][s.id].as_str() {
            Some("5h") if supports_five_hour => Period::FiveHour,
            Some("weekly") => Period::Weekly,
            _ => Period::Auto,
        };
        providers.push(Provider {
            id: s.id.into(),
            name: s.name.into(),
            logo: s.logo,
            dashboard: s.dashboard,
            shown: !hidden.iter().any(|id| id == s.id),
            can_hide: true,
            available: r.available,
            installed: r.installed,
            refreshing: r.refreshing || r.logging_in,
            period,
            supports_five_hour,
            left: period.remaining(windows),
            windows: windows.clone(),
            plan: r.usage.plan.clone(),
            updated: ago(r.updated, at),
            error: r.error.clone(),
        });
    }
    let mut visible = providers.iter_mut().filter(|p| p.shown && p.available);
    if let Some(first) = visible.next() {
        first.can_hide = visible.next().is_some();
    }
    Some(State { providers })
}

impl State {
    pub fn send(&self, action: Action) -> bool {
        let i = match action {
            Action::Login(i) | Action::Refresh(i) | Action::Shown(i, _) | Action::Period(i, _) => i,
        };
        let Some(p) = self.providers.get(i) else {
            return false;
        };
        if !SERVICES.get(i).is_some_and(|s| s.id == p.id) {
            return false;
        }
        match action {
            Action::Login(_) => p.installed && start(i, Request::Login),
            Action::Refresh(_) => p.available && start(i, Request::Refresh),
            Action::Period(_, period) => {
                let mut periods = config::get()["UsagePeriods"].clone();
                periods[&p.id] = json!(match period {
                    Period::Auto => "auto",
                    Period::FiveHour => "5h",
                    Period::Weekly => "weekly",
                });
                config::set("UsagePeriods", periods);
                CHANGED.store(true, Ordering::Release);
                true
            }
            Action::Shown(_, shown) => {
                if !shown && !p.can_hide {
                    return false;
                }
                let mut hidden = config::get()["HiddenUsage"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                hidden.retain(|id| id != &p.id);
                if !shown {
                    hidden.push(json!(p.id));
                }
                config::set("HiddenUsage", json!(hidden));
                CHANGED.store(true, Ordering::Release);
                true
            }
        }
    }
}

#[test]
fn grok_requires_a_five_hour_window() {
    let mut window = Window {
        minutes: Some(10080),
        label: "주간".into(),
        used: 35.,
        reset: None,
    };
    assert!(!supports_five_hour("grok", &[]));
    assert!(!supports_five_hour("grok", &[window.clone()]));
    assert!(supports_five_hour("codex", &[]));
    window.minutes = Some(300);
    assert!(supports_five_hour("grok", &[window]));
}

#[test]
fn settings_include_hidden_services_without_shifting_command_indices() {
    let mut state = load().unwrap();
    assert_eq!(
        state
            .providers
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        ["claude", "codex", "grok", "opencode", "agy", "gemini"]
    );
    assert_eq!(super::source(5), super::source(4));
    state.providers[0].shown = false;
    state.providers[1].shown = true;
    state.providers[1].available = true;
    let items = super::items(&state);
    assert_eq!(items[0].id, "codex");
    assert_eq!(ago(Some(380), 500), "2분 전");
    assert!(!state.send(Action::Login(usize::MAX)));
}
