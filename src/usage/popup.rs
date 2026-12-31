use super::settings::{self, Provider};
use crate::{bar::rounded, popup::Font};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::{Gdi::*, GdiPlus as gp},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::WM_MOUSELEAVE,
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, SetWindowSubclass, ShellExecuteW},
            WindowsAndMessaging::*,
        },
    },
};

const CLASS: *const u16 = w!("Mindows.Usage");
const ACTIONS: [&str; 4] = [
    "새로 고침",
    "사용량 대시보드",
    "AI 사용량 설정",
    "메뉴 막대에서 숨기기",
];
const WIDTH: i32 = 344;
const ROW: i32 = 44;
const FOOTER: i32 = 136;

thread_local! {
    static HANDLE: Cell<HWND> = const { Cell::new(null_mut()) };
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
    static HOVER: Cell<i32> = const { Cell::new(-1) };
}
struct Panel {
    provider: Provider,
    anchor: POINT,
    first: usize,
    count: usize,
    last_check: (u64, bool),
}

fn until(reset: u64, now: u64) -> String {
    let seconds = reset.saturating_sub(now);
    let span = match seconds {
        0 => return "곧 초기화".into(),
        1..3600 => format!("{}분", (seconds / 60).max(1)),
        3600..86400 => format!("{}시간 {}분", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{}일 {}시간", seconds / 86400, seconds % 86400 / 3600),
    };
    format!("{span} 후 초기화")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn provider(id: &str) -> Option<Provider> {
    settings::load()?
        .providers
        .into_iter()
        .find(|p| p.id == id && p.available)
}
fn scale(h: HWND, v: i32) -> i32 {
    unsafe { (v * GetDpiForWindow(h) as i32 + 48) / 96 }
}
impl Panel {
    fn needs_repaint(&mut self, now: u64, light: bool) -> bool {
        let (previous, was_light) = std::mem::replace(&mut self.last_check, (now, light));
        light != was_light
            || self.provider.windows[self.first..self.first + self.count]
                .iter()
                .filter_map(|window| window.reset)
                .any(|reset| until(reset, previous) != until(reset, now))
    }

    fn base(&self) -> i32 {
        76 + if self.provider.error.is_empty() {
            0
        } else {
            40
        }
    }
    fn footer(&self) -> i32 {
        self.base() + ROW * self.count as i32
    }
    fn fit(&mut self, space: i32) {
        self.count = self
            .provider
            .windows
            .len()
            .min(((space - self.base() - FOOTER) / ROW).max(1) as usize);
        self.first = self.first.min(self.provider.windows.len() - self.count);
    }
    fn button(&self, h: HWND, index: i32) -> RECT {
        let y = self.footer() + 6 + index * 28 + if index >= 2 { 10 } else { 0 };
        RECT {
            left: scale(h, 7),
            top: scale(h, y),
            right: scale(h, WIDTH - 7),
            bottom: scale(h, y + 28),
        }
    }
}

pub(super) unsafe fn close() {
    let h = HANDLE.get();
    if !h.is_null() {
        DestroyWindow(h);
    }
}

pub(super) unsafe fn show(id: &str, p: POINT) {
    let same = PANEL.with_borrow(|v| v.as_ref().is_some_and(|panel| panel.provider.id == id));
    close();
    if same {
        return;
    }
    let Some(data) = provider(id) else { return };
    if let Some(h) = create(data, p) {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        SetForegroundWindow(h);
        SetFocus(h);
    }
}

unsafe fn create(data: Provider, p: POINT) -> Option<HWND> {
    let instance = GetModuleHandleW(null());
    RegisterClassW(&WNDCLASSW {
        hInstance: instance,
        lpszClassName: CLASS,
        lpfnWndProc: Some(proc),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    });
    let title = wide(&format!("{} 사용량", data.name));
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        CLASS,
        title.as_ptr(),
        WS_POPUP,
        p.x,
        p.y,
        1,
        1,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if h.is_null() {
        return None;
    }
    HANDLE.set(h);
    PANEL.replace(Some(Panel {
        provider: data,
        anchor: p,
        first: 0,
        count: 0,
        last_check: (super::now(), crate::shell::light()),
    }));
    for (i, label) in ACTIONS.iter().enumerate() {
        let child = CreateWindowExW(
            0,
            w!("BUTTON"),
            wide(label).as_ptr(),
            WS_CHILD | WS_TABSTOP | WS_VISIBLE,
            0,
            0,
            0,
            0,
            h,
            (i + 1) as HMENU,
            instance,
            null(),
        );
        if child.is_null() || SetWindowSubclass(child, Some(button_proc), i + 1, 0) == 0 {
            close();
            return None;
        }
    }
    position(h);
    Some(h)
}

unsafe fn position(h: HWND) {
    let Some((x, y, w, height, buttons, busy)) = PANEL.with_borrow_mut(|panel| {
        let panel = panel.as_mut()?;
        let p = panel.anchor;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
            return None;
        }
        let area = info.rcWork;
        let dpi = GetDpiForWindow(h).max(1) as i32;
        panel.fit((area.bottom - area.top) * 96 / dpi);
        let w = scale(h, WIDTH);
        let height = scale(h, panel.footer() + FOOTER);
        let x = (p.x - w / 2).clamp(area.left, (area.right - w).max(area.left));
        let y = (p.y + scale(h, 6)).clamp(area.top, (area.bottom - height).max(area.top));
        let buttons: [RECT; 4] = std::array::from_fn(|i| panel.button(h, i as i32));
        Some((x, y, w, height, buttons, panel.provider.refreshing))
    }) else {
        return;
    };
    SetWindowPos(
        h,
        null_mut(),
        x,
        y,
        w,
        height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    for (i, r) in buttons.into_iter().enumerate() {
        let child = GetDlgItem(h, i as i32 + 1);
        SetWindowPos(
            child,
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        EnableWindow(child, (i != 0 || !busy) as i32);
    }
    InvalidateRect(h, null(), 0);
}

pub(super) unsafe fn update() {
    let h = HANDLE.get();
    if h.is_null() {
        return;
    }
    let Some(next) = PANEL.with_borrow(|p| provider(&p.as_ref()?.provider.id)) else {
        close();
        return;
    };
    let changed = PANEL.with_borrow_mut(|p| {
        let Some(panel) = p else { return false };
        if panel.provider == next {
            return false;
        }
        panel.provider = next;
        true
    });
    if changed {
        position(h);
    } else if PANEL.with_borrow_mut(|p| {
        p.as_mut()
            .is_some_and(|panel| panel.needs_repaint(super::now(), crate::shell::light()))
    }) {
        InvalidateRect(h, null(), 0);
    }
}

unsafe fn activate(index: i32) {
    let Some((id, url, busy)) = PANEL.with_borrow(|p| {
        let data = &p.as_ref()?.provider;
        Some((data.id.clone(), data.dashboard, data.refreshing))
    }) else {
        return;
    };
    match index {
        0 if !busy => {
            super::refresh(&id);
            update();
        }
        1 => {
            close();
            if ShellExecuteW(
                null_mut(),
                w!("open"),
                wide(url).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            ) as isize
                <= 32
            {
                MessageBoxW(
                    null_mut(),
                    w!("사용량 대시보드를 열 수 없습니다."),
                    w!("AI 사용량"),
                    MB_ICONWARNING,
                );
            }
        }
        2 => {
            close();
            crate::settings::open_ai();
        }
        3 => {
            close();
            crate::config::set("ShowUsage", serde_json::json!(false));
        }
        _ => {}
    }
}

// Native buttons expose names and actions to screen readers; the parent paints them.
unsafe extern "system" fn button_proc(
    child: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    let parent = GetParent(child);
    match m {
        WM_NCHITTEST => return HTTRANSPARENT as isize,
        WM_PAINT => {
            ValidateRect(child, null());
            return 0;
        }
        WM_ERASEBKGND | WM_PRINTCLIENT | WM_CHAR => return 1,
        WM_KEYDOWN | WM_MOUSEWHEEL => return SendMessageW(parent, m, w, l),
        BM_CLICK | WM_LBUTTONUP => {
            if IsWindowEnabled(child) != 0 {
                activate(id as i32 - 1);
            }
            return 0;
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            InvalidateRect(parent, null(), 0);
            return 0;
        }
        _ => {}
    }
    DefSubclassProc(child, m, w, l)
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_ACTIVATE if wp as u16 == WA_INACTIVE as u16 => {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => position(h),
        WM_KEYDOWN => match wp as u16 {
            VK_ESCAPE => close(),
            VK_TAB | VK_DOWN | VK_UP => {
                let reverse =
                    wp as u16 == VK_UP || wp as u16 == VK_TAB && GetKeyState(VK_SHIFT as i32) < 0;
                let mut index = if GetParent(GetFocus()) == h {
                    GetDlgCtrlID(GetFocus()) - 1
                } else if reverse {
                    0
                } else {
                    3
                };
                for _ in ACTIONS {
                    index = (index + if reverse { -1 } else { 1 }).rem_euclid(4);
                    let child = GetDlgItem(h, index + 1);
                    if IsWindowEnabled(child) != 0 {
                        HOVER.set(-1);
                        SetFocus(child);
                        break;
                    }
                }
            }
            VK_SPACE | VK_RETURN if GetParent(GetFocus()) == h => {
                activate(GetDlgCtrlID(GetFocus()) - 1)
            }
            VK_PRIOR | VK_NEXT => scroll(h, if wp as u16 == VK_PRIOR { -1 } else { 1 }),
            _ => {}
        },
        WM_MOUSEWHEEL => scroll(h, -((wp >> 16) as i16 as i32).signum()),
        WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONUP => {
            let hit = if m == WM_MOUSELEAVE {
                -1
            } else {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    hwndTrack: h,
                    dwFlags: TME_LEAVE,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
                let (x, y) = (lp as i16 as i32, (lp >> 16) as i16 as i32);
                PANEL
                    .with_borrow(|value| {
                        let panel = value.as_ref()?;
                        (0..4).find(|&i| {
                            let r = panel.button(h, i);
                            (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
                        })
                    })
                    .unwrap_or(-1)
            };
            if HOVER.replace(hit) != hit {
                InvalidateRect(h, null(), 0);
            }
            if m == WM_LBUTTONUP {
                activate(hit);
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let light = crate::shell::light();
            PANEL.with_borrow(|p| {
                if let Some(panel) = p {
                    crate::bar::paint_buffered(h, dc, |dc| paint(panel, h, dc, light));
                }
            });
            crate::popup::frame(h, light);
            EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return 1,
        WM_DESTROY => {
            HANDLE.set(null_mut());
            HOVER.set(-1);
            PANEL.take();
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}

unsafe fn scroll(h: HWND, delta: i32) {
    PANEL.with_borrow_mut(|p| {
        if let Some(panel) = p {
            panel.first = panel
                .first
                .saturating_add_signed(delta as isize)
                .min(panel.provider.windows.len().saturating_sub(panel.count));
        }
    });
    InvalidateRect(h, null(), 0);
}

unsafe fn paint(panel: &Panel, h: HWND, dc: HDC, light: bool) {
    let dpi = GetDpiForWindow(h) as f32 / 96.;
    let d = |v| scale(h, v);
    let rect = |l, t, r, b| RECT {
        left: d(l),
        top: d(t),
        right: d(r),
        bottom: d(b),
    };
    let (bg, fg, dim, line, hover) = if light {
        (0xf6f6f6, 0x1c1c1c, 0x737373, 0xd8d8d8, 0xe5e5e5)
    } else {
        (0x2b2b2b, 0xf0f0f0, 0xb1b1b1, 0x555555, 0x444444)
    };
    let p = &panel.provider;
    let color = match p.id.as_str() {
        "claude" => 0x5777d9,
        "codex" => 0x7fa310,
        "gemini" | "agy" => 0xd0570b,
        "opencode" | "grok" if !light => fg,
        "opencode" => 0x101013,
        "grok" => 0,
        _ => 0x7eba60,
    };
    let bottom = panel.footer();
    let brush = CreateSolidBrush(bg);
    FillRect(dc, &rect(0, 0, WIDTH, bottom + FOOTER), brush);
    DeleteObject(brush);
    let normal = Font::new(13. * dpi, false);
    let bold = Font::new(14. * dpi, true);
    let small = Font::new(12. * dpi, false);
    let text = |font: &Font, s: &str, r: RECT, c: u32, right: bool| {
        if !s.is_empty() && r.right > r.left {
            font.draw(
                dc,
                &s.encode_utf16().collect::<Vec<_>>(),
                r,
                c,
                if right {
                    gp::StringAlignmentFar
                } else {
                    gp::StringAlignmentNear
                },
            );
        }
    };
    let end = WIDTH - 16;
    text(&bold, &p.name, rect(16, 10, 155, 32), fg, false);
    text(&normal, &p.plan, rect(155, 10, end, 32), dim, true);
    let updated = if p.refreshing {
        "업데이트 중…".into()
    } else if p.updated == "–" || p.updated.is_empty() {
        "아직 업데이트되지 않음".into()
    } else {
        format!("{} 업데이트", p.updated)
    };
    text(&normal, &updated, rect(16, 33, 220, 53), dim, false);
    if panel.count < p.windows.len() {
        text(
            &small,
            &format!(
                "{}–{} / {}",
                panel.first + 1,
                panel.first + panel.count,
                p.windows.len()
            ),
            rect(220, 33, end, 53),
            dim,
            true,
        );
    }
    for y in [62, bottom, bottom + 67] {
        rounded(dc, rect(16, y, end, y + 1), 0, line);
    }
    let now = super::now();
    for (index, window) in p
        .windows
        .iter()
        .skip(panel.first)
        .take(panel.count)
        .enumerate()
    {
        let y = 71 + ROW * index as i32;
        let left = (100. - window.used).clamp(0., 100.);
        let mut title = rect(16, y, end, y + 21);
        if let Some(reset) = window.reset {
            let label = until(reset, now);
            text(&small, &label, title, dim, true);
            title.right -= small.width(dc, &label.encode_utf16().collect::<Vec<_>>()) + d(5);
        }
        let percent = format!("{left:.0}% 남음");
        let split = title.right - bold.width(dc, &percent.encode_utf16().collect::<Vec<_>>());
        text(
            &bold,
            &window.label,
            RECT {
                right: split - d(5),
                ..title
            },
            fg,
            false,
        );
        text(
            &bold,
            &percent,
            RECT {
                left: split - d(2),
                ..title
            },
            fg,
            true,
        );
        let bar = rect(16, y + 26, end, y + 32);
        rounded(dc, bar, d(3), line);
        let width = ((bar.right - bar.left) as f64 * left / 100.).round() as i32;
        if width > 0 {
            rounded(
                dc,
                RECT {
                    right: bar.left + width,
                    ..bar
                },
                d(3).min(width / 2),
                color,
            );
        }
    }
    if !p.error.is_empty() {
        let mut r = rect(16, bottom - 40, end, bottom - 1);
        let font = CreateFontW(
            -d(12),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            0,
            0,
            w!("Segoe UI"),
        );
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, if light { 0x3524c7 } else { 0x807aff });
        DrawTextW(
            dc,
            wide(&p.error).as_ptr(),
            -1,
            &mut r,
            DT_NOPREFIX | DT_WORDBREAK | DT_END_ELLIPSIS,
        );
        SelectObject(dc, old);
        DeleteObject(font);
    }
    for (index, label) in ACTIONS.iter().enumerate() {
        let i = index as i32;
        let mut r = panel.button(h, i);
        let disabled = i == 0 && p.refreshing;
        if !disabled {
            if HOVER.get() == i {
                rounded(dc, r, d(5), hover);
            } else if GetFocus() == GetDlgItem(h, i + 1) {
                rounded(dc, r, d(5), 0xff7a00);
                InflateRect(&mut r, -d(2), -d(2));
                rounded(dc, r, d(4), bg);
            }
        }
        r.left = d(16);
        text(&normal, label, r, if disabled { dim } else { fg }, false);
    }
}

#[test]
fn reset_descriptions() {
    assert_eq!(until(99, 100), "곧 초기화");
    assert_eq!(until(120, 100), "1분 후 초기화");
    assert_eq!(until(100 + 218 * 60 + 30, 100), "3시간 38분 후 초기화");
    assert_eq!(until(100 + 60 * 3600, 100), "2일 12시간 후 초기화");
}

#[test]
fn popup_rows_and_actions() {
    let _gdiplus = crate::icons::GdiPlus::start().unwrap();
    let data = Provider {
        id: "codex".into(),
        name: "ChatGPT".into(),
        plan: "Plus".into(),
        refreshing: true,
        windows: vec![
            super::Window {
                minutes: Some(300),
                label: "세션".into(),
                used: 25.,
                reset: Some(250)
            };
            2
        ],
        ..Default::default()
    };
    unsafe {
        let h = create(data, POINT { x: 1, y: 1 }).unwrap();
        assert_eq!(IsWindowEnabled(GetDlgItem(h, 1)), 0);
        assert_ne!(IsWindowEnabled(GetDlgItem(h, 3)), 0);
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, scale(h, WIDTH), scale(h, 300));
        let old = SelectObject(dc, bmp);
        PANEL.with_borrow_mut(|p| {
            let panel = p.as_mut().unwrap();
            panel.last_check = (100, true);
            assert!(!panel.needs_repaint(101, true));
            assert!(panel.needs_repaint(131, true));
            assert!(!panel.needs_repaint(132, true));
            assert!(panel.needs_repaint(133, false));
            assert!(panel.needs_repaint(250, false));
            paint(panel, h, dc, true);
            let sample = |x| GetPixel(dc, scale(h, x), scale(h, 100));
            assert_eq!(sample(200), 0x7fa310);
            assert_eq!(sample(280), 0xd8d8d8);
            for id in ["gemini", "agy"] {
                panel.provider.id = id.into();
                for light in [true, false] {
                    paint(panel, h, dc, light);
                    assert_eq!(sample(200), 0xd0570b, "{id} light={light}");
                }
            }
        });
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        SendMessageW(h, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        assert!(HANDLE.get().is_null());
    }
}
