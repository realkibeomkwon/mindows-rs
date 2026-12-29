mod battery;
mod draw;
mod logo;
mod menu;
mod ticker;
use crate::{actions, config, dock, icons::BLUETOOTH, shell, system};
pub(crate) use draw::{rounded, shadow};
pub(crate) use logo::usage_logo;
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Power::*, SystemInformation::GetLocalTime},
        UI::{
            Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
            Controls::WM_MOUSELEAVE,
            HiDpi::*,
            Input::{Ime::ImmGetDefaultIMEWnd, KeyboardAndMouse::*},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
};
const VOLUME: &str = "7820ae73-23e3-4229-82c1-e41cb67d5b9c";
const CALLBACK: u32 = WM_APP + 490;
const FOREGROUND: u32 = WM_APP + 491;
const CLASS: *const u16 = w!("MindowsRsMenuBar");
const HEIGHT: i32 = 30;
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Logo,
    App,
    File,
    Edit,
    View,
    Native(String, char),
    Window,
    Help,
    Clock,
    Control,
    Battery,
    Network,
    Ime,
    Tray(String),
    Usage(String),
    Overflow,
    Ticker,
    Space,
}
impl Item {
    fn label(&self) -> Option<&str> {
        Some(match self {
            Self::File => "파일",
            Self::Edit => "편집",
            Self::View => "보기",
            Self::Native(label, _) => label,
            Self::Window => "윈도우",
            Self::Help => "도움말",
            _ => return None,
        })
    }

