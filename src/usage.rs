#[path = "usage_settings.rs"]
pub mod settings;

use serde_json::Value;
use std::{env, fs::File, io::Read, path::PathBuf, time::Duration};
use windows_sys::{
    core::w,
    Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*},
};

#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Item {
    pid: u32,
    window: HWND,
    index: usize,
    label: Vec<u16>,
    pub failed: bool,
    pub id: String,
    pub left: String,
    pub logo: String,
    pub tip: String,
}

fn valid(pid: u32, window: HWND) -> bool {
    pid != 0
        && unsafe { crate::shell_pid(window) } == pid
        && crate::icons::owner_path(window).is_some_and(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("UsageBar.exe"))
        })
}

pub fn load() -> Vec<Item> {
    read().unwrap_or_default()
}

fn read() -> Option<Vec<Item>> {
    let (data, pid, window) = status()?;
    Some(items(data["providers"].as_array()?, pid, window))
}

fn status() -> Option<(Value, u32, HWND)> {
    let path = PathBuf::from(env::var_os("LOCALAPPDATA")?).join(r"UsageBar\status.json");
    let file = File::open(path).ok()?;
    // UsageBar refreshes every five minutes. After three missed writes treat the file as stale.
    if file.metadata().ok()?.modified().ok()?.elapsed().ok()? > Duration::from_secs(900) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut bytes).ok()?;
    let data: Value = serde_json::from_slice(&bytes).ok()?;
    let pid = u32::try_from(data["pid"].as_u64()?).ok()?;
    let window = isize::try_from(data["hwnd"].as_i64()?).ok()? as HWND;
    if !valid(pid, window) {
        return None;
    }
    Some((data, pid, window))
}

fn items(providers: &[Value], pid: u32, window: HWND) -> Vec<Item> {
    providers
        .iter()
        .enumerate()
        .filter_map(|(index, p)| {
            let name = p["name"].as_str().or_else(|| p["id"].as_str())?.trim();
            if name.is_empty() || name.chars().any(char::is_control) {
                return None;
            }
            let left = match &p["remainingPercent"] {
                Value::Null => "–".to_string(),
                n => format!("{:.0}%", n.as_f64().filter(|v| (0.0..=100.0).contains(v))?),
            };
            Some(Item {
                pid,
                window,
                // Popup messages refer to the original array index, including skipped entries.
                index,
                id: p["id"].as_str().unwrap_or(name).to_owned(),
                logo: p["logo"]
                    .as_str()
                    .filter(|s| s.len() <= 65536)
                    .unwrap_or_default()
                    .to_owned(),
                tip: format!(
                    "{}: {}",
                    name,
                    p["error"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| if left == "–" {
                            "사용량 없음".to_owned()
                        } else {
                            format!("{left} 남음")
                        })
                ),
                label: format!("{name:.4} {left}").encode_utf16().collect(),
                left,
                failed: !p["error"].is_null(),
            })
        })
        .collect()
}

impl Item {
    pub fn owns(&self, owner: HWND) -> bool {
        unsafe { crate::shell_pid(owner) == self.pid }
    }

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
        let msg = RegisterWindowMessageW(w!("UsageBar.ShowPopup"));
        if msg != 0 && valid(self.pid, self.window) {
            AllowSetForegroundWindow(self.pid);
            let at = (p.y << 16) | (p.x & 0xffff);
            PostMessageW(self.window, msg, self.index, at as isize);
        }
    }
}

#[test]
fn popup_index_survives_missing_and_malformed_providers() {
    let providers = serde_json::json!([
        null, {"name":"Bad", "remainingPercent":110},
        {"name":"ChatGPT", "remainingPercent":42.8},
        {"name":"Grok", "error":"offline"}
    ]);
    let list = items(providers.as_array().unwrap(), 1, std::ptr::null_mut());
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].index, 2);
    assert_eq!(String::from_utf16(&list[0].label).unwrap(), "Chat 43%");
    assert!(list[1].failed);
}
