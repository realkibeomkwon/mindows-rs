//! Shared menu presentation. USER32 retains navigation, submenus and dismissal.
use std::{cell::RefCell, ptr::null};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::{Gdi::*, GdiPlus as gp},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Controls::{
                DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED,
                ODS_SELECTED, ODT_MENU,
            },
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            WindowsAndMessaging::*,
        },
    },
};

// Typographic metrics preserve fractional advances and tabular digits at non-integer DPI.
pub(crate) struct Font {
    font: *mut gp::GpFont,
    format: *mut gp::GpStringFormat,
    family: *mut gp::GpFontFamily,
    size: f32,
    style: i32,
}
impl Font {
    pub unsafe fn new(size: f32, bold: bool) -> Self {
        let (mut family, mut font, mut format) = (
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        // WPF resolves UiFont to Segoe UI. GDI+ can substitute a different face for Variable Text.
        if gp::GdipCreateFontFamilyFromName(w!("Segoe UI"), std::ptr::null_mut(), &mut family)
            != gp::Ok
        {
            gp::GdipGetGenericFontFamilySansSerif(&mut family);
        }
        let style = if bold {
            gp::FontStyleBold
        } else {
            gp::FontStyleRegular
        };
        gp::GdipCreateFont(family, size, style, gp::UnitPixel, &mut font);
        gp::GdipStringFormatGetGenericTypographic(&mut format);
        gp::GdipSetStringFormatFlags(
            format,
            gp::StringFormatFlagsNoWrap
                | gp::StringFormatFlagsMeasureTrailingSpaces
                | gp::StringFormatFlagsNoFitBlackBox,
        );
        gp::GdipSetStringFormatTrimming(format, gp::StringTrimmingEllipsisCharacter);
        gp::GdipSetStringFormatLineAlign(format, gp::StringAlignmentCenter);
        Self {
            font,
            format,
            family,
            size,
            style,
        }
    }
    pub unsafe fn width(&self, dc: HDC, text: &[u16]) -> i32 {
        self.advance(dc, text).ceil() as i32
    }
    pub unsafe fn advance(&self, dc: HDC, text: &[u16]) -> f32 {
        let mut g = std::ptr::null_mut();
        let mut bounds = gp::RectF::default();
        gp::GdipCreateFromHDC(dc, &mut g);
        gp::GdipSetTextRenderingHint(g, gp::TextRenderingHintAntiAlias);
        gp::GdipMeasureString(
            g,
            text.as_ptr(),
            text.len() as i32,
            self.font,
            &gp::RectF::default(),
            self.format,
            &mut bounds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        gp::GdipDeleteGraphics(g);
        bounds.Width
    }
    pub unsafe fn draw(&self, dc: HDC, text: &[u16], r: RECT, color: u32, align: i32) {
        self.paint(dc, text, r, color, align, None);
    }
    pub unsafe fn draw_outline(
        &self,
        dc: HDC,
        text: &[u16],
        r: RECT,
        color: u32,
        offset: (f32, f32),
    ) {
        self.paint(dc, text, r, color, gp::StringAlignmentCenter, Some(offset));
    }
    unsafe fn paint(
        &self,
        dc: HDC,
        text: &[u16],
        r: RECT,
        color: u32,
        align: i32,
        offset: Option<(f32, f32)>,
    ) {
        let mut g = std::ptr::null_mut();
        let mut brush = std::ptr::null_mut();
        gp::GdipCreateFromHDC(dc, &mut g);
        gp::GdipSetTextRenderingHint(g, gp::TextRenderingHintAntiAlias);
        // Match WPF's grayscale stroke coverage on a transparent surface.
        gp::GdipSetTextContrast(g, 0);
        gp::GdipCreateSolidFill(
            0xff000000 | (color & 255) << 16 | color & 0xff00 | (color >> 16) & 255,
            &mut brush,
        );
        gp::GdipSetStringFormatAlign(self.format, align);
        let bounds = gp::RectF {
            X: r.left as f32,
            Y: r.top as f32,
            Width: (r.right - r.left) as f32,
            Height: (r.bottom - r.top) as f32,
        };
        let outlined = offset.is_some_and(|(dx, dy)| {
            let mut path = std::ptr::null_mut();
            let layout = gp::RectF {
                X: bounds.X + dx,
                Y: bounds.Y + dy,
                ..bounds
            };
            let ok = gp::GdipCreatePath(gp::FillModeWinding, &mut path) == gp::Ok
                && gp::GdipAddPathString(
                    path,
                    text.as_ptr(),
                    text.len() as i32,
                    self.family,
                    self.style,
                    self.size,
                    &layout,
                    self.format,
                ) == gp::Ok
                && gp::GdipSetSmoothingMode(g, gp::SmoothingModeAntiAlias) == gp::Ok
                && gp::GdipSetPixelOffsetMode(g, gp::PixelOffsetModeHalf) == gp::Ok
                && gp::GdipFillPath(g, brush.cast(), path) == gp::Ok;
            if !path.is_null() {
                gp::GdipDeletePath(path);
            }
            ok
        });
        if !outlined {
            gp::GdipDrawString(
                g,
                text.as_ptr(),
                text.len() as i32,
                self.font,
                &bounds,
                self.format,
                brush.cast(),
            );
        }
        gp::GdipDeleteBrush(brush.cast());
        gp::GdipDeleteGraphics(g);
    }
}
impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            gp::GdipDeleteFont(self.font);
            gp::GdipDeleteFontFamily(self.family);
            gp::GdipDeleteStringFormat(self.format);
        }
    }
}