    fn drag(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::Tray(s) => Some(("TrayOrder", s)),
            Self::Usage(s) => Some(("UsageOrder", s)),
            _ => None,
        }
    }
}
#[derive(Clone, PartialEq)]
struct Hit {
    left: i32,
    right: i32,
    item: Item,
}
impl Hit {
    fn before_center(&self, x: i32) -> bool {
        x < (self.left + self.right) / 2
    }
}
const SLIDE: usize = 6;
struct Drag {
    item: Item,
    grab: i32,
    pointer: Option<i32>,
    positions: Vec<(Item, f32)>,
    moving: bool,
}
impl Drag {
    fn new(hit: &Hit, x: i32, hits: &[Hit]) -> Self {
        let key = hit.item.drag().unwrap().0;
        let mut positions: Vec<_> = hits
            .iter()
            .filter(|e| e.item.drag().is_some_and(|(k, _)| k == key))
            .map(|e| (e.item.clone(), e.left as f32))
            .collect();
        // The grabbed icon is composited last when crossing its neighbors.
        positions.sort_by_key(|(item, _)| *item == hit.item);
        Self {
            item: hit.item.clone(),
            grab: x - hit.left,
            pointer: Some(x),
            positions,
            moving: false,
        }
    }
    fn step(&mut self, hits: &[Hit], dpi: f32, tick: bool) -> bool {
        let from = hits.iter().find(|h| h.item == self.item);
        let mut moving = false;
        for (item, left) in &mut self.positions {
            let Some(hit) = hits.iter().find(|h| h.item == *item) else {
                continue;
            };
            let mut target = hit.left;
            if let (Some(x), Some(source)) = (self.pointer, from) {
                if *item == self.item {
                    *left = (x - self.grab) as f32;
                    continue;
                }
                let width = source.right - source.left;
                if hit.left < source.left && hit.before_center(x) {
                    target += width;
                } else if hit.left > source.left && !hit.before_center(x) {
                    target -= width;
                }
            }
            let target = target as f32;
            if tick {
                *left = target + (*left - target) * 0.7;
            }
            if (*left - target).abs() < 0.25 * dpi {
                *left = target;
            } else {
                moving = true;
            }
        }
        moving
    }
}
struct Bar {
    h: HWND,
    monitor: HMONITOR,
    hits: Vec<Hit>,
    overflow: Vec<String>,
    hover: Item,
    reserve: bool,
    cache: Option<draw::Cache>,
    drag: Option<Drag>,
}
#[derive(Clone, Copy)]
struct TrayMenu {
    pid: u32,
    started: Instant,
    bar: RECT,
    right: bool,
    electron: Option<(HWND, POINT)>,
}
thread_local! {
    static BARS:RefCell<Vec<Bar>>=const{RefCell::new(Vec::new())};
    static FG:Cell<HWND>=const{Cell::new(null_mut())};
    static HOOK:Cell<HWINEVENTHOOK>=const{Cell::new(null_mut())};
    static PRIMARY:Cell<HWND>=const{Cell::new(null_mut())};
    static MENU_OWNER:Cell<Option<TrayMenu>>=const{Cell::new(None)};
    static NAME:RefCell<String>=RefCell::new("Mindows".to_owned());
    static MENUS:RefCell<Vec<Item>>=RefCell::new(app_menus(null_mut()));
    static IME:Cell<&'static str>=const{Cell::new("")};
    static TIP:RefCell<Option<(HWND,Vec<u16>)>>=const{RefCell::new(None)};
    static VOLUME_X:Cell<Option<(i32,Instant)>>=const{Cell::new(None)};
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
unsafe fn bounds(h: HWND) -> RECT {
    let mut rect = RECT::default();
    GetWindowRect(h, &mut rect);
    rect
}
unsafe fn scale(h: HWND, n: i32) -> i32 {
    (GetDpiForWindow(h) as i32 * n + 48) / 96
}
unsafe fn appbar(h: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as _,
        hWnd: h,
        uCallbackMessage: CALLBACK,
        uEdge: ABE_TOP,
        ..Default::default()
    }
}
unsafe fn position(h: HWND) {
    let Some((mon, reserve)) = BARS.with_borrow(|b| {
        b.iter()
            .find(|bar| bar.h == h)
            .map(|bar| (bar.monitor, bar.reserve))
    }) else {
        return;
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    if GetMonitorInfoW(mon, &mut info) == 0 {
        return;
    }
    let mut data = appbar(h);
    data.rc = info.rcMonitor;
    let height = scale(h, HEIGHT);
    data.rc.bottom = data.rc.top + height;
    if reserve {
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        data.rc.bottom = data.rc.top + height;
        SHAppBarMessage(ABM_SETPOS, &mut data);
    }
    let r = data.rc;
    SetWindowPos(
        h,
        HWND_TOPMOST,
        r.left,
        r.top,
        r.right - r.left,
        height,
        SWP_NOACTIVATE,
    );
}
unsafe extern "system" fn create(mon: HMONITOR, _: HDC, r: *mut RECT, reserve: LPARAM) -> i32 {
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE,
        CLASS,
        w!("Mindows Menu Bar"),
        WS_POPUP,
        (*r).left,
        (*r).top,
        10,
        10,
        null_mut(),
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    );
    if h.is_null() {
        return 0;
    }
    ChangeWindowMessageFilterEx(h, CALLBACK, MSGFLT_ALLOW, null_mut());
    let reserve = reserve != 0 && SHAppBarMessage(ABM_NEW, &mut appbar(h)) != 0;
    BARS.with_borrow_mut(|b| {
        b.push(Bar {
            h,
            monitor: mon,
            hits: vec![],
            overflow: vec![],
            hover: Item::Space,
            reserve,
            cache: None,
            drag: None,
        })
    });
    position(h);
    ShowWindow(h, SW_SHOWNOACTIVATE);
    1
}
unsafe extern "system" fn foreground(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object == 0 && !PRIMARY.get().is_null() {
        PostMessageW(PRIMARY.get(), FOREGROUND, 0, 0);
    }
}
pub unsafe fn start() -> bool {
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc),
        style: CS_DBLCLKS,
        lpszClassName: CLASS,
        hInstance: GetModuleHandleW(null()),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    });
    if EnumDisplayMonitors(null_mut(), null(), Some(create), 1) == 0 {
        stop();
        return false;
    }
    let primary = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
    let Some(h) = BARS.with_borrow(|b| {
        b.iter()
            .find(|v| v.monitor == primary)
            .or_else(|| b.first())
            .map(|v| v.h)
    }) else {
        return false;
    };
    PRIMARY.set(h);
    HOOK.set(SetWinEventHook(
        EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_FOREGROUND,
        null_mut(),
        Some(foreground),
        0,
        0,
        WINEVENT_SKIPOWNPROCESS,
    ));
    SetTimer(h, 1, 200, None);
    refresh();
    true
}
pub unsafe fn stop() {
    PRIMARY.take();
    let hook = HOOK.take();
    if !hook.is_null() {
        UnhookWinEvent(hook);
    }
    close_tip();
    ticker::enable(false);
    for b in BARS.take() {
        if b.reserve {
            SHAppBarMessage(ABM_REMOVE, &mut appbar(b.h));
        }
        DestroyWindow(b.h);
    }
    UnregisterClassW(CLASS, GetModuleHandleW(null()));
}
fn native_label(text: &str) -> Option<(String, char)> {
    let (before, after) = text.split_once('&')?;
    let key = after.chars().next()?.to_ascii_lowercase();
    if !key.is_ascii_alphanumeric() {
        return None;
    }
    let label = if before.ends_with('(') && after.len() == 2 && after.ends_with(')') {
        before[..before.len() - 1].trim().to_owned()
    } else {
        format!("{before}{after}")
    };
    (!label.is_empty()).then_some((label, key))
}

