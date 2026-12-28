use super::*;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows_sys::Win32::Graphics::GdiPlus::*;

const PARGB: i32 = 0xe200b;
struct Pixels {
    data: Vec<u8>,
    width: i32,
    height: i32,
}

unsafe fn extract(path: &str) -> Option<Pixels> {
    use windows::{
        core::PCWSTR,
        Win32::{
            Foundation::SIZE,
            UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY},
        },
    };
    let file = wide(path);
    let mut bitmap = null_mut();
    let mut icon = null_mut();
    if path.to_ascii_lowercase().ends_with(".exe")
        && PrivateExtractIconsW(file.as_ptr(), 0, 128, 128, &mut icon, null_mut(), 1, 0) == 1
    {
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info) != 0 {
            bitmap = info.hbmColor;
            DeleteObject(info.hbmMask);
        }
        DestroyIcon(icon);
    }
    let shell_icon = bitmap.is_null();
    if shell_icon {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(file.as_ptr()), None).ok()?;
        bitmap = factory
            .GetImage(SIZE { cx: 128, cy: 128 }, SIIGBF_ICONONLY)
            .ok()?
            .0;
    }
    let mut bm = BITMAP::default();
    GetObjectW(
        bitmap,
        size_of::<BITMAP>() as i32,
        (&mut bm as *mut BITMAP).cast(),
    );
    let (width, height) = (bm.bmWidth, bm.bmHeight);
    if !(1..=1024).contains(&width) || !(1..=1024).contains(&height) {
        DeleteObject(bitmap);
        return None;
    }
    let dc = CreateCompatibleDC(null_mut());
    let mut data = vec![0u8; (width * height * 4) as usize];
    let rows = GetDIBits(
        dc,
        bitmap,
        0,
        height as u32,
        data.as_mut_ptr().cast(),
        &mut dib(width, height),
        DIB_RGB_COLORS,
    );
    DeleteDC(dc);
    DeleteObject(bitmap);
    if rows != height {
        return None;
    }
    let pixels = data.as_chunks_mut::<4>().0;
    if pixels.iter().all(|p| p[3] == 0) {
        for p in pixels {
            p[3] = 255
        }
    } else if pixels.iter().any(|p| p[..3].iter().any(|&c| c > p[3])) {
        for p in pixels {
            for i in 0..3 {
                p[i] = (p[i] as u16 * p[3] as u16 / 255) as u8;
            }
        }
    }
    if shell_icon {
        fill_glyph(&mut data, width as usize);
    }
    Some(Pixels {
        data,
        width,
        height,
    })
}

// Monochrome packaged icons need a contrasting interior, leaving the outside clear.
fn fill_glyph(data: &mut [u8], width: usize) {
    let mut tone = None;
    let mut clear = false;
    for p in data.as_chunks::<4>().0 {
        if p[3] == 0 {
            clear = true;
        }
        if p[3] == 255 {
            if p[0] != p[1] || p[1] != p[2] || tone.is_some_and(|v| v != p[0]) {
                return;
            }
            tone = Some(p[0]);
        }
    }
    let Some(tone) = tone.filter(|_| clear) else {
        return;
    };
    let count = data.len() / 4;
    let mut outside = vec![false; count];
    let mut todo: Vec<_> = (0..count)
        .filter(|i| *i < width || *i >= count - width || i % width == 0 || i % width == width - 1)
        .collect();
    while let Some(i) = todo.pop() {
        if outside[i] || data[4 * i + 3] == 255 {
            continue;
        }
        outside[i] = true;
        if i >= width {
            todo.push(i - width)
        }
        if i + width < count {
            todo.push(i + width)
        }
        if !i.is_multiple_of(width) {
            todo.push(i - 1)
        }
        if i % width != width - 1 {
            todo.push(i + 1)
        }
    }
    for (p, exterior) in data.as_chunks_mut::<4>().0.iter_mut().zip(outside) {
        if !exterior {
            if tone < 128 {
                let a = 255 - p[3];
                for c in &mut p[..3] {
                    *c = c.saturating_add(a);
                }
            }
            p[3] = 255;
        }
    }
}
#[test]
fn glyph_fill_only_enclosed_pixels() {
    let mut data = [0u8; 5 * 5 * 4];
    for i in [7, 11, 13, 17] {
        data[4 * i + 3] = 255;
    }
    fill_glyph(&mut data, 5);
    assert_eq!(&data[48..52], &[255; 4]);
    assert_eq!(&data[..4], &[0; 4]);
}

