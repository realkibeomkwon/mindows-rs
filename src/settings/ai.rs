use super::*;
use crate::usage::settings::{self, Action, Period, State};
use Period::*;

pub(super) const TIMER: usize = 1;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Master,
    Startup,
    Service(usize),
    Show(usize),
    Relogin(usize),
    Login(usize),
    Refresh(usize),
    Display(usize, Period),
}
use Kind::*;
#[derive(Clone, Copy)]
pub(super) struct Row {
    pub kind: Kind,
    pub y: i32,
}
impl Row {
    pub fn bounds(self, width: i32) -> [i32; 4] {
        let right = width - 42;
        let display = 302.min(right - 226);
        let y = self.y - SCROLL.get();
        match self.kind {
            Master | Startup => [262, y, right - 262, 46],
            Service(_) => [262, y, right - 332, 44],
            Show(_) => [right - 38, y + 11, 38, 22],
            Login(_) => [right - 64, y + 8, 64, 28],
            Relogin(_) => [380, y, 88, 28],
            Refresh(_) => [302, y, 72, 28],
            Display(_, FiveHour) => [display, y, 90, 28],
            Display(_, Weekly) => [display + 96, y, 78, 28],
            Display(_, Auto) => [display + 180, y, 46, 28],
        }
    }
    pub fn hit(self, x: i32, y: i32, width: i32) -> bool {
        let [left, top, w, h] = self.bounds(width);
        (left..left + w).contains(&x) && (top..top + h).contains(&y)
    }
}

#[derive(Default)]
pub(super) struct Page {
    pub state: Option<State>,
    pub expanded: Option<usize>,
    pub rows: Vec<Row>,
    pub bottom: i32,
}
impl Page {
    fn layout(&mut self) {
        self.rows.clear();
        self.rows.push(Row {
            kind: Master,
            y: 62,
        });
        self.bottom = 108;
        let Some(state) = &self.state else { return };
        self.rows.push(Row {
            kind: Startup,
            y: 109,
        });
        let mut y = 190;
        let order = ["codex", "claude", "gemini", "agy", "grok", "opencode"];
        let mut providers: Vec<_> = state.providers.iter().enumerate().collect();
        providers.sort_by_key(|(_, p)| order.iter().position(|id| *id == p.id));
        for (i, p) in providers {
            self.rows.push(Row {
                kind: Service(i),
                y,
            });
            self.rows.push(Row {
                kind: if p.available { Show(i) } else { Login(i) },
                y,
            });
            y += 44;
            if self.expanded == Some(i) {
                if p.available {
                    self.rows.push(Row {
                        kind: Refresh(i),
                        y: y + 25,
                    });
                    self.rows.push(Row {
                        kind: Relogin(i),
                        y: y + 25,
                    });
                    y += 60;
                } else {
                    y += 36;
                }
                for period in [FiveHour, Weekly, Auto] {
                    self.rows.push(Row {
                        kind: Display(i, period),
                        y,
                    });
                }
                y += 42;
            }
        }
        self.bottom = y;
    }
}
thread_local! {
 pub(super) static DATA:RefCell<Page>=RefCell::new(Page::default());
}
pub(super) fn count() -> usize {
    DATA.with_borrow(|p| p.rows.len())
}
pub(super) fn row(i: usize) -> Row {
    DATA.with_borrow(|p| p.rows[i])
}
pub(super) fn height() -> i32 {
    DATA.with_borrow(|p| p.bottom + 102)
}
pub(super) unsafe fn open(h: HWND) {
    let state = settings::load();
    let expanded = state
        .as_ref()
        .and_then(|s| s.providers.iter().position(|p| p.id == "codex"));
    let mut page = Page {
        state,
        expanded,
        ..Page::default()
    };
    page.layout();
    DATA.set(page);
    SetTimer(h, TIMER, 1000, None);
}
pub(super) unsafe fn close(h: HWND) {
    KillTimer(h, TIMER);
    DATA.take();
}
pub(super) unsafe fn update(h: HWND) {
    let state = settings::load();
    if DATA.with_borrow(|p| p.state == state) {
        return;
    }
    let focused = DATA.with_borrow(|p| p.rows.get(FOCUS.get() as usize).map(|r| r.kind));
    controls::clear_rows(h);
    DATA.with_borrow_mut(|p| {
        p.state = state;
        p.layout();
        FOCUS.set(
            p.rows
                .iter()
                .position(|r| Some(r.kind) == focused)
                .map_or(-1, |i| i as i32),
        );
    });
    scroll(h, SCROLL.get());
}
pub(super) unsafe fn activate(h: HWND, i: usize) {
    let kind = row(i).kind;
    if kind == Master {
        config::set("ShowUsage", json!(config::get()["ShowUsage"] != true));
        return;
    }
    if let Service(index) = kind {
        controls::clear_rows(h);
        DATA.with_borrow_mut(|p| {
            p.expanded = (p.expanded != Some(index)).then_some(index);
            p.layout();
            FOCUS.set(p.rows.iter().position(|r| r.kind == kind).unwrap() as i32);
        });
        let y = row_y(FOCUS.get() as usize);
        scroll(h, SCROLL.get() + y.min(0) + (y + 146 - size(h).1).max(0));
        return;
    }
    if !config::writable() {
        return;
    }
    if let Login(j) | Relogin(j) = kind {
        let Some((name, id)) = DATA.with_borrow(|p| {
            let service = p.state.as_ref()?.providers.get(j)?;
            (service.installed && !service.refreshing)
                .then(|| (service.name.clone(), service.id.clone()))
        }) else {
            return;
        };
        let hint = if matches!(id.as_str(), "agy" | "gemini") {
            "로그인을 마친 후 /exit를 입력하세요."
        } else {
            "로그인을 마치면 사용량을 다시 확인합니다."
        };
        let msg = wide(&format!("{name} 로그인 터미널을 열까요?\n\n{hint}"));
        if MessageBoxW(
            h,
            msg.as_ptr(),
            w!("AI 사용량"),
            MB_OKCANCEL | MB_ICONINFORMATION,
        ) != IDOK
            || !DATA.with_borrow(|p| {
                p.state
                    .as_ref()
                    .and_then(|s| s.providers.get(j))
                    .is_some_and(|p| p.id == id)
            })
        {
            return;
        }
    }
    let state = DATA.with_borrow(|p| p.state.clone());
    let ok = (|| {
        let Some(s) = state else { return false };
        let action = match kind {
            Startup => return toggle_login(),
            Display(j, period) if period != FiveHour || s.providers[j].supports_five_hour => {
                Action::Period(j, period)
            }
            Show(j) => {
                let service = &s.providers[j];
                if service.shown && !service.can_hide || config::get()["ShowUsage"] != true {
                    return true;
                }
                Action::Shown(j, !service.shown)
            }
            Login(j) | Relogin(j) if s.providers[j].installed => Action::Login(j),
            Refresh(j) if !s.providers[j].refreshing => Action::Refresh(j),
            _ => return true,
        };
        s.send(action)
    })();
    if !ok {
        MessageBoxW(
            h,
            w!("요청을 처리하지 못했습니다. 서비스 설치 상태와 설정을 확인하세요."),
            w!("AI 사용량"),
            MB_ICONWARNING,
        );
    }
    update(h);
}