thread_local! {static ACTIVE:RefCell<Option<Popup>>=const{RefCell::new(None)};}
struct Popup {
    owner: HWND,
    dpi: i32,
    light: bool,
    font: Font,
    background: HBRUSH,
    rows: Vec<Row>,
}
struct Row {
    menu: HMENU,
    title: Vec<u16>,
    shortcut: Vec<u16>,
    separator: bool,
    checks: bool,
    top: i32,
    bottom: i32,
    width: i32,
    height: i32,
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.background);
        }
    }
}
unsafe fn native() -> bool {
    let mut reader = 0i32;
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as _,
        ..Default::default()
    };
    SystemParametersInfoW(SPI_GETSCREENREADER, 0, (&mut reader as *mut i32).cast(), 0);
    SystemParametersInfoW(
        SPI_GETHIGHCONTRAST,
        hc.cbSize,
        (&mut hc as *mut HIGHCONTRASTW).cast(),
        0,
    );
    reader != 0 || hc.dwFlags & HCF_HIGHCONTRASTON != 0
}
impl Popup {
    fn d(&self, n: i32) -> i32 {
        (self.dpi * n + 48) / 96
    }
    unsafe fn new(owner: HWND) -> Option<Self> {
        let dpi = GetDpiForWindow(owner).max(96) as i32;
        let light = crate::shell::light();
        let font = Font::new(13. * dpi as f32 / 96., false);
        let background = CreateSolidBrush(if light { 0xf6f6f6 } else { 0x2b2b2b });
        let popup = Self {
            owner,
            dpi,
            light,
            font,
            background,
            rows: vec![],
        };
        (!popup.font.font.is_null() && !background.is_null()).then_some(popup)
    }
    unsafe fn prepare(&mut self, menu: HMENU, dc: HDC) {
        let items = GetMenuItemCount(menu);
        let has_check =
            (0..items).any(|i| GetMenuState(menu, i as u32, MF_BYPOSITION) & MF_CHECKED != 0);
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as _,
            fMask: MIM_BACKGROUND | MIM_STYLE,
            hbrBack: self.background,
            dwStyle: MNS_NOCHECK,
            ..Default::default()
        };
        SetMenuInfo(menu, &info);
        for i in 0..items {
            let mut item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as _,
                fMask: MIIM_FTYPE | MIIM_SUBMENU | MIIM_STRING,
                ..Default::default()
            };
            let mut buffer = [0; 1024];
            item.dwTypeData = buffer.as_mut_ptr();
            item.cch = buffer.len() as _;
            if GetMenuItemInfoW(menu, i as u32, 1, &mut item) == 0 {
                continue;
            }
            let separator = item.fType & MFT_SEPARATOR != 0;
            let title = String::from_utf16_lossy(&buffer[..(item.cch as usize).min(buffer.len())])
                .replace("&&", "&");
            let (name, keys) = title.split_once('\t').unwrap_or((&title, ""));
            let title: Vec<_> = name.encode_utf16().collect();
            let shortcut: Vec<_> = keys.encode_utf16().collect();
            let mut w = self.font.width(dc, &title) + self.d(if has_check { 52 } else { 36 });
            if !shortcut.is_empty() || !item.hSubMenu.is_null() {
                w += self.d(28) + self.font.width(dc, &shortcut);
            }
            if !item.hSubMenu.is_null() {
                self.prepare(item.hSubMenu, dc)
            }
            let top = if i == 0 { self.d(6) } else { 0 };
            let bottom = if i == items - 1 { self.d(6) } else { 0 };
            self.rows.push(Row {
                menu,
                title,
                shortcut,
                separator,
                checks: has_check,
                top,
                bottom,
                width: w.clamp(self.d(200), self.d(640)),
                height: self.d(if separator { 11 } else { 24 }) + top + bottom,
            });
            // Keep MIIM_STRING for assistive technology. dwItemData is an index, never a pointer.
            item.fMask = MIIM_FTYPE | MIIM_DATA;
            item.fType |= MFT_OWNERDRAW;
            item.dwItemData = self.rows.len();
            SetMenuItemInfoW(menu, i as u32, 1, &item);
        }
    }
    unsafe fn draw(&self, row: &Row, item: &DRAWITEMSTRUCT) {
        let dc = item.hDC;
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        let mut r = item.rcItem;
        FillRect(dc, &r, self.background);
        r.left += self.d(6);
        r.right -= self.d(6);
        r.top += row.top;
        r.bottom -= row.bottom;
        let disabled = item.itemState & (ODS_GRAYED | ODS_DISABLED) != 0;
        let selected = !disabled && item.itemState & ODS_SELECTED != 0;
        let (fg, dim, line, accent) = if self.light {
            (0x1c1c1c, 0x898989, 0xd5d5d5, 0xff7a00)
        } else {
            (0xf0f0f0, 0x8d8d8d, 0x40403d, 0xff840a)
        };
        SelectObject(dc, GetStockObject(NULL_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        if row.separator {
            let y = (r.top + r.bottom) / 2;
            SetDCBrushColor(dc, line);
            Rectangle(
                dc,
                r.left + self.d(4),
                y,
                r.right - self.d(4),
                y + self.d(1) + 1,
            );
        } else {
            if selected {
                SetDCBrushColor(dc, accent);
                let n = self.d(16);
                RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, n, n);
            }
            r.left += self.d(10);
            r.right -= self.d(12);
            let text = |s: &[u16], rc: RECT, flags: u32, color: u32| {
                self.font.draw(
                    dc,
                    s,
                    rc,
                    color,
                    if flags == DT_LEFT {
                        gp::StringAlignmentNear
                    } else {
                        gp::StringAlignmentFar
                    },
                );
            };
            let color = if disabled {
                dim
            } else if selected {
                0xffffff
            } else {
                fg
            };
            if row.checks {
                if item.itemState & ODS_CHECKED != 0 {
                    text(&[0x2713], r, DT_LEFT, color)
                }
                r.left += self.d(16);
            }
            if !row.shortcut.is_empty() {
                text(
                    &row.shortcut,
                    r,
                    DT_RIGHT,
                    if selected { 0xffc080 } else { dim },
                );
                // Leave room for USER32's frame and GDI+ glyph overhang before trimming.
                r.right -= self.font.width(dc, &row.shortcut) + self.d(24);
            }
            text(&row.title, r, DT_LEFT, color);
        }
        RestoreDC(dc, saved);
    }
}

