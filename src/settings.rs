use crate::{config, config::PREVIEW_SIZE as DRAG, shell};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    os::windows::process::CommandExt,
    process::Command,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*, GdiPlus as gp},
        System::{LibraryLoader::*, Registry::*},
        UI::{
            Controls::{SetScrollInfo, MARGINS, WM_MOUSELEAVE},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};
mod ai;
mod controls;
mod paint;
const AI: usize = 4;
const TABS: [&str; 8] = [
    "일반",
    "외관",
    "Dock",
    "트레이 아이콘",
    "AI 사용량",
    "핫 코너",
    "가상 데스크탑",
    "윈도우",
];
const ROWS: [&[(&str, &str)]; 4] = [
    &[
        ("로그인 시 자동 실행", "Login"),
        ("BTC/USDT 표시", "ShowBtcTicker"),
    ],
    &[
        ("창 투명 효과", "EnableTransparency"),
        ("메뉴 막대 투명", "MenuBarTransparent"),
    ],
    &[
        ("크기", "DockIconSize"),
        ("확대 효과", "DockMagnification"),
        ("자동으로 Dock 가리기 및 보기", "DockAutoHide"),
        ("가리기 및 보기 애니메이션", "DockAutoHideAnimation"),
    ],
    &[("최대 표시 개수 (0은 제한 없음)", "MaxTrayIcons")],
];
const LAYOUT: [&str; 9] = [
    "왼쪽 절반",
    "오른쪽 절반",
    "위쪽 절반",
    "아래쪽 절반",
    "왼쪽 위",
    "오른쪽 위",
    "왼쪽 아래",
    "오른쪽 아래",
    "이전 크기로 복원",
];
const CORNERS: [(&str, &str); 11] = [
    ("MissionControl", "Mission Control"),
    ("ApplicationWindows", "응용 프로그램 윈도우"),
    ("Desktop", "데스크탑"),
    ("NotificationCenter", "알림 센터"),
    ("Apps", "앱"),
    ("QuickNote", "빠른 메모"),
    ("StartScreenSaver", "화면 보호기 시작"),
    ("DisableScreenSaver", "화면 보호기 비활성화"),
    ("DisplaySleep", "디스플레이를 잠자기 상태로 전환"),
    ("LockScreen", "화면 잠금"),
    ("None", "-"),
];
const PERSONAL: *const u16 =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const CLASS: *const u16 = w!("Mindows.Settings");
thread_local! {
    static HWND_SETTINGS:Cell<HWND>=const {Cell::new(null_mut())};
    static PAGE:Cell<usize>=const {Cell::new(0)};
    static SCROLL:Cell<i32>=const {Cell::new(0)};
    static FOCUS:Cell<i32>=const {Cell::new(-1)};
    static HOVER:Cell<i32>=const {Cell::new(-1)};
    static RECORD:Cell<Option<usize>>=const {Cell::new(None)};
    static EDIT:RefCell<Option<String>>=const {RefCell::new(None)};
    static TRAY:RefCell<Vec<(String,String)>>=const {RefCell::new(Vec::new())};
    static LOGIN:Cell<bool>=const {Cell::new(false)};
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
unsafe fn pref(name: *const u16, default: u32) -> bool {
    let mut n = default;
    RegGetValueW(
        HKEY_CURRENT_USER,
        PERSONAL,
        name,
        RRF_RT_REG_DWORD,
        null_mut(),
        (&mut n as *mut u32).cast(),
        &mut 4,
    );
    n != 0
}
unsafe fn backdrop(h: HWND) {
    let dark = (!pref(w!("SystemUsesLightTheme"), 0)) as i32;
    let on = pref(w!("EnableTransparency"), 1);
    let mode: i32 = if on { 3 } else { 1 };
    let m = if on { -1 } else { 0 };
    DwmSetWindowAttribute(h, 20, (&dark as *const i32).cast(), 4);
    DwmExtendFrameIntoClientArea(
        h,
        &MARGINS {
            cxLeftWidth: m,
            cxRightWidth: m,
            cyTopHeight: m,
            cyBottomHeight: m,
        },
    );
    DwmSetWindowAttribute(h, 38, (&mode as *const i32).cast(), 4);
    InvalidateRect(h, null(), 0);
}

const LOGIN_TIMER: usize = 2;
thread_local! {
    static JOB: RefCell<Option<std::thread::JoinHandle<Option<bool>>>> = const { RefCell::new(None) };
    static TOGGLING: Cell<bool> = const { Cell::new(false) };
}
fn task(mode: &str) -> Option<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let root = std::path::PathBuf::from(std::env::var_os("SystemRoot")?);
    let script = concat!(
        "& {\n",
        include_str!("settings/task.ps1"),
        "\n} $env:MINDOWS_MODE $env:MINDOWS_EXE"
    );
    let mut child = Command::new(root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("MINDOWS_EXE", std::env::current_exe().ok()?)
        .env("MINDOWS_MODE", mode)
        .creation_flags(0x08000000)
        .spawn()
        .ok()?;
    if unsafe { WaitForSingleObject(child.as_raw_handle(), 15000) } != WAIT_OBJECT_0 {
        let _ = child.kill();
        crate::log_error("Login task operation timed out");
        return None;
    }
    match child.wait().ok()?.code()? {
        10 => Some(false),
        11 => Some(true),
        _ => None,
    }
}
fn request_login(h: HWND, toggle: bool) -> bool {
    if unsafe { SetTimer(h, LOGIN_TIMER, 100, None) } == 0 {
        return false;
    }
    // Use the displayed state even when the original query is still pending.
    if JOB.with_borrow(Option::is_some) && (!toggle || TOGGLING.get()) {
        return true;
    }
    let mode = if !toggle {
        "Query"
    } else if LOGIN.get() {
        "Disable"
    } else {
        "Enable"
    };
    let Ok(worker) = std::thread::Builder::new().spawn(move || task(mode)) else {
        unsafe {
            KillTimer(h, LOGIN_TIMER);
        }
        return false;
    };
    TOGGLING.set(toggle);
    JOB.set(Some(worker));
    true
}
fn toggle_login() -> bool {
    config::writable() && request_login(HWND_SETTINGS.get(), true)
}
unsafe fn finish_login(h: HWND) {
    if !JOB.with_borrow(|job| job.as_ref().is_some_and(|job| job.is_finished())) {
        return;
    }
    KillTimer(h, LOGIN_TIMER);
    let result = JOB.take().and_then(|worker| worker.join().ok().flatten());
    LOGIN.set(result.unwrap_or(false));
    InvalidateRect(h, null(), 0);
    if TOGGLING.replace(false) && result.is_none() {
        MessageBoxW(
            h,
            w!("로그인 시 자동 실행을 바꾸지 못했습니다."),
            w!("Mindows"),
            MB_ICONWARNING,
        );
    }
}
unsafe fn held() -> u32 {
    let down = |v| GetKeyState(v) < 0;
    down(18) as u32
        | (down(17) as u32) << 1
        | (down(16) as u32) << 2
        | ((down(91) || down(92)) as u32) << 3
}
fn glyphs(mask: u32) -> String {
    [(2, "Ctrl"), (8, "Win"), (1, "Alt"), (4, "Shift")]
        .into_iter()
        .filter_map(|(k, s)| (mask & k != 0).then_some(s))
        .collect::<Vec<_>>()
        .join("+")
}
fn shortcut_list() -> &'static str {
    if PAGE.get() == 6 {
        "DesktopShortcuts"
    } else {
        "WindowShortcuts"
    }
}
pub fn describe(item: &Value) -> String {
    let key = item["Key"].as_str().unwrap_or("None");
    let label = match config::key_code(key) {
        0 => return "없음".into(),
        48..=57 => key[1..].to_string(),
        96..=105 => format!("Num {}", &key[6..]),
        n @ 186..=192 => [";", "=", ",", "-", ".", "/", "`"][(n - 186) as usize].to_string(),
        n @ 219..=222 => ["[", "\\", "]", "'"][(n - 219) as usize].to_string(),
        _ => key.to_string(),
    };
    let mods = glyphs(config::modifiers(item["Modifiers"].as_str().unwrap_or("")));
    format!("{mods}+{label}").trim_start_matches('+').into()
}
#[test]
fn shortcut_uses_printed_keys_in_modifier_order() {
    let sc = serde_json::json!({"Modifiers":"Alt, Control", "Key":"OemQuestion"});
    assert_eq!(describe(&sc), "Ctrl+Alt+/");
}
unsafe fn corner_menu(h: HWND, index: usize, mut p: POINT) {
    let mut corners = config::get()["HotCorners"].clone();
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    for (i, (key, name)) in CORNERS.iter().enumerate() {
        if [4, 5, 6, 8, 9, 10].contains(&i) {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        let flag = if corners[index]["Action"] == *key {
            MF_CHECKED
        } else {
            MF_STRING
        };
        let text = if *key == "None" {
            name.to_string()
        } else {
            format!("{} {name}", glyphs(held())).trim_start().into()
        };
        AppendMenuW(menu, flag, i + 1, wide(&text).as_ptr());
    }
    ClientToScreen(h, &mut p);
    let id = crate::popup::track(menu, TPM_RETURNCMD, p.x, p.y, h);
    if id > 0 {
        let action = CORNERS[id as usize - 1].0;
        let mask = if action == "None" { 0 } else { held() };
        corners[index] = json!({"Action":action,"Modifiers":config::modifier_name(mask)});
        config::set("HotCorners", corners);
    }
}
fn finish() {
    if RECORD.replace(None).is_some() {
        shell::register_shortcuts(true);
    }
    if let Some(n) = EDIT.take().and_then(|s| s.parse::<i32>().ok()) {
        if PAGE.get() == 2 {
            config::set("DockIconSize", json!(n.clamp(24, 96)));
        } else if PAGE.get() == 3 {
            config::set("MaxTrayIcons", json!(n));
        }
    }
}
fn row_count() -> usize {
    match PAGE.get() {
        3 => TRAY.with_borrow(|a| a.len() + 1),
        AI => ai::count(),
        5 => 4,
        6 | 7 => 9,
        i => ROWS[i].len(),
    }
}
fn row_y(i: usize) -> i32 {
    let y = 62 - SCROLL.get();
    match PAGE.get() {
        2 => y + 47 * i as i32 + if i > 0 { 13 } else { 0 } + if i >= 2 { 19 } else { 0 },
        3 if i > 0 => y + 19 + 47 * i as i32,
        AI => ai::row(i).y - SCROLL.get(),
        5 => y + 14 + 64 * (i / 2) as i32,
        _ => y + 47 * i as i32,
    }
}
fn corner_half(width: i32) -> i32 {
    ((width + 220) / 2 - 318).clamp(12, 75)
}
fn corner_bounds(width: i32, i: usize) -> [i32; 4] {
    let mid = (width + 220) / 2;
    let gap = corner_half(width) + 14;
    let (x, end) = if i % 2 == 0 {
        (262, mid - gap)
    } else {
        (mid + gap, width - 42)
    };
    [x, row_y(i), end - x, 30]
}
unsafe fn scale(h: HWND) -> f32 {
    GetDpiForWindow(h).max(96) as f32 / 96.
}
unsafe fn size(h: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    GetClientRect(h, &mut r);
    let dpi = scale(h);
    (
        (r.right as f32 / dpi) as i32,
        (r.bottom as f32 / dpi) as i32,
    )
}
unsafe fn scroll(h: HWND, offset: i32) {
    let (_, height) = size(h);
    let max = match PAGE.get() {
        AI => ai::height(),
        5 => 210,
        6 => 550,
        7 => 610,
        _ => row_y(row_count() - 1) + SCROLL.get() + 74,
    };
    let pos = offset.clamp(0, (max - height).max(0));
    SCROLL.set(pos);
    let si = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_PAGE | SIF_POS | SIF_RANGE,
        nMax: max - 1,
        nPage: height.max(1) as u32,
        nPos: pos,
        ..Default::default()
    };
    SetScrollInfo(h, SB_VERT, &si, 1);
    InvalidateRect(h, null(), 0);
}
unsafe fn select(h: HWND, i: usize) {
    finish();
    controls::clear_rows(h);
    if PAGE.get() == AI {
        ai::close(h);
    }
    PAGE.set(i);
    if i == AI {
        ai::open(h);
    }
    controls::focus(h, -1);
    if i == 3 {
        TRAY.set(shell::tray_items());
    }
    scroll(h, 0);
}
fn hidden(id: &str, data: &Value) -> bool {
    data["HiddenTrayIcons"].as_array().is_some_and(|a| {
        a.iter()
            .any(|s| config::saved_as(id, s.as_str().unwrap_or("")))
    })
}
unsafe fn activate(h: HWND, i: usize) {
    finish();
    let d = config::get();
    let page = PAGE.get();
    if i >= row_count() {
        return;
    }
    controls::focus(h, i as i32);
    match page {
        6 | 7 => {
            RECORD.set(Some(i));
            shell::register_shortcuts(false);
        }
        AI => ai::activate(h, i),
        5 => {
            let [x, y, _, height] = corner_bounds(size(h).0, i);
            let s = scale(h);
            corner_menu(
                h,
                i,
                POINT {
                    x: (x as f32 * s) as i32,
                    y: ((y + height) as f32 * s) as i32,
                },
            );
        }
        3 if i > 0 => {
            let id = TRAY.with_borrow(|a| a[i - 1].0.clone());
            let mut list = d["HiddenTrayIcons"].as_array().cloned().unwrap_or_default();
            list.retain(|s| !config::saved_as(&id, s.as_str().unwrap_or("")));
            if !hidden(&id, &d) {
                list.push(json!(id));
            }
            config::set("HiddenTrayIcons", Value::Array(list));
        }
        _ => match ROWS[page][i].1 {
            "Login" if config::writable() => {
                if !toggle_login() {
                    MessageBoxW(
                        h,
                        w!("로그인 시 자동 실행을 바꾸지 못했습니다."),
                        w!("Mindows"),
                        MB_ICONWARNING,
                    );
                }
            }
            "EnableTransparency" if config::writable() => {
                let n = (!pref(w!("EnableTransparency"), 1)) as u32;
                if RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    PERSONAL,
                    w!("EnableTransparency"),
                    REG_DWORD,
                    (&n as *const u32).cast(),
                    4,
                ) == 0
                {
                    SendMessageTimeoutW(
                        HWND_BROADCAST,
                        WM_SETTINGCHANGE,
                        0,
                        w!("ImmersiveColorSet") as isize,
                        SMTO_ABORTIFHUNG,
                        1000,
                        null_mut(),
                    );
                    backdrop(h);
                } else {
                    MessageBoxW(
                        h,
                        w!("창 투명 효과를 바꾸지 못했습니다."),
                        w!("Mindows"),
                        MB_ICONWARNING,
                    );
                }
            }
            "Login" | "EnableTransparency" => {}
            "DockAutoHideAnimation" if d["DockAutoHide"] != true => {}
            "MaxTrayIcons" | "DockIconSize" => EDIT.set(Some(String::new())),
            key => config::set(key, json!(d[key] != true)),
        },
    }
    InvalidateRect(h, null(), 0);
}

