use super::*;
use draw::rounded;
use menu::{PowerGetEffectiveOverlayScheme, PowerSetActiveOverlayScheme, MODES};
use windows_sys::Win32::Graphics::GdiPlus as gp;
const CLASS: *const u16 = w!("MindowsRsBattery");
thread_local! {
    static INFO:RefCell<Option<Info>>=const{RefCell::new(None)};
    static HOVER:Cell<i32>=const{Cell::new(-1)};
}
struct Info {
    ac: bool,
    charging: bool,
    percent: i32,
    time: Option<String>,
    mode: Option<usize>,
}
fn duration(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}분"),
        (h, 0) => format!("{h}시간"),
        (h, m) => format!("{h}시간 {m}분"),
    }
}
fn minutes(full: i32, left: i32, rate: i32) -> Option<u32> {
    if rate <= 0 || full < left || left < 0 {
        return None;
    }
    u32::try_from(((full - left) as u64 * 60).div_ceil(rate as u64)).ok()
}
fn to_full() -> Option<u32> {
    let report = windows::Devices::Power::Battery::AggregateBattery()
        .ok()?
        .GetReport()
        .ok()?;
    minutes(
        report
            .FullChargeCapacityInMilliwattHours()
            .ok()?
            .Value()
            .ok()?,
        report
            .RemainingCapacityInMilliwattHours()
            .ok()?
            .Value()
            .ok()?,
        report.ChargeRateInMilliwatts().ok()?.Value().ok()?,
    )
}
impl Info {
    unsafe fn read() -> Option<Self> {
        let mut power = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut power) == 0
            || power.BatteryLifePercent > 100
            || matches!(power.BatteryFlag, 128 | 255)
        {
            return None;
        }
        let ac = power.ACLineStatus == 1;
        let charging = power.BatteryFlag & 8 != 0;
        let percent = power.BatteryLifePercent as i32;
        let time = if charging {
            to_full().map(duration)
        } else if ac {
            (percent == 100).then(|| "완료".to_owned())
        } else {
            (power.BatteryLifeTime != u32::MAX).then(|| duration(power.BatteryLifeTime / 60))
        };
        let mut guid = windows_sys::core::GUID::from_u128(0);
        let mode = if PowerGetEffectiveOverlayScheme(&mut guid) == 0 {
            MODES.iter().position(|m| {
                m.data1 == guid.data1
                    && m.data2 == guid.data2
                    && m.data3 == guid.data3
                    && m.data4 == guid.data4
            })
        } else {
            None
        };
        Some(Self {
            ac,
            charging,
            percent,
            time,
            mode,
        })
    }
    fn offset(&self) -> i32 {
        if self.time.is_some() {
            22
        } else {
            0
        }
    }
    fn height(&self) -> i32 {
        259 + self.offset()
    }
    fn button(&self, i: i32, dpi: i32) -> RECT {
        let d = |v: i32| (v * dpi + 48) / 96;
        let o = self.offset();
        let (left, top, right, bottom) = if i == 3 {
            (8, 225, 280, 251)
        } else {
            (16 + i * 256 / 3, 169, 16 + (i + 1) * 256 / 3, 197)
        };
        RECT {
            left: d(left),
            top: d(top + o),
            right: d(right),
            bottom: d(bottom + o),
        }
    }
    fn hit(&self, x: i32, y: i32, dpi: i32) -> i32 {
        (0..4)
            .find(|&i| {
                let r = self.button(i, dpi);
                (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
            })
            .unwrap_or(-1)
    }
}
pub(super) unsafe fn open(bar: HWND, point: POINT) -> bool {
    let Some(info) = Info::read() else {
        return false;
    };
    let width = scale(bar, 288);
    let height = scale(bar, info.height());
    let r = bounds(bar);
    let x = (point.x - width / 2).clamp(r.left, (r.right - width).max(r.left));
    let instance = GetModuleHandleW(null());
    RegisterClassW(&WNDCLASSW {
        hInstance: instance,
        lpszClassName: CLASS,
        lpfnWndProc: Some(proc),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    });
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        CLASS,
        w!("배터리"),
        WS_POPUP,
        x,
        point.y,
        width,
        height,
        bar,
        null_mut(),
        instance,
        null(),
    );
    if h.is_null() {
        return false;
    }
    INFO.replace(Some(info));
    HOVER.set(-1);
    SetTimer(h, 1, 1000, None);
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
    SetFocus(h);
    true
}
unsafe fn refresh(h: HWND) {
    let Some(info) = Info::read() else {
        DestroyWindow(h);
        return;
    };
    let height = scale(h, info.height());
    let old = INFO.replace(Some(info));
    if old.is_none_or(|old| scale(h, old.height()) != height) {
        HOVER.set(-1);
        SetWindowPos(
            h,
            null_mut(),
            0,
            0,
            scale(h, 288),
            height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    InvalidateRect(h, null(), 0);
}
unsafe fn activate(h: HWND, hit: i32) {
    match hit {
        0..=2 => {
            PowerSetActiveOverlayScheme(MODES[hit as usize]);
            refresh(h)
        }
        3 => {
            DestroyWindow(h);
            menu::launch("ms-settings:batterysaver", "", false)
        }
        _ => {}
    }
}
unsafe extern "system" fn proc(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    match m {
        WM_ACTIVATE if wp as u16 == WA_INACTIVE as u16 => {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
        WM_TIMER => refresh(h),
        WM_KEYDOWN => match wp as u16 {
            VK_ESCAPE => {
                DestroyWindow(h);
            }
            VK_LEFT | VK_RIGHT | VK_TAB => {
                let delta = if wp as u16 == VK_LEFT || GetKeyState(VK_SHIFT as i32) < 0 {
                    -1
                } else {
                    1
                };
                let old = HOVER.get();
                HOVER.set(if old < 0 {
                    0
                } else {
                    (old + delta).rem_euclid(4)
                });
                InvalidateRect(h, null(), 0);
            }
            VK_SPACE | VK_RETURN => activate(h, HOVER.get()),
            _ => {}
        },
        WM_MOUSEMOVE | WM_LBUTTONUP | WM_MOUSELEAVE => {
            let dpi = GetDpiForWindow(h).max(1) as i32;
            let hit = if m == WM_MOUSELEAVE {
                -1
            } else {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
                INFO.with_borrow(|v| {
                    v.as_ref().map_or(-1, |d| {
                        d.hit(lp as i16 as i32, (lp >> 16) as i16 as i32, dpi)
                    })
                })
            };
            if HOVER.replace(hit) != hit {
                InvalidateRect(h, null(), 0);
            }
            if m == WM_LBUTTONUP {
                activate(h, hit)
            }
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut paint);
            INFO.with_borrow(|v| {
                if let Some(info) = v {
                    let light = shell::light();
                    paint_panel(dc, GetDpiForWindow(h), info, HOVER.get(), light);
                    crate::popup::frame(h, light);
                }
            });
            EndPaint(h, &paint);
        }
        WM_DESTROY => {
            KillTimer(h, 1);
            INFO.take();
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}
unsafe fn paint_panel(dc: HDC, dpi: u32, info: &Info, hover: i32, light: bool) {
    let d = |v: i32| (v * dpi as i32 + 48) / 96;
    let rect = |l, t, r, b| RECT {
        left: d(l),
        top: d(t),
        right: d(r),
        bottom: d(b),
    };
    let (bg, fg, dim, track, selected, border, accent) = if light {
        (
            0xf6f6f6, 0x1c1c1c, 0x737373, 0xd8d8d8, 0xbebebe, 0xd5d5d5, 0xff7a00,
        )
    } else {
        (
            0x2b2b2b, 0xf0f0f0, 0xa1a1a1, 0x555555, 0x777777, 0x40403d, 0xff840a,
        )
    };
    let brush = CreateSolidBrush(bg);
    FillRect(dc, &rect(0, 0, 288, info.height()), brush);
    DeleteObject(brush);
    SetBkMode(dc, TRANSPARENT as i32);
    let text = |s: &str, r: RECT, size: i32, weight: i32, color: u32, align: u32| {
        let font = crate::popup::Font::new(size as f32 * dpi as f32 / 96., weight >= 600);
        let text: Vec<_> = s.encode_utf16().collect();
        font.draw(
            dc,
            &text,
            r,
            color,
            match align {
                DT_RIGHT => gp::StringAlignmentFar,
                DT_CENTER => gp::StringAlignmentCenter,
                _ => gp::StringAlignmentNear,
            },
        );
        font.width(dc, &text)
    };
    let full = info.ac && info.percent >= 100;
    let state = if info.charging {
        "충전 중"
    } else if !info.ac {
        "배터리 사용 중"
    } else if full {
        "완충됨"
    } else {
        "전원 연결됨"
    };
    text(state, rect(14, 12, 274, 30), 13, 600, dim, 0);
    let n = text(
        &info.percent.to_string(),
        rect(14, 30, 274, 71),
        34,
        600,
        fg,
        0,
    );
    let x = 14 + (n * 96 + dpi as i32 / 2) / dpi as i32;
    text("%", rect(x, 43, x + 22, 69), 18, 400, fg, 0);
    if info.charging || full {
        logo::bolt(dc, d(x + 25), d(38), d(14), d(24), dpi as f32 / 96.);
    }
    rounded(dc, rect(14, 84, 274, 92), d(4), track);
    if info.percent > 0 {
        rounded(
            dc,
            rect(14, 84, 14 + 260 * info.percent / 100, 92),
            d(4),
            if info.ac {
                0x32cd32
            } else if info.percent <= 20 {
                0x0045ff
            } else {
                fg
            },
        );
    }
    let row = |y, label: &str, value: &str| {
        text(label, rect(14, y, 274, y + 18), 13, 400, dim, 0);
        text(value, rect(14, y, 274, y + 18), 13, 400, fg, DT_RIGHT);
    };
    let o = info.offset();
    if let Some(time) = &info.time {
        row(
            102,
            if info.ac || info.charging {
                "완충까지"
            } else {
                "남은 시간"
            },
            time,
        );
    }
    row(
        102 + o,
        "전원",
        if info.ac {
            "전원 어댑터"
        } else {
            "배터리"
        },
    );
    for y in [131 + o, 212 + o] {
        rounded(dc, rect(0, y, 288, y + 1), 0, border);
    }
    text(
        "전원 모드",
        rect(14, 144 + o, 274, 161 + o),
        12,
        600,
        dim,
        0,
    );
    rounded(dc, rect(14, 167 + o, 274, 199 + o), d(9), track);
    for (i, label) in ["최고 효율", "균형", "최고 성능"].iter().enumerate() {
        let checked = info.mode == Some(i);
        let bounds = info.button(i as i32, dpi as i32);
        if checked {
            rounded(dc, bounds, d(7), selected)
        }
        text(
            label,
            bounds,
            13,
            400,
            if checked || hover == i as i32 {
                fg
            } else {
                dim
            },
            DT_CENTER,
        );
    }
    if hover == 3 {
        rounded(dc, info.button(3, dpi as i32), d(8), accent)
    }
    text(
        "배터리 설정…",
        rect(14, 225 + o, 274, 251 + o),
        13,
        400,
        if hover == 3 { 0xffffff } else { fg },
        0,
    );
}
#[test]
fn estimates_and_panel() {
    let _g = crate::icons::GdiPlus::start().unwrap();
    assert_eq!(minutes(60000, 20000, 30000), Some(80));
    assert_eq!(minutes(60001, 20000, 30000), Some(81));
    assert_eq!(minutes(60000, 20000, 0), None);
    assert_eq!(duration(81), "1시간 21분");
    let mut info = Info {
        ac: true,
        charging: true,
        percent: 35,
        time: Some(duration(81)),
        mode: Some(1),
    };
    assert_eq!(info.hit(170, 205, 96), 1);
    assert_eq!(info.hit(170, 232, 96), -1);
    info.time = None;
    assert_eq!(info.hit(226, 400, 216), 0);
    assert_eq!(info.hit(227, 400, 216), 1);
    assert_eq!(info.hit(419, 400, 216), 2);
    assert_eq!(info.hit(419, 443, 216), -1);
    assert_eq!(info.hit(170, 168, 96), -1);
    assert_eq!(info.hit(170, 169, 96), 1);
    assert_eq!(info.hit(170, 196, 96), 1);
    assert_eq!(info.hit(170, 197, 96), -1);
    assert_eq!(info.hit(170, 212, 96), -1);
    assert_eq!(info.hit(170, 232, 96), 3);
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, 576, 562);
        let old = SelectObject(dc, bmp);
        for light in [false, true] {
            paint_panel(dc, 192, &info, 3, light);
            assert_eq!(GetPixel(dc, 50, 176), 0x32cd32);
            assert_ne!(GetPixel(dc, 400, 176), 0x32cd32);
        }
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
    }
}
