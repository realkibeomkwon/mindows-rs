use super::*;
use windows_sys::{core::GUID, Win32::System::Shutdown::*};

#[link(name = "powrprof", kind = "raw-dylib")]
extern "system" {
    pub(super) fn PowerGetEffectiveOverlayScheme(scheme: *mut GUID) -> u32;
    pub(super) fn PowerSetActiveOverlayScheme(scheme: GUID) -> u32;
}
pub(super) const MODES: [GUID; 3] = [
    GUID::from_u128(0x961cc77725474f9d81747d86181b8a7a),
    GUID::from_u128(0),
    GUID::from_u128(0xded574b545a04f42873746345c09c238),
];
pub(super) use crate::launch::open as launch;
unsafe fn confirm(owner: HWND, s: &str) -> bool {
    MessageBoxW(
        owner,
        wide(s).as_ptr(),
        w!("Mindows"),
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
    ) == IDYES
}
unsafe fn add(menu: HMENU, id: usize, title: &str, flags: u32) {
    if title.is_empty() {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    } else {
        AppendMenuW(menu, flags, id, wide(&title.replace('&', "&&")).as_ptr());
    }
}
unsafe fn logo(menu: HMENU, right: bool) {
    let shutdown = (6, "시스템 종료...\tAlt+F4");
    let normal = &[
        (1, "이 PC에 관하여"),
        (0, ""),
        (2, "시스템 설정..."),
        (3, "작업 관리자\tCtrl+Shift+Esc"),
        (0, ""),
        (4, "잠자기"),
        (5, "재시동..."),
        shutdown,
        (0, ""),
        (7, "화면 잠금\tWin+L"),
        (8, "로그아웃..."),
        (0, ""),
        (9, "Mindows 설정..."),
        (10, "Mindows 종료"),
    ];
    let power = &[
        (11, "설치된 앱"),
        (12, "모빌리티 센터"),
        (13, "전원 옵션"),
        (14, "이벤트 뷰어"),
        (1, "시스템"),
        (15, "장치 관리자"),
        (16, "네트워크 연결"),
        (17, "디스크 관리"),
        (18, "컴퓨터 관리"),
        (19, "터미널"),
        (20, "터미널(관리자)"),
        (0, ""),
        (3, "작업 관리자"),
        (2, "설정"),
        (21, "파일 탐색기"),
        (22, "검색"),
        (23, "실행"),
        (0, ""),
        shutdown,
        (5, "재시동"),
        (4, "잠자기"),
        (8, "로그아웃"),
        (0, ""),
        (24, "바탕 화면"),
    ];
    let items: &[(usize, &str)] = if right { power } else { normal };
    for &(id, title) in items {
        add(menu, id, title, 0)
    }
}
#[test]
fn both_logo_menus_show_the_shutdown_shortcut() {
    unsafe {
        for right in [false, true] {
            let menu = CreatePopupMenu();
            logo(menu, right);
            let mut title = [0; 64];
            let len = GetMenuStringW(
                menu,
                6,
                title.as_mut_ptr(),
                title.len() as i32,
                MF_BYCOMMAND,
            );
            DestroyMenu(menu);
            assert_eq!(
                String::from_utf16_lossy(&title[..len as usize]),
                "시스템 종료...\tAlt+F4"
            );
        }
    }
}
unsafe extern "system" fn collect(h: HWND, p: LPARAM) -> i32 {
    if dock::is_app(h) {
        (*(p as *mut Vec<HWND>)).push(h)
    }
    1
}
unsafe fn focus(h: HWND) {
    if IsIconic(h) != 0 {
        ShowWindowAsync(h, SW_RESTORE);
    }
    SetForegroundWindow(h);
}
unsafe fn battery(menu: HMENU) {
    let mut power = SYSTEM_POWER_STATUS::default();
    GetSystemPowerStatus(&mut power);
    let ac = power.ACLineStatus == 1;
    let percent = power.BatteryLifePercent;
    let status = if power.BatteryFlag & 8 != 0 {
        "충전 중"
    } else if !ac {
        "배터리 사용 중"
    } else if percent == 100 {
        "완충됨"
    } else {
        "전원 연결됨"
    };
    add(
        menu,
        0,
        &format!("배터리\t{percent}% · {status}"),
        MF_GRAYED,
    );
    add(
        menu,
        0,
        if ac {
            "전원 공급원\t전원 어댑터"
        } else {
            "전원 공급원\t배터리"
        },
        MF_GRAYED,
    );
    if !ac && power.BatteryLifeTime != u32::MAX {
        let m = power.BatteryLifeTime / 60;
        add(
            menu,
            0,
            &format!("남은 시간\t{}시간 {}분", m / 60, m % 60),
            MF_GRAYED,
        )
    } else if ac && percent == 100 {
        add(menu, 0, "완충까지\t완료", MF_GRAYED)
    }
    add(menu, 0, "", 0);
    let mut mode = GUID::from_u128(0);
    let ok = PowerGetEffectiveOverlayScheme(&mut mode) == 0;
    for (i, name) in ["최고의 전원 효율성", "균형 조정", "최고의 성능"]
        .iter()
        .enumerate()
    {
        add(
            menu,
            70 + i,
            name,
            if ok && mode.data1 == MODES[i].data1 {
                MF_CHECKED
            } else {
                0
            },
        )
    }
    add(menu, 0, "", 0);
    add(menu, 73, "배터리 설정...", 0);
}

