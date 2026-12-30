use super::*;
use windows_sys::Win32::Graphics::GdiPlus::*;
fn argb(c: u32) -> u32 {
    0xff000000 | (c & 255) << 16 | (c & 0xff00) | (c >> 16 & 255)
}
unsafe fn graphics(dc: HDC) -> *mut GpGraphics {
    let mut g = null_mut();
    GdipCreateFromHDC(dc, &mut g);
    if !g.is_null() {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    }
    g
}

unsafe fn rounded(path: *mut GpPath, x: f32, y: f32, w: f32, h: f32, radius: f32) {
    let d = radius * 2.;
    for (u, v, a) in [
        (x, y, 180.),
        (x + w - d, y, 270.),
        (x + w - d, y + h - d, 0.),
        (x, y + h - d, 90.),
    ] {
        GdipAddPathArc(path, u, v, d, d, a, 90.);
    }
    GdipClosePathFigure(path);
}

pub(super) unsafe fn pill(dc: HDC, r: RECT, color: u32) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias8x8);
    let (mut path, mut brush) = (null_mut(), null_mut());
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipCreateSolidFill(argb(color), &mut brush);
    let w = (r.right - r.left) as f32;
    let h = (r.bottom - r.top) as f32;
    rounded(path, r.left as f32, r.top as f32, w, h, w.min(h) / 2.);
    GdipFillPath(g, brush.cast(), path);
    GdipDeleteBrush(brush.cast());
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn mindows(dc: HDC, height: i32) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    // MenuBarWindow.xaml uses a 256-unit vector canvas inside an 18 DIP Viewbox.
    let scale = height as f32 / super::HEIGHT as f32;
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    GdipTranslateWorldTransform(g, 18. * scale, 6. * scale, MatrixOrderPrepend);
    let unit = 18. * scale / 256.;
    GdipScaleWorldTransform(g, unit, unit, MatrixOrderPrepend);
    let mut path = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    let tile = |x, y, n, radius, top, bottom| {
        GdipResetPath(path);
        rounded(path, x, y, n, n, radius);
        let mut brush = null_mut();
        GdipCreateLineBrushFromRect(
            &RectF {
                X: x,
                Y: y,
                Width: n,
                Height: n,
            },
            top,
            bottom,
            LinearGradientModeVertical,
            WrapModeTileFlipY,
            &mut brush,
        );
        GdipFillPath(g, brush.cast(), path);
        GdipDeleteBrush(brush.cast());
    };
    tile(5., 5., 246., 64., 0xff29384f, 0xff151d2d);
    for y in [46., 133.] {
        tile(46., y, 77., 24., 0xff65d0fe, 0xff2090f1);
        tile(133., y, 77., 24., 0xfffdfdfe, 0xffe2eaf2);
    }
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn status(
    dc: HDC,
    center: f32,
    height: i32,
    fg: u32,
    bg: u32,
    bars: Option<u8>,
    volume: bool,
) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    let scale = height as f32 / super::HEIGHT as f32;
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    GdipTranslateWorldTransform(g, center, height as f32 / 2., MatrixOrderPrepend);
    GdipScaleWorldTransform(g, scale, scale, MatrixOrderPrepend);
    let mut brush = null_mut();
    let mut pen = null_mut();
    GdipCreateSolidFill(argb(fg), &mut brush);
    GdipCreatePen1(argb(fg), 1.6, UnitWorld, &mut pen);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    if volume || bars.is_some() {
        let (sx, sy, mid) = if volume {
            (0.96, 1., 10.9)
        } else {
            (0.76, 0.76, 10.5)
        };
        GdipScaleWorldTransform(g, sx, sy, MatrixOrderPrepend);
        GdipTranslateWorldTransform(g, -mid, -7.5, MatrixOrderPrepend);
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        let draw = |data: &str, width: f32, active: bool| {
            GdipResetPath(path);
            if path_data(data, path).is_none() {
                return;
            }
            let c = if active {
                fg
            } else {
                ((fg & 255) * 3 + (bg & 255) * 7) / 10 * 0x10101
            };
            if width == 0. {
                GdipSetSolidFillColor(brush, argb(c));
                GdipFillPath(g, brush.cast(), path);
            } else {
                GdipSetPenColor(pen, argb(c));
                GdipSetPenWidth(pen, width);
                GdipDrawPath(g, pen, path);
            }
        };
        if volume {
            if bars.is_none() {
                GdipTranslateWorldTransform(g, 3., 0., MatrixOrderPrepend);
            }
            draw(
                "M.3 5.6 C.3 4.8 .7 4.4 1.5 4.4 L4.25 4.4 7.6 1.3
                 C8.5 .5 9.55 .8 9.55 2 L9.55 13 C9.55 14.2 8.5 14.5 7.6 13.7
                 L4.25 10.6 1.5 10.6 C.7 10.6 .3 10.2 .3 9.4 Z",
                0.,
                true,
            );
            if let Some(waves) = bars {
                draw("M12 4.8 C13.4 6.3 13.4 8.7 12 10.2", 1.55, waves >= 1);
                draw("M15.3 2.8 C17.4 5.3 17.4 9.7 15.3 12.2", 1.55, waves >= 2);
                draw("M18.3 1 C21.4 4.6 21.4 10.4 18.3 14", 1.55, waves >= 3);
            } else {
                GdipSetPenColor(pen, argb(bg));
                GdipSetPenWidth(pen, 3.2);
                GdipDrawLine(g, pen, 1., 0.9, 14.2, 14.1);
                draw("M1 .9 L14.2 14.1", 1.6, true);
            }
        } else {
            let signal = bars.unwrap_or_default();
            draw(
                "M.45 4.35 C5.6 -1.3 15.4 -1.3 20.55 4.35
                 C20.8 4.6 20.8 4.9 20.55 5.15 L19.35 6.35
                 C19.15 6.55 18.95 6.55 18.75 6.3 C14.5 1.6 6.5 1.6 2.25 6.3
                 C2.05 6.55 1.85 6.55 1.65 6.35 L.45 5.15 C.2 4.9 .2 4.6 .45 4.35 Z",
                0.,
                signal >= 3,
            );
            draw(
                "M4 8 C7.15 4.35 13.85 4.35 17 8 C17.2 8.25 17.2 8.5 17 8.7
                 L15.7 10 C15.5 10.2 15.3 10.2 15.1 9.95 C12.9 7.3 8.1 7.3 5.9 9.95
                 C5.7 10.2 5.5 10.2 5.3 10 L4 8.7 C3.8 8.5 3.8 8.25 4 8 Z",
                0.,
                signal >= 2,
            );
            draw(
                "M7.7 11.6 C9 10 12 10 13.3 11.6 C13.55 11.9 13.55 12.15 13.3 12.4
                 L11 14.7 C10.7 15 10.3 15 10 14.7 L7.7 12.4 C7.45 12.15 7.45 11.9 7.7 11.6 Z",
                0.,
                signal >= 1,
            );
        }
        GdipDeletePath(path);
    } else {
        GdipTranslateWorldTransform(g, -9.25, -14., MatrixOrderPrepend);
        for x in [5.75, 9.25, 12.75] {
            GdipFillEllipse(g, brush.cast(), x - 1., 13., 2., 2.);
        }
        for (a, b) in [(4.75, 0.8), (13.75, 17.7)] {
            GdipDrawLine(g, pen, a, 9.8, b, 14.);
            GdipDrawLine(g, pen, b, 14., a, 18.2);
        }
    }
    GdipDeletePen(pen);
    GdipDeleteBrush(brush.cast());
    GdipDeleteGraphics(g);
}

