mod draw;
mod glass;
mod input;
mod names;
mod tracker;
use std::{
    cell::RefCell,
    collections::HashMap,
    ptr::{null, null_mut},
    time::Instant,
};
pub use tracker::{app_name, is_app};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const SEARCH: &str = "mindows:search";
const TRASH: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
const CLASS: *const u16 = w!("Mindows.Rust.Dock");
const APPBAR: u32 = WM_APP + 42;
const LOADED: u32 = WM_APP + 43;
const FRAME: usize = 1;
const POLL: usize = 2;
const FLUSH: usize = 3;
const WATCH_SEARCH: usize = 4;
static TEST_UI: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::args_os().any(|a| a == "--test-ui"));

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn filename(s: &str) -> String {
    s.rsplit('\\').next().unwrap_or(s).to_ascii_lowercase()
}
pub(crate) fn is_shell_host(path: &str) -> bool {
    matches!(
        filename(path).as_str(),
        "searchhost.exe" | "startmenuexperiencehost.exe" | "shellexperiencehost.exe"
    )
}

#[derive(Clone, Default, PartialEq)]
struct Slot {
    key: String,
    name: String,
    exe: String,
    pinned: bool,
    windows: Vec<HWND>,
}
impl Slot {
    fn new(key: &str, name: &str) -> Self {
        Self {
            key: key.to_owned(),
            name: name.to_owned(),
            ..Default::default()
        }
    }
}
#[derive(Default)]
struct Dock {
    hwnd: HWND,
    monitor: HMONITOR,
    bounds: RECT,
    reservation: Option<[i32; 4]>,
    pos: POINT,
    width: i32,
    height: i32,
    dpi: f32,
    base: f32,
    max: f32,
    light: bool,
    auto: bool,
    animate: bool,
    hidden: bool,
    fullscreen_reported: bool,
    pointer: Option<(f32, f32)>,
    anchor: Option<f32>,
    blend: f32,
    ticking: bool,
    slide: f32,
    sliding: Option<(Instant, f32)>,
    boxes: Vec<[f32; 3]>,
    shifts: Vec<f32>,
    collapse: f32,
    zone: [f32; 3],
    pressed: Option<input::Press>,
    ghost: HWND,
    tag: HWND,
    tag_index: Option<usize>,
    tag_content: Option<(String, i32, f32, bool)>,
    bounce: Option<(String, Instant)>,
    returning: Option<(String, [f32; 3], Instant)>,
    search: bool,
    opening_search: Option<Instant>,
    transparent: bool,
    glass: Option<glass::Glass>,
}
struct Docks {
    all: Vec<Dock>,
    slots: Vec<Slot>,
    images: draw::Images,
}
thread_local! {static DOCKS:RefCell<Option<Docks>>=const{RefCell::new(None)};}

pub unsafe fn shelf_top(hwnd: HWND) -> i32 {
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    DOCKS
        .with(|c| {
            c.try_borrow().ok().and_then(|d| {
                d.as_ref()?
                    .all
                    .iter()
                    .find(|d| d.monitor == mon)
                    .map(|d| d.pos.y + d.height - d.shelf_height().round() as i32)
            })
        })
        .unwrap_or_else(|| GetSystemMetrics(SM_CYSCREEN) - 78)
}

