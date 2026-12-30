use crate::protocol::Request;
use std::{path::PathBuf, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Gdi::*, GdiPlus::*},
    System::Threading::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub(crate) const BLUETOOTH: &str = "6da68f06-00f1-4e6e-8158-7f1ffd4f9db9";

pub struct GdiPlus(usize);

impl GdiPlus {
    pub fn start() -> Option<Self> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            SuppressExternalCodecs: 1,
            ..Default::default()
        };
        let mut token = 0;
        (unsafe { GdiplusStartup(&mut token, &input, null_mut()) } == Ok).then(|| Self(token))
    }
}

impl Drop for GdiPlus {
    fn drop(&mut self) {
        unsafe { GdiplusShutdown(self.0) }
    }
}

unsafe fn upscale(dc: HDC, x: i32, y: i32, size: i32, src: i32, pixels: *const u8) -> bool {
    // GDI+ PixelFormat32bppRGB ignores the unused byte after compositing on COLOR_WINDOW.
    const RGB32: i32 = PixelFormatGDI as i32 | (32 << 8) | 9;
    let mut bitmap = null_mut();
    if GdiFlush() == 0
        || GdipCreateBitmapFromScan0(src, src, 4 * src, RGB32, pixels, &mut bitmap) != Ok
    {
        return false;
    }
    let mut graphics = null_mut();
    let mut attrs = null_mut();
    let ok = GdipCreateFromHDC(dc, &mut graphics) == Ok
        && GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic) == Ok
        && GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf) == Ok
        && GdipCreateImageAttributes(&mut attrs) == Ok
        && GdipSetImageAttributesWrapMode(attrs, WrapModeTileFlipXY, 0, 0) == Ok
        && GdipDrawImageRectRectI(
            graphics,
            bitmap.cast(),
            x,
            y,
            size,
            size,
            0,
            0,
            src,
            src,
            UnitPixel,
            attrs,
            0,
            null_mut(),
        ) == Ok;
    if !attrs.is_null() {
        GdipDisposeImageAttributes(attrs);
    }
    if !graphics.is_null() {
        GdipDeleteGraphics(graphics);
    }
    GdipDisposeImage(bitmap.cast());
    ok
}

#[derive(Default)]
pub struct Icon {
    pub owner: HWND,
    key: std::cell::OnceCell<String>,
    path: String,
    id: u32,
    guid: u128,
    callback: u32,
    image: HICON,
    large: HICON,
    native_size: i32,
    pub tip: String,
    hidden: bool,
    version: u32,
}

impl Drop for Icon {
    fn drop(&mut self) {
        self.clear_images();
    }
}

thread_local! {pub(crate) static REVISION: std::cell::Cell<u64> = const {std::cell::Cell::new(0)};}

pub fn update(icons: &mut Vec<Icon>, r: Request) -> bool {
    let guid = if r.flags & NIF_GUID != 0 { r.guid } else { 0 };
    let owner = r.hwnd as HWND;
    let index = icons.iter().position(|i| {
        if guid != 0 {
            guid == i.guid
        } else {
            i.owner == owner && i.id == r.id
        }
    });
    let i = match (r.op, index) {
        (NIM_ADD, None) if !owner.is_null() => {
            icons.push(Icon {
                owner,
                id: r.id,
                guid,
                tip: String::new(),
                path: String::new(),
                key: Default::default(),
                ..Default::default()
            });
            icons.last_mut().unwrap()
        }
        (NIM_ADD | NIM_MODIFY, Some(n)) => &mut icons[n],
        (NIM_DELETE, Some(n)) => {
            icons.remove(n);
            return true;
        }
        (NIM_SETVERSION, Some(n)) if r.version <= NOTIFYICON_VERSION_4 => {
            icons[n].version = r.version;
            return true;
        }
        (NIM_SETFOCUS, Some(_)) => return true,
        _ => return false,
    };
    if r.op == NIM_ADD || (i.guid == 0 && r.flags & NIF_TIP != 0 && i.tip != r.tip) {
        i.key.take();
    }
    if r.op == NIM_ADD {
        i.version = 0;
        if !owner.is_null() {
            i.owner = owner;
            i.path = owner_path(owner)
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            i.id = r.id;
        }
    }
    if r.flags & NIF_MESSAGE != 0 {
        i.callback = r.callback;
    }
    if r.flags & NIF_TIP != 0 {
        i.tip = r.tip;
    }
    if r.flags & NIF_STATE != 0 && r.mask & NIS_HIDDEN != 0 {
        i.hidden = r.state & NIS_HIDDEN != 0;
    }
    if r.flags & NIF_ICON != 0 {
        REVISION.set(REVISION.get().wrapping_add(1));
        // The sender may free its icon as soon as Shell_NotifyIcon returns.
        let next = unsafe { CopyIcon(r.icon as HICON) };
        i.clear_images();
        i.image = next;
        i.native_size = unsafe { native_size(next) };
        if let Some(icon) = grok_fallback(i.path(), next, i.native_size) {
            unsafe {
                DestroyIcon(next);
            }
            i.image = icon;
            i.native_size = unsafe { native_size(icon) };
            return true;
        }
        i.large = match i.native_size {
            16 => crate::signal::upgrade(i.owner, next),
            24 => gemini(i.owner, next),
            _ => None,
        }
        .unwrap_or(null_mut());
    }
    true
}