pub(crate) unsafe fn frame(h: HWND, light: bool) {
    let mut rect = RECT::default();
    if GetWindowRect(h, &mut rect) == 0 {
        return;
    }
    let d = |v| (GetDpiForWindow(h) as i32 * v + 48) / 96;
    let diameter = d(28);
    let region = CreateRoundRectRgn(
        0,
        0,
        rect.right - rect.left + 1,
        rect.bottom - rect.top + 1,
        diameter,
        diameter,
    );
    if region.is_null() {
        return;
    }
    let mut old = RECT::default();
    let changed = GetWindowRgnBox(h, &mut old) == 0
        || old.right != rect.right - rect.left
        || old.bottom != rect.bottom - rect.top;
    let dc = GetWindowDC(h);
    if !dc.is_null() {
        let brush = CreateSolidBrush(if light { 0xd5d5d5 } else { 0x40403d });
        FrameRgn(dc, region, brush, d(1), d(1));
        DeleteObject(brush);
        ReleaseDC(h, dc);
    }
    if !changed || SetWindowRgn(h, region, 0) == 0 {
        DeleteObject(region);
    } else {
        // WPF MenuBg has alpha 0xf2. USER32 composites the entire popup as one surface.
        let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if style & WS_EX_LAYERED == 0 && !native() {
            SetWindowLongW(h, GWL_EXSTYLE, (style | WS_EX_LAYERED) as i32);
            if SetLayeredWindowAttributes(h, 0, 0xf2, LWA_ALPHA) == 0 {
                SetWindowLongW(h, GWL_EXSTYLE, style as i32);
            }
            InvalidateRect(h, null(), 0);
        }
        crate::bar::shadow(h, rect, diameter);
    }
}
pub unsafe fn handle(owner: HWND, msg: u32, wp: usize, lp: isize) -> bool {
    if msg == WM_ENTERIDLE && wp == MSGF_MENU as usize && lp != 0 {
        let menu = lp as HWND;
        let light =
            ACTIVE.with_borrow(|p| p.as_ref().filter(|p| p.owner == owner).map(|p| p.light));
        if let Some(light) = light {
            let mut name = [0; 16];
            if GetWindowThreadProcessId(menu, std::ptr::null_mut())
                == windows_sys::Win32::System::Threading::GetCurrentThreadId()
                && GetClassNameW(menu, name.as_mut_ptr(), 16) == 6
                && name[..6].iter().copied().eq("#32768".encode_utf16())
            {
                frame(menu, light);
            }
        }
        return false;
    }
    if wp != 0 || lp == 0 || !matches!(msg, WM_DRAWITEM | WM_MEASUREITEM) {
        return false;
    }
    ACTIVE.with_borrow(|active| {
        let Some(popup) = active.as_ref().filter(|p| p.owner == owner) else {
            return false;
        };
        // USER32 supplies the two system-message buffers, never use itemData as an address.
        if msg == WM_MEASUREITEM {
            let p = lp as *mut MEASUREITEMSTRUCT;
            if !p.is_aligned() || (*p).CtlType != ODT_MENU {
                return false;
            }
            let Some(row) = popup.rows.get((*p).itemData.wrapping_sub(1)) else {
                return false;
            };
            // USER32 adds its check column even to owner-drawn menu items.
            let gutter = GetSystemMetricsForDpi(SM_CXMENUCHECK, popup.dpi as u32);
            (*p).itemWidth = (row.width - gutter).max(1) as _;
            (*p).itemHeight = row.height as _;
        } else {
            let p = lp as *const DRAWITEMSTRUCT;
            if !p.is_aligned() || (*p).CtlType != ODT_MENU {
                return false;
            }
            let item = &*p;
            let Some(row) = popup.rows.get(item.itemData.wrapping_sub(1)) else {
                return false;
            };
            if item.hwndItem != row.menu || item.hDC.is_null() {
                return false;
            }
            popup.draw(row, item);
        }
        true
    })
}