#[test]
fn expanded_service_keeps_command_targets_and_separate_hit_areas() {
    let mut state = settings::load().unwrap();
    state.providers[1].available = true;
    state.providers[1].installed = true;
    state.providers[0].available = false;
    state.providers[0].installed = true;
    let mut page = Page {
        state: Some(state),
        expanded: Some(1),
        ..Default::default()
    };
    page.layout();
    let providers = &page.state.as_ref().unwrap().providers;
    let names = page
        .rows
        .iter()
        .filter_map(|r| match r.kind {
            Service(i) => Some(providers[i].name.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "ChatGPT",
            "Claude",
            "Gemini",
            "Antigravity",
            "Grok",
            "OpenCode"
        ]
    );
    let target = |p: &Page, x, y| {
        p.rows
            .iter()
            .filter(|r| r.hit(x, y, 820))
            .map(|r| r.kind)
            .collect::<Vec<_>>()
    };
    assert!(target(&page, 320, 212) == [Service(1)]);
    assert!(target(&page, 760, 212) == [Show(1)]);
    assert!(target(&page, 320, 270) == [Refresh(1)]);
    assert!(target(&page, 410, 270) == [Relogin(1)]);
    assert!(target(&page, 320, 310) == [Display(1, FiveHour)]);
    assert!(target(&page, 410, 310) == [Display(1, Weekly)]);
    assert!(target(&page, 500, 310) == [Display(1, Auto)]);
    assert!(target(&page, 740, 350) == [Login(0)]);
    page.expanded = Some(0);
    page.layout();
    assert!(target(&page, 410, 320) == [Display(0, Weekly)]);
    page.expanded = None;
    page.layout();
    assert!(target(&page, 740, 250) == [Login(0)]);
    assert!(!page
        .rows
        .iter()
        .any(|r| matches!(r.kind, Refresh(_) | Relogin(_) | Display(_, _))));
}
