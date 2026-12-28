use super::*;
mod usage;

struct Canvas {
    g: *mut gp::GpGraphics,
    brush: *mut gp::GpSolidFill,
    fonts: [*mut gp::GpFont; 6],
    format: *mut gp::GpStringFormat,
    fg: u32,
    card: u32,
    line: u32,
    accent: u32,
    window: u32,
}
type BoxDip = [i32; 4];
impl Canvas {
    unsafe fn new(g: *mut gp::GpGraphics, light: bool) -> Self {
        let mut brush = null_mut();
        let mut format = null_mut();
        gp::GdipCreateSolidFill(0, &mut brush);
        gp::GdipCreateStringFormat(0, 0, &mut format);
        gp::GdipSetStringFormatLineAlign(format, gp::StringAlignmentCenter);
        gp::GdipSetStringFormatTrimming(format, gp::StringTrimmingEllipsisCharacter);
        let mut fonts = [null_mut(); 6];
        for (i, (name, size)) in [
            ("Segoe UI", 13.),
            ("Segoe UI Semibold", 13.),
            ("Segoe UI Semibold", 17.),
            ("Segoe Fluent Icons", 14.),
            ("Segoe UI", 11.),
            ("Segoe Fluent Icons", 8.),
        ]
        .into_iter()
        .enumerate()
        {
            let mut family = null_mut();
            if gp::GdipCreateFontFamilyFromName(wide(name).as_ptr(), null_mut(), &mut family)
                != gp::Ok
            {
                gp::GdipCreateFontFamilyFromName(
                    if matches!(i, 3 | 5) {
                        w!("Segoe MDL2 Assets")
                    } else {
                        w!("Segoe UI")
                    },
                    null_mut(),
                    &mut family,
                );
            }
            gp::GdipCreateFont(
                family,
                size,
                gp::FontStyleRegular,
                gp::UnitPixel,
                &mut fonts[i],
            );
            gp::GdipDeleteFontFamily(family);
        }
        let [fg, card, line, accent] = if light {
            [0xff1c1c1c, 0xfff7f7f7, 0x22000000, 0xff007aff]
        } else {
            [0xfff0f0f0, 0xff292c2e, 0xff3d4040, 0xff0a84ff]
        };
        Self {
            g,
            brush,
            fonts,
            format,
            fg,
            card,
            line,
            accent,
            window: if light { u32::MAX } else { 0xff222528 },
        }
    }
    unsafe fn rect(&self, [x, y, w, h]: BoxDip, r: i32, c: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        gp::GdipSetSolidFillColor(self.brush, c);
        let d = (2 * r).min(h).min(w);
        if d == 0 {
            gp::GdipFillRectangleI(self.g, self.brush.cast(), x, y, w, h);
        } else if d == w && d == h {
            gp::GdipFillEllipseI(self.g, self.brush.cast(), x, y, w, h);
        } else {
            let mut path = null_mut();
            gp::GdipCreatePath(gp::FillModeAlternate, &mut path);
            for (a, b, angle) in [
                (x, y, 180.),
                (x + w - d, y, 270.),
                (x + w - d, y + h - d, 0.),
                (x, y + h - d, 90.),
            ] {
                gp::GdipAddPathArcI(path, a, b, d, d, angle, 90.);
            }
            gp::GdipClosePathFigure(path);
            gp::GdipFillPath(self.g, self.brush.cast(), path);
            gp::GdipDeletePath(path);
        }
    }
    unsafe fn text(&self, s: &str, [x, y, w, h]: BoxDip, font: usize, center: bool, color: u32) {
        if w <= 0 {
            return;
        }
        let r = gp::RectF {
            X: x as f32,
            Y: y as f32,
            Width: w as f32,
            Height: h as f32,
        };
        gp::GdipSetStringFormatAlign(
            self.format,
            if center {
                gp::StringAlignmentCenter
            } else {
                gp::StringAlignmentNear
            },
        );
        gp::GdipSetStringFormatFlags(
            self.format,
            if h > 60 {
                0
            } else {
                gp::StringFormatFlagsNoWrap
            },
        );
        gp::GdipSetStringFormatLineAlign(
            self.format,
            if h > 60 {
                gp::StringAlignmentNear
            } else {
                gp::StringAlignmentCenter
            },
        );
        gp::GdipSetSolidFillColor(self.brush, color);
        gp::GdipDrawString(
            self.g,
            wide(s).as_ptr(),
            -1,
            self.fonts[font],
            &r,
            self.format,
            self.brush.cast(),
        );
    }
    unsafe fn button(&self, [x, y, w, h]: BoxDip, i: usize, s: &str, center: bool) {
        self.rect([x, y, w, h], 6, self.line);
        if FOCUS.get() == i as i32 {
            self.rect([x, y, w, h], 6, self.accent);
            self.rect([x + 2, y + 2, w - 4, h - 4], 4, self.card);
            self.rect([x + 2, y + 2, w - 4, h - 4], 4, self.line);
        }
        self.text(
            s,
            [
                x + if center { 4 } else { 10 },
                y,
                w - if center { 8 } else { 32 },
                h,
            ],
            0,
            center,
            self.fg,
        );
    }
    unsafe fn switch(&self, x: i32, y: i32, i: usize, on: bool) {
        if FOCUS.get() == i as i32 {
            self.rect([x - 4, y - 4, 46, 30], 15, self.accent);
            self.rect([x - 2, y - 2, 42, 26], 13, self.card);
        }
        self.rect([x, y, 38, 22], 11, if on { self.accent } else { self.line });
        let knob = x + if on { 18 } else { 2 };
        self.rect([knob - 1, y + 2, 20, 20], 10, 0x18000000);
        self.rect([knob, y + 3, 18, 18], 9, 0x30000000);
        self.rect([knob, y + 2, 18, 18], 9, u32::MAX);
    }
    unsafe fn wallpaper(&self, x: i32, y: i32, width: i32) {
        self.rect([x, y, width, 94], 0, self.line);
        if let Some(app) = std::env::var_os("APPDATA") {
            let path =
                std::path::PathBuf::from(app).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
            let mut image = null_mut();
            if gp::GdipLoadImageFromFile(wide(&path.to_string_lossy()).as_ptr(), &mut image)
                == gp::Ok
            {
                let (mut w, mut h) = (0, 0);
                gp::GdipGetImageWidth(image, &mut w);
                gp::GdipGetImageHeight(image, &mut h);
                let ratio = (w as f32 / width as f32).min(h as f32 / 94.);
                let (sw, sh) = ((ratio * width as f32) as i32, (ratio * 94.) as i32);
                gp::GdipDrawImageRectRectI(
                    self.g,
                    image,
                    x,
                    y,
                    width,
                    94,
                    (w as i32 - sw) / 2,
                    (h as i32 - sh) / 2,
                    sw,
                    sh,
                    gp::UnitPixel,
                    null(),
                    0,
                    null_mut(),
                );
                gp::GdipDisposeImage(image);
            }
        }
        let mut pen = null_mut();
        gp::GdipCreatePen1(0x99000000, 1., gp::UnitPixel, &mut pen);
        for (a, b, dx, dy) in [
            (x + 4, y + 4, 12, 12),
            (x + width - 4, y + 4, -12, 12),
            (x + 4, y + 90, 12, -12),
            (x + width - 4, y + 90, -12, -12),
        ] {
            let triangle = [
                gp::Point { X: a, Y: b },
                gp::Point { X: a + dx, Y: b },
                gp::Point { X: a, Y: b + dy },
            ];
            gp::GdipSetSolidFillColor(self.brush, u32::MAX);
            gp::GdipFillPolygonI(
                self.g,
                self.brush.cast(),
                triangle.as_ptr(),
                3,
                gp::FillModeAlternate,
            );
            gp::GdipDrawPolygonI(self.g, pen, triangle.as_ptr(), 3);
        }
        gp::GdipDeletePen(pen);
    }
    unsafe fn content(&self, width: i32, height: i32) {
        let page = PAGE.get();
        let d = config::get();
        let y = 62 - SCROLL.get();
        let right = width - 42;
        let muted = self.fg & 0x99ffffff;
        self.text(
            TABS[page],
            [246, y - 43, width - 270, 25],
            2,
            false,
            self.fg,
        );
        let card = |top, h| self.rect([244, top, width - 268, h], 14, self.card);
        match page {
            2 => {
                card(y, 106);
                card(y + 126, 93);
            }
            3 => {
                card(y, 46);
                card(y + 66, 47 * (row_count() as i32 - 1).max(1) - 1);
            }
            AI => return self.ai(width, &d),
            5 => {
                card(y, 122);
                let mid = (width + 220) / 2;
                let half = corner_half(width);
                self.wallpaper(mid - half, y + 14, half * 2);
                for i in 0..4 {
                    let item = &d["HotCorners"][i];
                    let name = CORNERS
                        .iter()
                        .find(|c| item["Action"] == c.0)
                        .map_or("-", |c| c.1);
                    let label = format!(
                        "{} {name}",
                        glyphs(config::modifiers(item["Modifiers"].as_str().unwrap_or("")))
                    );
                    let bounds = corner_bounds(width, i);
                    let [x, top, w, _] = bounds;
                    controls::row(i, &format!("{} 핫 코너", LAYOUT[4 + i]), bounds, None, true);
                    self.button(bounds, i, label.trim_start(), false);
                    self.text("\u{e70e}", [x + w - 21, top + 5, 18, 10], 5, true, self.fg);
                    self.text("\u{e70d}", [x + w - 21, top + 15, 18, 10], 5, true, self.fg);
                }
                return;
            }
            6 | 7 => {
                card(y, 422);
                let msg = if page == 6 {
                    let mut len = 0;
                    RegGetValueW(HKEY_CURRENT_USER,w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops"),w!("VirtualDesktopIDs"),RRF_RT_REG_BINARY,null_mut(),null_mut(),&mut len);
                    format!("현재 데스크탑은 {}개입니다. Ctrl+Win+D로 새 데스크탑을 추가할 수 있습니다.",(len/16).max(1))
                } else {
                    "윈도우 메뉴의 이동 및 크기 조절을 맨 앞의 창에 바로 적용하는 단축키입니다. 칸을 클릭한 뒤 조합을 누르면 저장되고, Backspace나 Delete를 누르면 없음으로 지워집니다. Esc는 취소입니다.".into()
                };
                self.text(&msg, [246, y + 442, width - 272, 128], 0, false, muted);
            }
            _ => card(y, 93),
        }
        for i in 0..row_count() {
            let t = row_y(i);
            if HWND_SETTINGS.get().is_null() && (t > height || t < -60) {
                continue;
            }
            if i > 0 && !(page == 2 && i == 2 || page == 3 && i == 1) {
                self.rect([262, t - 1, right - 262, 1], 0, self.line);
            }
            if page >= 6 {
                let label = if page == 6 {
                    format!("데스크탑 {}", i + 1)
                } else {
                    LAYOUT[i].into()
                };
                let failed = shell::shortcut_failed(page == 7, i);
                self.text(
                    &label,
                    [262, t, right - 390, if failed { 27 } else { 46 }],
                    0,
                    false,
                    self.fg,
                );
                if failed {
                    self.text(
                        "다른 앱이 이미 사용 중인 단축키입니다.",
                        [262, t + 23, right - 390, 19],
                        4,
                        false,
                        0xffff3b30,
                    );
                }
                let text = if RECORD.get() == Some(i) {
                    "키 입력…".into()
                } else {
                    describe(&d[shortcut_list()][i])
                };
                let bounds = [right - 120, t + 8, 120, 30];
                controls::row(i, &label, bounds, None, true);
                self.button(bounds, i, &text, true);
            } else if page == 3 && i > 0 {
                TRAY.with_borrow(|a| {
                    let (id, name) = &a[i - 1];
                    self.text(name, [262, t, right - 310, 46], 0, false, self.fg);
                    let on = !hidden(id, &d);
                    controls::row(i, name, [right - 38, t + 12, 38, 22], Some(on), true);
                    self.switch(right - 38, t + 12, i, on);
                });
            } else {
                let (label, key) = ROWS[page][i];
                if key == "DockIconSize" || key == "MaxTrayIcons" {
                    let dock = page == 2;
                    let n = d[key].as_f64().unwrap_or(0.).round() as i32;
                    let editing = EDIT.with_borrow(Clone::clone);
                    let input = editing
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| n.to_string());
                    let top = t + if dock { 9 } else { 10 };
                    let bounds = [right - 44, top, 44, 26];
                    controls::number(bounds, &input);
                    self.rect(
                        bounds,
                        5,
                        if FOCUS.get() == 0 {
                            self.accent
                        } else {
                            self.line
                        },
                    );
                    self.rect([right - 43, top + 1, 42, 24], 4, self.window);
                    self.text(&input, bounds, 0, true, self.fg);
                    if dock {
                        self.text(label, [262, t, 46, 59], 0, false, self.fg);
                        let left = (width - 323).max(313);
                        let span = width - 105 - left;
                        controls::slider([left - 9, t + 12, span + 18, 20], n);
                        let len = span * (n - 24) / 72;
                        self.rect([left, t + 20, span, 4], 2, self.line);
                        self.rect([left, t + 20, len, 4], 2, self.accent);
                        self.rect([left + len - 10, t + 12, 20, 20], 10, self.line);
                        self.rect([left + len - 9, t + 13, 18, 18], 9, u32::MAX);
                        self.text("작게", [left - 9, t + 35, 40, 17], 4, false, muted);
                        self.text("크게", [left + span - 16, t + 35, 40, 17], 4, false, muted);
                    } else {
                        self.text(label, [262, t, right - 315, 46], 0, false, self.fg);
                        if row_count() == 1 {
                            self.text(
                                "표시할 트레이 아이콘이 없습니다.",
                                [262, t + 66, right - 262, 46],
                                0,
                                false,
                                muted,
                            );
                        }
                    }
                } else {
                    let on = match key {
                        "Login" => LOGIN.get(),
                        "EnableTransparency" => pref(w!("EnableTransparency"), 1),
                        _ => d[key] == true,
                    };
                    self.text(label, [262, t, right - 310, 46], 0, false, self.fg);
                    let disabled = key == "DockAutoHideAnimation" && d["DockAutoHide"] != true
                        || matches!(key, "Login" | "EnableTransparency") && !config::writable();
                    controls::row(i, label, [right - 38, t + 12, 38, 22], Some(on), !disabled);
                    self.switch(right - 38, t + 12, i, on);
                    if disabled {
                        self.rect([262, t, right - 262, 46], 0, self.card & 0x99ffffff);
                    }
                }
            }
        }
    }
    unsafe fn sidebar(&self, height: i32, light: bool) {
        let bg = match (light, pref(w!("EnableTransparency"), 1)) {
            (true, true) => 0xf2f6f6f6,
            (true, false) => 0xfff1efee,
            (false, true) => 0x66121617,
            (false, false) => 0xff121617,
        };
        self.rect([0, 0, 220, height], 0, bg);
        let colors = [
            0xff8e8e93, 0xff32ade6, 0xff5e5ce6, 0xffff9500, 0xff00a398, 0xff34c759, 0xff007aff,
            0xffaf52de,
        ];
        for (i, title) in TABS.iter().enumerate() {
            let y = 17 + i as i32 * 40;
            controls::tab(i, y);
            let active = i == PAGE.get();
            if active || i as i32 == HOVER.get() {
                self.rect(
                    [12, y, 196, 38],
                    10,
                    if active {
                        self.accent
                    } else if light {
                        0x1f000000
                    } else {
                        0x33ffffff
                    },
                );
            }
            self.rect([20, y + 6, 26, 26], 7, colors[i]);
            if i == 2 {
                self.rect([25, y + 13, 16, 12], 3, u32::MAX);
                self.rect([26, y + 14, 14, 10], 2, colors[i]);
                self.rect([28, y + 20, 10, 3], 1, u32::MAX);
            } else if i == AI {
                crate::bar::usage_logo(
                    self.g,
                    "M3 17A10 10 0 1 1 21 17L19.6 16.2A8.4 8.4 0 1 0 4.4 16.2Z M10 14L17 7L13 15A1.8 1.8 0 1 1 10 14Z",
                    25, y+11, 16, u32::MAX,
                );
            } else {
                let icon = [
                    "\u{e713}", "\u{e790}", "", "\u{e8a9}", "", "\u{e740}", "\u{e7c4}", "\u{e80a}",
                ][i];
                self.text(icon, [20, y + 6, 26, 26], 3, true, u32::MAX);
            }
            self.text(
                title,
                [56, y, 150, 38],
                active as usize,
                false,
                if active { u32::MAX } else { self.fg },
            );
        }
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            for font in self.fonts {
                gp::GdipDeleteFont(font);
            }
            gp::GdipDeleteBrush(self.brush.cast());
            gp::GdipDeleteStringFormat(self.format);
        }
    }
}
unsafe fn render(w: i32, hgt: i32, s: f32, light: bool) -> Vec<u32> {
    let mut pixels = vec![0u32; w as usize * hgt as usize];
    let mut bitmap = null_mut();
    let mut g = null_mut();
    if gp::GdipCreateBitmapFromScan0(
        w,
        hgt,
        w * 4,
        0xe200b,
        pixels.as_mut_ptr().cast(),
        &mut bitmap,
    ) == gp::Ok
    {
        if gp::GdipGetImageGraphicsContext(bitmap.cast(), &mut g) == gp::Ok {
            let (width, height) = ((w as f32 / s) as i32, (hgt as f32 / s) as i32);
            gp::GdipScaleWorldTransform(g, s, s, gp::MatrixOrderAppend);
            gp::GdipSetSmoothingMode(g, gp::SmoothingModeAntiAlias);
            gp::GdipSetTextRenderingHint(g, gp::TextRenderingHintAntiAlias);
            gp::GdipSetTextContrast(g, 0);
            let c = Canvas::new(g, light);
            c.sidebar(height + 1, light);
            c.rect([220, 0, width - 219, height + 1], 0, c.window);
            c.content(width, height);
            drop(c);
            gp::GdipDeleteGraphics(g);
        }
        gp::GdipDisposeImage(bitmap.cast());
    }
    pixels
}
pub(super) unsafe fn draw(h: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(h, &mut ps);
    let mut r = RECT::default();
    GetClientRect(h, &mut r);
    let (w, hgt) = (r.right, r.bottom);
    if w > 0 && hgt > 0 {
        let pixels = render(w, hgt, scale(h), shell::light());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -hgt,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        SetDIBitsToDevice(
            dc,
            0,
            0,
            w as u32,
            hgt as u32,
            0,
            0,
            0,
            hgt as u32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
    }
    EndPaint(h, &ps);
}

#[test]
fn render_categories_offscreen() {
    let _gdiplus = crate::icons::GdiPlus::start().unwrap();
    for page in 0..TABS.len() {
        PAGE.set(page);
        let light = page % 2 == 0;
        let s = if light { 1 } else { 2 };
        let pixels = unsafe { render(820 * s, 480 * s, s as f32, light) };
        let sample = |x: usize, y: usize| pixels[(y * 820 * s as usize + x) * s as usize];
        assert_eq!(
            sample(180, 36 + 40 * page),
            if light { 0xff007aff } else { 0xff0a84ff }
        );
        assert_eq!(sample(230, 10), if light { u32::MAX } else { 0xff222528 });
        assert!(
            (20..44).any(|y| (246..425).any(|x| sample(x, y) != sample(230, 10))),
            "empty heading on page {page}"
        );
    }
    PAGE.set(0);
}

#[test]
fn native_controls_follow_page_selection() {
    use windows_sys::Win32::UI::Controls::{TBM_GETRANGEMAX, TBM_GETRANGEMIN};
    let _gdiplus = crate::icons::GdiPlus::start().unwrap();
    unsafe {
        let h = create();
        assert!(!h.is_null());
        render(820, 480, 1., false);
        let tab = GetDlgItem(h, 3);
        let mut title = [0; 32];
        let n = GetWindowTextW(tab, title.as_mut_ptr(), 32);
        assert_eq!(String::from_utf16_lossy(&title[..n as usize]), "Dock");
        SendMessageW(tab, BM_CLICK, 0, 0);
        render(820, 480, 1., false);
        assert_eq!(PAGE.get(), 2);
        assert_eq!(SendMessageW(tab, BM_GETCHECK, 0, 0), 1);
        let slider = GetDlgItem(h, 9);
        assert_eq!(SendMessageW(slider, TBM_GETRANGEMIN, 0, 0), 24);
        assert_eq!(SendMessageW(slider, TBM_GETRANGEMAX, 0, 0), 96);
        assert_eq!(IsWindowEnabled(GetDlgItem(h, 14)), 0);
        let edit = GetDlgItem(h, 10);
        SendMessageW(edit, WM_SETFOCUS, 0, 0);
        SendMessageW(edit, WM_KEYDOWN, b'6' as usize, 0);
        render(820, 480, 1., false);
        let n = GetWindowTextW(edit, title.as_mut_ptr(), 32);
        assert_eq!(String::from_utf16_lossy(&title[..n as usize]), "6");
        assert_eq!(EDIT.with_borrow(Clone::clone).as_deref(), Some("6"));
        SendMessageW(edit, WM_KEYDOWN, 27, 0);
        assert!(EDIT.with_borrow(Option::is_none));
        SendMessageW(edit, WM_KEYDOWN, 9, 0);
        assert_eq!(FOCUS.get(), 1);
        SendMessageW(edit, WM_KEYDOWN, b'7' as usize, 0);
        assert!(EDIT.with_borrow(Option::is_none));
        SendMessageW(GetDlgItem(h, 1), BM_CLICK, 0, 0);
        assert_eq!(PAGE.get(), 0);
        assert!(GetDlgItem(h, 9).is_null());
        stop();
        assert_eq!(IsWindow(tab), 0);
    }
}
