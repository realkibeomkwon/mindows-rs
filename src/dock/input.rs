use super::*;
use serde_json::json;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
#[derive(Clone, Copy)]
pub struct Press {
    pub index: usize,
    pub dragging: bool,
    home: usize,
    pub(super) remove: bool,
    at: (f32, f32),
    grab: (f32, f32),
    size: f32,
}

#[test]
fn dragging_a_pin_off_the_shelf_closes_and_reopens_its_gap() {
    let mut d = Dock::default();
    (d.width, d.height, d.base, d.max, d.dpi) = (1000, 160, 66., 115.5, 1.);
    let slots = [Slot::new("a", "A"), Slot::new("b", "B")];
    d.pressed = Some(Press {
        index: 0,
        home: 0,
        dragging: true,
        remove: true,
        at: (0., 0.),
        grab: (0., 0.),
        size: 66.,
    });
    d.shifts = vec![85., 0.];
    d.anchor = Some(500.);
    assert!(d.advance());
    assert!((100. ..185.).contains(&d.layout(&slots)[2]));
    for _ in 0..24 {
        d.advance();
    }
    assert_eq!(d.layout(&slots)[2], 100.);
    assert_eq!(d.boxes[0][2], 0.);
    assert!(d.shifts.is_empty());
    d.pressed.as_mut().unwrap().remove = false;
    for _ in 0..24 {
        d.advance();
    }
    assert_eq!(d.layout(&slots)[2], 185.);
    assert_eq!(d.boxes[0][2], 66.);
}