pub(crate) fn owner_path(owner: HWND) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    unsafe {
        let process = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            crate::shell_pid(owner),
        );
        if process.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&name[..len as usize])))
    }
}

pub(crate) fn pixels(icon: HICON, size: i32) -> Option<Vec<u8>> {
    unsafe {
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info) == 0 {
            return None;
        }
        DeleteObject(info.hbmMask);
        if info.hbmColor.is_null() {
            return None;
        }
        let mut bm = BITMAP::default();
        let mut data = vec![0; (size * size * 4) as usize];
        let ok = GetObjectW(
            info.hbmColor,
            size_of::<BITMAP>() as i32,
            (&raw mut bm).cast(),
        ) != 0
            && bm.bmWidth == size
            && bm.bmHeight == size
            && bm.bmBitsPixel == 32
            && GetBitmapBits(info.hbmColor, data.len() as i32, data.as_mut_ptr().cast())
                == data.len() as i32;
        DeleteObject(info.hbmColor);
        ok.then_some(data)
    }
}

fn grok_fallback(path: &str, image: HICON, size: i32) -> Option<HICON> {
    let exe = std::path::Path::new(path);
    if size == 0 || !exe.file_name()?.eq_ignore_ascii_case("Grok Bot.exe") {
        return None;
    }
    // Grok Bot sometimes registers only a faint vertical line (peak alpha 17).
    if !faded_frame(&pixels(image, size)?) {
        return None;
    }
    extract(exe, 48)
}

fn faded_frame(data: &[u8]) -> bool {
    data.as_chunks::<4>().0.iter().all(|pixel| pixel[3] < 32)
}

fn extract(exe: &std::path::Path, size: i32) -> Option<HICON> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut icon = null_mut();
    let count =
        unsafe { PrivateExtractIconsW(path.as_ptr(), 0, size, size, &mut icon, null_mut(), 1, 0) };
    (count == 1 && !icon.is_null()).then_some(icon)
}

fn gemini(owner: HWND, image: HICON) -> Option<HICON> {
    let exe = owner_path(owner)?;
    if !exe
        .file_name()?
        .eq_ignore_ascii_case("GeminiAppLauncher.exe")
        || !exe.parent()?.file_name()?.to_str()?.starts_with("app-")
        || exe.parent()?.parent()?
            != PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Google\Gemini")
    {
        return None;
    }
    // Preserve any badge or alternate state, even if just one pixel differs.
    let reference = extract(&exe, 24)?;
    let base = pixels(reference, 24);
    unsafe {
        DestroyIcon(reference);
    }
    if base? != pixels(image, 24)? {
        return None;
    }
    extract(&exe, 48)
}

unsafe fn native_size(image: HICON) -> i32 {
    let mut info = ICONINFO::default();
    if image.is_null() || GetIconInfo(image, &mut info) == 0 {
        return 0;
    }
    let mut mask = BITMAP::default();
    GetObjectW(
        info.hbmMask,
        size_of::<BITMAP>() as i32,
        (&raw mut mask).cast(),
    );
    DeleteObject(info.hbmMask);
    if info.hbmColor.is_null() {
        mask.bmHeight /= 2;
    } else {
        DeleteObject(info.hbmColor);
    }
    if mask.bmWidth == mask.bmHeight && (1..=256).contains(&mask.bmWidth) {
        mask.bmWidth
    } else {
        0
    }
}

impl Icon {
    #[cfg(test)]
    pub fn large_image(&self) -> HICON {
        self.large
    }