unsafe fn keydown(h: HWND, vk: u32) -> bool {
    let mods = held();
    if let Some(i) = RECORD.get() {
        match (mods, vk) {
            (0, 27) => finish(),
            (0, 8 | 46) => {
                config::shortcut(shortcut_list(), i, "None", 0);
                finish();
            }
            _ if mods & 11 != 0 => {
                if let Some(name) = config::key_name(vk) {
                    config::shortcut(shortcut_list(), i, &name, mods);
                    finish();
                }
            }
            _ => {}
        }
    } else if EDIT.with_borrow(Option::is_some) && vk != 9 {
        match vk {
            27 => EDIT.set(None),
            13 => finish(),
            8 => EDIT.with_borrow_mut(|s| {
                s.as_mut().unwrap().pop();
            }),
            48..=57 | 96..=105 => EDIT.with_borrow_mut(|s| {
                let input = s.as_mut().unwrap();
                if input.len() < if PAGE.get() == 2 { 3 } else { 2 } {
                    input.push((48 + vk as u8 % 16) as char);
                }
            }),
            _ => {}
        }
    } else {
        match vk {
            27 => {
                DestroyWindow(h);
            }
            38 | 40 if FOCUS.get() < 0 => select(
                h,
                (PAGE.get() + if vk == 40 { 1 } else { TABS.len() - 1 }) % TABS.len(),
            ),
            9 | 38 | 40 => {
                finish();
                let n = row_count() as i32 + 1;
                let delta = if vk == 38 || vk == 9 && mods & 4 != 0 {
                    -1
                } else {
                    1
                };
                let pos = (FOCUS.get() + 1 + delta).rem_euclid(n) - 1;
                controls::focus(h, pos);
                if pos >= 0 {
                    let y = row_y(pos as usize);
                    let height = size(h).1;
                    scroll(h, SCROLL.get() + y.min(0) + (y + 50 - height).max(0));
                }
            }
            33..=37 | 39 if PAGE.get() == 2 && FOCUS.get() == 0 => {
                let v = config::get()["DockIconSize"].as_f64().unwrap_or(48.) as i32;
                let n = match vk {
                    33 => v + 8,
                    34 => v - 8,
                    35 => 96,
                    36 => 24,
                    37 => v - 4,
                    _ => v + 4,
                };
                config::set("DockIconSize", json!(n.clamp(24, 96)));
            }
            13 | 32 if FOCUS.get() >= 0 => activate(h, FOCUS.get() as usize),
            _ => return false,
        }
    }
    InvalidateRect(h, null(), 0);
    true
}
fn slide(x: i32, width: i32) -> i32 {
    let left = (width - 323).max(313);
    let span = (width - 105 - left).max(1);
    24 + ((x - left) * 72 + span / 2).div_euclid(span).clamp(0, 72)
}
unsafe fn preview(x: i32, width: i32) {
    let size = slide(x, width);
    if DRAG.replace(Some(size)) != Some(size) {
        crate::dock::refresh();
    }
}
unsafe fn point(h: HWND, l: LPARAM) -> (i32, i32) {
    let s = scale(h);
    (
        (l as i16 as f32 / s) as i32,
        ((l >> 16) as i16 as f32 / s) as i32,
    )
}
unsafe extern "system" fn wnd(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if crate::popup::handle(h, m, w, l) {
        return 1;
    }
    match m {
        WM_ERASEBKGND => return 1,
        WM_PAINT => paint::draw(h),
        WM_GETMINMAXINFO => {
            let s = scale(h);
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: (560. * s) as i32,
                y: (380. * s) as i32,
            };
        }
        WM_DPICHANGED => {
            let r = *(l as *const RECT);
            SetWindowPos(
                h,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        WM_SIZE if w != SIZE_MINIMIZED as usize => scroll(h, SCROLL.get()),
        WM_ACTIVATE if w & 65535 != 0 => {
            if PAGE.get() == 3 {
                controls::clear_rows(h);
                TRAY.set(shell::tray_items());
                if FOCUS.get() >= row_count() as i32 {
                    FOCUS.set(-1);
                }
                scroll(h, SCROLL.get());
            }
            if matches!(PAGE.get(), 0 | AI) {
                request_login(h, false);
            }
            backdrop(h);
        }
        WM_TIMER if w == LOGIN_TIMER => finish_login(h),
        WM_TIMER if PAGE.get() == AI && w == ai::TIMER => ai::update(h),
        WM_SETTINGCHANGE | WM_THEMECHANGED => backdrop(h),
        WM_KILLFOCUS => {
            finish();
            InvalidateRect(h, null(), 0);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if keydown(h, w as u32) => {}
        WM_VSCROLL => {
            let offset = SCROLL.get();
            let target = match w as u16 as i32 {
                SB_LINEUP => offset - 24,
                SB_LINEDOWN => offset + 24,
                SB_PAGEUP => offset - size(h).1,
                SB_PAGEDOWN => offset + size(h).1,
                SB_THUMBTRACK | SB_THUMBPOSITION => (w >> 16) as i32,
                _ => offset,
            };
            scroll(h, target);
        }
        WM_MOUSEWHEEL => scroll(h, SCROLL.get() - ((w >> 16) as i16 as i32) * 47 / 60),
        WM_MOUSELEAVE => {
            if HOVER.replace(-1) >= 0 {
                InvalidateRect(h, null(), 0);
            }
        }
        WM_LBUTTONDOWN | WM_MOUSEMOVE => {
            let (x, y) = point(h, l);
            let width = size(h).0;
            let tab = if (12..208).contains(&x) && (16..16 + 40 * TABS.len() as i32).contains(&y) {
                (y - 16) / 40
            } else {
                -1
            };
            if HOVER.replace(tab) != tab {
                if tab >= 0 {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        ..Default::default()
                    });
                }
                InvalidateRect(h, null(), 0);
            }
            if DRAG.get().is_some() {
                preview(x, width);
                InvalidateRect(h, null(), 0);
            } else if m == WM_LBUTTONDOWN {
                finish();
                if tab >= 0 {
                    select(h, tab as usize);
                } else if x >= 262 && x < width - 42 {
                    let page = PAGE.get();
                    for i in 0..row_count() {
                        let dy = y - row_y(i);
                        let hit = match page {
                            AI => ai::row(i).hit(x, y, width),
                            5 => {
                                let [left, _, w, height] = corner_bounds(width, i);
                                (0..height).contains(&dy) && (left..left + w).contains(&x)
                            }
                            2 if i == 0 => {
                                (9..35).contains(&dy)
                                    && (x >= width - 86
                                        || ((width - 332).max(304)..width - 96).contains(&x))
                            }
                            3 if i == 0 => (10..36).contains(&dy) && x >= width - 86,
                            6 | 7 => (8..38).contains(&dy) && x >= width - 162,
                            _ => (12..34).contains(&dy) && x >= width - 80,
                        };
                        if hit {
                            if page == 2 && i == 0 && x < width - 96 {
                                FOCUS.set(0);
                                SetCapture(h);
                                preview(x, width);
                            } else {
                                activate(h, i);
                            }
                            break;
                        }
                    }
                }
                InvalidateRect(h, null(), 0);
            }
        }
        WM_LBUTTONUP => {
            if let Some(n) = DRAG.replace(None) {
                ReleaseCapture();
                config::set("DockIconSize", json!(n));
                InvalidateRect(h, null(), 0);
            }
        }
        WM_CAPTURECHANGED => {
            if DRAG.replace(None).is_some() {
                crate::dock::refresh();
            }
            InvalidateRect(h, null(), 0);
        }
        WM_DESTROY => {
            finish();
            if PAGE.get() == AI {
                ai::close(h);
            }
            HWND_SETTINGS.set(null_mut());
            TRAY.take();
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}
pub unsafe fn open_ai() {
    open();
    let h = HWND_SETTINGS.get();
    if !h.is_null() {
        select(h, AI);
    }
}
pub unsafe fn open() {
    let mut h = HWND_SETTINGS.get();
    if h.is_null() {
        h = create();
        if h.is_null() {
            return;
        }
    }
    if IsIconic(h) != 0 {
        ShowWindow(h, SW_RESTORE);
    }
    if IsWindowVisible(h) == 0 {
        // A hidden launch can override the first ShowWindow call.
        SetWindowPos(
            h,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
    }
    SetForegroundWindow(h);
}
unsafe fn create() -> HWND {
    let inst = GetModuleHandleW(null());
    RegisterClassW(&WNDCLASSW {
        hInstance: inst,
        lpszClassName: CLASS,
        lpfnWndProc: Some(wnd),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        style: CS_HREDRAW | CS_VREDRAW,
        ..Default::default()
    });
    let dpi = GetDpiForSystem() as i32;
    let width = 820 * dpi / 96;
    let height = 480 * dpi / 96;
    PAGE.set(0);
    SCROLL.set(0);
    FOCUS.set(-1);
    HOVER.set(-1);
    let h = CreateWindowExW(
        0,
        CLASS,
        w!("Mindows 설정"),
        WS_OVERLAPPEDWINDOW,
        (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
        (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
        width,
        height,
        null_mut(),
        null_mut(),
        inst,
        null(),
    );
    HWND_SETTINGS.set(h);
    h
}
pub unsafe fn stop() {
    let h = HWND_SETTINGS.get();
    if !h.is_null() {
        DestroyWindow(h);
    }
}
