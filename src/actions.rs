use super::*;
use windows::{
    core::GUID,
    Win32::{
        Foundation::HWND as Window,
        System::Com::{CoCreateInstance, CLSCTX_ALL},
        UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager},
    },
};
use windows_sys::Win32::{
    Graphics::Dwm::*,
    System::{Power::*, Registry::*, Shutdown::LockWorkStation},
    UI::Input::KeyboardAndMouse::*,
};
thread_local! {
    static FAILED:Cell<u32>=const{Cell::new(0)};
    static BEFORE:RefCell<Vec<(HWND,u32,RECT)>>=const{RefCell::new(Vec::new())};
    static MINIMIZED:RefCell<Vec<(HWND,u32)>>=const{RefCell::new(Vec::new())};
    static CORNERS:RefCell<Vec<(String,u32)>>=const{RefCell::new(Vec::new())};
    static VISIT:Cell<(Option<usize>,bool)>=const{Cell::new((None,false))};
    static SAVER:Cell<Option<u32>>=const{Cell::new(None)};
    static HELPER:Cell<HWND>=const{Cell::new(null_mut())};
}
pub fn failed(window: bool, index: usize) -> bool {
    index < 9 && FAILED.get() & (1 << (index + 9 * window as usize)) != 0
}
pub unsafe fn register(h: HWND, enabled: bool) {
    for i in 1..=18 {
        UnregisterHotKey(h, i);
    }
    if !enabled {
        return;
    }
    let c = config::get();
    let mut errors = 0;
    for (group, name) in ["DesktopShortcuts", "WindowShortcuts"].iter().enumerate() {
        for i in 0..9 {
            let item = &c[*name][i];
            let vk = config::key_code(item["Key"].as_str().unwrap_or_default());
            let mods = config::modifiers(item["Modifiers"].as_str().unwrap_or_default());
            let slot = group * 9 + i;
            if vk != 0
                && mods & (MOD_CONTROL | MOD_ALT | MOD_WIN) != 0
                && RegisterHotKey(h, slot as i32 + 1, mods | MOD_NOREPEAT, vk) == 0
            {
                errors |= 1 << slot;
            }
        }
    }
    FAILED.set(errors);
    let mut corners: Vec<_> = (0..4)
        .map(|i| {
            let item = &c["HotCorners"][i];
            (
                item["Action"].as_str().unwrap_or("None").to_owned(),
                config::modifiers(item["Modifiers"].as_str().unwrap_or_default()),
            )
        })
        .collect();
    if corners.iter().all(|a| a.0 == "None") {
        corners.clear();
    }
    if CORNERS.with_borrow(|old| *old != corners) {
        leave();
        CORNERS.replace(corners);
    }
}
pub unsafe fn hotkey(id: usize) {
    match id {
        1..=9 => desktop(id - 1),
        10..=18 => {
            keys(0, 0xe8);
            layout(id - 10, GetForegroundWindow());
        }
        _ => {}
    }
}
unsafe fn press(vk: u16, up: bool) {
    let ext = if matches!(
        vk,
        VK_LWIN | VK_RWIN | VK_RCONTROL | VK_RMENU | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN
    ) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        0
    };
    keybd_event(vk as u8, 0, ext | if up { KEYEVENTF_KEYUP } else { 0 }, 0);
}
pub unsafe fn keys(modifiers: u32, vk: u16) {
    let mask = [
        (MOD_WIN, VK_LWIN),
        (MOD_CONTROL, VK_CONTROL),
        (MOD_ALT, VK_MENU),
        (MOD_SHIFT, VK_SHIFT),
    ];
    for (m, k) in mask {
        if m & modifiers != 0 {
            press(k, false)
        }
    }
    press(vk, false);
    press(vk, true);
    for (m, k) in mask.into_iter().rev() {
        if m & modifiers != 0 {
            press(k, true)
        }
    }
}
fn region(mut r: RECT, index: usize) -> RECT {
    let x = r.left + ((r.right - r.left) as f64 * 0.5).round_ties_even() as i32;
    let y = r.top + ((r.bottom - r.top) as f64 * 0.5).round_ties_even() as i32;
    match index {
        0 | 4 | 6 => r.right = x,
        1 | 5 | 7 => r.left = x,
        _ => {}
    }
    match index {
        2 | 4 | 5 => r.bottom = y,
        3 | 6 | 7 => r.top = y,
        _ => {}
    }
    r
}
unsafe extern "system" fn area(mon: HMONITOR, _: HDC, _: *mut RECT, l: isize) -> i32 {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(mon, &mut info) != 0 {
        (*(l as *mut Vec<(HMONITOR, RECT)>)).push((mon, info.rcWork))
    }
    1
}
unsafe fn external_app(h: HWND) -> bool {
    shell_pid(h) != std::process::id()
        && icons::owner_path(h).is_some_and(|p| {
            !matches!(
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .as_str(),
                "searchhost.exe" | "startmenuexperiencehost.exe"
            )
        })
}
unsafe fn visible_bounds(h: HWND, outer: RECT) -> RECT {
    let mut frame = RECT::default();
    if DwmGetWindowAttribute(
        h,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        (&mut frame as *mut RECT).cast(),
        size_of::<RECT>() as u32,
    ) == 0
    {
        frame
    } else {
        outer
    }
}
fn outer_bounds(target: RECT, outer: RECT, frame: RECT) -> RECT {
    RECT {
        left: target.left + outer.left - frame.left,
        top: target.top + outer.top - frame.top,
        right: target.right + outer.right - frame.right,
        bottom: target.bottom + outer.bottom - frame.bottom,
    }
}
pub unsafe fn can_restore(h: HWND) -> bool {
    BEFORE.with_borrow(|v| v.iter().any(|&(hw, pid, _)| hw == h && shell_pid(h) == pid))
}
pub unsafe fn layout(index: usize, h: HWND) {
    if h.is_null() || !dock::is_app(h) || index > 11 || !external_app(h) {
        return;
    }
    let pid = shell_pid(h);
    if index == 8 {
        let prev = BEFORE.with_borrow_mut(|v| {
            v.iter()
                .position(|a| a.0 == h && a.1 == pid)
                .map(|i| v.remove(i).2)
        });
        if let Some(r) = prev {
            if IsZoomed(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            }
            SetWindowPos(
                h,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        return;
    }
    let mut areas: Vec<(HMONITOR, RECT)> = vec![];
    EnumDisplayMonitors(
        null_mut(),
        null(),
        Some(area),
        &mut areas as *mut _ as isize,
    );
    if index == 11 && areas.len() < 2 {
        return;
    }
    let zoomed = IsZoomed(h) != 0;
    if zoomed || IsIconic(h) != 0 {
        ShowWindow(h, SW_RESTORE);
    }
    let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
    let Some(pos) = areas.iter().position(|a| a.0 == mon) else {
        return;
    };
    let a = areas[pos].1;
    let mut r = RECT::default();
    if GetWindowRect(h, &mut r) == 0 {
        return;
    }
    BEFORE.with_borrow_mut(|v| {
        v.retain(|(hw, p, _)| shell_pid(*hw) == *p);
        if !v.iter().any(|e| e.0 == h) {
            v.push((h, pid, r))
        }
    });
    let f = visible_bounds(h, r);
    let target = match index {
        10 => {
            let (w, h) = (f.right - f.left, f.bottom - f.top);
            let left = a.left + (a.right - a.left - w) / 2;
            let top = a.top + ((a.bottom - a.top - h) / 2).max(0);
            RECT {
                left,
                top,
                right: left + w,
                bottom: top + h,
            }
        }
        11 => {
            let b = areas[(pos + 1) % areas.len()].1;
            let x = |v: i32| {
                b.left
                    + ((v - a.left) as f64 * (b.right - b.left) as f64 / (a.right - a.left) as f64)
                        .round_ties_even() as i32
            };
            let y = |v: i32| {
                b.top
                    + ((v - a.top) as f64 * (b.bottom - b.top) as f64 / (a.bottom - a.top) as f64)
                        .round_ties_even() as i32
            };
            RECT {
                left: x(f.left),
                top: y(f.top),
                right: x(f.right),
                bottom: y(f.bottom),
            }
        }
        _ => region(a, index),
    };
    // WM_DPICHANGED may resize the window and change its invisible borders on the destination monitor.
    for pass in 0..=usize::from(index == 11) {
        let frame = if pass == 0 {
            f
        } else {
            if shell_pid(h) != pid || GetWindowRect(h, &mut r) == 0 {
                return;
            }
            visible_bounds(h, r)
        };
        let b = outer_bounds(target, r, frame);
        SetWindowPos(
            h,
            null_mut(),
            b.left,
            b.top,
            b.right - b.left,
            b.bottom - b.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    if index == 11 && zoomed {
        ShowWindow(h, SW_MAXIMIZE);
    }
}
unsafe fn ids(name: *const u16) -> Vec<GUID> {
    let mut buf = [GUID::zeroed(); 128];
    let mut bytes = size_of_val(&buf) as u32;
    if RegGetValueW(
        HKEY_CURRENT_USER,
        w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops"),
        name,
        RRF_RT_REG_BINARY,
        null_mut(),
        buf.as_mut_ptr().cast(),
        &mut bytes,
    ) != 0
    {
        return Vec::new();
    }
    buf[..bytes as usize / 16].to_vec()
}
unsafe extern "system" fn hide_helper(h: HWND, _: u32, id: usize, _: u32) {
    KillTimer(h, id);
    if HELPER.get() == h {
        if GetForegroundWindow() == h {
            SetForegroundWindow(GetShellWindow());
        }
        ShowWindow(h, SW_HIDE);
    }
}
unsafe fn windows_in_order() -> Vec<HWND> {
    unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> i32 {
        if IsIconic(h) == 0 && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
            (*(l as *mut Vec<HWND>)).push(h);
        }
        1
    }
    let mut windows = Vec::new();
    EnumWindows(Some(collect), &mut windows as *mut Vec<HWND> as isize);
    windows
}
unsafe fn take_foreground(h: HWND) {
    if SetForegroundWindow(h) == 0 {
        press(VK_MENU, false);
        SetForegroundWindow(h);
        keys(0, 0xe8);
        press(VK_MENU, true);
    }
}
unsafe fn toggle_desktop() {
    let mut back = MINIMIZED.take();
    back.retain(|&(h, pid)| shell_pid(h) == pid && IsIconic(h) != 0);
    if back.is_empty() {
        let apps: Vec<_> = windows_in_order()
            .into_iter()
            .filter(|&h| dock::is_app(h) && external_app(h))
            .map(|h| (h, shell_pid(h)))
            .collect();
        take_foreground(GetShellWindow());
        for &(h, _) in &apps {
            PostMessageW(h, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
        }
        MINIMIZED.set(apps);
        return;
    }
    // Restore bottom first, then reestablish z-order even when foreground activation was denied.
    for &(h, pid) in back.iter().rev() {
        if shell_pid(h) == pid {
            SendMessageTimeoutW(
                h,
                WM_SYSCOMMAND,
                SC_RESTORE as usize,
                0,
                SMTO_ABORTIFHUNG,
                500,
                null_mut(),
            );
        }
    }
    back.retain(|&(h, pid)| shell_pid(h) == pid && IsIconic(h) == 0);
    for pair in back.windows(2) {
        SetWindowPos(
            pair[1].0,
            pair[0].0,
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
    if let Some(&(h, _)) = back.first() {
        take_foreground(h);
    }
}
pub unsafe fn desktop(index: usize) {
    let Some(&target) = ids(w!("VirtualDesktopIDs")).get(index) else {
        return;
    };
    if ids(w!("CurrentVirtualDesktop")).first() == Some(&target) {
        return;
    }
    let Ok(manager): windows::core::Result<IVirtualDesktopManager> =
        CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL)
    else {
        return;
    };
    for hw in windows_in_order() {
        // Other desktops are cloaked, so dock::is_app would reject the target.
        let ex = GetWindowLongW(hw, GWL_EXSTYLE) as u32;
        if ex & WS_EX_APPWINDOW == 0
            && (ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 || GetWindowTextLengthW(hw) == 0)
        {
            continue;
        }
        if manager.GetWindowDesktopId(Window(hw)).ok() != Some(target) || !external_app(hw) {
            continue;
        }
        if SetForegroundWindow(hw) != 0 {
            keys(0, 0xe8);
            return;
        }
        break;
    }
    let mut h = HELPER.get();
    if h.is_null() {
        h = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            -10000,
            -10000,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        HELPER.set(h);
    }
    if !h.is_null() {
        ShowWindow(h, SW_SHOWNOACTIVATE);
        if manager.MoveWindowToDesktop(Window(h), &target).is_ok() {
            SetForegroundWindow(h);
        }
        if SetTimer(h, 1, 500, Some(hide_helper)) == 0 {
            hide_helper(h, 0, 1, 0);
        }
    }
    keys(0, 0xe8);
}
unsafe fn leave() {
    VISIT.set((None, false));
    if let Some(active) = SAVER.take() {
        SystemParametersInfoW(SPI_SETSCREENSAVEACTIVE, active, null_mut(), 0);
        SetThreadExecutionState(ES_CONTINUOUS);
    }
}
pub unsafe fn stop() {
    leave();
    let h = HELPER.take();
    if !h.is_null() {
        DestroyWindow(h);
    }
}
fn corner(pt: POINT, width: i32, height: i32) -> Option<usize> {
    let x = if pt.x == 0 {
        0
    } else if pt.x == width - 1 {
        1
    } else {
        return None;
    };
    if pt.y == 0 {
        Some(x)
    } else if pt.y == height - 1 {
        Some(2 + x)
    } else {
        None
    }
}
pub unsafe fn poll() {
    if CORNERS.with_borrow(Vec::is_empty) {
        return;
    }
    let mut p = POINT::default();
    if GetCursorPos(&mut p) == 0 {
        return;
    }
    let current = corner(
        p,
        GetSystemMetrics(SM_CXSCREEN),
        GetSystemMetrics(SM_CYSCREEN),
    );
    if current != VISIT.get().0 {
        leave();
        VISIT.set((current, false));
    }
    let Some(i) = current else { return };
    if VISIT.get().1 {
        return;
    }
    let (action, mods) = CORNERS.with_borrow(|c| c[i].clone());
    if action == "None" {
        return;
    }
    let mut held = Vec::new();
    let mut mask = 0;
    for (k, m) in [
        (VK_LSHIFT, MOD_SHIFT),
        (VK_RSHIFT, MOD_SHIFT),
        (VK_LMENU, MOD_ALT),
        (VK_RMENU, MOD_ALT),
        (VK_LCONTROL, MOD_CONTROL),
        (VK_RCONTROL, MOD_CONTROL),
        (VK_LWIN, MOD_WIN),
        (VK_RWIN, MOD_WIN),
    ] {
        if GetAsyncKeyState(k as i32) < 0 {
            held.push(k);
            mask |= m;
        }
    }
    if mask != mods {
        return;
    }
    VISIT.set((current, true));
    if mods != 0 {
        keys(0, 0xe8);
        for &k in &held {
            press(k, true)
        }
    }
    match action.as_str() {
        "MissionControl" | "ApplicationWindows" => keys(MOD_WIN, VK_TAB),
        "Desktop" => toggle_desktop(),
        "NotificationCenter" => keys(MOD_WIN, b'N' as u16),
        "Apps" => keys(0, VK_LWIN),
        "QuickNote" => crate::launch::open("notepad.exe", "", false),
        "StartScreenSaver" => {
            let mut path = [0u16; 1024];
            let ok = RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Control Panel\Desktop"),
                w!("SCRNSAVE.EXE"),
                RRF_RT_REG_SZ,
                null_mut(),
                path.as_mut_ptr().cast(),
                &mut 2048,
            );
            let saver = if ok == 0 && path[0] != 0 {
                String::from_utf16_lossy(
                    &path[..path.iter().position(|&v| v == 0).unwrap_or(path.len())],
                )
            } else {
                "scrnsave.scr".to_owned()
            };
            crate::launch::open(&saver, "/s", false);
        }
        "DisableScreenSaver" => {
            let mut active = 0u32;
            if SystemParametersInfoW(
                SPI_GETSCREENSAVEACTIVE,
                0,
                (&mut active as *mut u32).cast(),
                0,
            ) != 0
            {
                SAVER.set(Some(active));
                SystemParametersInfoW(SPI_SETSCREENSAVEACTIVE, 0, null_mut(), 0);
                SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED);
            }
        }
        "DisplaySleep" => {
            PostMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER as usize, 2);
        }
        "LockScreen" => {
            LockWorkStation();
        }
        _ => {}
    }
    if mods != 0 {
        for k in held {
            press(k, false)
        }
        keys(0, 0xe8);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires Explorer virtual desktop registry state"]
    fn current_desktop_is_listed() {
        unsafe {
            let current = ids(w!("CurrentVirtualDesktop"));
            let desktops = ids(w!("VirtualDesktopIDs"));
            assert_eq!(current.len(), 1);
            assert!(desktops.contains(&current[0]));
            eprintln!("Explorer desktops: {}", desktops.len());
        }
    }
    #[test]
    fn destination_dpi_changes_the_invisible_border() {
        let target = RECT {
            left: -1920,
            top: 32,
            right: -960,
            bottom: 1040,
        };
        for border in [8, 12, 16] {
            let outer = RECT {
                left: 100,
                top: 30,
                right: 1700,
                bottom: 950,
            };
            let frame = RECT {
                left: 100 + border,
                top: 30,
                right: 1700 - border,
                bottom: 950 - border,
            };
            let placed = outer_bounds(target, outer, frame);
            assert_eq!(
                (
                    placed.left + border,
                    placed.top,
                    placed.right - border,
                    placed.bottom - border
                ),
                (-1920, 32, -960, 1040)
            );
        }
    }
    #[test]
    fn corner_is_one_pixel() {
        for (x, y, c) in [
            (0, 0, Some(0)),
            (1919, 0, Some(1)),
            (0, 1079, Some(2)),
            (1919, 1079, Some(3)),
            (-1, 0, None),
            (0, 1, None),
            (1920, 1079, None),
        ] {
            assert_eq!(corner(POINT { x, y }, 1920, 1080), c);
        }
    }
    #[test]
    fn odd_work_area_tiles_without_gaps() {
        let r = RECT {
            left: -1921,
            right: 0,
            top: 42,
            bottom: 1081,
        };
        let q = [4, 5, 6, 7].map(|i| region(r, i));
        assert_eq!(q[0].right, q[1].left);
        assert_eq!(q[1].bottom, q[3].top);
        assert_eq!(
            q.iter()
                .map(|a| (a.right - a.left) * (a.bottom - a.top))
                .sum::<i32>(),
            1921 * 1039
        );
        assert_eq!(region(r, 0).right, region(r, 1).left);
    }
}