pub unsafe fn start() -> bool {
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc),
        lpszClassName: CLASS,
        hInstance: GetModuleHandleW(null()),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    });
    let mut state = Docks {
        all: vec![],
        slots: vec![],
        images: draw::Images::new(),
    };
    let ok = state.sync();
    DOCKS.with(|v| v.replace(Some(state)));
    ok
}
pub unsafe fn stop() {
    DOCKS.with(|v| {
        if let Ok(mut d) = v.try_borrow_mut() {
            d.take();
        }
    });
}
pub unsafe fn refresh() {
    DOCKS.with(|v| {
        if let Ok(mut d) = v.try_borrow_mut() {
            if let Some(d) = d.as_mut() {
                d.sync();
            }
        }
    });
}
impl Docks {
    unsafe fn sync(&mut self) -> bool {
        unsafe extern "system" fn visit(m: HMONITOR, _: HDC, _: *mut RECT, p: isize) -> i32 {
            (*(p as *mut Vec<HMONITOR>)).push(m);
            1
        }
        let mut monitors: Vec<HMONITOR> = vec![];
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(visit),
            (&mut monitors as *mut Vec<HMONITOR>) as isize,
        );
        if monitors.is_empty() {
            return false;
        }
        let cfg = crate::config::get();
        self.all.retain(|d| monitors.contains(&d.monitor));
        for monitor in monitors {
            if !self.all.iter().any(|d| d.monitor == monitor) {
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                    CLASS,
                    w!("Mindows Dock"),
                    WS_POPUP,
                    -20000,
                    -20000,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                if hwnd.is_null() {
                    return false;
                }
                let mut d = Dock::default();
                (d.hwnd, d.monitor) = (hwnd, monitor);
                ChangeWindowMessageFilterEx(hwnd, APPBAR, MSGFLT_ALLOW, null_mut());
                d.bar(ABM_NEW);
                self.all.push(d);
            }
        }
        for d in &mut self.all {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(d.monitor, &mut info) == 0 {
                return false;
            }
            d.bounds = info.rcMonitor;
            let mut dpi = 96;
            GetDpiForMonitor(d.monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut 96);
            let scale = dpi.max(48) as f32 / 96.;
            if d.dpi != scale {
                d.glass = None;
                d.dpi = scale;
            }
            let size = cfg["DockIconSize"].as_f64().unwrap_or(48.).clamp(24., 96.) as f32;
            d.base = size * d.dpi;
            d.max = if cfg["DockMagnification"] == true {
                (size * 1.75).round_ties_even() * d.dpi
            } else {
                d.base
            };
            d.auto = cfg["DockAutoHide"] == true;
            d.animate = cfg["DockAutoHideAnimation"] == true;
            d.light = crate::shell::light();
            d.transparent = glass::Glass::enabled();
            d.slide = if d.auto && d.pointer.is_none() {
                1.
            } else {
                0.
            };
            d.sliding = None;
            d.position();
        }
        self.poll(true);
        true
    }
    // One window drives both shared scans, even when several monitors are visible.
    unsafe fn timers(&self) {
        let (poll, search) = timer_needs(&self.all);
        let first = self.all[0].hwnd;
        for (id, enabled, ms) in [(POLL, poll, 1000), (WATCH_SEARCH, search, 100)] {
            if enabled {
                SetTimer(first, id, ms, None);
            } else {
                KillTimer(first, id);
            }
        }
    }
    unsafe fn poll(&mut self, mut redraw: bool) {
        if self.all.iter().any(|d| d.pressed.is_some()) {
            self.timers();
            return;
        }
        let positioning = redraw;
        let cfg = crate::config::get();
        let mut slots = tracker::collect(&cfg, &self.slots);
        let search = tracker::search_shown();
        redraw |= self
            .images
            .update(&slots, self.all[0].light, self.all[0].hwnd);
        slots.retain(|s| self.images.ready(&s.key));
        for slot in &mut slots {
            if let Some(name) = self.images.names.get(&slot.key.to_ascii_lowercase()) {
                slot.name.clone_from(name);
            }
        }
        let end = slots.partition_point(|s| s.key == SEARCH || s.pinned);
        if slots.get(end).is_some_and(|s| s.key != TRASH) {
            slots.insert(end, Slot::default());
        }
        if slots.last().is_some_and(|s| s.key == TRASH) {
            slots.insert(slots.len() - 1, Slot::default());
        }
        if slots != self.slots {
            self.slots = slots;
            redraw = true;
        }
        for d in &mut self.all {
            let hidden = d.fullscreen_reported && d.fullscreen();
            let visible_changed = hidden != d.hidden;
            if visible_changed || positioning {
                if *TEST_UI {
                    eprintln!(
                        "dock {:?} fullscreen={hidden} auto={} slots={}",
                        d.hwnd,
                        d.auto,
                        self.slots.len()
                    );
                }
                d.hidden = hidden;
                ShowWindow(d.hwnd, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
                if hidden {
                    d.glass = None;
                    d.hide_tag();
                }
            }
            let lit = d.search_lit(search);
            if visible_changed || redraw || lit != d.search {
                d.search = lit;
                if positioning || visible_changed || !d.auto || d.slide < 1. {
                    d.render(&self.slots, &self.images);
                }
            }
        }
        self.timers();
    }
}
fn timer_needs(all: &[Dock]) -> (bool, bool) {
    let visible = |d: &Dock| !d.hidden && (!d.auto || d.pointer.is_some());
    (
        all.iter().any(|d| visible(d) || d.fullscreen_reported),
        all.iter().any(|d| visible(d) && d.search),
    )
}
impl Drop for Dock {
    fn drop(&mut self) {
        unsafe {
            if self.hwnd.is_null() {
                return;
            }
            self.glass = None;
            if !self.tag.is_null() {
                DestroyWindow(self.tag);
            }
            if !self.ghost.is_null() {
                DestroyWindow(self.ghost);
            }
            self.bar(ABM_REMOVE);
            DestroyWindow(self.hwnd);
        }
    }
}
impl Dock {
    fn search_lit(&mut self, shown: bool) -> bool {
        if shown
            || self
                .opening_search
                .is_some_and(|at| at.elapsed().as_secs() >= 2)
        {
            self.opening_search = None;
        }
        shown || self.opening_search.is_some()
    }
    unsafe fn fullscreen(&self) -> bool {
        let h = GetForegroundWindow();
        if h.is_null() || !is_app(h) {
            return false;
        }
        let mut r = RECT::default();
        GetWindowRect(h, &mut r);
        let b = self.bounds;
        r.left <= b.left && r.right >= b.right && r.top <= b.top && r.bottom >= b.bottom
    }
    // The reference has 132 px icons in a 202 px shelf, 10 px above the screen edge.
    fn shelf_height(&self) -> f32 {
        self.base * 212. / 132.
    }
    unsafe fn bar(&mut self, cmd: u32) -> RECT {
        let reserve = if self.auto {
            0
        } else {
            (self.shelf_height() + 3. * self.dpi).round() as i32
        };
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: APPBAR,
            uEdge: ABE_BOTTOM,
            rc: self.bounds,
            ..Default::default()
        };
        if cmd == ABM_SETPOS {
            data.rc.top = data.rc.bottom - reserve;
            SHAppBarMessage(ABM_QUERYPOS, &mut data);
            data.rc.top = data.rc.bottom - reserve;
            let rc = data.rc;
            if self.reservation == Some([rc.left, rc.top, rc.right, rc.bottom]) {
                return rc;
            }
        } else {
            self.reservation = None;
        }
        let ok = SHAppBarMessage(cmd, &mut data);
        if cmd == ABM_SETPOS && ok != 0 {
            let rc = data.rc;
            self.reservation = Some([rc.left, rc.top, rc.right, rc.bottom]);
        }
        if *TEST_UI && ok == 0 {
            eprintln!(
                "dock {:?} ABM {cmd} failed, error={}",
                self.hwnd,
                GetLastError()
            );
        }
        data.rc
    }
    unsafe fn position(&mut self) {
        let reserved = self.bar(ABM_SETPOS);
        // A zero-height AppBar can be assigned to the next monitor or above Explorer's edge.
        let r = if self.auto { self.bounds } else { reserved };
        self.width = r.right - r.left;
        self.height = (self.shelf_height() - self.base + self.max + 36. * self.dpi).ceil() as i32;
        self.pos = POINT {
            x: r.left,
            y: r.bottom - self.height,
        };
        SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
        );
        if *TEST_UI {
            eprintln!(
                "dock {:?} dpi={} pos=({}, {}) size={}x{} bottom={} appbar_bottom={}",
                self.hwnd,
                self.dpi,
                self.pos.x,
                self.pos.y,
                self.width,
                self.height,
                r.bottom,
                reserved.bottom
            );
        }
    }
    unsafe fn tick(&mut self) {
        // Resetting a running timer on each WM_MOUSEMOVE starves continuous motion.
        if !self.ticking {
            self.ticking = SetTimer(self.hwnd, FRAME, 16, None) != 0;
        }
    }
    unsafe fn hide_tag(&mut self) {
        if self.tag_index.take().is_some() {
            ShowWindow(self.tag, SW_HIDE);
        }
    }
    unsafe fn update_tag(&mut self, slots: &[Slot]) {
        let Some(i) = self
            .pointer
            .and_then(|(x, y)| self.hit(x, y))
            .filter(|&i| i < slots.len() && self.pressed.is_none())
        else {
            self.hide_tag();
            return;
        };
        if self.tag.is_null() {
            self.tag = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("Static"),
                null(),
                WS_POPUP,
                -20000,
                -20000,
                1,
                1,
                self.hwnd,
                null_mut(),
                null_mut(),
                null(),
            );
            if self.tag.is_null() {
                return;
            }
        }
        let [x, y, n] = self.boxes[i];
        let text = &slots[i].name;
        let width = ((text.chars().count() as f32 * 15. + 48.) * self.dpi)
            .ceil()
            .min(self.width as f32) as i32;
        let pos = POINT {
            x: self.pos.x + (x + n / 2.).round() as i32 - width / 2,
            y: self.pos.y + (y - self.base * 35. / 132. - 34. * self.dpi).round() as i32,
        };
        if *TEST_UI && self.tag_index != Some(i) {
            eprintln!(
                "dock {:?} tooltip index={i} pos=({}, {})",
                self.hwnd, pos.x, pos.y
            );
        }
        if self.tag_index == Some(i)
            && self
                .tag_content
                .as_ref()
                .is_some_and(|(name, w, dpi, light)| {
                    name == text && *w == width && *dpi == self.dpi && *light == self.light
                })
            && SetWindowPos(
                self.tag,
                null_mut(),
                pos.x,
                pos.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            ) != 0
        {
            return;
        }
        let painted = draw::layer(self.tag, pos, width, (31. * self.dpi).ceil() as i32, |g| {
            draw::label(
                g,
                text,
                (width / 2) as f32,
                self.dpi * 0.5,
                24. * self.dpi,
                self.light,
            );
        });
        self.tag_content = painted.then(|| (text.clone(), width, self.dpi, self.light));
        if self.tag_index.is_none() {
            ShowWindow(self.tag, SW_SHOWNOACTIVATE);
        }
        self.tag_index = Some(i);
    }
    unsafe fn hover(&mut self, p: Option<(f32, f32)>) {
        let entering = self.pointer.is_none() != p.is_none();
        if entering && *TEST_UI {
            eprintln!("dock {:?} hover={p:?} slide={}", self.hwnd, self.slide);
        }
        if entering && self.auto {
            self.sliding = Some((Instant::now(), self.slide));
        }
        if let Some((x, _)) = p {
            self.anchor = Some(x)
        }
        self.pointer = p;
        self.tick();
    }
    fn advance(&mut self) -> bool {
        let target = if self.pointer.is_some() { 1. } else { 0. };
        let removing = self.pressed.is_some_and(|p| p.remove);
        let collapse = if removing { 1. } else { 0. };
        self.collapse += (collapse - self.collapse) * 0.3;
        if self.pressed.is_none() || (self.collapse - collapse).abs() * self.base < 0.25 * self.dpi
        {
            self.collapse = collapse;
        }
        for x in &mut self.shifts {
            *x *= 0.7;
        }
        if self.shifts.iter().all(|x| x.abs() < 0.25 * self.dpi) {
            self.shifts.clear();
        }
        if self.max == self.base {
            self.blend = target;
        } else {
            self.blend += (target - self.blend) * 0.3;
        }
        if (self.blend - target).abs() < 0.01 {
            self.blend = target;
            if target == 0. {
                self.anchor = None;
            }
        }
        if let Some((start, from)) = self.sliding {
            let t = if self.animate {
                (start.elapsed().as_secs_f32() / 0.25).min(1.)
            } else {
                1.
            };
            let to = 1. - target;
            self.slide = to + (from - to) * (1. - t).powi(2);
            if t >= 1. {
                self.sliding = None;
            }
        }
        if let Some((key, time)) = &self.bounce {
            if time.elapsed().as_millis() >= if key == SEARCH { 350 } else { 1680 } {
                self.bounce = None;
            }
        }
        if self
            .returning
            .as_ref()
            .is_some_and(|(_, _, t)| t.elapsed().as_millis() >= 300)
        {
            self.returning = None;
        }
        self.blend != target
            || self.collapse != collapse
            || !self.shifts.is_empty()
            || self.sliding.is_some()
            || self.bounce.is_some()
            || self.returning.is_some()
    }
    fn layout(&mut self, slots: &[Slot]) -> [f32; 4] {
        let pitch = |s: &Slot| if s.key.is_empty() { 80. } else { 170. };
        let units = 30. + slots.iter().map(pitch).sum::<f32>();
        // Keep the AppBar reservation stable while the number of running apps changes.
        let width = self.width as f32;
        let fit = (width / (units * self.base / 132. + 3. * (self.max - self.base))).min(1.);
        let base = self.base * fit;
        let unit = base / 132.;
        let total = (units - 170. * self.collapse) * unit;
        let mut left = (self.width as f32 - total) / 2.;
        let mut x = left + 15. * unit;
        let mut extra = 0.;
        let mut shift = 0.;
        let top = self.height as f32 - 212. * unit + self.slide * (212. * unit + 2. * self.dpi);
        self.boxes.clear();
        for (i, s) in slots.iter().enumerate() {
            let sep = s.key.is_empty();
            let scale = if self.pressed.is_some_and(|p| p.index == i) {
                1. - self.collapse
            } else {
                1.
            };
            let w = pitch(s) * unit * scale;
            let mut grow = 0.;
            if let Some(a) = self.anchor.filter(|_| !sep && w > 0.) {
                let d = ((a - x - w / 2.).abs() / (base * 3.3)).min(1.);
                grow = (self.max - self.base)
                    * fit
                    * scale
                    * self.blend
                    * ((d * std::f32::consts::PI).cos() + 1.)
                    / 2.;
                shift += grow * ((a - x) / w).clamp(0., 1.);
            }
            let size = if sep { 0. } else { base * scale + grow };
            self.boxes.push([
                x + extra + w / 2. + grow / 2. - size / 2.,
                top + 167. * unit - size,
                size,
            ]);
            x += w;
            extra += grow;
        }
        shift = shift.clamp((extra - left).min(left), left);
        left -= shift;
        for b in &mut self.boxes {
            b[0] -= shift;
        }
        self.zone = [
            left,
            top - (self.max - self.base) * fit - 4. * self.dpi,
            total + extra,
        ];
        [left, top, total + extra, 202. * unit]
    }
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.boxes
            .iter()
            .position(|&[l, t, n]| n > 0. && x >= l && x < l + n && y >= t && y < t + n)
    }
    unsafe fn render(&mut self, slots: &[Slot], images: &draw::Images) {
        if self.hidden {
            return;
        }
        if self.auto && self.slide >= 1. {
            self.hide_tag();
            self.glass = None;
            self.boxes.clear();
            let height = self.dpi.round().max(1.) as i32;
            let pos = POINT {
                x: self.pos.x,
                y: self.pos.y + self.height - height,
            };
            draw::layer(self.hwnd, pos, self.width, height, |g| {
                windows_sys::Win32::Graphics::GdiPlus::GdipGraphicsClear(g, 0x01000000);
            });
            return;
        }
        let [l, t, w, h] = self.layout(slots);
        let u = h / 202.;
        let radius = 58. * u;
        let dpi = self.dpi;
        if !self.transparent {
            self.glass = None;
        } else {
            if self.glass.is_none() {
                self.glass = glass::Glass::new(dpi);
                self.transparent = self.glass.is_some();
            }
            if let Some(v) = &mut self.glass {
                v.sync(self.hwnd, self.pos, [l, t, w, h], radius);
            }
        }
        draw::layer(self.hwnd, self.pos, self.width, self.height, |g| {
            use draw::shape;
            if self.auto {
                shape(
                    g,
                    [0., self.height as f32 - dpi, self.width as f32, dpi],
                    0.,
                    0x01000000,
                    None,
                );
            }
            if self.pointer.is_some() {
                let [x, y, z] = self.zone;
                shape(g, [x, y, z, self.height as f32 - y], 0., 0x01000000, None);
            }
            let (bg, fg, line, shine, edge) = if self.light {
                (0x22ffffff, 0xf5000922, 0x85001934, 0x9bedfaff, 0x44001324)
            } else {
                (0x39090c12, 0xf5e0f6ff, 0x8af3fbff, 0x56b5e5ff, 0x50000f1f)
            };
            let rim = (2. * u).max(1.);
            let tint = match (self.transparent, self.light) {
                (true, _) => bg,
                (false, true) => 0xffe5e7ea,
                (false, false) => 0xff292b30,
            };
            shape(g, [l, t, w, h], radius, tint, None);
            // Soft reflection under the narrow highlight along both horizontal edges.
            let glow = if self.light { 0x16d7f5ff } else { 0x0db5deff };
            let contrast = if self.light { 0x45ffffff } else { 0x50000000 };
            let inset = 6. * u;
            shape(
                g,
                [l + inset, t + inset, w - 2. * inset, h - 2. * inset],
                radius - inset,
                0,
                Some((&[glow, 0, 0, glow], &[0., 0.06, 0.94, 1.], inset * 2.)),
            );
            shape(
                g,
                [l + rim / 2., t + rim / 2., w - rim, h - rim],
                radius - rim / 2.,
                0,
                Some((&[shine, edge, edge, shine], &[0., 0.24, 0.76, 1.], rim)),
            );
            for (i, (s, &[x, y, n])) in slots.iter().zip(&self.boxes).enumerate() {
                let x = x + self.shifts.get(i).copied().unwrap_or_default();
                if s.key.is_empty() {
                    shape(
                        g,
                        [x - rim / 2., t + 26. * u, rim * 1.5, 150. * u],
                        0.,
                        contrast,
                        None,
                    );
                    shape(
                        g,
                        [x - rim / 2., t + 26. * u, rim, 150. * u],
                        0.,
                        line,
                        None,
                    );
                    continue;
                }
                if self
                    .pressed
                    .as_ref()
                    .is_some_and(|p| p.dragging && p.index == i)
                {
                    continue;
                }
                let mut b = [x, y, n];
                if let Some((_, from, start)) =
                    self.returning.as_ref().filter(|(k, _, _)| k == &s.key)
                {
                    let factor = 0.7f32.powf(start.elapsed().as_secs_f32() * 60.);
                    for (v, origin) in b.iter_mut().zip(from) {
                        *v += (origin - *v) * factor;
                    }
                }
                let mut active = self.search;
                if let Some((_, start)) = self.bounce.as_ref().filter(|(k, _)| k == &s.key) {
                    let elapsed = start.elapsed().as_secs_f32();
                    if s.key == SEARCH {
                        let scale = if elapsed < 0.1 {
                            active = false;
                            0.7 + 0.3 * (1. - elapsed * 10.).powi(2)
                        } else {
                            let f = (1. - (elapsed - 0.1) * 4.).max(0.);
                            1. - 0.3 * (f.powi(3) - 0.5 * f * (std::f32::consts::PI * f).sin())
                        };
                        let offset = n * (1. - scale) / 2.;
                        b = [x + offset, y + offset, n * scale];
                    } else {
                        let phase = (elapsed % 0.56) / 0.28 - 1.;
                        b[1] -= 22. * dpi * (1. - phase * phase);
                    }
                }
                images.draw(g, &s.key, active, b);
                if !s.windows.is_empty() {
                    let d = (8. * u).max(1.);
                    let cx = x + n / 2.;
                    let cy = t + h - 12. * u;
                    let outer = d + rim;
                    shape(
                        g,
                        [cx - outer / 2., cy - outer / 2., outer, outer],
                        outer / 2.,
                        contrast,
                        None,
                    );
                    shape(g, [cx - d / 2., cy - d / 2., d, d], d / 2., fg, None);
                }
            }
        });
        self.update_tag(slots);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    if crate::popup::handle(hwnd, msg, wp, lp) {
        return 1;
    }
    let handled = DOCKS.with(|cell| {
        let Ok(mut state) = cell.try_borrow_mut() else {
            return false;
        };
        let Some(docks) = state.as_mut() else {
            return false;
        };
        let Some(d) = docks.all.iter_mut().find(|d| d.hwnd == hwnd) else {
            return false;
        };
        match msg {
            LOADED => {
                // Discard full-size source bitmaps immediately, but batch layout and painting.
                docks.images.collect_loaded();
                SetTimer(hwnd, FLUSH, 30, None);
            }
            WM_TIMER if wp == FLUSH => {
                KillTimer(hwnd, FLUSH);
                docks.poll(false);
            }
            WM_TIMER if wp == POLL => docks.poll(false),
            WM_TIMER if wp == WATCH_SEARCH => {
                let shown = tracker::search_shown();
                for d in &mut docks.all {
                    let lit = d.search_lit(shown);
                    if lit != d.search {
                        d.search = lit;
                        if !d.auto || d.slide < 1. {
                            d.render(&docks.slots, &docks.images);
                        }
                    }
                }
                if !timer_needs(&docks.all).1 {
                    KillTimer(hwnd, WATCH_SEARCH);
                }
            }
            WM_TIMER if wp == FRAME => {
                if !d.advance() {
                    KillTimer(hwnd, FRAME);
                    d.ticking = false;
                }
                d.render(&docks.slots, &docks.images);
            }
            APPBAR if wp == ABN_POSCHANGED as usize => {
                if !d.auto {
                    let before = d.reservation;
                    d.position();
                    if before != d.reservation {
                        d.render(&docks.slots, &docks.images);
                    }
                }
            }
            APPBAR if wp == ABN_FULLSCREENAPP as usize => {
                d.fullscreen_reported = lp != 0;
                docks.poll(false)
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => crate::shell::refresh(),

            WM_CLOSE => crate::shell::quit(),
            _ => {
                let over = d.pointer.is_some();
                let opening = d.opening_search;
                let handled = d.input(msg, lp, &mut docks.slots, &docks.images);
                if opening != d.opening_search {
                    docks.timers();
                } else if d.auto && over != d.pointer.is_some() {
                    if over {
                        docks.timers();
                    } else {
                        docks.poll(false);
                    }
                }
                return handled;
            }
        }
        true
    });
    if handled {
        0
    } else {
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

#[test]
fn auto_hidden_docks_suspend_shared_scans_until_edge_entry() {
    let mut screens = [Dock::default(), Dock::default()];
    for d in &mut screens {
        d.auto = true;
        d.slide = 1.;
        d.search = true;
    }
    assert_eq!(timer_needs(&screens), (false, false));
    screens[1].pointer = Some((500., 99.));
    assert_eq!(timer_needs(&screens), (true, true));
    screens[0].pointer = Some((100., 99.));
    screens[1].pointer = None;
    assert_eq!(timer_needs(&screens), (true, true));
    screens[0].pointer = None;
    screens[1].fullscreen_reported = true;
    assert_eq!(timer_needs(&screens), (true, false));
    screens[1].fullscreen_reported = false;
    assert_eq!(timer_needs(&screens), (false, false));
}

#[test]
fn search_waits_for_startup_then_reverts_on_close_or_timeout() {
    let mut d = Dock::default();
    d.opening_search = Some(Instant::now());
    assert!(d.search_lit(false));
    assert!(d.search_lit(true));
    assert!(!d.search_lit(false));
    d.opening_search = Some(Instant::now() - std::time::Duration::from_secs(2));
    assert!(!d.search_lit(false));
}

#[test]
fn edge_entry_and_leave_settle_at_the_configured_slide_endpoints() {
    let mut d = Dock::default();
    (d.auto, d.animate, d.slide, d.pointer) = (true, true, 1., Some((100., 99.)));
    let settled = Instant::now() - std::time::Duration::from_millis(260);
    d.sliding = Some((settled, 1.));
    d.advance();
    assert_eq!(d.slide, 0.);
    d.pointer = None;
    d.sliding = Some((settled, 0.));
    d.advance();
    assert_eq!(d.slide, 1.);
    assert!(d.sliding.is_none());
}

#[test]
fn tooltip_moves_and_resizes_when_the_title_changes() {
    unsafe {
        let _g = crate::icons::GdiPlus::start().unwrap();
        let mut d = Dock::default();
        (d.width, d.base, d.dpi) = (2000, 108., 2.25);
        d.pos = POINT {
            x: -20000,
            y: -20000,
        };
        d.pointer = Some((120., 120.));
        d.boxes.push([100., 100., 108.]);
        let mut slots = [Slot::new("app", "A")];
        let rect = |h| {
            let mut r = RECT::default();
            assert_ne!(GetWindowRect(h, &mut r), 0);
            (r.left, r.right - r.left)
        };
        d.update_tag(&slots);
        let (x, width) = rect(d.tag);
        d.boxes[0][0] += 10.;
        d.update_tag(&slots);
        assert_eq!(rect(d.tag), (x + 10, width));
        slots[0].name = "Longer title".into();
        d.update_tag(&slots);
        assert!(rect(d.tag).1 > width);
        DestroyWindow(d.tag);
    }
}

#[test]
fn crowded_dock_keeps_every_icon_on_screen() {
    let mut d = Dock::default();
    (d.width, d.height, d.base, d.max, d.dpi) = (1920, 280, 96., 168., 1.);
    let mut items = vec![Slot::new("app", "App"); 18];
    items.insert(17, Slot::default());
    d.blend = 1.;
    for x in (0..=1920).step_by(20) {
        d.anchor = Some(x as f32);
        let [left, _, width, _] = d.layout(&items);
        assert!(left >= -0.01 && left + width <= 1920.01);
        for (i, &[x, y, n]) in d.boxes.iter().enumerate() {
            if !items[i].key.is_empty() {
                assert!(x >= 0. && x + n <= 1920.);
                assert_eq!(d.hit(x + n / 2., y + n / 2.), Some(i));
            }
        }
    }
}

#[test]
fn pointer_keeps_its_position_as_icons_grow() {
    let mut d = Dock::default();
    (d.width, d.height, d.base, d.max, d.dpi) = (1000, 320, 132., 231., 2.);
    let items = [
        Slot::new("a", "A"),
        Slot::new("b", "B"),
        Slot::new("c", "C"),
    ];
    assert_eq!(d.layout(&items), [230., 108., 540., 202.]);
    assert_eq!(d.boxes[0], [264., 143., 132.]);
    assert_eq!(d.boxes[1], [434., 143., 132.]);
    d.anchor = Some(500.);
    d.blend = 1.;
    d.layout(&items);
    assert_eq!(d.boxes[1][2], 231.);
    assert!((d.boxes[1][0] + 115.5 - 500.).abs() < 0.01);
}

#[test]
fn shell_hosts_match_only_the_executable_name() {
    assert!(is_shell_host(
        r"C:\Windows\SystemApps\ShellExperienceHost_cw5n1h2txyewy\ShellExperienceHost.exe"
    ));
    assert!(is_shell_host("SearchHost.exe"));
    assert!(is_shell_host("StartMenuExperienceHost.exe"));
    assert!(!is_shell_host(r"C:\Windows\explorer.exe"));
    assert!(!is_shell_host(r"C:\ShellExperienceHost.exe\app.exe"));
}