#[test]
fn menu_mnemonics() {
    assert_eq!(native_label("지갑(&W)"), Some(("지갑".into(), 'w')));
    assert_eq!(native_label("&Tools"), Some(("Tools".into(), 't')));
    assert_eq!(native_label("A && B"), None);
}

fn app_menus(h: HWND) -> Vec<Item> {
    let mut items = vec![Item::File, Item::Edit, Item::View];
    if !h.is_null() {
        unsafe {
            let menu = GetMenu(h);
            for i in 0..GetMenuItemCount(menu).min(32) {
                let mut buf = [0; 128];
                let n = GetMenuStringW(menu, i as u32, buf.as_mut_ptr(), 128, MF_BYPOSITION);
                if GetSubMenu(menu, i).is_null()
                    || GetMenuState(menu, i as u32, MF_BYPOSITION) & (MF_DISABLED | MF_GRAYED) != 0
                {
                    continue;
                }
                if let Some((label, key)) =
                    native_label(&String::from_utf16_lossy(&buf[..n as usize]))
                {
                    match label.to_lowercase().as_str() {
                        "파일" | "file" | "편집" | "edit" | "보기" | "view" | "window" | "창"
                        | "윈도우" | "help" | "도움말" => (),
                        _ => items.push(Item::Native(label, key)),
                    }
                }
            }
        }
    }
    items.extend([Item::Window, Item::Help]);
    items
}