/// Takes ownership of the menu and its submenus.
pub unsafe fn track(menu: HMENU, flags: u32, x: i32, y: i32, owner: HWND) -> i32 {
    if ACTIVE.with_borrow(Option::is_some) {
        DestroyMenu(menu);
        return 0;
    }
    if !native() {
        if let Some(mut popup) = Popup::new(owner) {
            let dc = GetDC(owner);
            if !dc.is_null() {
                popup.prepare(menu, dc);
                ReleaseDC(owner, dc);
                ACTIVE.replace(Some(popup));
            }
        }
    }
    let cmd = TrackPopupMenu(menu, flags, x, y, 0, owner, null());
    DestroyMenu(menu);
    ACTIVE.take();
    cmd
}

#[test]
fn menu_preserves_commands_and_rejects_unknown_items() {
    let _g = crate::icons::GdiPlus::start().unwrap();
    unsafe {
        let h = GetDesktopWindow();
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_CHECKED, 24, w!("체크\tCtrl+A"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_GRAYED, 36, w!("설정"));
        let dc = GetDC(h);
        let mut popup = Popup::new(h).unwrap();
        let font = Font::new(29.25, false);
        let measure = |s: &str| font.width(dc, &s.encode_utf16().collect::<Vec<_>>());
        assert_eq!(measure("11:11"), measure("88:88"));
        popup.prepare(menu, dc);
        assert_eq!(GetMenuItemID(menu, 0), 24);
        let mut label = [0; 64];
        let mut original = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as _,
            fMask: MIIM_STRING | MIIM_DATA | MIIM_FTYPE,
            dwTypeData: label.as_mut_ptr(),
            cch: label.len() as _,
            ..Default::default()
        };
        assert_ne!(GetMenuItemInfoW(menu, 0, 1, &mut original), 0);
        assert_eq!(
            String::from_utf16_lossy(&label[..original.cch as usize]),
            "체크\tCtrl+A"
        );
        assert_ne!(original.fType & MFT_OWNERDRAW, 0);
        assert_ne!(GetMenuState(menu, 2, MF_BYPOSITION) & MF_GRAYED, 0);
        assert_eq!(String::from_utf16_lossy(&popup.rows[0].shortcut), "Ctrl+A");
        let expected = popup.d(11);
        let mem = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, popup.rows[0].width, popup.rows[0].height);
        let previous = SelectObject(mem, bitmap);
        let mut draw = DRAWITEMSTRUCT {
            CtlType: ODT_MENU,
            itemData: original.dwItemData,
            hwndItem: menu,
            hDC: mem,
            itemState: ODS_SELECTED | ODS_CHECKED,
            rcItem: RECT {
                left: 0,
                top: 0,
                right: popup.rows[0].width,
                bottom: popup.rows[0].height,
            },
            ..Default::default()
        };
        let color = if popup.light { 0xff7a00 } else { 0xff840a };
        let center = popup.d(100);
        ACTIVE.replace(Some(popup));
        assert!(handle(
            h,
            WM_DRAWITEM,
            0,
            (&mut draw as *mut DRAWITEMSTRUCT) as isize
        ));
        assert_eq!(GetPixel(mem, center, expected), color);
        SelectObject(mem, previous);
        DeleteObject(bitmap);
        DeleteDC(mem);
        let mut measure = MEASUREITEMSTRUCT {
            CtlType: ODT_MENU,
            itemData: 2,
            ..Default::default()
        };
        let lp = (&mut measure as *mut MEASUREITEMSTRUCT) as isize;
        assert!(handle(h, WM_MEASUREITEM, 0, lp));
        assert_eq!(measure.itemHeight, expected as u32);
        measure.itemData = usize::MAX;
        assert!(!handle(
            h,
            WM_MEASUREITEM,
            0,
            (&mut measure as *mut MEASUREITEMSTRUCT) as isize
        ));
        ReleaseDC(h, dc);
        DestroyMenu(menu);
        ACTIVE.take();
    }
}