// The scan0 backing allocation must outlive its GDI+ image.
struct Image(*mut GpImage, Option<Pixels>);
impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                GdipDisposeImage(self.0);
            }
        }
    }
}
type Loaded = (String, Option<Pixels>);
pub struct Images {
    requests: Sender<(String, String, usize)>,
    results: Receiver<Loaded>,
    cache: HashMap<String, Image>,
    search: [Image; 2],
    light: bool,
    full: Option<bool>,
}
impl Images {
    pub unsafe fn new() -> Self {
        let (requests, rx) = channel::<(String, String, usize)>();
        let (tx, results) = channel();
        std::thread::spawn(move || {
            use windows::Win32::System::Com::*;
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            while let Result::Ok((key, exe, owner)) = rx.recv() {
                let pixels = extract(&key).or_else(|| {
                    if exe.is_empty() || exe == key {
                        None
                    } else {
                        extract(&exe)
                    }
                });
                if tx.send((key, pixels)).is_err() {
                    break;
                }
                PostMessageW(owner as HWND, LOADED, 0, 0);
            }
            if com.is_ok() {
                CoUninitialize();
            }
        });
        Self {
            requests,
            results,
            cache: HashMap::new(),
            search: [Image(null_mut(), None), Image(null_mut(), None)],
            light: !crate::shell::light(),
            full: None,
        }
    }
    pub fn ready(&self, key: &str) -> bool {
        if key == SEARCH {
            !self.search[0].0.is_null()
        } else {
            self.cache.get(key).is_some_and(|v| v.1.is_some())
        }
    }
    pub unsafe fn update(&mut self, slots: &[Slot], light: bool, owner: HWND) -> bool {
        let mut changed = self.light != light;
        if changed {
            self.light = light;
            let root = std::env::var("WINDIR").unwrap_or_default();
            let folder = r"SystemApps\MicrosoftWindows.Client.Core_cw5n1h2txyewy\StartMenu\Assets\SearchIcons";
            let theme = if light { "Light" } else { "Dark" };
            self.search = ["Off", "On"].map(|state| {
                let file = wide(&format!(
                    r"{root}\{folder}\SearchIcon{state}{theme}.scale-400.png"
                ));
                let mut img = null_mut();
                GdipLoadImageFromFile(file.as_ptr(), &mut img);
                Image(img, None)
            });
        }
        self.cache.retain(|k, _| slots.iter().any(|s| &s.key == k));
        for s in slots {
            if s.key.is_empty() || s.key == SEARCH {
                continue;
            }
            let mut reload = false;
            if s.key == TRASH {
                let mut bin = SHQUERYRBINFO {
                    cbSize: size_of::<SHQUERYRBINFO>() as u32,
                    ..Default::default()
                };
                if SHQueryRecycleBinW(null(), &mut bin) == 0 {
                    let full = bin.i64NumItems != 0;
                    reload = self.full != Some(full);
                    self.full = Some(full);
                }
            }
            if reload || !self.cache.contains_key(&s.key) {
                self.cache
                    .entry(s.key.clone())
                    .or_insert(Image(null_mut(), None));
                let _ = self
                    .requests
                    .send((s.key.clone(), s.exe.clone(), owner as usize));
            }
        }
        while let Result::Ok((key, pixels)) = self.results.try_recv() {
            if let (Some(entry), Some(pixels)) = (self.cache.get_mut(&key), pixels) {
                let mut img = null_mut();
                if GdipCreateBitmapFromScan0(
                    pixels.width,
                    pixels.height,
                    pixels.width * 4,
                    PARGB,
                    pixels.data.as_ptr(),
                    &mut img,
                ) == 0
                {
                    *entry = Image(img.cast(), Some(pixels));
                    changed = true;
                }
            }
        }
        changed
    }
    pub unsafe fn draw(&self, g: *mut GpGraphics, key: &str, active: bool, [x, y, n]: [f32; 3]) {
        let (img, pad) = if key == SEARCH {
            (&self.search[active as usize], n * 0.1)
        } else if let Some(i) = self.cache.get(key) {
            (i, 0.)
        } else {
            return;
        };
        img.paint(g, x + pad, y + pad, n - 2. * pad);
    }
}
impl Image {
    unsafe fn paint(&self, g: *mut GpGraphics, x: f32, y: f32, n: f32) {
        if let Some(pixels) = &self.1 {
            let w = pixels.width as f32;
            let h = pixels.height as f32;
            // WPF clips the scaled texture on an 8x8 coverage grid at fractional edges.
            let mut brush = null_mut();
            if n * 2. >= w && GdipCreateTexture(self.0, WrapModeTileFlipXY, &mut brush) == 0 {
                GdipTranslateTextureTransform(brush, x, y, MatrixOrderPrepend);
                GdipScaleTextureTransform(brush, n / w, n / h, MatrixOrderPrepend);
                let drawn = GdipFillRectangle(g, brush.cast(), x, y, n, n);
                GdipDeleteBrush(brush.cast());
                if drawn == 0 {
                    return;
                }
            }
            if n * 2. < w {
                GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            }
            GdipDrawImageRectRect(
                g,
                self.0,
                x - n / w,
                y - n / h,
                n + 2. * n / w,
                n + 2. * n / h,
                -1.,
                -1.,
                w + 2.,
                h + 2.,
                UnitPixel,
                null(),
                0,
                null_mut(),
            );
            if n * 2. < w {
                GdipSetInterpolationMode(g, InterpolationModeBilinear);
            }
        } else if !self.0.is_null() {
            GdipDrawImageRect(g, self.0, x, y, n, n);
        }
    }
}