fn pin(s: &Slot, before: Option<&str>, remove: bool) {
    let mut pins = crate::config::get()["Pinned"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let same = |item: &serde_json::Value, key: &str| {
        item["Path"]
            .as_str()
            .is_some_and(|p| p.eq_ignore_ascii_case(key))
    };
    let old = pins.iter().find(|p| same(p, &s.key)).cloned();
    pins.retain(|p| !same(p, &s.key));
    if !remove {
        let index = before
            .and_then(|key| pins.iter().position(|p| same(p, key)))
            .unwrap_or(pins.len());
        pins.insert(
            index,
            old.unwrap_or_else(|| json!({"Name":s.name,"Path":s.key})),
        );
    }
    crate::config::set("Pinned", pins.into());
}
unsafe fn launch(path: &str, args: &str) {
    crate::launch::open(path, args, false);
}
unsafe fn focus(h: HWND) {
    if IsIconic(h) != 0 {
        ShowWindowAsync(h, SW_RESTORE);
    }
    SetForegroundWindow(h);
}
fn browser(path: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match filename(path).as_str() {
        "chrome.exe" | "whale.exe" => ("--new-window", "--incognito", "새 시크릿 창"),
        "msedge.exe" => ("--new-window", "--inprivate", "새 InPrivate 창"),
        "brave.exe" | "vivaldi.exe" => ("--new-window", "--incognito", "새 개인 창"),
        "opera.exe" => ("--new-window", "--private", "새 개인 창"),
        "firefox.exe" => ("-new-window", "-private-window", "새 사생활 보호 창"),
        _ => return None,
    })
}
impl Dock {
    unsafe fn click(&mut self, s: &Slot) {
        if s.key == TRASH {
            launch("shell:RecycleBinFolder", "");
            return;
        }
        if s.key == SEARCH {
            let keys = [
                (VK_LWIN, 0),
                (b'S' as u16, 0),
                (b'S' as u16, KEYEVENTF_KEYUP),
                (VK_LWIN, KEYEVENTF_KEYUP),
            ]
            .map(|(key, flags)| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: key,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            });
            let open = tracker::search_shown();
            if SendInput(4, keys.as_ptr(), size_of::<INPUT>() as i32) != 4 || open {
                return;
            }
            self.search = true;
            self.opening_search = Some(Instant::now());
        } else if s.windows.is_empty() {
            if filename(&s.key) == "explorer.exe" || !crate::shell::tray_open(&s.key) {
                launch(&s.key, "");
            }
        } else {
            let h = if s.windows.contains(&GetForegroundWindow()) {
                s.windows[s.windows.len() - 1]
            } else {
                s.windows[0]
            };
            focus(h);
            return;
        }
        self.bounce = Some((s.key.clone(), Instant::now()));
        self.tick();
    }

    unsafe fn menu(&mut self, s: &Slot, [x, y, n]: [f32; 3]) {
        if s.key == SEARCH {
            return;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let add = |id: usize, text: &str| {
            let flags = if id == 0 {
                MF_SEPARATOR
            } else if id == 3 && s.pinned {
                MF_CHECKED
            } else {
                0
            };
            AppendMenuW(menu, flags, id, wide(&text.replace('&', "&&")).as_ptr());
        };
        let browser = browser(&s.key);
        if s.key == TRASH {
            add(1, "열기");
            add(2, "휴지통 비우기...");
        } else {
            for (i, h) in s.windows.iter().enumerate() {
                let text = tracker::title(*h);
                add(i + 10, if text.is_empty() { &s.name } else { &text });
            }
            if !s.windows.is_empty() {
                add(0, "");
            }
            if let Some((_, _, label)) = browser {
                add(4, "새 창");
                add(5, label);
                add(0, "");
            } else if !s.windows.is_empty() {
                add(4, "새 창");
                add(0, "");
            }
            add(3, "Dock에 유지");
            if !s.key.to_lowercase().starts_with("shell:") {
                add(6, "파일 위치 열기");
            }
            add(0, "");
            if s.windows.is_empty() {
                add(1, "열기");
            } else {
                add(7, "종료");
            }
        }
        SetForegroundWindow(self.hwnd);
        let cmd = crate::popup::track(
            menu,
            TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_CENTERALIGN | TPM_RIGHTBUTTON,
            self.pos.x + (x + n / 2.) as i32,
            self.pos.y + y as i32,
            self.hwnd,
        );
        match cmd {
            1 => self.click(s),
            2 => {
                SHEmptyRecycleBinW(self.hwnd, null(), 0);
            }
            3 => pin(s, None, s.pinned),
            4 => launch(&s.key, browser.map_or("", |b| b.0)),
            5 => {
                if let Some((_, arg, _)) = browser {
                    launch(&s.key, arg)
                }
            }
            6 => launch("explorer.exe", &format!("/select,\"{}\"", s.key)),
            7 => {
                for h in &s.windows {
                    if IsWindow(*h) != 0 {
                        PostMessageW(*h, WM_CLOSE, 0, 0);
                    }
                }
            }
            10.. => {
                if let Some(h) = s.windows.get((cmd - 10) as usize) {
                    focus(*h)
                }
            }
            _ => {}
        }
        self.hover(None);
    }

    unsafe fn drag(
        &mut self,
        p: &mut Press,
        x: f32,
        y: f32,
        slots: &mut Vec<Slot>,
        images: &draw::Images,
    ) {
        if matches!(slots[p.index].key.as_str(), TRASH | SEARCH) {
            return;
        }
        if !p.dragging {
            if (x - p.at.0).abs() < GetSystemMetrics(SM_CXDRAG) as f32
                && (y - p.at.1).abs() < GetSystemMetrics(SM_CYDRAG) as f32
            {
                return;
            }
            p.dragging = true;
            self.ghost = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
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
        }
        let [l, t, w] = self.zone;
        let margin = self.base / 2.;
        let outside = x < l - margin
            || x > l + w + margin
            || y < t - margin
            || y > self.height as f32 + margin;
        p.remove = outside && slots[p.index].pinned;
        let mut target = if p.remove { p.index } else { p.home };
        if !outside {
            let first = usize::from(slots.first().is_some_and(|s| s.key == SEARCH));
            let end = first
                + slots
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| *i != p.index && s.pinned)
                    .count();
            let drop = self
                .boxes
                .iter()
                .enumerate()
                .filter(|(i, b)| *i != p.index && x > b[0] + b[2] / 2.)
                .count();
            if drop <= end || slots[p.index].pinned {
                target = drop.clamp(first, end)
            }
        }
        if target != p.index {
            self.shifts.resize(slots.len(), 0.);
            for (offset, b) in self.shifts.iter_mut().zip(&self.boxes) {
                *offset += b[0];
            }
            let old = self.shifts.remove(p.index);
            self.shifts.insert(target, old);
            for (offset, b) in self.shifts.iter_mut().zip(&self.boxes) {
                *offset -= b[0];
            }
            self.shifts[target] = 0.;
            let item = slots.remove(p.index);
            slots.insert(target, item);
            p.index = target;
        }
        let width = p.size.max(76. * self.dpi);
        let pad = 36. * self.dpi;
        let pos = POINT {
            x: self.pos.x + (x - p.grab.0 - (width - p.size) / 2.).round() as i32,
            y: self.pos.y + (y - p.grab.1 - pad).round() as i32,
        };
        draw::layer(
            self.ghost,
            pos,
            width.ceil() as i32,
            (p.size + pad).ceil() as i32,
            |g| {
                if p.remove {
                    draw::label(g, "제거", width / 2., 0., 24. * self.dpi, Some(self.light));
                }
                images.draw(
                    g,
                    &slots[p.index].key,
                    false,
                    [(width - p.size) / 2., pad, p.size],
                );
            },
        );
        ShowWindow(self.ghost, SW_SHOWNOACTIVATE);
    }

    pub unsafe fn input(
        &mut self,
        msg: u32,
        lp: isize,
        slots: &mut Vec<Slot>,
        images: &draw::Images,
    ) -> bool {
        let x = lp as i16 as f32;
        let y = (lp >> 16) as i16 as f32;
        match msg {
            WM_MOUSEMOVE => {
                let mut pt = POINT::default();
                let (x, y) = if GetCursorPos(&mut pt) != 0 {
                    ((pt.x - self.pos.x) as f32, (pt.y - self.pos.y) as f32)
                } else {
                    (x, y)
                };
                if self.pointer.is_none() {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    });
                }
                if let Some(mut p) = self.pressed.take() {
                    self.drag(&mut p, x, y, slots, images);
                    self.pressed = Some(p);
                } else if self.pointer.is_some() && self.max == self.base && self.slide == 0. {
                    self.pointer = Some((x, y));
                    if self.hit(x, y) != self.tag_index {
                        self.update_tag(slots);
                    }
                    return true;
                }
                self.hover(Some((x, y)));
            }
            WM_MOUSELEAVE => {
                if self.pressed.is_none() {
                    self.hover(None);
                }
            }
            WM_LBUTTONDOWN => {
                if let Some(i) = self.hit(x, y).filter(|&i| i < slots.len()) {
                    let [l, t, n] = self.boxes[i];
                    self.pressed = Some(Press {
                        index: i,
                        home: i,
                        dragging: false,
                        remove: false,
                        at: (x, y),
                        grab: (x - l, y - t),
                        size: n,
                    });
                    SetCapture(self.hwnd);
                }
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                if let Some(p) = self.pressed.take() {
                    if GetCapture() == self.hwnd {
                        ReleaseCapture();
                    }
                    if !self.ghost.is_null() {
                        DestroyWindow(self.ghost);
                        self.ghost = null_mut();
                    }
                    if p.dragging {
                        self.collapse = 0.;
                        if msg == WM_LBUTTONUP && !p.remove {
                            self.returning = Some((
                                slots[p.index].key.clone(),
                                [x - p.grab.0, y - p.grab.1, p.size],
                                Instant::now(),
                            ));
                        }
                        if msg == WM_LBUTTONUP && (p.remove || p.index != p.home) {
                            let before = slots[p.index + 1..]
                                .iter()
                                .find(|s| s.pinned)
                                .map(|s| s.key.as_str());
                            pin(&slots[p.index], before, p.remove);
                        } else if p.index != p.home {
                            let s = slots.remove(p.index);
                            slots.insert(p.home, s);
                        }
                        let [left, top, width] = self.zone;
                        self.hover(
                            (msg == WM_LBUTTONUP
                                && x >= left
                                && x < left + width
                                && y >= top
                                && y < self.height as f32)
                                .then_some((x, y)),
                        );
                        crate::shell::refresh();
                    } else if msg == WM_LBUTTONUP {
                        self.click(&slots[p.index]);
                    }
                }
            }
            WM_RBUTTONUP => {
                if let Some(i) = self.hit(x, y).filter(|&i| i < slots.len()) {
                    self.menu(&slots[i], self.boxes[i]);
                }
            }
            _ => return false,
        }
        true
    }
}