thread_local! {
    static DISMISSED: Cell<Option<(HWND, Item, Option<u32>)>> = const { Cell::new(None) };
    static SHUTDOWN_SELECTED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn alt_f4(msg: u32, key: WPARAM, data: LPARAM) -> bool {
    msg == WM_SYSKEYDOWN && key == VK_F4 as usize && (data >> 16) as u32 & KF_ALTDOWN != 0
}

unsafe extern "system" fn logo_key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == MSGF_MENU as i32 {
        let msg = &*(lp as *const MSG);
        if alt_f4(msg.message, msg.wParam, msg.lParam) {
            SHUTDOWN_SELECTED.set(true);
            EndMenu();
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

unsafe fn logo_hook() -> HHOOK {
    SetWindowsHookExW(
        WH_MSGFILTER,
        Some(logo_key),
        null_mut(),
        windows_sys::Win32::System::Threading::GetCurrentThreadId(),
    )
}

#[test]
fn logo_filter_only_selects_shutdown_for_alt_f4() {
    unsafe {
        let hook = logo_hook();
        assert!(!hook.is_null());
        let mut msg = MSG {
            message: WM_KEYDOWN,
            wParam: VK_F4 as usize,
            ..Default::default()
        };
        CallMsgFilterW(&msg, MSGF_MENU as i32);
        assert!(!SHUTDOWN_SELECTED.take());
        msg.message = WM_SYSKEYDOWN;
        msg.lParam = (KF_ALTDOWN << 16) as isize;
        CallMsgFilterW(&msg, MSGF_MENU as i32);
        UnhookWindowsHookEx(hook);
        assert!(SHUTDOWN_SELECTED.take());
    }
}

pub(super) fn dismiss_click(owner: HWND, item: &Item, msg: u32, time: u32) -> bool {
    let Some((bar, closed, pending)) = DISMISSED.take() else {
        return false;
    };
    if bar == owner && closed == *item {
        if msg == WM_LBUTTONUP {
            return true;
        }
        if pending == Some(time) {
            DISMISSED.set(Some((bar, closed, None)));
        }
    }
    false
}

#[test]
fn only_the_click_that_closed_the_same_menu_is_consumed() {
    let h = null_mut();
    for down in [WM_LBUTTONDOWN, WM_LBUTTONDBLCLK] {
        DISMISSED.set(Some((h, Item::App, Some(10))));
        assert!(!dismiss_click(h, &Item::App, down, 10));
        assert!(dismiss_click(h, &Item::App, WM_LBUTTONUP, 11));
        assert!(!dismiss_click(h, &Item::App, down, 12));
        assert!(!dismiss_click(h, &Item::App, WM_LBUTTONUP, 13));
    }
    DISMISSED.set(Some((h, Item::Logo, Some(20))));
    assert!(!dismiss_click(h, &Item::App, WM_LBUTTONDOWN, 20));
    assert!(!dismiss_click(h, &Item::App, WM_LBUTTONUP, 21));
    DISMISSED.set(Some((h, Item::Logo, None)));
    assert!(dismiss_click(h, &Item::Logo, WM_LBUTTONUP, 22));
    DISMISSED.set(Some((h, Item::Logo, Some(30))));
    assert!(!dismiss_click(h, &Item::Logo, WM_LBUTTONDOWN, 31));
    assert!(!dismiss_click(h, &Item::Logo, WM_LBUTTONUP, 32));
}

pub(super) unsafe fn show(owner: HWND, item: Item, p: POINT, right: bool) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let target = FG.get();
    let valid = dock::is_app(target);
    let disabled = if valid { 0 } else { MF_GRAYED };
    let top = GetWindowLongPtrW(target, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
    let mut windows: Vec<HWND> = vec![];
    let mut same = Vec::new();
    let mut overflow = vec![];
    let mut flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
    if item == Item::App && !right && valid {
        EnumWindows(Some(collect), (&mut windows as *mut Vec<HWND>) as isize);
        let exe = crate::icons::owner_path(target);
        same.extend(
            windows
                .iter()
                .copied()
                .filter(|&h| h == target || exe.is_some() && crate::icons::owner_path(h) == exe),
        );
    }
    match item {
        Item::Logo => logo(menu, right),
        Item::Space if right => {
            add(menu, 3, "작업 관리자", 0);
            add(menu, 25, "작업 표시줄 설정", 0)
        }
        Item::App if !right => {
            for (id, label) in [
                (33, "최소화"),
                (34, "확대/축소"),
                (35, "닫기"),
                (0, ""),
                (49, "채우기"),
                (50, "가운데로"),
            ] {
                add(menu, id, label, disabled)
            }
            let sub = CreatePopupMenu();
            let cfg = config::get();
            for (i, label) in [
                "왼쪽 절반",
                "오른쪽 절반",
                "위쪽 절반",
                "아래쪽 절반",
                "왼쪽 위",
                "오른쪽 위",
                "왼쪽 아래",
                "오른쪽 아래",
                "이전 크기로 복원",
            ]
            .iter()
            .enumerate()
            {
                if i == 4 || i == 8 {
                    add(sub, 0, "", 0)
                }
                let sc = &cfg["WindowShortcuts"][i];
                let mut title = label.to_string();
                if config::key_code(sc["Key"].as_str().unwrap_or_default()) != 0 {
                    title.push('\t');
                    title.push_str(&crate::settings::describe(sc));
                }
                add(
                    sub,
                    i + 40,
                    &title,
                    if i == 8 && !actions::can_restore(target) {
                        MF_GRAYED
                    } else {
                        disabled
                    },
                );
            }
            add(menu, sub as usize, "이동 및 크기 조절", MF_POPUP | disabled);
            if GetSystemMetrics(SM_CMONITORS) > 1 {
                add(menu, 51, "다음 디스플레이로 이동", disabled)
            }
            add(
                menu,
                52,
                "항상 위에 표시",
                disabled | if top { MF_CHECKED } else { 0 },
            );
            add(menu, 0, "", 0);
            let app = NAME.with_borrow(Clone::clone);
            add(menu, 30, &format!("{app} 가리기"), disabled);
            add(menu, 31, "기타 가리기", disabled);
            add(menu, 0, "", 0);
            add(menu, 32, &format!("{app} 종료"), disabled);
            if valid {
                add(menu, 0, "", 0);
                add(menu, 53, "모두 앞으로 가져오기", 0);
                add(menu, 0, "", 0);
                for (i, &h) in same.iter().enumerate() {
                    let mut title = [0; 512];
                    let n = GetWindowTextW(h, title.as_mut_ptr(), 512);
                    let name = if n == 0 {
                        dock::app_name(h)
                    } else {
                        String::from_utf16_lossy(&title[..n as usize])
                    };
                    add(
                        menu,
                        i + 100,
                        &name,
                        if h == target { MF_CHECKED } else { 0 },
                    )
                }
            }
        }
        Item::Overflow if !right => {
            overflow = BARS.with_borrow(|bars| {
                bars.iter()
                    .find(|b| b.h == owner)
                    .map(|b| b.overflow.clone())
                    .unwrap_or_default()
            });
            crate::with_tray(|icons, _| {
                for (i, k) in overflow.iter().enumerate() {
                    let title = if k == VOLUME {
                        "Volume"
                    } else {
                        icons
                            .iter()
                            .find(|ic| ic.key() == *k)
                            .map(|ic| ic.tip.lines().next().unwrap_or(ic.path()))
                            .unwrap_or(k)
                    };
                    add(menu, 100 + i, title, 0)
                }
            });
        }
        Item::Battery if !right => {
            flags |= TPM_CENTERALIGN;
            battery(menu)
        }
        _ => {
            DestroyMenu(menu);
            return;
        }
    }
    SetForegroundWindow(owner);
    // TrackPopupMenu runs its own keyboard loop. Only filter this thread's logo menu.
    let hook = (item == Item::Logo).then(|| logo_hook());
    let mut id = crate::popup::track(menu, flags, p.x, p.y, owner) as usize;
    if let Some(hook) = hook.filter(|h| !h.is_null()) {
        UnhookWindowsHookEx(hook);
        if SHUTDOWN_SELECTED.take() {
            id = 6;
        }
    }
    PostMessageW(owner, WM_NULL, 0, 0);
    if id == 0 {
        // TrackPopupMenu can leave the dismissing press queued for the bar.
        if !right {
            let mut press = MSG::default();
            let queued = PeekMessageW(
                &mut press,
                owner,
                WM_LBUTTONDOWN,
                WM_LBUTTONDBLCLK,
                PM_NOREMOVE,
            ) != 0
                && matches!(press.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK);
            if queued || GetKeyState(VK_LBUTTON as i32) < 0 {
                DISMISSED.set(Some((owner, item, queued.then_some(press.time))));
            }
        }
        return;
    }
    if matches!(id, 30..=53) && !dock::is_app(target) {
        return;
    }
    // The popup took focus. Let Windows activate the next app on minimize.
    if matches!(id, 30 | 33) && IsIconic(target) == 0 {
        SetForegroundWindow(target);
    }
    match id {
        1 => launch("ms-settings:about", "", false),
        2 => launch("ms-settings:", "", false),
        3 => launch("taskmgr.exe", "", false),
        4 => {
            SetSuspendState(false, false, false);
        }
        5 if confirm(owner, "지금 재시동하시겠습니까?") => {
            launch("shutdown.exe", "/r /t 0", false)
        }
        6 => crate::launch::shutdown_dialog(owner),
        7 => {
            LockWorkStation();
        }
        8 if confirm(owner, "로그아웃하시겠습니까?") => {
            ExitWindowsEx(0, 0);
        }
        9 => shell::settings(),
        10 => shell::quit(),
        11..=19 => launch(
            [
                "ms-settings:appsfeatures",
                "mblctr.exe",
                "ms-settings:powersleep",
                "eventvwr.msc",
                "devmgmt.msc",
                "ms-settings:network-status",
                "diskmgmt.msc",
                "compmgmt.msc",
                "wt.exe",
            ][id - 11],
            "",
            false,
        ),
        20 => launch("wt.exe", "", true),
        21 => launch("explorer.exe", "", false),
        22 => actions::keys(MOD_WIN, b'S' as u16),
        23 => actions::keys(MOD_WIN, b'R' as u16),
        24 => actions::keys(MOD_WIN, b'D' as u16),
        25 => launch("ms-settings:taskbar", "", false),
        30 | 31 => {
            for h in windows {
                if same.contains(&h) == (id == 30) {
                    ShowWindowAsync(h, SW_MINIMIZE);
                }
            }
        }
        32 => {
            for h in same {
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
        }
        33 => {
            ShowWindowAsync(target, SW_MINIMIZE);
        }
        34 => {
            ShowWindowAsync(
                target,
                if IsZoomed(target) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                },
            );
        }
        35 => {
            PostMessageW(target, WM_CLOSE, 0, 0);
        }
        40..=51 => actions::layout(id - 40, target),
        52 => {
            SetWindowPos(
                target,
                if top { HWND_NOTOPMOST } else { HWND_TOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
            );
        }
        53 => {
            for h in same.into_iter().rev() {
                if h != target && IsIconic(h) == 0 {
                    SetWindowPos(
                        h,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
                    );
                }
            }
            focus(target)
        }
        70..=72 => {
            PowerSetActiveOverlayScheme(MODES[id - 70]);
        }
        73 => launch("ms-settings:batterysaver", "", false),
        100.. => {
            if let Some(key) = overflow.get(id - 100) {
                if GetAsyncKeyState(VK_CONTROL as i32) < 0 {
                    let at = BARS.with_borrow(|bars| {
                        bars.iter()
                            .find(|b| b.h == owner)?
                            .hits
                            .iter()
                            .find(|e| matches!(e.item, Item::Tray(_)))
                            .map(|e| e.right)
                    });
                    if let Some(x) = at {
                        reorder(owner, Item::Tray(key.clone()), x);
                        refresh();
                    }
                    return;
                }
                tray_click(owner, key, WM_LBUTTONDOWN, p);
                tray_click(owner, key, WM_LBUTTONUP, p)
            } else if let Some(&h) = same.get(id - 100) {
                focus(h)
            }
        }
        _ => {}
    }
}
