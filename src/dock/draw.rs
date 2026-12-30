use super::*;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use windows_sys::Win32::Graphics::GdiPlus::*;

const PARGB: i32 = 0xe200b;
struct Pixels {
    data: Vec<u8>,
    width: i32,
    height: i32,
}

impl Pixels {
    // GDI+ path clipping has binary edges. Mask the premultiplied source before scaling.
    fn round_corners(&mut self, [x, y, w, h]: [f32; 4]) {
        let radius = w.max(h) / 4.;
        let width = self.width as usize;
        for (i, p) in self.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let dx = ((i % width) as f32 + 0.5 - x - w / 2.).abs() - radius;
            let dy = ((i / width) as f32 + 0.5 - y - h / 2.).abs() - radius;
            if dx > 0. && dy > 0. {
                let coverage = (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0., 1.);
                for c in p {
                    *c = (*c as f32 * coverage).round() as u8;
                }
            }
        }
    }

    fn artwork(&self) -> ([f32; 4], bool) {
        let (mut left, mut top, mut right, mut bottom) = (self.width, self.height, 0, 0);
        let mut solid = 0;
        for (i, p) in self.data.as_chunks::<4>().0.iter().enumerate() {
            if p[3] < 32 {
                continue;
            }
            let (x, y) = (i as i32 % self.width, i as i32 / self.width);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
            solid += i32::from(p[3] >= 192);
        }
        if right == 0 {
            return ([0., 0., self.width as f32, self.height as f32], false);
        }
        let (w, h) = (right - left, bottom - top);
        let tile = solid * 100 < 86 * w.max(h).pow(2);
        ([left as f32, top as f32, w as f32, h as f32], tile)
    }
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
        && PrivateExtractIconsW(file.as_ptr(), 0, 256, 256, &mut icon, null_mut(), 1, 0) == 1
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
            .GetImage(SIZE { cx: 256, cy: 256 }, SIIGBF_ICONONLY)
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
    // Pure white glyphs disappear against the white tile.
    if data
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| p[..3].iter().all(|&c| c == p[3]))
    {
        for p in data.as_chunks_mut::<4>().0 {
            let tone = p[3] / 6;
            p[..3].fill(tone);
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
enum Request {
    Icon(String, String, usize),
    CheckBin,
}
enum Loaded {
    Names(HashMap<String, String>),
    Icon(String, Option<(Pixels, [f32; 4], bool)>, bool),
    Missing(String),
    Bin(Option<bool>),
}
pub struct Images {
    pub(super) names: HashMap<String, String>,
    requests: Sender<Request>,
    results: Receiver<Loaded>,
    changed: bool,
    cache: HashMap<String, Image>,
    search: [Image; 2],
    light: bool,
    full: Option<bool>,
    next_bin: Option<Instant>,
    retries: HashMap<String, Instant>,
}
impl Images {
    pub unsafe fn new() -> Self {
        let (requests, rx) = channel();
        let (tx, results) = channel();
        std::thread::spawn(move || {
            use windows::Win32::System::Com::*;
            let mut names_loaded = false;
            while let Result::Ok(first) = rx.recv() {
                // Release the shell apartment between batches while the worker is idle.
                let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let mut notify = None;
                for request in std::iter::once(first).chain(rx.try_iter()) {
                    let Request::Icon(key, exe, owner) = request else {
                        let mut bin = SHQUERYRBINFO {
                            cbSize: size_of::<SHQUERYRBINFO>() as u32,
                            ..Default::default()
                        };
                        let full = (SHQueryRecycleBinW(null(), &mut bin) == 0)
                            .then_some(bin.i64NumItems != 0);
                        if tx.send(Loaded::Bin(full)).is_err() {
                            break;
                        }
                        continue;
                    };
                    notify = Some(owner);
                    let path = std::path::Path::new(&key);
                    if exe.is_empty()
                        && path.is_absolute()
                        && path.try_exists().is_ok_and(|exists| !exists)
                    {
                        if tx.send(Loaded::Missing(key)).is_err() {
                            break;
                        }
                        continue;
                    }
                    let pixels = extract(&key).or_else(|| {
                        if exe.is_empty() || exe == key {
                            None
                        } else {
                            extract(&exe)
                        }
                    });
                    let native = key == TRASH
                        || filename(&key) == "explorer.exe"
                        || filename(&exe) == "explorer.exe"
                        || path.is_dir();
                    let pixels = pixels.map(|mut pixels| {
                        let (bounds, sparse) = pixels.artwork();
                        if !native && !sparse {
                            pixels.round_corners(bounds);
                        }
                        (pixels, bounds, sparse)
                    });
                    if tx.send(Loaded::Icon(key, pixels, native)).is_err() {
                        break;
                    }
                    PostMessageW(owner as HWND, LOADED, 0, 0);
                }
                if com.is_ok() {
                    if let Some(owner) = notify.filter(|_| !names_loaded) {
                        let _ = tx.send(Loaded::Names(names::load()));
                        names_loaded = true;
                        PostMessageW(owner as HWND, LOADED, 0, 0);
                    }
                    CoUninitialize();
                }
            }
        });
        Self {
            names: HashMap::new(),
            requests,
            results,
            changed: false,
            cache: HashMap::new(),
            search: [Image(null_mut(), None), Image(null_mut(), None)],
            light: !crate::shell::light(),
            full: None,
            next_bin: Some(Instant::now()),
            retries: HashMap::new(),
        }
    }
    pub fn ready(&self, key: &str) -> bool {
        if key == SEARCH {
            !self.search[0].0.is_null()
        } else {
            self.cache.get(key).is_some_and(|v| !v.0.is_null())
        }
    }
    pub unsafe fn update(&mut self, slots: &[Slot], light: bool, owner: HWND) -> bool {
        if self.light != light {
            self.changed = true;
            self.light = light;
            let root = std::env::var("WINDIR").unwrap_or_default();
            let folder = r"SystemApps\MicrosoftWindows.Client.Core_cw5n1h2txyewy\StartMenu\Assets\SearchIcons";
            self.search = ["Off", "On"].map(|state| {
                let file = wide(&format!(
                    r"{root}\{folder}\SearchIcon{state}Light.scale-400.png"
                ));
                let mut img = null_mut();
                GdipLoadImageFromFile(file.as_ptr(), &mut img);
                Image(img, None).styled(false, [21., 20., 86., 86.], true)
            });
        }
        self.cache.retain(|k, _| slots.iter().any(|s| &s.key == k));
        self.retries.retain(|k, _| self.cache.contains_key(k));
        self.collect_loaded();
        let now = Instant::now();
        for s in slots {
            if s.key.is_empty() || s.key == SEARCH {
                continue;
            }
            if !self.cache.contains_key(&s.key)
                || self.retries.get(&s.key).is_some_and(|at| now >= *at)
            {
                self.retries.remove(&s.key);
                self.cache
                    .entry(s.key.clone())
                    .or_insert(Image(null_mut(), None));
                let _ =
                    self.requests
                        .send(Request::Icon(s.key.clone(), s.exe.clone(), owner as usize));
            }
            if s.key == TRASH && self.next_bin.is_some_and(|at| now >= at) {
                self.next_bin = None;
                let _ = self.requests.send(Request::CheckBin);
            }
        }
        std::mem::take(&mut self.changed)
    }
    pub(super) unsafe fn collect_loaded(&mut self) {
        while let Result::Ok(result) = self.results.try_recv() {
            let (key, pixels, native) = match result {
                Loaded::Names(names) => {
                    self.names = names;
                    continue;
                }
                Loaded::Missing(key) => {
                    self.retries
                        .insert(key, Instant::now() + Duration::from_secs(10));
                    continue;
                }
                Loaded::Bin(full) => {
                    self.next_bin = Some(Instant::now() + Duration::from_secs(4));
                    if let Some(full) = full {
                        if self.full.replace(full).is_some_and(|old| old != full) {
                            self.retries.insert(TRASH.into(), Instant::now());
                        }
                    }
                    continue;
                }
                Loaded::Icon(key, pixels, native) => (key, pixels, native),
            };
            let Some(entry) = self.cache.get_mut(&key) else {
                continue;
            };
            if let Some((pixels, bounds, sparse)) = pixels {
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
                    *entry = Image(img.cast(), Some(pixels)).styled(native, bounds, sparse);
                    self.changed = true;
                    continue;
                }
            }
            if entry.0.is_null() {
                let mut bitmap = null_mut();
                if GdipCreateBitmapFromHICON(LoadIconW(null_mut(), IDI_APPLICATION), &mut bitmap)
                    == 0
                {
                    *entry = Image(bitmap.cast(), None).styled(false, [18., 17., 92., 92.], true);
                    self.changed = true;
                }
            }
            self.retries
                .insert(key, Instant::now() + Duration::from_secs(10));
        }
    }
    pub unsafe fn draw(&self, g: *mut GpGraphics, key: &str, active: bool, [x, y, n]: [f32; 3]) {
        let img = if key == SEARCH {
            &self.search[active as usize]
        } else if let Some(i) = self.cache.get(key) {
            i
        } else {
            return;
        };
        let unit = n / 116.;
        img.paint(g, x - 6. * unit, y - 5. * unit, 128. * unit);
    }
}
impl Image {
    // Bake the tile and shadow once so magnification only scales one bitmap.
    unsafe fn styled(self, native: bool, bounds: [f32; 4], sparse: bool) -> Self {
        if self.0.is_null() {
            return self;
        }
        let mut output = Pixels {
            data: vec![0; 128 * 128 * 4],
            width: 128,
            height: 128,
        };
        let mut bitmap = null_mut();
        if GdipCreateBitmapFromScan0(128, 128, 512, PARGB, output.data.as_mut_ptr(), &mut bitmap)
            != 0
        {
            return self;
        }
        let mut g = null_mut();
        if GdipGetImageGraphicsContext(bitmap.cast(), &mut g) != 0 {
            GdipDisposeImage(bitmap.cast());
            return self;
        }
        let (bounds, tile) = if let Some(pixels) = &self.1 {
            let [x, y, w, h] = bounds;
            let tile = sparse && !native;
            let scale = if tile { 93. } else { 116. } / w.max(h);
            (
                [
                    64. - (x + w / 2.) * scale,
                    63. - (y + h / 2.) * scale,
                    pixels.width as f32 * scale,
                    pixels.height as f32 * scale,
                ],
                tile,
            )
        } else {
            (bounds, true)
        };
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias8x8);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        if !native {
            for spread in 0..4 {
                let s = spread as f32;
                let size = 116. + 2. * s;
                shape(g, [6. - s, 7. - s, size, size], 29. + s, 0x0b000000, None);
            }
        }
        if tile {
            shape(g, [6., 5., 116., 116.], 29., 0xffffffff, None);
        }
        let [x, y, w, h] = bounds;
        let status = GdipDrawImageRect(g, self.0, x, y, w, h);
        if !native {
            shape(
                g,
                [6.75, 5.75, 114.5, 114.5],
                28.25,
                0,
                Some((
                    &[0x48ffffff, 0x12ffffff, 0x09000000, 0x25ffffff],
                    &[0., 0.18, 0.8, 1.],
                    1.5,
                )),
            );
        }
        GdipDeleteGraphics(g);
        if status != 0 {
            GdipDisposeImage(bitmap.cast());
            return self;
        }
        Image(bitmap.cast(), Some(output))
    }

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
pub unsafe fn layer(
    hwnd: HWND,
    pos: POINT,
    w: i32,
    h: i32,
    paint: impl FnOnce(*mut GpGraphics),
) -> bool {
    if w <= 0 || h <= 0 {
        if *TEST_UI {
            eprintln!("dock {hwnd:?} invalid layer {w}x{h}");
        }
        return false;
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
    painted
}

unsafe fn rounded_path([x, y, w, h]: [f32; 4], r: f32) -> *mut GpPath {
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
    p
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
        let p = rounded_path([x, y, w, h], r);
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

pub unsafe fn label(g: *mut GpGraphics, text: &str, cx: f32, top: f32, height: f32, light: bool) {
    let s = wide(text);
    let mut family = null_mut();
    let mut font = null_mut();
    let mut fmt = null_mut();
    if GdipCreateFontFamilyFromName(w!("Segoe UI"), null_mut(), &mut family) != 0 {
        GdipGetGenericFontFamilySansSerif(&mut family);
    }
    let size = height * (13. / 24.);
    GdipCreateFont(family, size, FontStyleRegular, UnitPixel, &mut font);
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
    let width = (bounds.Width + height).max(height);
    let fg = if light { 0xff000000 } else { 0xffffffff };
    {
        let dpi = height / 24.;
        let height = bounds.Height + 6. * dpi;
        let top = top + (24. * dpi - height) / 2.;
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
    }
    let mut b = null_mut();
    GdipCreateSolidFill(fg, &mut b);
    let layout = RectF {
        X: cx - width / 2.,
        Y: top,
        Width: width,
        Height: height,
    };
    GdipDrawString(g, s.as_ptr(), -1, font, &layout, fmt, b.cast());
    GdipDeleteBrush(b.cast());
    GdipDeleteStringFormat(fmt);
    GdipDeleteFont(font);
    GdipDeleteFontFamily(family);
}

#[test]
fn failed_icons_retry_once_after_delay_and_bin_checks_do_not_queue() {
    use std::result::Result::Ok;
    let _gdi = crate::icons::GdiPlus::start().unwrap();
    unsafe {
        let mut images = Images::new();
        let (requests, rx) = channel();
        let (tx, results) = channel();
        images.requests = requests;
        images.results = results;
        let slots = [Slot::new("app", "App"), Slot::new(TRASH, "Bin")];
        images.update(&slots, images.light, null_mut());
        assert!(matches!(rx.try_recv(), Ok(Request::Icon(k, _, _)) if k == "app"));
        assert!(matches!(rx.try_recv(), Ok(Request::Icon(k, _, _)) if k == TRASH));
        assert!(matches!(rx.try_recv(), Ok(Request::CheckBin)));
        tx.send(Loaded::Icon("app".into(), None, false)).unwrap();
        images.update(&slots, images.light, null_mut());
        assert!(images.ready("app"));
        assert!(rx.try_recv().is_err());
        *images.retries.get_mut("app").unwrap() = Instant::now();
        images.update(&slots, images.light, null_mut());
        images.update(&slots, images.light, null_mut());
        assert!(matches!(rx.try_recv(), Ok(Request::Icon(k, _, _)) if k == "app"));
        assert!(rx.try_recv().is_err());
        tx.send(Loaded::Bin(Some(false))).unwrap();
        images.update(&slots, images.light, null_mut());
        assert!(rx.try_recv().is_err());
        images.next_bin = Some(Instant::now());
        images.update(&slots, images.light, null_mut());
        assert!(matches!(rx.try_recv(), Ok(Request::CheckBin)));
        tx.send(Loaded::Bin(Some(true))).unwrap();
        images.update(&slots, images.light, null_mut());
        assert!(matches!(rx.try_recv(), Ok(Request::Icon(k, _, _)) if k == TRASH));
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn missing_pinned_executable_is_hidden_until_retry() {
    let _gdi = crate::icons::GdiPlus::start().unwrap();
    let path = std::env::temp_dir().join(format!("mindows-missing-{}.exe", std::process::id()));
    assert!(!path.exists());
    let key = path.to_str().unwrap();
    unsafe {
        let mut images = Images::new();
        let slots = [Slot::new(key, "Missing")];
        images.update(&slots, images.light, null_mut());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !images.retries.contains_key(key) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            images.collect_loaded();
        }
        assert!(images.retries.contains_key(key));
        assert!(!images.ready(key));
    }
}

#[test]
fn loaded_icons_shrink_before_the_next_layout_and_trigger_one_redraw() {
    let _gdi = crate::icons::GdiPlus::start().unwrap();
    unsafe {
        let mut images = Images::new();
        let (tx, rx) = channel();
        images.results = rx;
        let slots = [Slot::new("app", "App")];
        images.cache.insert("app".into(), Image(null_mut(), None));
        let pixels = Pixels {
            data: vec![255; 256 * 256 * 4],
            width: 256,
            height: 256,
        };
        tx.send(Loaded::Icon(
            "app".into(),
            Some((pixels, [0., 0., 256., 256.], false)),
            false,
        ))
        .unwrap();
        images.collect_loaded();
        assert_eq!(
            images.cache["app"].1.as_ref().unwrap().data.len(),
            128 * 128 * 4
        );
        assert!(images.update(&slots, images.light, null_mut()));
        assert!(!images.update(&slots, images.light, null_mut()));
    }
}

#[test]
fn square_artwork_keeps_its_color_with_rounded_corners() {
    let _gdi = crate::icons::GdiPlus::start().expect("GDI+");
    let mut src = Pixels {
        data: [0, 120, 255, 255].repeat(64 * 64),
        width: 64,
        height: 64,
    };
    let (bounds, sparse) = src.artwork();
    src.round_corners(bounds);
    assert!(src
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| (1..255).contains(&p[3])));
    unsafe {
        let mut icon = null_mut();
        assert_eq!(
            GdipCreateBitmapFromScan0(64, 64, 256, PARGB, src.data.as_ptr(), &mut icon),
            0
        );
        let styled = Image(icon.cast(), Some(src)).styled(false, bounds, sparse);
        let data = &styled.1.as_ref().unwrap().data;
        let center = (64 * 128 + 64) * 4;
        assert_eq!(&data[center..center + 4], &[0, 120, 255, 255]);
        assert!(data[(7 * 128 + 8) * 4 + 3] < 32);
    }
}

#[test]
fn artwork_ignores_padding_and_distinguishes_sparse_icons() {
    let mut pixels = Pixels {
        data: vec![0; 16 * 12 * 4],
        width: 16,
        height: 12,
    };
    for y in 2..10 {
        for x in 5..13 {
            pixels.data[(y * 16 + x) * 4 + 3] = 255;
        }
    }
    pixels.data[3] = 12;
    assert_eq!(pixels.artwork(), ([5., 2., 8., 8.], false));
    pixels.data[4 * 16 * 4..7 * 16 * 4].fill(0);
    assert_eq!(pixels.artwork(), ([5., 2., 8., 8.], true));
}

#[test]
fn fractional_icon_edges_and_tag_width() {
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
        label(graphics, "Claude", 160., 1.125, 54., true);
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
    assert!(
        pixels
            .iter()
            .filter(|&&p| p >> 24 == 255 && p & 0xffffff < 0x444444)
            .count()
            > 30
    );
    assert!(pixels[62 * 320 + 160] >> 24 > 160);
}