    fn clear_images(&mut self) {
        for handle in [&mut self.image, &mut self.large] {
            if !handle.is_null() {
                unsafe {
                    DestroyIcon(*handle);
                }
                *handle = null_mut();
            }
        }
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn key(&self) -> &str {
        self.key.get_or_init(|| self.format_key())
    }
    fn format_key(&self) -> String {
        if self.guid == 0 {
            return format!("{}:{}:{}", self.path, self.id, self.tip);
        }
        let g = self.guid;
        let tail = ((g >> 64) as u64).swap_bytes();
        format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            g as u32,
            (g >> 32) as u16,
            (g >> 48) as u16,
            tail >> 48,
            tail & 0xffffffffffff
        )
    }
    pub fn visible(&self) -> bool {
        !self.hidden && !self.image.is_null()
    }
    pub fn own_tooltip(&self) -> bool {
        self.version == NOTIFYICON_VERSION_4
    }
    pub fn listed(&self) -> bool {
        self.visible()
            && !std::path::Path::new(self.path())
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("UsageBar.exe"))
            && !matches!(
                self.guid,
                0x9c5b7db61ce4c182422923e37820ae73 | 0x9c5b7db61ce4c182422923e37820ae74
            )
    }
    pub fn alive(&self) -> bool {
        unsafe { IsWindow(self.owner) != 0 }
    }
    pub unsafe fn draw(&self, dc: HDC, n: i32, cell: i32, size: i32) {
        self.draw_on(dc, n, cell, size, GetSysColorBrush(COLOR_WINDOW));
    }
    pub unsafe fn draw_on(&self, dc: HDC, n: i32, cell: i32, size: i32, background: HBRUSH) {
        let y = (cell - size) / 2;
        let x = n * cell + y;
        let (image, src) = if !self.large.is_null() && size > self.native_size {
            (self.large, 48)
        } else {
            (self.image, self.native_size)
        };
        if src != 0 && src != size {
            // Composite the icon's alpha or monochrome mask before filtering the pixels.
            let mem = CreateCompatibleDC(dc);
            let mut pixels = null_mut();
            let bitmap = if src < size {
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: src,
                        biHeight: -src,
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0)
            } else {
                CreateCompatibleBitmap(dc, src, src)
            };
            let saved = SaveDC(dc);
            let ok = saved != 0
                && !mem.is_null()
                && !bitmap.is_null()
                && !SelectObject(mem, bitmap).is_null()
                && DrawIconEx(mem, 0, 0, image, src, src, 0, background, DI_NORMAL) != 0
                && ((!pixels.is_null() && upscale(dc, x, y, size, src, pixels.cast()))
                    || (SetStretchBltMode(dc, HALFTONE) != 0
                        && SetBrushOrgEx(dc, 0, 0, null_mut()) != 0
                        && StretchBlt(dc, x, y, size, size, mem, 0, 0, src, src, SRCCOPY) != 0));
            if saved != 0 {
                RestoreDC(dc, saved);
            }
            DeleteDC(mem);
            DeleteObject(bitmap);
            if ok {
                return;
            }
        }
        DrawIconEx(dc, x, y, image, size, size, 0, null_mut(), DI_NORMAL);
    }
    pub unsafe fn click(&self, msg: u32, p: POINT) {
        if self.callback == 0 || !self.alive() {
            return;
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(self.owner, &mut pid) == 0 {
            return;
        }
        let button = !matches!(msg, WM_MOUSEMOVE | NIN_POPUPOPEN | NIN_POPUPCLOSE);
        let foreground = button && AllowSetForegroundWindow(pid) != 0;
        // Explorer registers Bluetooth without NIM_SETVERSION but expects a v4 context menu.
        let version = if msg == WM_RBUTTONUP && self.guid != 0 && self.key() == BLUETOOTH {
            NOTIFYICON_VERSION_4
        } else {
            self.version
        };
        let send = |event: u32| {
            let (wp, lp) = if version == NOTIFYICON_VERSION_4 {
                (
                    (p.x as u16 as usize) | ((p.y as u16 as usize) << 16),
                    ((self.id << 16) | event) as isize,
                )
            } else {
                (self.id as usize, event as isize)
            };
            let sent = PostMessageW(self.owner, self.callback, wp, lp);
            if button {
                let error = if sent == 0 { GetLastError() } else { 0 };
                if std::env::args_os().any(|arg| arg == "--test-ui") {
                    eprintln!(
                        "tray pid={pid} version={} event={event} foreground={foreground} error={error}",
                        version
                    );
                }
            }
        };
        send(msg);
        if version >= 3 {
            match msg {
                WM_LBUTTONUP => send(NIN_SELECT),
                WM_RBUTTONUP => send(WM_CONTEXTMENU),
                _ => {}
            }
        }
    }
}