fn number(s: &mut &str) -> Option<f32> {
    *s = s.trim_start_matches([',', ' ', '\t', '\n', '\r']);
    let mut end = 0;
    let mut dot = false;
    for b in s.bytes() {
        match b {
            b'0'..=b'9' => {}
            b'-' | b'+' if end == 0 => {}
            b'.' if !dot => dot = true,
            _ => break,
        }
        end += 1;
    }
    let n = s[..end].parse::<f32>().ok().filter(|n| n.abs() < 1e6)?;
    *s = &s[end..];
    Some(n)
}
// Convert endpoint SVG arcs to unit-circle segments, then rotate and scale their cubic controls.
unsafe fn arc(
    path: *mut GpPath,
    s: &mut &str,
    (x, y): (f32, f32),
    (dx, dy): (f32, f32),
) -> Option<(f32, f32)> {
    let mut rx = number(s)?.abs();
    let mut ry = number(s)?.abs();
    let (sin, cos) = number(s)?.to_radians().sin_cos();
    let flag = |s: &mut &str| {
        *s = s.trim_start_matches([',', ' ', '\t', '\n', '\r']);
        let b = *s.as_bytes().first()?;
        if !matches!(b, b'0' | b'1') {
            return None;
        }
        *s = &s[1..];
        Some(b == b'1')
    };
    let large = flag(s)?;
    let sweep = flag(s)?;
    let end = (number(s)? + dx, number(s)? + dy);
    if end == (x, y) {
        return Some(end);
    }
    let (u, v) = end;
    if rx == 0. || ry == 0. {
        GdipAddPathLine(path, x, y, u, v);
        return Some(end);
    }
    let (mut a, mut b) = (
        ((x - u) * cos + (y - v) * sin) / (2. * rx),
        ((y - v) * cos - (x - u) * sin) / (2. * ry),
    );
    let length = a.hypot(b);
    if !length.is_finite() || length == 0. {
        return None;
    }
    if length > 1. {
        rx *= length;
        ry *= length;
        a /= length;
        b /= length;
    }
    let k = (1. - length * length).max(0.).sqrt() / length * if large == sweep { -1. } else { 1. };
    let (cx, cy) = (k * b, -k * a);
    let start = (b - cy).atan2(a - cx);
    let mut delta = (-b - cy).atan2(-a - cx) - start;
    if sweep && delta < 0. {
        delta += std::f32::consts::TAU
    }
    if !sweep && delta > 0. {
        delta -= std::f32::consts::TAU
    }
    let steps = (delta.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.) as i32;
    let step = delta / steps as f32;
    let tangent = (step / 4.).tan() * (4. / 3.);
    let point = |angle: f32, offset: f32| {
        let (p, q) = angle.sin_cos();
        let (a, b) = (rx * (cx + q - offset * p), ry * (cy + p + offset * q));
        (
            (x + u) / 2. + cos * a - sin * b,
            (y + v) / 2. + sin * a + cos * b,
        )
    };
    let mut from = (x, y);
    for i in 0..steps {
        let angle = start + i as f32 * step;
        let c = point(angle, tangent);
        let d = point(angle + step, -tangent);
        let to = if i + 1 == steps {
            end
        } else {
            point(angle + step, 0.)
        };
        if GdipAddPathBezier(path, from.0, from.1, c.0, c.1, d.0, d.1, to.0, to.1) != 0 {
            return None;
        }
        from = to;
    }
    Some(end)
}
unsafe fn path_data(mut s: &str, path: *mut GpPath) -> Option<()> {
    let (mut x, mut y, mut start, mut cmd) = (0., 0., (0., 0.), b' ');
    while !s.trim().is_empty() {
        s = s.trim_start_matches([',', ' ', '\t', '\n', '\r']);
        let b = *s.as_bytes().first()?;
        if b.is_ascii_alphabetic() {
            cmd = b;
            s = &s[1..];
        }
        let (dx, dy) = if cmd.is_ascii_lowercase() {
            (x, y)
        } else {
            (0., 0.)
        };
        match cmd.to_ascii_uppercase() {
            b'F' => {
                GdipSetPathFillMode(
                    path,
                    if number(&mut s)? == 0. {
                        FillModeAlternate
                    } else {
                        FillModeWinding
                    },
                );
                cmd = 0;
            }
            b'M' => {
                x = number(&mut s)? + dx;
                y = number(&mut s)? + dy;
                start = (x, y);
                GdipStartPathFigure(path);
                cmd = if cmd == b'm' { b'l' } else { b'L' };
            }
            b'Z' => {
                GdipClosePathFigure(path);
                (x, y) = start;
                cmd = 0;
            }
            b'C' => {
                let (a, b, c, d, u, v) = (
                    number(&mut s)? + dx,
                    number(&mut s)? + dy,
                    number(&mut s)? + dx,
                    number(&mut s)? + dy,
                    number(&mut s)? + dx,
                    number(&mut s)? + dy,
                );
                GdipAddPathBezier(path, x, y, a, b, c, d, u, v);
                (x, y) = (u, v);
            }
            b'A' => (x, y) = arc(path, &mut s, (x, y), (dx, dy))?,
            b'L' | b'H' | b'V' => {
                let op = cmd.to_ascii_uppercase();
                let u = if op == b'V' { x } else { number(&mut s)? + dx };
                let v = if op == b'H' { y } else { number(&mut s)? + dy };
                GdipAddPathLine(path, x, y, u, v);
                (x, y) = (u, v);
            }
            _ => return None,
        }
    }
    Some(())
}
pub(super) unsafe fn draw(dc: HDC, data: &str, x: i32, y: i32, n: i32, c: u32) -> bool {
    let g = graphics(dc);
    if g.is_null() {
        return false;
    }
    let drawn = usage_logo(g, data, x, y, n, argb(c));
    GdipDeleteGraphics(g);
    drawn
}
pub(crate) unsafe fn usage_logo(
    g: *mut GpGraphics,
    data: &str,
    x: i32,
    y: i32,
    n: i32,
    color: u32,
) -> bool {
    let mut path = null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 {
        return false;
    }
    let mut r = RectF::default();
    let mut valid = path_data(data, path).is_some()
        && GdipGetPathWorldBounds(path, &mut r, null_mut(), null_mut()) == 0
        && r.Width > 0.
        && r.Height > 0.;
    if valid {
        let mut matrix = null_mut();
        let mut brush = null_mut();
        let scale = n as f32 / r.Width.max(r.Height);
        let dx = x as f32 + (n as f32 - scale * r.Width) * 0.5 - r.X * scale;
        let dy = y as f32 + (n as f32 - scale * r.Height) * 0.5 - r.Y * scale;
        valid = GdipCreateMatrix2(scale, 0., 0., scale, dx, dy, &mut matrix) == 0
            && GdipTransformPath(path, matrix) == 0
            && GdipCreateSolidFill(color, &mut brush) == 0
            && GdipFillPath(g, brush.cast(), path) == 0;
        if !brush.is_null() {
            GdipDeleteBrush(brush.cast());
        }
        if !matrix.is_null() {
            GdipDeleteMatrix(matrix);
        }
    }
    GdipDeletePath(path);
    valid
}
#[test]
fn svg_arcs_follow_sweep_and_correct_short_radii() {
    let _gdiplus = crate::icons::GdiPlus::start().unwrap();
    unsafe {
        let mut path = null_mut();
        assert_eq!(GdipCreatePath(FillModeAlternate, &mut path), 0);
        for (data, top) in [
            ("M0,0 A10,10 0 0 1 20,0", -10.),
            ("M0,0 a5,5 0 00 20,0", 0.),
        ] {
            GdipResetPath(path);
            path_data(data, path).unwrap();
            let mut bounds = RectF::default();
            assert_eq!(
                GdipGetPathWorldBounds(path, &mut bounds, null_mut(), null_mut()),
                0
            );
            assert!((bounds.Y - top).abs() < 0.01 && (bounds.Height - 10.).abs() < 0.01);
        }
        assert!(path_data("M0 0 A10 10 0 2 0 20 10", path).is_none());
        GdipDeletePath(path);
    }
}
#[test]
fn compact_numbers() {
    let mut s = ".391-.29.95";
    assert_eq!(number(&mut s), Some(0.391));
    assert_eq!(number(&mut s), Some(-0.29));
    assert_eq!(number(&mut s), Some(0.95));
    assert_eq!(number(&mut s), None);
}
pub(super) unsafe fn bluetooth(dc: HDC, center: f32, height: i32, fg: u32) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    let scale = height as f32 / super::HEIGHT as f32;
    let points = [
        (-3.75, 3.),
        (3.75, -3.25),
        (0., -6.5),
        (0., 6.5),
        (3.75, 3.25),
        (-3.75, -3.),
    ]
    .map(|(x, y)| PointF {
        X: center + x * scale,
        Y: height as f32 / 2. + y * scale,
    });
    let mut pen = null_mut();
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    GdipCreatePen1(argb(fg), 1.2 * scale, UnitPixel, &mut pen);
    GdipSetPenLineJoin(pen, LineJoinRound);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    GdipDrawLines(g, pen, points.as_ptr(), points.len() as i32);
    GdipDeletePen(pen);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn control(dc: HDC, center: f32, height: i32, fg: u32) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    let scale = height as f32 / super::HEIGHT as f32;
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias8x8);
    GdipTranslateWorldTransform(g, center - 6.5 * scale, 8.5 * scale, MatrixOrderPrepend);
    GdipScaleWorldTransform(g, scale, scale, MatrixOrderPrepend);
    let (mut path, mut brush) = (null_mut(), null_mut());
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipCreateSolidFill(argb(fg), &mut brush);
    rounded(path, 0., 0., 13., 6., 3.);
    rounded(path, 1.15, 1.15, 10.7, 3.7, 1.85);
    rounded(path, 1.7, 1.65, 5., 2.7, 1.35);
    rounded(path, 0., 7.2, 13., 5.8, 2.9);
    rounded(path, 6.4, 8.4, 5.55, 3.4, 1.7);
    GdipFillPath(g, brush.cast(), path);
    GdipDeleteBrush(brush.cast());
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}
pub(super) unsafe fn battery(
    dc: HDC,
    x: i32,
    height: i32,
    fg: u32,
    backdrop: u32,
    percent: u8,
    charging: bool,
) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    let scale = height as f32 / super::HEIGHT as f32;
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias8x8);
    GdipTranslateWorldTransform(g, x as f32, 9. * scale, MatrixOrderPrepend);
    GdipScaleWorldTransform(g, scale, scale, MatrixOrderPrepend);
    let (mut path, mut brush) = (null_mut(), null_mut());
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipCreateSolidFill(argb(fg), &mut brush);
    rounded(path, 0., 0., 23., 12., 3.25);
    rounded(path, 1.5, 1.5, 20., 9., 1.75);
    rounded(path, 23.75, 4., 2., 4., 1.);
    GdipFillPath(g, brush.cast(), path);
    if percent > 0 {
        GdipResetPath(path);
        let width = (17.5 * percent as f32 / 100.).max(1.);
        rounded(path, 2.75, 2.75, width, 6.5, 1.5_f32.min(width / 2.));
        if !charging && percent <= 20 {
            GdipSetSolidFillColor(brush, 0xffff4500);
        }
        GdipFillPath(g, brush.cast(), path);
    }
    if charging {
        GdipResetPath(path);
        path_data("M13.25 -.75 L8 5.5 H11 L9.75 12.75 L15.75 5 H12.5 Z", path);
        // Erase both the case and the charge behind the bolt on each matte.
        let mut pen = null_mut();
        GdipCreatePen1(argb(backdrop), 2.5, UnitWorld, &mut pen);
        GdipSetPenLineJoin(pen, LineJoinRound);
        GdipDrawPath(g, pen, path);
        GdipFillPath(g, brush.cast(), path);
        GdipDeletePen(pen);
    }
    GdipDeleteBrush(brush.cast());
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn bolt(dc: HDC, x: i32, y: i32, width: i32, height: i32, scale: f32) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    GdipTranslateWorldTransform(g, x as f32, y as f32, MatrixOrderPrepend);
    let points = [
        (3.8, 0.),
        (0.4, 5.4),
        (2.5, 5.4),
        (1.9, 9.),
        (5.6, 3.4),
        (3.4, 3.4),
    ]
    .map(|(x, y)| PointF {
        X: 0.4 * scale + (x - 0.4) * (width as f32 - 0.8 * scale) / 5.2,
        Y: 0.4 * scale + y * (height as f32 - 0.8 * scale) / 9.,
    });
    let (mut brush, mut pen) = (null_mut(), null_mut());
    GdipCreateSolidFill(0xffffe600, &mut brush);
    GdipCreatePen1(0xcc000000, 0.8 * scale, UnitPixel, &mut pen);
    GdipSetPenLineJoin(pen, LineJoinRound);
    GdipFillPolygon(g, brush.cast(), points.as_ptr(), 6, FillModeAlternate);
    GdipDrawPolygon(g, pen, points.as_ptr(), 6);
    GdipDeleteBrush(brush.cast());
    GdipDeletePen(pen);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn input_source(dc: HDC, center: f32, height: i32, fg: u32) {
    let g = graphics(dc);
    if g.is_null() {
        return;
    }
    let scale = height as f32 / super::HEIGHT as f32;
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    GdipTranslateWorldTransform(g, center, height as f32 / 2., MatrixOrderPrepend);
    GdipScaleWorldTransform(g, scale, scale, MatrixOrderPrepend);
    let (mut path, mut brush) = (null_mut(), null_mut());
    GdipCreatePath(FillModeAlternate, &mut path);
    rounded(path, -10.25, -7.5, 20.5, 15., 2.7);
    GdipCreateSolidFill(argb(fg), &mut brush);
    GdipFillPath(g, brush.cast(), path);
    GdipDeleteBrush(brush.cast());
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}