pub unsafe fn refresh() {
    let fg = GetForegroundWindow();
    if fg != FG.get() && !fg.is_null() && IsIconic(fg) == 0 && dock::is_app(fg) {
        FG.set(fg);
        NAME.replace(dock::app_name(fg));
        MENUS.replace(app_menus(fg));
    } else if !FG.get().is_null() && (IsIconic(FG.get()) != 0 || IsWindowVisible(FG.get()) == 0) {
        FG.set(null_mut());
        NAME.replace("Mindows".to_owned());
        MENUS.replace(app_menus(null_mut()));
    }
    ticker::enable(config::get()["ShowBtcTicker"].as_bool().unwrap_or(true));
    for h in BARS.with_borrow(|bars| bars.iter().map(|b| b.h).collect::<Vec<_>>()) {
        draw::render(h)
    }
}
unsafe fn update_ime() {
    thread_local! {static LAST:Cell<Option<(HWND,u32)>>=const{Cell::new(None)};}
    let fg = GetForegroundWindow();
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as _,
        dwTime: 0,
    };
    // The IME can publish its new mode after the key event.
    if GetLastInputInfo(&mut input) != 0
        && LAST.get() == Some((fg, input.dwTime))
        && windows_sys::Win32::System::SystemInformation::GetTickCount().wrapping_sub(input.dwTime)
            > 1000
    {
        return;
    }
    let label =
        if GetKeyboardLayout(GetWindowThreadProcessId(fg, null_mut())) as usize & 0xffff == 0x412 {
            let mut result = 0;
            let ime = ImmGetDefaultIMEWnd(fg);
            if !ime.is_null()
                && SendMessageTimeoutW(ime, WM_IME_CONTROL, 1, 0, SMTO_ABORTIFHUNG, 20, &mut result)
                    == 0
            {
                return;
            }
            if result & 1 != 0 {
                "한"
            } else {
                "A"
            }
        } else {
            ""
        };
    LAST.set(Some((fg, input.dwTime)));
    if IME.replace(label) != label {
        refresh()
    }
}
fn move_before(
    mut order: Vec<String>,
    shown: &[String],
    id: &str,
    next: Option<&str>,
    usage: bool,
) -> Vec<String> {
    let mut missing = Vec::new();
    for s in shown {
        if let Some(o) = order.iter_mut().find(|v| {
            if usage {
                *v == s
            } else {
                config::pinned_as(s, v)
            }
        }) {
            o.clone_from(s)
        } else {
            missing.push(s.clone())
        }
    }
    if usage {
        order.extend(missing)
    } else {
        missing.extend(order);
        order = missing
    }
    order.retain(|s| !s.eq_ignore_ascii_case(id));
    let at = next
        .and_then(|n| order.iter().position(|s| s.eq_ignore_ascii_case(n)))
        .unwrap_or(order.len());
    order.insert(at, id.to_owned());
    order
}
fn list(c: &serde_json::Value, k: &str) -> Vec<String> {
    c[k].as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str().map(str::to_owned))
        .collect()
}
fn reorder(h: HWND, from: Item, x: i32) {
    let Some((key, id)) = from.drag() else { return };
    let usage = key == "UsageOrder";
    let mut shown = vec![];
    let mut next = None;
    BARS.with_borrow(|b| {
        let Some(bar) = b.iter().find(|b| b.h == h) else {
            return;
        };
        if !usage {
            shown.clone_from(&bar.overflow);
            if bar
                .hits
                .iter()
                .any(|e| e.item == Item::Overflow && x >= e.left && x < e.right)
            {
                next = bar.overflow.first().cloned();
            }
        }
        for hit in &bar.hits {
            if let Some((k, s)) = hit.item.drag() {
                if k != key {
                    continue;
                }
                if hit.before_center(x) && id != s && next.is_none() {
                    next = Some(s.to_owned())
                }
                shown.push(s.to_owned());
            }
        }
    });
    if !shown.iter().any(|s| s == id) {
        return;
    }
    let order = move_before(
        list(&config::get(), key),
        &shown,
        id,
        next.as_deref(),
        usage,
    );
    config::set(key, serde_json::json!(order));
}
unsafe fn close_tip() {
    if let Some((tip, _text)) = TIP.take() {
        DestroyWindow(tip);
    }
}
unsafe fn tooltip(h: HWND) {
    use windows_sys::Win32::UI::Controls::*;
    let Some(item) =
        BARS.with_borrow(|bars| bars.iter().find(|b| b.h == h).map(|b| b.hover.clone()))
    else {
        return;
    };
    let mut p = POINT::default();
    GetCursorPos(&mut p);
    if WindowFromPoint(p) != h {
        return;
    }
    let text = crate::with_tray(|icons, users| match item {
        Item::Control => Some("빠른 설정".to_owned()),
        Item::Overflow => Some("더 보기".to_owned()),
        Item::Usage(id) => users.iter().find(|u| u.id == id).map(|u| u.tip.clone()),
        Item::Tray(id) => icons.iter().find(|i| i.key() == id).and_then(|i| {
            if i.own_tooltip() {
                i.click(NIN_POPUPOPEN, p);
                None
            } else {
                Some(i.tip.clone())
            }
        }),
        _ => None,
    });
    let Some(s) = text.filter(|s| !s.is_empty()) else {
        return;
    };
    let mut buffer = wide(&s);
    let tip = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        TOOLTIPS_CLASSW,
        null(),
        WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
        0,
        0,
        0,
        0,
        h,
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    );
    if tip.is_null() {
        return;
    }
    let info = TTTOOLINFOW {
        cbSize: size_of::<TTTOOLINFOW>() as _,
        hwnd: h,
        uId: 1,
        uFlags: TTF_TRACK | TTF_TRANSPARENT,
        lpszText: buffer.as_mut_ptr(),
        ..Default::default()
    };
    let param = (&info as *const TTTOOLINFOW) as isize;
    SendMessageW(tip, TTM_ADDTOOLW, 0, param);
    SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, scale(h, 420) as isize);
    let position = ((bounds(h).bottom + scale(h, 4)) << 16) | (p.x & 65535);
    SendMessageW(tip, TTM_TRACKPOSITION, 0, position as isize);
    SendMessageW(tip, TTM_TRACKACTIVATE, 1, param);
    TIP.replace(Some((tip, buffer)));
}
unsafe fn tray_click(h: HWND, id: &str, msg: u32, p: POINT) {
    if id == VOLUME {
        if msg == WM_LBUTTONDOWN {
            VOLUME_X.set(Some((p.x, Instant::now())));
            actions::keys(MOD_WIN | MOD_CONTROL, b'V' as u16)
        } else if msg == WM_RBUTTONUP {
            system::click(1, msg, p)
        }
    } else {
        crate::with_tray(|icons, _| {
            if let Some(i) = icons.iter().find(|i| i.key() == id) {
                if !PRIMARY.get().is_null() && watch_tray_menu(i.path(), msg) {
                    let electron = msg != WM_LBUTTONUP && uses_electron_menu(i.path());
                    MENU_OWNER.set(Some(TrayMenu {
                        pid: crate::shell_pid(i.owner),
                        started: Instant::now(),
                        bar: bounds(h),
                        right: msg != WM_LBUTTONUP,
                        electron: electron.then(|| (GetForegroundWindow(), p)),
                    }));
                    SetTimer(PRIMARY.get(), 5, 10, None);
                }
                if msg == WM_MOUSELEAVE {
                    if i.own_tooltip() {
                        i.click(NIN_POPUPCLOSE, p)
                    }
                } else {
                    i.click(msg, p)
                }
            }
        });
    }
}
fn opens_on_press(path: &str) -> bool {
    std::path::Path::new(path).file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("ChatGPT.exe") || name.eq_ignore_ascii_case("Grok Bot.exe")
    })
}
fn watch_tray_menu(path: &str, msg: u32) -> bool {
    match msg {
        // A popup opened on press can take focus before the release reaches the bar.
        WM_RBUTTONDOWN => opens_on_press(path),
        WM_RBUTTONUP => !opens_on_press(path),
        WM_LBUTTONUP => true,
        _ => false,
    }
}
fn uses_electron_menu(path: &str) -> bool {
    opens_on_press(path)
        || std::path::Path::new(path)
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Signal.exe"))
}
fn near_bar(r: RECT, bar: RECT, right: bool) -> bool {
    let gap = if right { (bar.bottom - bar.top) / 2 } else { 0 };
    r.top < bar.bottom + gap && r.bottom > bar.top && r.left < bar.right && r.right > bar.left
}
fn electron_popup(style: u32, r: RECT, bar: RECT, click: POINT) -> bool {
    style & (WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZE) == WS_POPUP
        && r.right - r.left < bar.right - bar.left
        && (r.left..r.right).contains(&click.x)
        && near_bar(r, bar, true)
        && r.bottom > click.y
}
unsafe fn tray_menu(h: HWND) {
    if let Some(request) = MENU_OWNER
        .get()
        .filter(|m| m.started.elapsed().as_millis() < 500)
    {
        let mut menu = FindWindowW(w!("#32768"), null());
        let electron = crate::shell_pid(menu) != request.pid || IsWindowVisible(menu) == 0;
        if electron {
            // Only move a newly opened Electron popup, never the app's main window.
            let Some((previous, click)) = request.electron else {
                return;
            };
            menu = GetForegroundWindow();
            if menu == previous
                || crate::shell_pid(menu) != request.pid
                || IsWindowVisible(menu) == 0
            {
                return;
            }
            let mut class = [0; 32];
            let n = GetClassNameW(menu, class.as_mut_ptr(), class.len() as i32);
            if !class[..n as usize]
                .iter()
                .copied()
                .eq("Chrome_WidgetWin_1".encode_utf16())
                || !electron_popup(
                    GetWindowLongW(menu, GWL_STYLE) as u32,
                    bounds(menu),
                    request.bar,
                    click,
                )
            {
                return;
            }
        }
        if request.pid == 0 {
            return;
        }
        let r = bounds(menu);
        let bar = request.bar;
        let frame = actions::visible_bounds(menu, r);
        // Chromium includes a 12 DIP transparent shadow inside the popup frame.
        let top = if electron {
            r.top + scale(menu, 12)
        } else {
            frame.top
        };
        if top != bar.bottom && near_bar(frame, bar, request.right) {
            SetWindowPos(
                menu,
                null_mut(),
                r.left,
                r.top + (bar.bottom - top),
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    KillTimer(h, 5);
    MENU_OWNER.take();
}
fn end_drag(h: HWND) -> Option<Item> {
    BARS.with_borrow_mut(|bars| {
        let bar = bars.iter_mut().find(|b| b.h == h)?;
        let drag = bar.drag.as_mut()?;
        drag.pointer.take()?;
        bar.hover = Item::Space;
        Some(drag.item.clone())
    })
}
unsafe fn dispatch(h: HWND, msg: u32, wp: usize, lp: isize) {
    // Mouse messages can wait in the queue while the pointer moves to another icon.
    let mut p = POINT {
        x: lp as i16 as i32,
        y: (lp >> 16) as i16 as i32,
    };
    if msg == WM_MOUSELEAVE {
        GetCursorPos(&mut p);
    } else if msg != WM_MOUSEWHEEL && ClientToScreen(h, &mut p) == 0 {
        return;
    }
    let rect = bounds(h);
    let x = p.x - rect.left;
    let hit = BARS
        .with_borrow(|b| {
            b.iter()
                .find(|b| b.h == h)?
                .hits
                .iter()
                .find(|e| e.left <= x && e.right > x)
                .cloned()
        })
        .unwrap_or(Hit {
            left: x,
            right: x,
            item: Item::Space,
        });
    let mut anchor = POINT {
        x: rect.left + (hit.left + hit.right) / 2,
        y: rect.bottom,
    };
    if msg == WM_MOUSEMOVE || msg == WM_MOUSELEAVE {
        let dragging = BARS.with_borrow_mut(|bars| {
            let drag = bars.iter_mut().find(|b| b.h == h)?.drag.as_mut()?;
            let pointer = drag.pointer.as_mut()?;
            if msg == WM_MOUSEMOVE {
                *pointer = x;
            }
            Some(())
        });
        if dragging.is_some() {
            draw::animate(h, false);
            return;
        }
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as _,
            dwFlags: TME_LEAVE,
            hwndTrack: h,
            dwHoverTime: 0,
        };
        if msg == WM_MOUSEMOVE {
            TrackMouseEvent(&mut track);
        }
        let item = if msg == WM_MOUSELEAVE {
            Item::Space
        } else {
            hit.item
        };
        let prev = BARS.with_borrow_mut(|bars| {
            bars.iter_mut()
                .find(|b| b.h == h)
                .map(|b| std::mem::replace(&mut b.hover, item.clone()))
        });
        if prev.as_ref() != Some(&item) {
            KillTimer(h, 4);
            close_tip();
            if matches!(
                item,
                Item::Control | Item::Usage(_) | Item::Tray(_) | Item::Overflow
            ) {
                SetTimer(h, 4, 500, None);
            }
            if let Some(Item::Tray(id)) = prev {
                tray_click(h, &id, WM_MOUSELEAVE, p)
            }
            draw::render(h);
        }
        if let Item::Tray(id) = item {
            tray_click(h, &id, msg, p)
        }
        return;
    }
    KillTimer(h, 4);
    close_tip();
    if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP)
        && menu::dismiss_click(h, &hit.item, msg, GetMessageTime() as u32)
    {
        return;
    }
    if msg == WM_LBUTTONDOWN && hit.item.drag().is_some() && GetAsyncKeyState(VK_CONTROL as i32) < 0
    {
        SetCapture(h);
        if GetCapture() == h {
            BARS.with_borrow_mut(|bars| {
                if let Some(bar) = bars.iter_mut().find(|b| b.h == h) {
                    KillTimer(h, SLIDE);
                    bar.hover = hit.item.clone();
                    bar.drag = Some(Drag::new(&hit, x, &bar.hits));
                }
            });
            draw::render(h);
        }
        return;
    }
    if msg == WM_LBUTTONUP {
        if let Some(from) = end_drag(h) {
            ReleaseCapture();
            reorder(h, from, x);
            refresh();
            return;
        }
    }
    if msg == WM_MOUSEWHEEL {
        if matches!(hit.item,Item::Tray(id) if id==VOLUME) {
            system::wheel((wp >> 16) as i16);
            system::refresh();
            refresh()
        }
        return;
    }
    if let Item::Tray(id) = &hit.item {
        let below = id == VOLUME || matches!(msg, WM_RBUTTONDOWN | WM_RBUTTONUP);
        tray_click(h, id, msg, if below { anchor } else { p });
        return;
    }
    if !matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP) {
        return;
    }
    if msg == WM_LBUTTONUP {
        match &hit.item {
            Item::Clock => return actions::keys(MOD_WIN, b'N' as u16),
            Item::Native(_, key) => {
                let target = FG.get();
                if target == GetForegroundWindow() && dock::is_app(target) {
                    PostMessageW(target, WM_SYSCOMMAND, SC_KEYMENU as usize, *key as isize);
                }
                return;
            }
            Item::Control => {
                VOLUME_X.set(None);
                return actions::keys(MOD_WIN, b'A' as u16);
            }
            Item::Ime => return actions::keys(0, VK_HANGUL),
            Item::Battery if battery::open(h, anchor) => return,
            Item::Network => return system::click(0, msg, p),
            Item::Usage(id) => {
                crate::with_tray(|_, u| {
                    if let Some(item) = u.iter().find(|v| &v.id == id) {
                        item.click(anchor)
                    }
                });
                return;
            }
            _ => {}
        }
    }
    if !matches!(hit.item, Item::Battery) {
        anchor.x = rect.left
            + hit.left
            + if hit.item == Item::Logo {
                scale(h, 9)
            } else {
                0
            }
    }
    menu::show(h, hit.item, anchor, msg == WM_RBUTTONUP)
}
unsafe extern "system" fn proc(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    if crate::popup::handle(h, m, wp, lp) {
        return 1;
    }
    match m {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
        WM_TIMER if wp == 1 => {
            update_ime();
            draw::flyout(h)
        }
        FOREGROUND => {
            if MENU_OWNER.get().is_some_and(|m| m.electron.is_some()) {
                tray_menu(h);
            }
            update_ime();
            draw::flyout(h);
            if FG.get() != GetForegroundWindow() {
                refresh()
            }
        }
        WM_TIMER if wp == SLIDE => draw::animate(h, true),
        WM_TIMER if wp == 5 => tray_menu(h),
        WM_TIMER if wp == 4 => {
            KillTimer(h, 4);
            tooltip(h)
        }
        WM_TIMER if wp == 3 => {
            KillTimer(h, 3);
            position(h);
            draw::render(h)
        }
        CALLBACK if wp == ABN_POSCHANGED as usize => {
            SetTimer(h, 3, 100, None);
        }
        CALLBACK if wp == ABN_FULLSCREENAPP as usize => {
            SetWindowPos(
                h,
                if lp != 0 { HWND_BOTTOM } else { HWND_TOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        WM_DPICHANGED => {
            SetTimer(h, 3, 100, None);
        }
        WM_CAPTURECHANGED => {
            if end_drag(h).is_some() {
                draw::render(h);
            }
        }
        WM_MOUSEMOVE..=WM_MOUSEWHEEL | WM_MOUSELEAVE => dispatch(h, m, wp, lp),
        WM_CLOSE => shell::quit(),
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}
#[test]
fn press_menus_are_tracked_before_release() {
    for app in [r"C:\Apps\ChatGPT.exe", r"C:\Apps\Grok Bot.exe"] {
        assert!(watch_tray_menu(app, WM_RBUTTONDOWN));
        assert!(!watch_tray_menu(app, WM_RBUTTONUP));
        assert!(uses_electron_menu(app));
    }
    assert!(!watch_tray_menu("Signal.exe", WM_RBUTTONDOWN));
    assert!(watch_tray_menu("Signal.exe", WM_RBUTTONUP));
}
#[test]
fn right_click_menu_can_start_below_secondary_bar() {
    let bar = RECT {
        left: -1920,
        top: 100,
        right: 0,
        bottom: 140,
    };
    let click = POINT { x: -150, y: 140 };
    let mut menu = RECT {
        left: -300,
        top: 146,
        right: -50,
        bottom: 400,
    };
    assert!(electron_popup(WS_POPUP, menu, bar, click));
    assert!(!near_bar(menu, bar, false));
    menu.top = 110;
    assert!(near_bar(menu, bar, true));
    menu.top = 240;
    assert!(!electron_popup(WS_POPUP, menu, bar, click));
}
#[test]
fn electron_popup_excludes_main_window_and_unrelated_clicks() {
    let bar = RECT {
        left: 0,
        top: 0,
        right: 3840,
        bottom: 63,
    };
    let menu = RECT {
        left: 2626,
        top: 2,
        right: 2879,
        bottom: 291,
    };
    let p = POINT { x: 2681, y: 31 };
    let style = 0x96000000;
    assert!(uses_electron_menu("Signal.exe"));
    assert!(uses_electron_menu(r"C:\Apps\ChatGPT.exe"));
    assert!(!uses_electron_menu("OtherChatGPT.exe"));
    assert!(electron_popup(style, menu, bar, p));
    let chatgpt = RECT {
        left: 2502,
        top: 7,
        right: 3585,
        bottom: 897,
    };
    let click = POINT { x: 2558, y: 34 };
    assert!(electron_popup(style, chatgpt, bar, click));
    assert!(!electron_popup(style | WS_THICKFRAME, menu, bar, p));
    assert!(!electron_popup(
        style,
        RECT {
            bottom: 2400,
            ..bar
        },
        bar,
        p
    ));
    assert!(!electron_popup(style, menu, bar, POINT { x: 100, ..p }));
}
#[test]
fn preserves_hidden_while_dragging() {
    let saved = ["c", "gone", "a"].map(str::to_owned);
    let shown = ["c", "b", "a"].map(str::to_owned);
    assert_eq!(
        move_before(saved.to_vec(), &shown, "b", Some("c"), true),
        ["b", "c", "gone", "a"]
    );
}
