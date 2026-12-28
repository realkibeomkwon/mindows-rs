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
    x: i32,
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
    GdipTranslateWorldTransform(g, x as f32, scale, MatrixOrderPrepend);
    GdipScaleWorldTransform(g, scale, scale, MatrixOrderPrepend);
    let mut brush = null_mut();
    let mut pen = null_mut();
    GdipCreateSolidFill(argb(fg), &mut brush);
    GdipCreatePen1(argb(fg), 1.6, UnitWorld, &mut pen);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    if let Some(bars) = bars {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        GdipSetPenLineJoin(pen, LineJoinRound);
        let stroke = |data: &str, width: f32, fill: bool, active: bool| {
            GdipResetPath(path);
            if path_data(data, path).is_none() {
                return;
            }
            let c = if active {
                fg
            } else {
                ((fg & 255) * 3 + (bg & 255) * 7) / 10 * 0x10101
            };
            if fill {
                GdipSetSolidFillColor(brush, argb(c));
                GdipFillPath(g, brush.cast(), path);
            }
            GdipSetPenColor(pen, argb(c));
            GdipSetPenWidth(pen, width);
            GdipDrawPath(g, pen, path);
        };
        if volume {
            GdipTranslateWorldTransform(g, 0., 7.8, MatrixOrderPrepend);
            GdipScaleWorldTransform(g, 18.4 / 17.5, 12.4 / 12.5, MatrixOrderPrepend);
            stroke(
                "M.35 3.7 L2.9 3.7 7.45 .35 7.45 12.15 2.9 8.8 .35 8.8 Z",
                0.7,
                true,
                true,
            );
            stroke(
                "M10.07 3.36 A5.45 5.45 0 0 1 10.07 9.14",
                1.3,
                false,
                bars >= 1,
            );
            stroke(
                "M12.83 1.64 A8.7 8.7 0 0 1 12.83 10.86",
                1.3,
                false,
                bars >= 2,
            );
            stroke("M15.4 .6 A11.9 11.9 0 0 1 15.4 11.9", 1.3, false, bars >= 3);
        } else {
            GdipTranslateWorldTransform(g, 0., 8.25, MatrixOrderPrepend);
            stroke(
                "M7.75 10.9 L6.09 9.24 A2.35 2.35 0 0 1 9.41 9.24 Z",
                0.8,
                true,
                bars >= 1,
            );
            stroke(
                "M3.75 6.55 A5.65 5.65 0 0 1 11.75 6.55",
                2.15,
                false,
                bars >= 2,
            );
            stroke(
                "M1.05 3.8 A9.55 9.55 0 0 1 14.45 3.8",
                2.15,
                false,
                bars >= 3,
            );
        }
        GdipDeletePath(path);
    } else {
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