fn dib(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}
pub unsafe fn layer(hwnd: HWND, pos: POINT, w: i32, h: i32, paint: impl FnOnce(*mut GpGraphics)) {
    if w <= 0 || h <= 0 {
        if *TEST_UI {
            eprintln!("dock {hwnd:?} invalid layer {w}x{h}");
        }
        return;
    }
    let mut painted = false;
    let dc = CreateCompatibleDC(null_mut());
    let mut bits = null_mut();
    let b = CreateDIBSection(dc, &dib(w, h), DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !b.is_null() {
        let old = SelectObject(dc, b);
        let mut bmp = null_mut();
        let mut g = null_mut();
        if GdipCreateBitmapFromScan0(w, h, 4 * w, PARGB, bits.cast(), &mut bmp) == 0 {
            if GdipGetImageGraphicsContext(bmp.cast(), &mut g) == 0 {
                GdipGraphicsClear(g, 0);
                GdipSetSmoothingMode(g, SmoothingModeAntiAlias8x8);
                GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
                GdipSetInterpolationMode(g, InterpolationModeBilinear);
                GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
                paint(g);
                GdipDeleteGraphics(g);
                painted = UpdateLayeredWindow(
                    hwnd,
                    null_mut(),
                    &pos,
                    &SIZE { cx: w, cy: h },
                    dc,
                    &POINT::default(),
                    0,
                    &BLENDFUNCTION {
                        BlendOp: 0,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: 1,
                    },
                    ULW_ALPHA,
                ) != 0;
                if *TEST_UI && !painted {
                    eprintln!("dock {hwnd:?} UpdateLayeredWindow error={}", GetLastError());
                }
            }
            GdipDisposeImage(bmp.cast());
        }
        SelectObject(dc, old);
        DeleteObject(b);
    }
    DeleteDC(dc);
    if *TEST_UI && !painted {
        eprintln!(
            "dock {hwnd:?} failed to render {w}x{h} at ({}, {})",
            pos.x, pos.y
        );
    }
}

pub unsafe fn shape(
    g: *mut GpGraphics,
    [x, y, w, h]: [f32; 4],
    r: f32,
    color: u32,
    border: Option<(&[u32], &[f32], f32)>,
) {
    let mut fill = null_mut();
    GdipCreateSolidFill(color, &mut fill);
    if r <= 0. {
        GdipFillRectangle(g, fill.cast(), x, y, w, h);
    } else {
        let mut p = null_mut();
        GdipCreatePath(FillModeWinding, &mut p);
        let d = r * 2.;
        for (u, v, a) in [
            (x, y, 180.),
            (x + w - d, y, 270.),
            (x + w - d, y + h - d, 0.),
            (x, y + h - d, 90.),
        ] {
            GdipAddPathArc(p, u, v, d, d, a, 90.);
        }
        GdipClosePathFigure(p);
        if color != 0 {
            GdipFillPath(g, fill.cast(), p);
        }
        if let Some((colors, stops, width)) = border {
            assert_eq!(colors.len(), stops.len());
            let mut gradient = null_mut();
            let mut pen = null_mut();
            GdipCreateLineBrush(
                &PointF {
                    X: x,
                    Y: y - width / 2.,
                },
                &PointF {
                    X: x,
                    Y: y + h + width / 2.,
                },
                colors[0],
                colors[colors.len() - 1],
                WrapModeTileFlipY,
                &mut gradient,
            );
            GdipSetLinePresetBlend(
                gradient,
                colors.as_ptr(),
                stops.as_ptr(),
                colors.len() as i32,
            );
            GdipCreatePen2(gradient.cast(), width, UnitPixel, &mut pen);
            GdipDrawPath(g, pen, p);
            GdipDeletePen(pen);
            GdipDeleteBrush(gradient.cast());
        }
        GdipDeletePath(p);
    }
    GdipDeleteBrush(fill.cast());
}

pub unsafe fn label(
    g: *mut GpGraphics,
    text: &str,
    anchor: f32,
    top: f32,
    height: f32,
    tag: Option<bool>,
) {
    let s = wide(text);
    let mut family = null_mut();
    let mut font = null_mut();
    let mut fmt = null_mut();
    if GdipCreateFontFamilyFromName(w!("Segoe UI"), null_mut(), &mut family) != 0 {
        GdipGetGenericFontFamilySansSerif(&mut family);
    }
    let style = if tag.is_some() {
        FontStyleRegular
    } else {
        FontStyleBold
    };
    GdipCreateFont(
        family,
        height * if tag.is_some() { 13. / 24. } else { 0.62 },
        style,
        UnitPixel,
        &mut font,
    );
    GdipStringFormatGetGenericTypographic(&mut fmt);
    GdipSetStringFormatFlags(
        fmt,
        StringFormatFlagsNoWrap | StringFormatFlagsNoClip | StringFormatFlagsNoFitBlackBox,
    );
    GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
    GdipSetStringFormatAlign(fmt, StringAlignmentCenter);
    GdipSetStringFormatLineAlign(fmt, StringAlignmentCenter);
    let mut bounds = RectF::default();
    GdipMeasureString(
        g,
        s.as_ptr(),
        -1,
        font,
        &RectF::default(),
        fmt,
        &mut bounds,
        null_mut(),
        null_mut(),
    );
    let width = (bounds.Width + height * if tag.is_some() { 1. } else { 0.5 }).max(height);
    let cx = if tag.is_some() {
        anchor
    } else {
        anchor - width / 2.
    };
    let mut fg = 0xffffffff;
    if let Some(light) = tag {
        let dpi = height / 24.;
        let height = bounds.Height + 6. * dpi;
        let top = top + (24. * dpi - height) / 2.;
        if light {
            fg = 0xff000000;
        }
        let bg = if light { 0xf2f6f6f6 } else { 0xf22b2b2b };
        let border = if light { 0x22000000 } else { 0xff3d4040 };
        let mut b = null_mut();
        GdipCreateSolidFill(bg, &mut b);
        let mut path = null_mut();
        let mut pen = null_mut();
        GdipCreatePath(FillModeWinding, &mut path);
        GdipAddPathArc(
            path,
            cx + width / 2. - height,
            top,
            height,
            height,
            270.,
            180.,
        );
        let bottom = top + height;
        let tip = bottom + 6. * dpi;
        let half_arrow = dpi * 48. / 7.;
        GdipAddPathLine(path, cx + half_arrow, bottom, cx, tip);
        GdipAddPathLine(path, cx, tip, cx - half_arrow, bottom);
        GdipAddPathArc(path, cx - width / 2., top, height, height, 90., 180.);
        GdipClosePathFigure(path);
        GdipFillPath(g, b.cast(), path);
        GdipCreatePen1(border, dpi, UnitPixel, &mut pen);
        GdipDrawPath(g, pen, path);
        GdipDeletePen(pen);
        GdipDeletePath(path);
        GdipDeleteBrush(b.cast());
    } else {
        shape(
            g,
            [cx - width / 2., top, width, height],
            height / 2.,
            0xffea4b45,
            None,
        );
    }
    let mut b = null_mut();
    GdipCreateSolidFill(fg, &mut b);
    let mut layout = RectF {
        X: cx - width / 2.,
        Y: top,
        Width: width,
        Height: height,
    };
    if tag.is_none() && !text.is_empty() {
        let mut path = null_mut();
        GdipCreatePath(FillModeWinding, &mut path);
        if GdipAddPathString(
            path,
            s.as_ptr(),
            -1,
            family,
            style,
            height * 0.62,
            &layout,
            fmt,
        ) == 0
            && GdipGetPathWorldBounds(path, &mut bounds, null(), null()) == 0
        {
            layout.Y += top + height / 2. - bounds.Y - bounds.Height / 2.;
        }
        GdipDeletePath(path);
    }
    GdipDrawString(g, s.as_ptr(), -1, font, &layout, fmt, b.cast());
    GdipDeleteBrush(b.cast());
    GdipDeleteStringFormat(fmt);
    GdipDeleteFont(font);
    GdipDeleteFontFamily(family);
}

#[test]
fn fractional_icon_edges_tag_width_and_badge_alignment() {
    let _gdi = crate::icons::GdiPlus::start().expect("GDI+");
    let mut pixels = vec![0u32; 320 * 80];
    unsafe {
        let mut bitmap = null_mut();
        let mut graphics = null_mut();
        assert_eq!(
            GdipCreateBitmapFromScan0(
                320,
                80,
                1280,
                PARGB,
                pixels.as_mut_ptr().cast(),
                &mut bitmap
            ),
            0
        );
        assert_eq!(GdipGetImageGraphicsContext(bitmap.cast(), &mut graphics), 0);
        GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias8x8);
        GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
        GdipSetInterpolationMode(graphics, InterpolationModeBilinear);
        let src = Pixels {
            data: vec![255; 4 * 16 * 16],
            width: 16,
            height: 16,
        };
        let mut icon = null_mut();
        assert_eq!(
            GdipCreateBitmapFromScan0(16, 16, 64, PARGB, src.data.as_ptr(), &mut icon),
            0
        );
        Image(icon.cast(), Some(src)).paint(graphics, 10.25, 60.558, 14.5);
        label(graphics, "Claude", 160., 1.125, 54., Some(true));
        label(graphics, "99+", 80., 8., 40., None);
        label(graphics, "1", 312., 8., 42.75, None);
        GdipDeleteGraphics(graphics);
        GdipDisposeImage(bitmap.cast());
    }
    assert_eq!(pixels[0], 0);
    assert_eq!(pixels[66 * 320 + 10] >> 24, 191);
    assert_eq!(pixels[66 * 320 + 24] >> 24, 191);
    assert_eq!(pixels[60 * 320 + 16] >> 24, 96);
    assert_eq!(pixels[75 * 320 + 16] >> 24, 32);
    let line = &pixels[28 * 320..29 * 320];
    let width = line[80..240].iter().filter(|&&p| p >> 24 > 128).count();
    assert!((143..=145).contains(&width), "Claude tag width {width}");
    assert!(line[23] != 0 && line[79] != 0 && line[81] == 0);
    assert!(line[267] == 0 && line[271] != 0 && line[311] != 0 && line[313] == 0);
    assert!(
        pixels
            .iter()
            .filter(|&&p| p >> 24 == 255 && p & 0xffffff < 0x444444)
            .count()
            > 30
    );
    assert!(pixels[62 * 320 + 160] >> 24 > 160);
}
