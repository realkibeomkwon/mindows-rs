use super::*;
use crate::bar::usage_logo;
use crate::usage::settings::Period::*;
use ai::Kind::*;

impl Canvas {
    pub(super) unsafe fn ai(&self, width: i32, d: &Value) {
        let right = width - 42;
        let offset = SCROLL.get();
        let muted = self.fg & 0xbbffffff;
        let enabled = d["ShowUsage"] == true;
        let writable = config::writable();
        ai::DATA.with_borrow(|page| {
            self.rect(
                [
                    244,
                    62 - offset,
                    width - 268,
                    if page.state.is_some() { 93 } else { 46 },
                ],
                14,
                self.card,
            );
            let providers = page
                .state
                .as_ref()
                .map(|s| s.providers.as_slice())
                .unwrap_or_default();
            for (i, row) in page.rows.iter().enumerate() {
                let bounds = row.bounds(width);
                let [x, y, w, h] = bounds;
                let focus = FOCUS.get() == i as i32;
                let dim = |active: bool| {
                    if !active {
                        self.rect(bounds, 6, self.card & 0x99ffffff);
                    }
                };
                match row.kind {
                    Master | Startup => {
                        let master = row.kind == Master;
                        let (label, on) = if master {
                            ("메뉴 막대에 잔여량 표시", enabled)
                        } else {
                            self.rect([262, y - 1, right - 262, 1], 0, self.line);
                            ("로그인 시 Mindows 자동 실행", LOGIN.get())
                        };
                        controls::row(i, label, bounds, Some(on), master || writable);
                        self.text(label, [x, y, w - 46, h], 0, false, self.fg);
                        self.switch(right - 38, y + 12, i, on);
                        dim(master || writable);
                    }
                    Service(j) => {
                        let p = &providers[j];
                        let expanded = page.expanded == Some(j);
                        if row.y == 190 {
                            self.text("서비스 관리", [248, y - 32, 160, 30], 4, false, muted);
                            self.rect([244, y, width - 268, page.bottom - 190], 14, self.card);
                        } else {
                            self.rect([x, y - 1, right - x, 1], 0, self.line);
                        }
                        if focus {
                            self.rect(bounds, 6, self.accent & 0x22ffffff);
                        }
                        self.text(
                            if expanded { "\u{e70d}" } else { "\u{e76c}" },
                            [x, y, 12, h],
                            5,
                            true,
                            if focus { self.accent } else { muted },
                        );
                        usage_logo(self.g, p.logo, x + 19, y + 13, 18, self.fg);
                        let status = if p.refreshing {
                            "확인 중".into()
                        } else if !p.installed && !p.available {
                            "설치 필요".into()
                        } else if !p.available {
                            "연결 안 됨".into()
                        } else if !p.error.is_empty() {
                            "확인 실패".into()
                        } else if p.left == "–" {
                            "정보 없음".into()
                        } else {
                            format!("{} 남음", p.left)
                        };
                        controls::row(
                            i,
                            &format!(
                                "{} {status} {}",
                                p.name,
                                if expanded { "접기" } else { "펼치기" }
                            ),
                            bounds,
                            None,
                            true,
                        );
                        let end = right - if p.available { 114 } else { 135 };
                        self.text(&p.name, [x + 47, y, end - x - 47, h], 0, false, self.fg);
                        self.text(&status, [end, y, 68, h], 4, true, muted);
                        if expanded {
                            if p.available {
                                let connected =
                                    !p.refreshing && p.error.is_empty() && p.updated != "–";
                                let label = if connected {
                                    "연결됨"
                                } else if p.refreshing {
                                    "확인 중"
                                } else {
                                    "확인 필요"
                                };
                                let color = if connected {
                                    if self.window == u32::MAX {
                                        0xff168443
                                    } else {
                                        0xff52d887
                                    }
                                } else {
                                    muted
                                };
                                self.rect([302, y + 51, 7, 7], 4, color);
                                self.text(label, [315, y + 43, 55, 22], 4, false, color);
                                let mut detail = if !p.error.is_empty() {
                                    p.error.clone()
                                } else if p.id == "gemini" {
                                    "Gemini 모델 · 로그인/새로고침 공유 · ".into()
                                } else if p.id == "agy" {
                                    "Claude·GPT 모델 · 로그인/새로고침 공유 · ".into()
                                } else if p.plan.is_empty() {
                                    String::new()
                                } else {
                                    format!("{} 요금제  ·  ", p.plan)
                                };
                                if p.error.is_empty() {
                                    detail += &format!("마지막 업데이트 {}", p.updated);
                                }
                                self.text(&detail, [369, y + 43, right - 369, 22], 4, false, muted);
                            } else {
                                let note = if p.installed {
                                    "로그인 후 사용량을 확인할 수 있습니다.".into()
                                } else if matches!(p.id.as_str(), "gemini" | "agy") {
                                    "Antigravity CLI(agy)를 설치한 뒤 로그인하세요.".into()
                                } else {
                                    format!("{} CLI를 설치한 뒤 로그인하세요.", p.id)
                                };
                                self.text(&note, [280, y + 40, right - 280, 30], 4, false, muted);
                            }
                        }
                    }
                    Show(j) => {
                        let p = &providers[j];
                        let active = writable && enabled && (!p.shown || p.can_hide);
                        controls::row(
                            i,
                            &format!("{} 메뉴 막대에 표시", p.name),
                            bounds,
                            Some(p.shown),
                            active,
                        );
                        self.switch(x, y, i, p.shown);
                        dim(active);
                    }
                    Login(j) | Refresh(j) | Relogin(j) | Display(j, _) => {
                        let p = &providers[j];
                        let (label, active) = match row.kind {
                            Display(_, FiveHour) => ("5시간 사용량", p.supports_five_hour),
                            Display(_, Weekly) => ("주간 사용량", true),
                            Display(_, Auto) => ("자동", true),
                            Refresh(_) => ("새로고침", !p.refreshing),
                            Login(_) => ("로그인", p.installed && !p.refreshing),
                            _ => ("다시 로그인", p.installed && !p.refreshing),
                        };
                        let checked = match row.kind {
                            Display(_, period) => Some(period == p.period),
                            _ => None,
                        };
                        controls::row(
                            i,
                            &format!("{} {label}", p.name),
                            bounds,
                            checked,
                            active && writable,
                        );
                        let primary = matches!(row.kind, Login(_)) || checked == Some(true);
                        if focus {
                            self.rect([x - 2, y - 2, w + 4, h + 4], 8, self.accent);
                            self.rect([x - 1, y - 1, w + 2, h + 2], 7, self.card);
                        }
                        self.rect(bounds, 6, if primary { self.accent } else { self.line });
                        if !primary {
                            self.rect([x + 1, y + 1, w - 2, h - 2], 5, self.window);
                        }
                        self.text(
                            label,
                            bounds,
                            if checked.is_some() { 4 } else { 0 },
                            true,
                            if primary { u32::MAX } else { self.fg },
                        );
                        dim(active && writable);
                    }
                }
            }
            let Some(state) = &page.state else {
                return;
            };
            let bottom = page.bottom - offset;
            self.text(
                "메뉴 막대 미리보기",
                [248, bottom + 4, 220, 30],
                4,
                false,
                muted,
            );
            self.rect([244, bottom + 35, width - 268, 44], 14, self.card);
            let mut items: Vec<_> = state
                .providers
                .iter()
                .filter(|p| p.available && p.shown)
                .collect();
            if items.is_empty() {
                items.extend(state.providers.iter().filter(|p| p.available));
            }
            if !enabled || items.is_empty() {
                self.text(
                    if enabled {
                        "연결된 서비스가 없습니다."
                    } else {
                        "메뉴 막대에 표시하지 않음"
                    },
                    [244, bottom + 35, width - 268, 44],
                    4,
                    true,
                    muted,
                );
                return;
            }
            items.sort_by_key(|p| {
                d["UsageOrder"]
                    .as_array()
                    .and_then(|a| a.iter().position(|id| id == &p.id))
                    .unwrap_or(usize::MAX)
            });
            let n = items.len() as i32;
            let step = ((width - 274) / n).min(78);
            let mut x = (width + 220 - step * n) / 2;
            for p in items {
                let color = if p.error.is_empty() { self.fg } else { muted };
                usage_logo(self.g, p.logo, x + 2, bottom + 50, 14, color);
                self.text(
                    &p.left,
                    [x + 17, bottom + 35, step - 17, 44],
                    4,
                    false,
                    color,
                );
                x += step;
            }
        });
    }
}
