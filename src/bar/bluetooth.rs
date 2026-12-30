mod backend;
use super::*;
use backend::{Kind, State};
use std::sync::mpsc::{self, Receiver};
use windows_sys::Win32::Graphics::GdiPlus as gp;

const CLASS: *const u16 = w!("MindowsRsBluetooth");
const WIDTH: i32 = 292;
const ROW: i32 = 38;
const TOP: i32 = 72;
thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct Panel {
    window: HWND,
    state: Option<State>,
    pending: Option<Receiver<Result<State, String>>>,
    message: String,
    confirm: bool,
    hover: i32,
    first: i32,
    limit: i32,
}

impl Panel {
    fn count(&self) -> i32 {
        self.state
            .as_ref()
            .filter(|s| s.enabled)
            .map_or(0, |s| s.devices.len() as i32)
    }
    fn footer(&self) -> i32 {
        TOP + self.count().min(self.limit) * ROW + 5
    }
    fn hit(&self, x: i32, y: i32) -> i32 {
        if !(7..WIDTH - 7).contains(&x) {
            return -1;
        }
        if (6..45).contains(&y) && self.state.is_some() {
            return 0;
        }
        if (TOP..self.footer() - 5).contains(&y) {
            return self.first + 1 + (y - TOP) / ROW;
        }
        if (self.footer() + 4..self.footer() + 36).contains(&y) {
            return self.count() + 1;
        }
        -1
    }
    fn request(&mut self, action: impl FnOnce() -> Result<(), String> + Send + 'static) {
        unsafe {
            SetTimer(self.window, 1, 80, None);
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(action().and_then(|_| backend::load()));
        });
    }
    fn activate(&mut self) -> bool {
        let i = self.hover;
        if i == self.count() + 1 {
            return true;
        }
        if i < 0 || (self.pending.is_some() && !self.message.is_empty()) {
            return false;
        }
        let Some(state) = &self.state else {
            return false;
        };
        if i == 0 {
            let on = !state.enabled;
            if !on && !self.confirm {
                self.pending = None;
                self.confirm = true;
                if !self.window.is_null() {
                    unsafe {
                        SetTimer(self.window, 1, 5000, None);
                    }
                }
                self.message = "입력 기기도 끊깁니다. 다시 눌러 끄세요.".into();
                return false;
            }
            self.message = "Bluetooth 전환 중…".into();
            self.request(move || backend::power(on));
        } else {
            let device = &state.devices[(i - 1) as usize];
            if device.kind != Kind::Audio {
                return true;
            }
            let id = device.id.clone();
            let on = !device.connected;
            self.message = if on {
                "연결 중…"
            } else {
                "연결 해제 중…"
            }
            .into();
            self.request(move || backend::connect(&id, on));
        }
        self.confirm = false;
        false
    }
}