#[test]
fn grok_faded_frame_preserves_visible_badges() {
    let mut data = [0u8; 18 * 18 * 4];
    for row in data.as_chunks_mut::<{ 18 * 4 }>().0 {
        row[8 * 4 + 3] = 17;
    }
    assert!(faded_frame(&data));
    data[..4].copy_from_slice(&[0, 0, 255, 255]);
    assert!(!faded_frame(&data));
}

#[test]
#[ignore = "requires Gemini Desktop running from the default installation"]
fn installed_gemini_only_upgrades_the_default_icon() {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    unsafe {
        let mut owner = null_mut();
        let exe = loop {
            owner = FindWindowExW(null_mut(), owner, null(), null());
            assert!(!owner.is_null(), "No Gemini launcher window");
            if let Some(path) = owner_path(owner) {
                if path.ends_with("GeminiAppLauncher.exe") {
                    break path;
                }
            }
        };
        let path: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
        let mut base = null_mut();
        assert_eq!(
            PrivateExtractIconsW(path.as_ptr(), 0, 24, 24, &mut base, null_mut(), 1, 0),
            1
        );
        let large = gemini(owner, base).unwrap();
        assert_eq!(native_size(large), 48);
        let mut data = pixels(base, 24).unwrap();
        data[..4].copy_from_slice(&[0, 0, 255, 255]);
        let badge = CreateIcon(null_mut(), 24, 24, 1, 32, [0; 96].as_ptr(), data.as_ptr());
        assert!(!badge.is_null());
        assert!(gemini(owner, badge).is_none());
        for handle in [base, large, badge] {
            DestroyIcon(handle);
        }
    }
}

#[test]
fn upscales_an_edge_without_stair_steps() {
    let _gdiplus = GdiPlus::start().unwrap();
    unsafe {
        let image = CreateIcon(
            null_mut(),
            16,
            16,
            1,
            1,
            [0; 32].as_ptr(),
            [0, 255].repeat(16).as_ptr(),
        );
        let icon = Icon {
            image,
            tip: String::new(),
            path: String::new(),
            key: Default::default(),
            native_size: native_size(image),
            ..Default::default()
        };
        assert_eq!(icon.native_size, 16);
        let dc = CreateCompatibleDC(null_mut());
        let bitmap = CreateBitmap(32, 32, 1, 32, null_mut());
        assert!(!SelectObject(dc, bitmap).is_null());
        icon.draw(dc, 0, 32, 32);
        let left = GetPixel(dc, 15, 16) & 255;
        let right = GetPixel(dc, 16, 16) & 255;
        DeleteDC(dc);
        DeleteObject(bitmap);
        assert!(
            0 < left && left < right && right < 255,
            "left={left} right={right}"
        );
    }
}

#[test]
fn downsamples_one_pixel_stripes_without_aliasing() {
    unsafe {
        let image = CreateIcon(
            null_mut(),
            32,
            32,
            1,
            1,
            [0; 128].as_ptr(),
            [0x55; 128].as_ptr(),
        );
        let icon = Icon {
            image,
            tip: String::new(),
            path: String::new(),
            key: Default::default(),
            native_size: native_size(image),
            ..Default::default()
        };
        assert_eq!(icon.native_size, 32);
        let dc = CreateCompatibleDC(null_mut());
        let bitmap = CreateBitmap(32, 32, 1, 32, null_mut());
        assert!(!SelectObject(dc, bitmap).is_null());
        icon.draw(dc, 0, 32, 16);
        let pixel = GetPixel(dc, 16, 16);
        DeleteDC(dc);
        DeleteObject(bitmap);
        assert!((110..=145).contains(&(pixel & 255)), "pixel={pixel:#x}");
    }
}

#[test]
fn identifier_uses_windows_guid_byte_order() {
    let mut icon = Icon::default();
    icon.guid = 0x9c5b7db61ce4c182422923e37820ae73;
    assert_eq!(icon.key(), "7820ae73-23e3-4229-82c1-e41cb67d5b9c");
    let mut icon = Icon::default();
    icon.id = 151;
    icon.tip = "한글".to_owned();
    assert_eq!(icon.key(), ":151:한글");
    let mut icons = vec![icon];
    assert!(update(
        &mut icons,
        Request {
            op: NIM_MODIFY,
            hwnd: 0,
            id: 151,
            flags: NIF_TIP,
            tip: "변경".into(),
            callback: 0,
            icon: 0,
            state: 0,
            mask: 0,
            version: 0,
            guid: 0,
        }
    ));
    assert_eq!(icons[0].key(), ":151:변경");
}
