use super::*;
use crate::popup::Font;
use std::hash::{DefaultHasher, Hash, Hasher};
use windows_sys::Win32::{Graphics::GdiPlus as gp, Storage::Xps::PrintWindow};

pub(super) struct Cache {
    width: i32,
    height: i32,
    surface: Surface,
    fonts: [Font; 4],
    state: u64,
    hover: Item,
}

struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
}
impl Surface {
    unsafe fn new(width: i32, height: i32) -> Option<Self> {
        if !(1..=65536).contains(&width)
            || !(1..=16384).contains(&height)
            || width * height > 32_000_000
        {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biSize: size_of::<BITMAPINFOHEADER>() as _,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let old = SelectObject(dc, bmp);
        let s = Self {
            dc,
            bmp,
            old,
            bits: bits.cast(),
        };
        (!s.old.is_null() && !s.bits.is_null()).then_some(s)
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

// The WPF shadow has a 28 DIP blur radius and an 8 DIP downward offset.
fn shade(x: f32, y: f32, edge: f32, r: f32) -> u32 {
    let distance = |y: f32| x.max(0.).hypot((y.abs() - edge).max(0.)) - r;
    if distance(y) <= 0. {
        return 0;
    }
    let delta = distance(y - 4. * r / 7.) / r;
    ((71.4 / (1. + (2.55 * delta).exp())).round() as u32) << 24
}

pub(crate) unsafe fn shadow(h: HWND, rect: RECT, diameter: i32) {
    let width = rect.right - rect.left + diameter * 2;
    let height = rect.bottom - rect.top + diameter * 2;
    let Some(s) = Surface::new(width, height) else {
        return;
    };
    let radius = diameter as f32 / 2.;
    let pixels = std::slice::from_raw_parts_mut(s.bits, (width * height) as usize);
    for (y, row) in pixels.chunks_exact_mut(width as usize).enumerate() {
        let y = y as f32 + 0.5 - height as f32 / 2.;
        let edge = height as f32 / 2. - 3. * radius;
        for (x, pixel) in row.iter_mut().enumerate() {
            let x = (x as f32 + 0.5 - width as f32 / 2.).abs() - width as f32 / 2. + 3. * radius;
            *pixel = if x < 0. && y.abs() < edge {
                0
            } else {
                shade(x, y, edge, radius)
            };
        }
    }
    // An owned transparent window is destroyed with its menu and cannot capture input.
    let key = w!("Mindows.Shadow");
    let mut layer = GetPropW(h, key);
    if layer.is_null() || GetWindow(layer, GW_OWNER) != h {
        layer = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            h,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if layer.is_null() {
            return;
        }
        SetPropW(h, key, layer);
    }
    let blend = BLENDFUNCTION {
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as _,
        ..Default::default()
    };
    if UpdateLayeredWindow(
        layer,
        null_mut(),
        &POINT {
            x: rect.left - diameter,
            y: rect.top - diameter,
        },
        &SIZE {
            cx: width,
            cy: height,
        },
        s.dc,
        &POINT::default(),
        0,
        &blend,
        ULW_ALPHA,
    ) != 0
    {
        ShowWindow(layer, SW_SHOWNOACTIVATE);
    } else {
        DestroyWindow(layer);
    }
}

#[test]
fn shadow_is_transparent_inside_and_darker_below() {
    assert_eq!(shade(0., 0., 100., 14.), 0);
    assert!(shade(0., 115., 100., 14.) > shade(0., -115., 100., 14.));
    assert!(shade(0., 115., 100., 14.) > shade(0., 135., 100., 14.));
}
pub(super) unsafe fn flyout(bar: HWND) {
    let h = GetForegroundWindow();
    let mut class = [0; 64];
    let n = GetClassNameW(h, class.as_mut_ptr(), 64);
    let search = match String::from_utf16_lossy(&class[..n as usize]).as_str() {
        "ControlCenterWindow" => false,
        "Windows.UI.Core.CoreWindow"
            if crate::icons::owner_path(h).and_then(|p| {
                p.file_name()
                    .map(|f| f.eq_ignore_ascii_case("SearchHost.exe"))
            }) == Some(true) =>
        {
            true
        }
        _ => return,
    };
    let rect = bounds(h);
    let w = (rect.right - rect.left) / 2 + 1;
    let height = rect.bottom - rect.top;
    let Some(s) = Surface::new(w, height) else {
        return;
    };
    if PrintWindow(h, s.dc, 2) == 0 {
        return;
    }
    GdiFlush();
    let Some(edge) = (0..height)
        .map(|y| if search { height - y - 1 } else { y })
        .find(|y| *s.bits.add((y * w + w - 1) as usize) & 0xffffff != 0)
    else {
        return;
    };
    let gap = scale(bar, 6);
    let r = bounds(bar);
    let y = if search {
        dock::shelf_top(h) - gap - edge - 1
    } else {
        r.bottom + gap - edge
    };
    let mut x = rect.left;
    if !search {
        if let Some((anchor, _)) = VOLUME_X.get().filter(|(_, at)| at.elapsed().as_secs() < 2) {
            x = (anchor - w + 1)
                .max(r.left)
                .min((r.right - rect.right + rect.left).max(r.left));
        }
    }
    if rect.top != y || rect.left != x {
        SetWindowPos(
            h,
            null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

unsafe fn clock() -> String {
    let mut t = SYSTEMTIME::default();
    GetLocalTime(&mut t);
    format!(
        "{} {} {}  {}:{:02}:{:02} {}",
        ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][t.wDayOfWeek as usize],
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
            [t.wMonth as usize - 1],
        t.wDay,
        (t.wHour + 11) % 12 + 1,
        t.wMinute,
        t.wSecond,
        if t.wHour >= 12 { "PM" } else { "AM" }
    )
}
pub(super) unsafe fn rounded(dc: HDC, r: RECT, radius: i32, color: u32) {
    let pen = SelectObject(dc, GetStockObject(NULL_PEN));
    let old = SelectObject(dc, GetStockObject(DC_BRUSH));
    SetDCBrushColor(dc, color);
    RoundRect(
        dc,
        r.left,
        r.top,
        r.right + 1,
        r.bottom + 1,
        radius * 2,
        radius * 2,
    );
    SelectObject(dc, old);
    SelectObject(dc, pen);
}
fn hit(hits: &mut Vec<Hit>, left: i32, right: i32, item: Item) {
    hits.push(Hit { left, right, item });
}
unsafe fn title_width(name: &[u16], size: f32) -> windows::core::Result<f32> {
    use windows::Win32::Graphics::DirectWrite::*;
    let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let format = factory.CreateTextFormat(
        windows::core::w!("Segoe UI"),
        None,
        DWRITE_FONT_WEIGHT_BOLD,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        windows::core::w!("ko-KR"),
    )?;
    let layout = factory.CreateTextLayout(name, &format, 65536., 65536.)?;
    let mut metrics = DWRITE_TEXT_METRICS::default();
    layout.GetMetrics(&mut metrics)?;
    Ok(metrics.widthIncludingTrailingWhitespace)
}
#[test]
fn title_advances_scale_with_dpi() {
    let measure = |s: &str, size| unsafe {
        title_width(&s.encode_utf16().collect::<Vec<_>>(), size).unwrap()
    };
    for name in ["PowerShell 7", "윈도우"] {
        let w = measure(name, 13.);
        assert!(w > 0. && (measure(name, 29.25) - w * 2.25).abs() < 0.1);
    }
}
pub(super) unsafe fn render(h: HWND) {
    const DARK_HOVER_ALPHA: u32 = 51;
    let Some((hover, previous)) = BARS.with_borrow_mut(|b| {
        b.iter_mut()
            .find(|bar| bar.h == h)
            .map(|b| (b.hover.clone(), b.cache.take()))
    }) else {
        return;
    };
    let r = bounds(h);
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let scale = height as f32 / HEIGHT as f32;
    let (s, fonts, cached) = match previous {
        Some(c) if c.width == width && c.height == height => {
            (c.surface, c.fonts, (c.hover == hover).then_some(c.state))
        }
        _ => {
            let Some(surface) = Surface::new(width, height * 2) else {
                return;
            };
            (
                surface,
                [
                    Font::new(13.75 * scale, false),
                    Font::new(14. * scale, true),
                    Font::new(12. * scale, true),
                    Font::new(12.5 * scale, true),
                ],
                None,
            )
        }
    };
    let dc = s.dc;
    let d = |n: i32| (n * height + HEIGHT / 2) / HEIGHT;
    let cfg = config::get();
    let transparent = cfg["MenuBarTransparent"].as_bool().unwrap_or(true);
    let light = !transparent && shell::light();
    let (fg, bg) = match (light, transparent) {
        (_, true) => (0xffffff, 0),
        (true, false) => (0x1c1c1c, 0xffffff),
        _ => (0xf5f5f5, 0x2b2b2b),
    };
    let [regular, bold, menu_font, latin] = &fonts;
    let measure = |dc, s: &str| regular.width(dc, &s.encode_utf16().collect::<Vec<_>>());
    let draw_text = |dc, x, w, height, s: &str, c| {
        // Fractional slot edges can leave GDI+ just short of the measured width.
        regular.draw(
            dc,
            &s.encode_utf16().collect::<Vec<_>>(),
            RECT {
                left: x - d(1),
                right: x + w + d(1),
                top: 0,
                bottom: height,
            },
            c,
            gp::StringAlignmentCenter,
        )
    };
    let mut hits = Vec::new();
    let name = NAME.with_borrow(Clone::clone);
    let time = clock();
    let mut power = SYSTEM_POWER_STATUS::default();
    let battery = GetSystemPowerStatus(&mut power) != 0
        && !matches!(power.BatteryFlag, 128 | 255)
        && power.BatteryLifePercent <= 100;
    let level = format!("{}%", power.BatteryLifePercent);
    let (volume, waves) = system::volume();
    let sound = volume.map(|v| format!("{v}%")).unwrap_or_default();
    let network = system::network();
    let price = ticker::price();
    let primary = h == PRIMARY.get();
    let mut overflow = Vec::new();
    let mut state = DefaultHasher::new();
    (
        transparent,
        light,
        &name,
        power.ACLineStatus,
        power.BatteryFlag,
        power.BatteryLifePercent,
        volume,
        waves,
        network,
        IME.get(),
        crate::icons::REVISION.get(),
    )
        .hash(&mut state);
    let mut partial = false;
    crate::with_tray(|icons, usage| {
        let order = list(&cfg, "TrayOrder");
        let hidden = list(&cfg, "HiddenTrayIcons");
        let providers = list(&cfg, "UsageOrder");
        let mut tray = icons
            .iter()
            .filter(|i| i.listed(usage))
            .map(|i| i.key())
            .chain([VOLUME.to_owned()])
            .filter(|id| !hidden.iter().any(|s| config::saved_as(id, s)))
            .collect::<Vec<_>>();
        tray.sort_by_cached_key(|id| order.iter().position(|s| config::pinned_as(id, s)));
        let max = cfg["MaxTrayIcons"].as_u64().unwrap_or_default() as usize;
        if max != 0 {
            overflow.extend(tray.drain(..tray.len().saturating_sub(max)))
        }
        let visible = if cfg["ShowUsage"] == false {
            &[]
        } else {
            usage
        };
        visible.hash(&mut state);
        let mut users = visible.iter().collect::<Vec<_>>();
        if !primary {
            tray.clear();
            overflow.clear();
        }
        users.sort_by_key(|item| {
            providers
                .iter()
                .position(|s| s == &item.id)
                .unwrap_or(usize::MAX)
        });
        // Round shared edges only once so fractional DPI does not shift the entire tray.
        let mut right = width as f32 - 10. * scale;
        let advance = |s: &str| regular.advance(dc, &s.encode_utf16().collect::<Vec<_>>());
        let mut add = |item, dip: f32, text: f32| {
            let edge = right.round() as i32;
            let span = dip * scale + text;
            right -= span;
            hit(&mut hits, right.round() as i32, edge, item);
            right + span / 2.
        };
        let clock_width = advance(&time);
        let clock_center = add(Item::Clock, 20., clock_width);
        let control_center = add(Item::Control, 36., 0.);
        if battery {
            add(Item::Battery, 51.5, advance(&level));
        }
        add(
            Item::Network,
            if network.is_none() { 38.5 } else { 35.5 },
            0.,
        );
        if !IME.get().is_empty() {
            add(Item::Ime, 36., 0.);
        }
        for id in tray.into_iter().rev() {
            if id == VOLUME {
                add(Item::Tray(id), 42.4, advance(&sound));
            } else {
                add(Item::Tray(id), 36., 0.);
            }
        }
        for u in users.iter().rev() {
            add(Item::Usage(u.id.clone()), 41., advance(&u.left));
        }
        if let Some((p, _)) = &price {
            add(Item::Ticker, 18., advance("BTC/USDT ") + advance(p));
        }
        if !overflow.is_empty() {
            add(Item::Overflow, 30., 0.);
        }
        hits.reverse();
        let app = d(45);
        // GDI+ omits pair kerning. Keep WPF's advance for the following button.
        thread_local! {
            static TITLE: RefCell<(String, i32, f32)> = const { RefCell::new((String::new(), 0, 0.)) };
        }
        let title = name.encode_utf16().collect::<Vec<_>>();
        let advance = bold.advance(dc, &title);
        let kerned = TITLE.with_borrow_mut(|last| {
            if last.0 != name || last.1 != height {
                *last = (
                    name.clone(),
                    height,
                    title_width(&title, 14. * scale)
                        .ok()
                        .filter(|width| (width - advance).abs() <= 4. * scale)
                        .unwrap_or(advance),
                );
            }
            last.2
        });
        let app_end = 65. * scale + kerned;
        let correction = (kerned - advance).round() as i32;
        let span = |item: &Item| {
            18.5 * scale
                + menu_font.advance(
                    dc,
                    &item.label().unwrap().encode_utf16().collect::<Vec<_>>(),
                )
        };
        let window = span(&Item::Window);
        let mut edge = app_end.min(right - window);
        hit(&mut hits, d(9), app, Item::Logo);
        if edge.round() as i32 > app {
            hit(&mut hits, app, edge.round() as i32, Item::App);
            MENUS.with_borrow(|menus| {
                let mut reserve = window;
                for item in menus {
                    if *item == Item::Window {
                        reserve = 0.;
                    }
                    let next = edge + span(item);
                    if (next + reserve).round() <= right.round() {
                        hit(
                            &mut hits,
                            edge.round() as i32,
                            next.round() as i32,
                            item.clone(),
                        );
                        edge = next;
                    }
                }
            });
        }
        let same_layout = BARS.with_borrow(|bars| bars.iter().any(|b| b.h == h && b.hits == hits));
        partial = same_layout && cached == Some(state.finish());
        if !same_layout && std::env::args_os().any(|arg| arg == "--test-ui") {
            for e in &hits {
                let label = match &e.item {
                    Item::Tray(id) if id == VOLUME => "Volume".to_owned(),
                    Item::Tray(id) => icons
                        .iter()
                        .find(|i| i.key() == *id)
                        .and_then(|i| std::path::Path::new(i.path()).file_name())
                        .map(|v| v.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    item => format!("{item:?}"),
                };
                eprintln!(
                    "bar x={}..{} y={} {}",
                    r.left + e.left,
                    r.left + e.right,
                    r.top + height / 2,
                    label
                );
            }
        }
        // Black/white mattes recover per-pixel alpha for ClearType-free GDI text and masked icons.
        for pass in 0..=i32::from(!light) {
            SetViewportOrgEx(dc, 0, height * pass, null_mut());
            let matte = if !light { pass as u32 * 0xffffff } else { bg };
            let brush = CreateSolidBrush(matte);
            if !partial {
                FillRect(
                    dc,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    },
                    brush,
                );
            }
            for e in &hits {
                if partial {
                    if !matches!(e.item, Item::Ticker | Item::Clock) {
                        continue;
                    }
                    FillRect(
                        dc,
                        &RECT {
                            left: e.left,
                            right: e.right,
                            top: 0,
                            bottom: height,
                        },
                        brush,
                    );
                }
                let (x, w) = (e.left, e.right - e.left);
                let center = x + w / 2;
                if e.item == hover && e.item != Item::Ticker {
                    let shade = if light { 31 } else { DARK_HOVER_ALPHA };
                    let c = if light {
                        (matte & 255) * (255 - shade) / 255
                    } else {
                        (matte & 255) * (255 - shade) / 255 + shade
                    };
                    rounded(
                        dc,
                        RECT {
                            left: x + d(1),
                            right: x + w - d(1),
                            top: d(3),
                            bottom: height - d(3),
                        },
                        d(5),
                        c * 0x10101,
                    );
                }
                match &e.item {
                    Item::Logo => logo::mindows(dc, height),
                    Item::App => bold.draw(
                        dc,
                        &title,
                        RECT {
                            left: x + correction,
                            right: x + w,
                            top: -d(1),
                            bottom: height - d(1),
                        },
                        fg,
                        gp::StringAlignmentCenter,
                    ),
                    item if item.label().is_some() || *item == Item::Clock => {
                        // Preserve fractional centers and avoid grid fitting mixed Hangul and digits.
                        let (font, label, mid, dy) = if e.item == Item::Clock {
                            (regular, time.as_str(), clock_center, -scale)
                        } else {
                            (
                                menu_font,
                                item.label().unwrap(),
                                x as f32 + w as f32 / 2.,
                                -1.5 * scale,
                            )
                        };
                        font.draw_outline(
                            dc,
                            &label.encode_utf16().collect::<Vec<_>>(),
                            RECT {
                                left: x - d(1),
                                right: x + w + d(1),
                                top: 0,
                                bottom: height,
                            },
                            fg,
                            (mid - x as f32 - w as f32 / 2., dy),
                        );
                    }
                    Item::Overflow => draw_text(dc, x, w, height, "•••", fg),
                    Item::Ticker => {
                        if let Some((p, c)) = &price {
                            let n = measure(dc, "BTC/USDT ");
                            draw_text(dc, x + d(9), n, height, "BTC/USDT ", fg);
                            draw_text(
                                dc,
                                x + d(9) + n,
                                w - n - d(18),
                                height,
                                p,
                                if *c == u32::MAX { fg } else { *c },
                            );
                        }
                    }
                    Item::Tray(id) if id == VOLUME => {
                        logo::status(dc, x + d(9), height, fg, matte, Some(waves), true);
                        draw_text(dc, x + d(33), w - d(42), height, &sound, fg);
                    }
                    Item::Tray(id) if id == BLUETOOTH => {
                        logo::bluetooth(dc, x as f32 + w as f32 / 2., height, fg);
                    }
                    Item::Tray(id) => {
                        if let Some(i) = icons.iter().find(|i| i.key() == *id) {
                            SetViewportOrgEx(
                                dc,
                                x + (w - d(16)) / 2,
                                height * pass + (height - d(16)) / 2,
                                null_mut(),
                            );
                            let brush = CreateSolidBrush(matte);
                            if !light && e.item == hover {
                                // Keep the hover highlight out of the icon's monochrome mask.
                                FillRect(
                                    dc,
                                    &RECT {
                                        left: 0,
                                        top: 0,
                                        right: d(16),
                                        bottom: d(16),
                                    },
                                    brush,
                                );
                            }
                            i.draw_on(dc, 0, d(16), d(16), brush);
                            DeleteObject(brush);
                            SetViewportOrgEx(dc, 0, height * pass, null_mut());
                        }
                    }
                    Item::Usage(id) => {
                        if let Some(i) = users.iter().find(|u| u.id == *id) {
                            let color = if i.failed {
                                ((fg & 0xfefefe) + (matte & 0xfefefe)) >> 1
                            } else {
                                fg
                            };
                            if !logo::draw(dc, &i.logo, x + d(10), d(8), d(14), color) {
                                draw_text(
                                    dc,
                                    x + d(10),
                                    d(14),
                                    height,
                                    &id.chars().take(1).collect::<String>(),
                                    color,
                                )
                            }
                            draw_text(dc, x + d(31), w - d(41), height, &i.left, color);
                        }
                    }
                    Item::Ime => {
                        let half = (10.25 * scale).round() as i32;
                        let offset = (0.7 * scale).round() as i32;
                        rounded(
                            dc,
                            RECT {
                                left: center - half,
                                right: center + half,
                                top: (6. * scale).round() as i32,
                                bottom: (24. * scale).round() as i32,
                            },
                            (3. * scale).round() as i32,
                            fg,
                        );
                        let font = if IME.get() == "A" { latin } else { menu_font };
                        font.draw(
                            dc,
                            &IME.get().encode_utf16().collect::<Vec<_>>(),
                            RECT {
                                left: x,
                                right: x + w,
                                top: offset,
                                bottom: height + offset,
                            },
                            matte,
                            gp::StringAlignmentCenter,
                        );
                    }
                    Item::Network => logo::status(dc, x + d(10), height, fg, matte, network, false),
                    Item::Control => logo::control(dc, control_center, height, fg),
                    Item::Battery => {
                        let ac = power.ACLineStatus == 1;
                        let percent = power.BatteryLifePercent as i32;
                        let box_at = |l: f32, t: f32, r: f32, b: f32, radius: f32, c| {
                            rounded(
                                dc,
                                RECT {
                                    left: x + ((10. + l) * scale).round() as i32,
                                    right: x + ((10. + r) * scale).round() as i32,
                                    top: ((t + 1.) * scale).round() as i32,
                                    bottom: ((b + 1.) * scale).round() as i32,
                                },
                                (radius * scale).round() as i32,
                                c,
                            )
                        };
                        box_at(0., 8.5, 23., 19.5, 3., fg);
                        box_at(1., 9.5, 22., 18.5, 2., matte);
                        box_at(
                            24.,
                            12.,
                            25.5,
                            16.,
                            1.,
                            ((fg & 255) * 6 + (matte & 255) * 4) / 10 * 0x10101,
                        );
                        box_at(
                            2.5,
                            11.,
                            2.5 + 18. * percent as f32 / 100.,
                            17.,
                            1.5,
                            if ac {
                                0x32cd32
                            } else if percent <= 20 {
                                0x0045ff
                            } else {
                                fg
                            },
                        );
                        if power.BatteryFlag & 8 != 0 || ac && percent == 100 {
                            logo::bolt(dc, x + d(17), (height - d(17)) / 2, d(9), d(17), scale)
                        }
                        draw_text(dc, x + d(42), w - d(52), height, &level, fg);
                    }
                    _ => {}
                }
            }
            DeleteObject(brush);
        }
    });
    SetViewportOrgEx(dc, 0, 0, null_mut());
    GdiFlush();
    let n = (width * height) as usize;
    let (dark, white) = std::slice::from_raw_parts_mut(s.bits, 2 * n).split_at_mut(n);
    if partial {
        for hit in hits
            .iter()
            .filter(|e| matches!(e.item, Item::Ticker | Item::Clock))
        {
            for row in (0..n).step_by(width as usize) {
                let range = row + hit.left.max(0) as usize..row + hit.right.max(0) as usize;
                let pixels = &mut dark[range.clone()];
                recover_alpha(pixels, &white[range], light);
                if transparent {
                    shade_bar(pixels);
                }
            }
        }
    } else {
        recover_alpha(dark, white, light);
        let size = d(16);
        for hit in &hits {
            if matches!(&hit.item,Item::Tray(id) if id!=VOLUME && id!=BLUETOOTH) {
                let dx = hit.right - hit.left - size;
                let dy = height - size;
                let x = hit.left + dx / 2;
                if x > 0 && x + size < width && dy >= 2 {
                    if !light {
                        tint(
                            dark,
                            width as usize,
                            x as usize,
                            (dy / 2) as usize,
                            size as usize,
                        );
                        if hit.item == hover {
                            for row in (dy / 2)..(dy / 2 + size) {
                                let start = (row * width + x) as usize;
                                for px in &mut dark[start..start + size as usize] {
                                    let white = (255 - (*px >> 24)) * DARK_HOVER_ALPHA / 255;
                                    *px = px.saturating_add(white * 0x01010101);
                                }
                            }
                        }
                    }
                    let start = ((dy / 2) * width + x) as usize;
                    center_icon(
                        &mut dark[start - width as usize - 1..],
                        width as usize,
                        size as usize,
                        dx % 2 != 0,
                        dy % 2 != 0,
                    );
                }
            }
        }
        if transparent {
            shade_bar(dark);
        }
    }
    if !light && !transparent {
        for px in dark {
            let matte = (255 - (*px >> 24).max(1)) * (bg & 255) / 255;
            *px = 0xff000000 | ((*px & 0xffffff).saturating_add(matte * 0x10101));
        }
    }
    BARS.with_borrow_mut(|b| {
        if let Some(bar) = b.iter_mut().find(|b| b.h == h) {
            bar.hits = hits;
            bar.cache = Some(Cache {
                width,
                height,
                surface: s,
                fonts,
                state: state.finish(),
                hover,
            });
            bar.overflow = overflow
        }
    });
    animate(h, false);
}

fn slide_pixels(src: &[u32], dst: &mut [u32], width: i32, hits: &[Hit], drag: &Drag) {
    dst.copy_from_slice(src);
    for (item, _) in &drag.positions {
        if let Some(hit) = hits.iter().find(|e| e.item == *item) {
            let left = hit.left.clamp(0, width) as usize;
            let right = hit.right.clamp(0, width) as usize;
            for row in dst.chunks_exact_mut(width as usize) {
                let background = row[width as usize - 1];
                row[left..right].fill(background);
            }
        }
    }
    for (item, x) in &drag.positions {
        let Some(hit) = hits.iter().find(|e| e.item == *item) else {
            continue;
        };
        let x = x.round() as i32;
        let begin = 0.max(-hit.left).max(-x);
        let end = (hit.right - hit.left).min(width - hit.left).min(width - x);
        if begin >= end {
            continue;
        }
        let a = (hit.left + begin) as usize;
        let b = (x + begin) as usize;
        let n = (end - begin) as usize;
        for row in (0..src.len()).step_by(width as usize) {
            dst[row + b..row + b + n].copy_from_slice(&src[row + a..row + a + n]);
        }
    }
}

#[test]
fn drag_slides_unequal_slots_without_changing_the_cached_bar() {
    let mut hits = Vec::new();
    hit(&mut hits, 0, 2, Item::Tray("a".into()));
    hit(&mut hits, 2, 5, Item::Tray("b".into()));
    hit(&mut hits, 5, 7, Item::Usage("c".into()));
    let src = [1, 1, 2, 2, 2, 3, 3, 0];
    let mut dst = [0; 8];
    let mut drag = Drag::new(&hits[0], 1, &hits);
    drag.pointer = Some(4);
    assert!(drag.step(&hits, 1., true));
    slide_pixels(&src, &mut dst, 8, &hits, &drag);
    assert_eq!(dst, [0, 2, 2, 1, 1, 3, 3, 0]);
    for _ in 0..20 {
        drag.step(&hits, 1., true);
    }
    slide_pixels(&src, &mut dst, 8, &hits, &drag);
    assert_eq!(dst, [2, 2, 2, 1, 1, 3, 3, 0]);
    drag.pointer = None;
    for _ in 0..20 {
        drag.step(&hits, 1., true);
    }
    assert!(!drag.step(&hits, 1., false));
    slide_pixels(&src, &mut dst, 8, &hits, &drag);
    assert_eq!(dst, src);
}

pub(super) unsafe fn animate(h: HWND, tick: bool) {
    let Some((dc, width, height, y)) = BARS.with_borrow_mut(|bars| {
        let bar = bars.iter_mut().find(|b| b.h == h)?;
        let cache = bar.cache.as_ref()?;
        let (width, height) = (cache.width, cache.height);
        let mut y = 0;
        if let Some(drag) = &mut bar.drag {
            let mut moving = drag.step(&bar.hits, height as f32 / HEIGHT as f32, tick);
            if moving != drag.moving {
                if moving {
                    moving = SetTimer(h, SLIDE, 16, None) != 0;
                } else {
                    KillTimer(h, SLIDE);
                }
                drag.moving = moving;
            }
            if moving || drag.pointer.is_some() {
                // Alpha recovery is complete. Reuse the white matte without changing the cache.
                let n = (width * height) as usize;
                let pixels = std::slice::from_raw_parts_mut(cache.surface.bits, 2 * n);
                let (src, dst) = pixels.split_at_mut(n);
                slide_pixels(src, dst, width, &bar.hits, drag);
                y = height;
            } else {
                bar.drag = None;
            }
        }
        Some((cache.surface.dc, width, height, y))
    }) else {
        return;
    };
    let blend = BLENDFUNCTION {
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as _,
        ..Default::default()
    };
    UpdateLayeredWindow(
        h,
        null_mut(),
        null(),
        &SIZE {
            cx: width,
            cy: height,
        },
        dc,
        &POINT { x: 0, y },
        0,
        &blend,
        ULW_ALPHA,
    );
}
fn recover_alpha(dark: &mut [u32], white: &[u32], light: bool) {
    for (v, w) in dark.iter_mut().zip(white) {
        let a = if light {
            255
        } else {
            255 - (w & 255).saturating_sub(*v & 255)
        };
        *v = (*v & 0xffffff) | (a << 24);
    }
}
fn shade_bar(pixels: &mut [u32]) {
    for px in pixels {
        let a = (*px >> 24).max(1);
        *px = (*px & 0xffffff) | ((a + (255 - a) / 4) << 24);
    }
}
// Half-pixel offsets on premultiplied BGRA keep transparent edges centered at fractional DPI.
fn center_icon(p: &mut [u32], stride: usize, size: usize, horizontal: bool, vertical: bool) {
    let avg = |a: u32, b: u32| (a & b) + (((a ^ b) & 0xfefefefe) >> 1);
    for (enabled, offset) in [(horizontal, 1), (vertical, stride)] {
        if enabled {
            for y in (1..=size + usize::from(vertical)).rev() {
                for x in (1..=size + usize::from(horizontal)).rev() {
                    let i = y * stride + x;
                    p[i] = avg(p[i], p[i - offset]);
                }
            }
        }
    }
}
#[test]
fn fractional_icon_center_preserves_premultiplied_edges() {
    let mut p = [0; 9];
    p[4] = 0xff804020;
    center_icon(&mut p, 3, 1, true, true);
    assert_eq!(
        p[3..],
        [0, 0x3f201008, 0x3f201008, 0, 0x3f201008, 0x3f201008]
    );
}
fn tint(pixels: &mut [u32], stride: usize, x: usize, y: usize, size: usize) {
    let indices = || (y..y + size).flat_map(|r| r * stride + x..r * stride + x + size);
    let (mut count, mut sum) = (0, 0);
    for i in indices() {
        let v = pixels[i];
        let a = v >> 24;
        if a < 128 {
            continue;
        }
        let channels = [v & 255, v >> 8 & 255, v >> 16 & 255].map(|c| c * 255 / a);
        if channels.iter().max().unwrap() - channels.iter().min().unwrap() > 40 {
            return;
        }
        sum += channels.iter().sum::<u32>();
        count += 1;
    }
    if sum >= count * 300 {
        return;
    }
    for i in indices() {
        let v = pixels[i];
        let a = v >> 24;
        let inv = |channel| a.saturating_sub(channel & 255);
        pixels[i] = (a << 24) | (inv(v >> 16) << 16) | (inv(v >> 8) << 8) | inv(v);
    }
}
#[test]
fn transparent_tray_keeps_background_and_partial_edges_neutral() {
    let mut pixels = [0; 4];
    let white = [0xffffff, 0x7f7f7f, 0, 0];
    recover_alpha(&mut pixels, &white, false);
    tint(&mut pixels, 2, 0, 0, 2);
    shade_bar(&mut pixels);
    assert_eq!(pixels, [0x40000000, 0x9f808080, 0xffffffff, 0xffffffff]);
}
#[test]
fn monochrome_tint_preserves_color_and_alpha() {
    let mut pixels = [0xff101010, 0x80000000, 0xff000000, 0xff000000];
    tint(&mut pixels, 2, 0, 0, 2);
    assert_eq!(pixels, [0xffefefef, 0x80808080, 0xffffffff, 0xffffffff]);
    let mut colored = [0xffff0000, 0xff000000, 0xff000000, 0xff000000];
    tint(&mut colored, 2, 0, 0, 2);
    assert_eq!(colored[1], 0xff000000);
}
#[test]
fn usage_logos_preserve_settings_dpi_and_color() {
    unsafe {
        let _g = crate::icons::GdiPlus::start().unwrap();
        let s = Surface::new(64, 24).unwrap();
        PatBlt(s.dc, 0, 0, 64, 24, BLACKNESS);
        let mut g = null_mut();
        assert_eq!(gp::GdipCreateFromHDC(s.dc, &mut g), 0);
        gp::GdipScaleWorldTransform(g, 2., 2., gp::MatrixOrderAppend);
        for x in [2, 20] {
            assert!(usage_logo(g, "M1 1H5V5H1Z", x, 2, 8, 0xffcd3412));
        }
        gp::GdipDeleteGraphics(g);
        GdiFlush();
        let pixels = std::slice::from_raw_parts(s.bits, 64 * 24);
        let rgb = |x: usize| pixels[12 * 64 + x] & 0xffffff;
        assert_eq!((rgb(12), rgb(30), rgb(48)), (0xcd3412, 0, 0xcd3412));
    }
}
#[test]
fn logo_gradient_and_control_cutouts() {
    unsafe {
        let _g = crate::icons::GdiPlus::start().unwrap();
        let s = Surface::new(160, 63).unwrap();
        PatBlt(s.dc, 0, 0, 160, 63, BLACKNESS);
        logo::mindows(s.dc, 63);
        logo::control(s.dc, 120., 63, 0xffffff);
        GdiFlush();
        let pixels = std::slice::from_raw_parts(s.bits, 160 * 63);
        let rgb = |x: usize, y: usize| pixels[y * 160 + x] & 0xffffff;
        assert!(rgb(54, 20) > rgb(54, 28));
        assert!(rgb(67, 23) > 0xd0d0d0);
        assert_eq!(rgb(127, 23), 0);
        assert_eq!(rgb(115, 23), 0xffffff);
        assert_eq!(rgb(127, 39), 0);
        assert_eq!(rgb(115, 39), 0xffffff);
        PatBlt(s.dc, 0, 0, 160, 63, BLACKNESS);
        logo::bluetooth(s.dc, 120., 63, 0xffffff);
        GdiFlush();
        let pixels = std::slice::from_raw_parts(s.bits, 160 * 63);
        assert_eq!(pixels[31 * 160 + 120] & 0xffffff, 0xffffff);
        assert_eq!(pixels[24 * 160 + 123] & 0xffffff, 0);
    }
}
#[test]
fn control_and_text_preserve_fractional_centers() {
    unsafe {
        let _g = crate::icons::GdiPlus::start().unwrap();
        let s = Surface::new(48, 63).unwrap();
        let font = Font::new(29.25, false);
        let text = "월".encode_utf16().collect::<Vec<_>>();
        let centroid = |center, label| {
            PatBlt(s.dc, 0, 0, 48, 63, BLACKNESS);
            if label {
                font.draw_outline(
                    s.dc,
                    &text,
                    RECT {
                        left: 0,
                        top: 0,
                        right: 48,
                        bottom: 63,
                    },
                    0xffffff,
                    (center - 24., 0.),
                );
            } else {
                logo::control(s.dc, center, 63, 0xffffff);
            }
            GdiFlush();
            let mut mass = 0.;
            let mut moment = 0.;
            for (i, v) in std::slice::from_raw_parts(s.bits, 48 * 63)
                .iter()
                .enumerate()
            {
                let coverage = (v & 255) as f32;
                mass += coverage;
                moment += coverage * (i % 48) as f32;
            }
            moment / mass
        };
        for label in [false, true] {
            assert!((centroid(24.5, label) - centroid(24., label) - 0.5).abs() < 0.05);
        }
    }
}
#[test]
fn status_uses_second_matte() {
    unsafe {
        let _g = crate::icons::GdiPlus::start().unwrap();
        let s = Surface::new(40, 56).unwrap();
        PatBlt(s.dc, 0, 0, 40, 56, BLACKNESS);
        SetViewportOrgEx(s.dc, 0, 28, null_mut());
        logo::status(s.dc, 3, 28, 0xffffff, 0, Some(3), true);
        GdiFlush();
        let (first, second) = std::slice::from_raw_parts(s.bits, 40 * 56).split_at(40 * 28);
        assert!(first.iter().all(|v| v & 0xffffff == 0));
        assert!(second.iter().any(|v| v & 0xffffff != 0));
    }
}

#[test]
fn menu_hit_regions_follow_rendered_width() {
    unsafe {
        let _g = crate::icons::GdiPlus::start().unwrap();
        NAME.replace("Tategoshi Wallet".into());
        MENUS.with_borrow_mut(|items| items.insert(3, Item::Native("지갑".into(), 'w')));
        for width in [1920, 1100] {
            let h = CreateWindowExW(
                WS_EX_LAYERED,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                width,
                60,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!h.is_null());
            BARS.with_borrow_mut(|bars| {
                bars.push(Bar {
                    h,
                    monitor: null_mut(),
                    hits: vec![],
                    overflow: vec![],
                    hover: Item::Space,
                    reserve: false,
                    cache: None,
                    drag: None,
                })
            });
            render(h);
            let mut bar = BARS.with_borrow_mut(|bars| bars.pop().unwrap());
            DestroyWindow(h);
            assert!(bar.cache.is_some());
            bar.hits.sort_by_key(|e| e.left);
            assert!(bar
                .hits
                .windows(2)
                .all(|pair| pair[0].right <= pair[1].left));
            assert!(bar.hits.iter().any(|e| e.item == Item::Window));
            if width == 1920 {
                assert_eq!(
                    bar.hits
                        .iter()
                        .filter_map(|e| e.item.label())
                        .collect::<Vec<_>>(),
                    ["파일", "편집", "보기", "지갑", "윈도우", "도움말"]
                );
            }
        }
    }
}