pub(super) unsafe fn click(bar: HWND, msg: u32, point: POINT) {
    if msg != WM_LBUTTONUP {
        return;
    }
    if let Some(h) = PANEL.with_borrow(|p| p.as_ref().map(|p| p.window)) {
        DestroyWindow(h);
        return;
    }
    let r = bounds(bar);
    let width = scale(bar, WIDTH);
    let x = (point.x - width / 2).clamp(r.left, (r.right - width).max(r.left));
    let instance = GetModuleHandleW(null());
    RegisterClassW(&WNDCLASSW {
        hInstance: instance,
        lpszClassName: CLASS,
        lpfnWndProc: Some(proc),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    });
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    GetMonitorInfoW(
        MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST),
        &mut monitor,
    );
    let mut panel = Panel {
        limit: ((monitor.rcWork.bottom - r.bottom - scale(bar, 132)) / scale(bar, ROW).max(1))
            .clamp(1, 10),
        hover: -1,
        message: "기기 확인 중…".into(),
        ..Default::default()
    };
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        CLASS,
        w!("Bluetooth"),
        WS_POPUP,
        x,
        r.bottom + scale(bar, 4),
        width,
        scale(bar, panel.footer() + 42),
        bar,
        null_mut(),
        instance,
        null(),
    );
    if h.is_null() {
        menu::launch("ms-settings:bluetooth", "", false);
        return;
    }
    panel.window = h;
    panel.request(|| Ok(()));
    PANEL.replace(Some(panel));
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
    SetFocus(h);
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    match m {
        WM_ACTIVATE if wp as u16 == WA_INACTIVE as u16 => {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
        WM_DESTROY => {
            KillTimer(h, 1);
            PANEL.take();
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            DestroyWindow(h);
        }
        WM_TIMER => {
            let height = PANEL.with_borrow_mut(|panel| {
                let p = panel.as_mut()?;
                let Some(rx) = &p.pending else {
                    p.confirm = false;
                    p.request(|| Ok(()));
                    return None;
                };
                let result = match rx.try_recv() {
                    Ok(r) => r,
                    Err(mpsc::TryRecvError::Empty) => return None,
                    Err(_) => Err("Bluetooth를 확인할 수 없습니다.".into()),
                };
                p.pending = None;
                SetTimer(h, 1, 3000, None);
                match result {
                    Ok(state) => {
                        if p.message.is_empty() && p.state.as_ref() == Some(&state) {
                            return None;
                        }
                        if p.state.as_ref().is_none_or(|s| {
                            s.enabled != state.enabled
                                || !s
                                    .devices
                                    .iter()
                                    .map(|d| &d.id)
                                    .eq(state.devices.iter().map(|d| &d.id))
                        }) {
                            p.hover = -1;
                        }
                        p.state = Some(state);
                        p.first = p.first.min((p.count() - p.limit).max(0));
                        p.message.clear();
                    }
                    Err(e) => {
                        p.message = e;
                    }
                }
                Some(p.footer() + 42)
            });
            if let Some(height) = height {
                // Discard the loading panel's clip before painting the expanded device list.
                SetWindowRgn(h, null_mut(), 0);
                SetWindowPos(
                    h,
                    null_mut(),
                    0,
                    0,
                    scale(h, WIDTH),
                    scale(h, height),
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                crate::popup::frame(h, shell::light());
                InvalidateRect(h, null(), 0);
            }
        }
        WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONUP | WM_KEYDOWN | WM_MOUSEWHEEL => {
            let dpi = GetDpiForWindow(h).max(1) as i32;
            let Some(settings) = PANEL.with_borrow_mut(|panel| {
                let p = panel.as_mut()?;
                match m {
                    WM_KEYDOWN => match wp as u16 {
                        VK_RETURN | VK_SPACE if lp & (1 << 30) == 0 => return Some(p.activate()),
                        VK_UP | VK_DOWN | VK_TAB => {
                            let back = wp as u16 == VK_UP
                                || (wp as u16 == VK_TAB && GetKeyState(VK_SHIFT as i32) < 0);
                            let start = if p.state.is_some() { 0 } else { 1 };
                            p.hover = if p.hover < 0 {
                                start
                            } else {
                                start
                                    + (p.hover - start + if back { -1 } else { 1 })
                                        .rem_euclid(p.count() + 2 - start)
                            };
                            if (1..=p.count()).contains(&p.hover) {
                                p.first = p.first.clamp((p.hover - p.limit).max(0), p.hover - 1);
                            }
                        }
                        _ => {}
                    },
                    WM_MOUSEWHEEL => {
                        p.first = (p.first - ((wp >> 16) as i16).signum() as i32)
                            .clamp(0, (p.count() - p.limit).max(0));
                        p.hover = -1;
                    }
                    WM_MOUSELEAVE if p.hover == -1 => return None,
                    WM_MOUSELEAVE => p.hover = -1,
                    _ => {
                        TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                            dwFlags: TME_LEAVE,
                            hwndTrack: h,
                            dwHoverTime: 0,
                        });
                        let hit = p.hit(
                            lp as i16 as i32 * 96 / dpi,
                            (lp >> 16) as i16 as i32 * 96 / dpi,
                        );
                        if m == WM_MOUSEMOVE && p.hover == hit {
                            return None;
                        }
                        p.hover = hit;
                        if m == WM_LBUTTONUP {
                            return Some(p.activate());
                        }
                    }
                }
                Some(false)
            }) else {
                return 0;
            };
            if settings {
                DestroyWindow(h);
                menu::launch("ms-settings:bluetooth", "", false);
            } else {
                InvalidateRect(h, null(), 0);
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let light = shell::light();
            PANEL.with_borrow(|panel| {
                if let Some(p) = panel {
                    let dpi = GetDpiForWindow(h) as i32;
                    let mut r = RECT::default();
                    GetClientRect(h, &mut r);
                    if let Some(buffer) = draw::Surface::new(r.right, r.bottom) {
                        paint(buffer.dc, dpi, p, light);
                        if BitBlt(dc, 0, 0, r.right, r.bottom, buffer.dc, 0, 0, SRCCOPY) != 0 {
                            return;
                        }
                    }
                    paint(dc, dpi, p, light);
                }
            });
            crate::popup::frame(h, light);
            EndPaint(h, &ps);
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}

unsafe fn paint(dc: HDC, dpi: i32, p: &Panel, light: bool) {
    let d = |v: i32| (v * dpi + 48) / 96;
    let rect = |l, t, r, b| RECT {
        left: d(l),
        top: d(t),
        right: d(r),
        bottom: d(b),
    };
    let (bg, fg, dim, track, hover, line, blue) = if light {
        (
            0xf6f6f6, 0x1c1c1c, 0x666666, 0xd8d8d8, 0xe6e6e6, 0xd5d5d5, 0xff7a00,
        )
    } else {
        (
            0x2b2b2b, 0xf0f0f0, 0xaaaaaa, 0x555555, 0x474747, 0x484848, 0xff840a,
        )
    };
    let footer = p.footer();
    let brush = GetStockObject(DC_BRUSH);
    SetDCBrushColor(dc, bg);
    FillRect(dc, &rect(0, 0, WIDTH, footer + 42), brush);
    SetBkMode(dc, TRANSPARENT as i32);
    let font = |size: f32, bold| crate::popup::Font::new(size * dpi as f32 / 96., bold);
    let title = font(14., true);
    let body = font(13., false);
    let small = font(12., false);
    let label = |f: &crate::popup::Font, s: &str, r, color| {
        f.draw(
            dc,
            &s.encode_utf16().collect::<Vec<_>>(),
            r,
            color,
            gp::StringAlignmentNear,
        )
    };
    let highlight = |i, y, height| {
        if p.hover == i {
            rounded(dc, rect(7, y, WIDTH - 7, y + height), d(10), hover);
        }
    };
    highlight(0, 6, 38);
    label(&title, "Bluetooth", rect(16, 6, 235, 44), fg);
    let on = p.state.as_ref().is_some_and(|s| s.enabled);
    if p.state.is_some() {
        logo::pill(dc, rect(239, 14, 276, 36), if on { blue } else { track });
        let x = if on { 256 } else { 241 };
        logo::pill(dc, rect(x, 16, x + 18, 34), 0xffffff);
    }
    for y in [47, footer] {
        SetDCBrushColor(dc, line);
        let mut r = rect(16, y, WIDTH - 16, y);
        r.bottom += 1;
        FillRect(dc, &r, brush);
    }
    let subtitle = if !p.message.is_empty() {
        &p.message
    } else if !on {
        "Bluetooth 꺼짐"
    } else if p.count() == 0 {
        "페어링된 기기 없음"
    } else {
        "나의 기기"
    };
    label(&small, subtitle, rect(16, 49, WIDTH - 12, TOP), dim);
    if p.count() > 0 {
        let icons = CreateFontW(
            -d(15),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            ANTIALIASED_QUALITY as _,
            0,
            w!("Segoe Fluent Icons"),
        );
        let old = SelectObject(dc, icons);
        for (n, dev) in p
            .state
            .as_ref()
            .unwrap()
            .devices
            .iter()
            .enumerate()
            .skip(p.first as usize)
            .take(p.limit as usize)
        {
            let y = TOP + (n as i32 - p.first) * ROW;
            highlight(n as i32 + 1, y, ROW);
            logo::pill(
                dc,
                rect(14, y + 5, 42, y + 33),
                if dev.connected { blue } else { track },
            );
            let glyph = match dev.kind {
                Kind::Audio => 0xe7f6,
                Kind::Keyboard => 0xe765,
                Kind::Mouse => 0xe962,
                Kind::Other => 0xe702,
            };
            SetTextColor(dc, if dev.connected { 0xffffff } else { fg });
            DrawTextW(
                dc,
                &glyph,
                1,
                &mut rect(14, y + 5, 42, y + 33),
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
            let status = match (dev.connected, dev.battery) {
                (true, Some(v)) => format!("{v}%"),
                (true, None) => "연결됨".into(),
                (false, _) => String::new(),
            };
            label(
                &body,
                &dev.name,
                rect(51, y, if status.is_empty() { 276 } else { 226 }, y + ROW),
                fg,
            );
            if !status.is_empty() {
                small.draw(
                    dc,
                    &status.encode_utf16().collect::<Vec<_>>(),
                    rect(226, y, 276, y + ROW),
                    dim,
                    gp::StringAlignmentFar,
                );
            }
        }
        SelectObject(dc, old);
        DeleteObject(icons);
        if p.count() > p.limit {
            let span = ROW * p.limit;
            let top = TOP + span * p.first / p.count();
            rounded(
                dc,
                rect(285, top, 288, top + span * p.limit / p.count()),
                d(2),
                dim,
            );
        }
    }
    highlight(p.count() + 1, footer + 4, 32);
    label(
        &body,
        "Bluetooth 설정…",
        rect(16, footer + 4, 276, footer + 36),
        fg,
    );
}

#[test]
fn scrolled_rows_and_power_confirmation() {
    let devices = (0..4)
        .map(|i| backend::Device {
            id: i.to_string(),
            name: format!("Mouse {i}"),
            connected: true,
            battery: Some(80),
            kind: Kind::Mouse,
        })
        .collect();
    let mut p = Panel {
        state: Some(State {
            enabled: true,
            devices,
        }),
        limit: 2,
        first: 2,
        ..Default::default()
    };
    assert_eq!(p.hit(20, TOP), 3);
    assert_eq!(p.hit(20, TOP + 2 * ROW - 1), 4);
    assert_eq!(p.hit(20, TOP + 2 * ROW), -1);
    p.hover = p.hit(20, p.footer() + 8);
    assert!(p.activate());
    p.hover = p.hit(252, 23);
    assert!(!p.activate());
    assert!(p.confirm && p.pending.is_none());
    p.state.as_mut().unwrap().enabled = false;
    assert_eq!(p.hit(20, TOP), -1);
    assert_eq!(p.hit(20, p.footer() + 8), 1);
}
