use std::mem::size_of;
use std::ptr::{null, null_mut};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
    },
};

unsafe extern "system" fn receiver(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_COPYDATA {
        SetWindowLongPtrW(h, GWLP_USERDATA, GetWindowLongPtrW(h, GWLP_USERDATA) + 1);
        return 1;
    }
    DefWindowProcW(h, m, w, l)
}

pub unsafe fn cross_process() {
    use std::{
        env, process,
        time::{Duration, Instant},
    };
    let sample = CreateWindowExW(
        WS_EX_APPWINDOW,
        w!("STATIC"),
        w!("Mindows layout test"),
        WS_POPUP | WS_VISIBLE,
        100,
        100,
        400,
        300,
        null_mut(),
        null_mut(),
        null_mut(),
        null(),
    );
    assert!(!sample.is_null());
    let mut child = process::Command::new(env::current_exe().unwrap())
        .args(["--exact", "isolated_tray"])
        .env("MINDOWS_TEST_PARENT", process::id().to_string())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut msg = MSG::default();
    loop {
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            DestroyWindow(sample);
            break;
        }
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("tray client timed out");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub unsafe fn placement(parent: u32) {
    let h = FindWindowW(w!("STATIC"), w!("Mindows layout test"));
    assert_eq!(crate::shell_pid(h), parent);
    let dpi = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(h));
    let bounds = || {
        let mut r = Default::default();
        assert_ne!(GetWindowRect(h, &mut r), 0);
        (r.left, r.top, r.right, r.bottom)
    };
    let original = bounds();
    assert!(!crate::actions::can_restore(h));
    crate::actions::layout(0, h);
    let half = bounds();
    assert!(crate::actions::can_restore(h));
    crate::actions::layout(4, h);
    let quarter = bounds();
    assert_eq!((half.0, half.1, half.2), (quarter.0, quarter.1, quarter.2));
    assert!(quarter.3 < half.3);
    crate::actions::layout(9, h);
    assert!(bounds().2 > half.2);
    crate::actions::layout(10, h);
    crate::actions::layout(8, h);
    assert_eq!(bounds(), original);
    assert!(!crate::actions::can_restore(h));
    SetThreadDpiAwarenessContext(dpi);
}

pub unsafe fn shortcuts() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    let host = message_window();
    let other = message_window();
    crate::config::init(true);
    let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
    let key = crate::config::key_code("F24");
    crate::config::shortcut("DesktopShortcuts", 0, "F24", mods);
    assert_ne!(RegisterHotKey(other, 1, mods, key), 0);
    crate::actions::register(host, true);
    assert!(crate::actions::failed(false, 0));
    assert_ne!(UnregisterHotKey(other, 1), 0);
    crate::actions::register(host, true);
    assert!(!crate::actions::failed(false, 0));
    crate::actions::register(host, false);
    assert_ne!(RegisterHotKey(other, 1, mods, key), 0);
    UnregisterHotKey(other, 1);
    DestroyWindow(other);
    DestroyWindow(host);
}

pub unsafe fn priority(host: HWND) {
    let other = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        crate::CLASS,
        null(),
        WS_POPUP,
        0,
        0,
        32,
        32,
        null_mut(),
        null_mut(),
        null_mut(),
        null(),
    );
    assert!(!other.is_null());
    ShowWindow(host, SW_SHOWNOACTIVATE);
    ShowWindow(other, SW_SHOWNOACTIVATE);
    for _ in 0..3 {
        assert_ne!(
            SetWindowPos(
                other,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE
            ),
            0
        );
        assert_eq!(FindWindowW(crate::CLASS, null()), other);
        assert!(!crate::keep_first(host, null_mut()));
        assert_eq!(FindWindowW(crate::CLASS, null()), other);
        crate::NEEDS_ICONS.set(false);
        assert!(crate::keep_first(host, other));
        assert!(crate::NEEDS_ICONS.take());
        assert_eq!(FindWindowW(crate::CLASS, null()), host);
    }
    assert_ne!(DestroyWindow(other), 0);
}

pub unsafe fn hidden_priority() {
    crate::FULL.set(true);
    let host = crate::host().unwrap();
    let other = crate::host().unwrap();
    assert_eq!(IsWindowVisible(host), 0);
    assert_eq!(FindWindowW(crate::CLASS, null()), other);
    assert!(!crate::keep_first(host, null_mut()));
    assert!(crate::keep_first(host, other));
    assert_ne!(GetWindowLongW(other, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST, 0);
    assert_eq!(IsWindowVisible(other), 0);
    assert_eq!(IsWindowVisible(host), 0);
    crate::shell::exercise_reshow(other);
    crate::FULL.set(false);
    exercise(host, true);
    DestroyWindow(other);
    DestroyWindow(host);
}

unsafe fn message_window() -> HWND {
    let owner = CreateWindowExW(
        0,
        w!("STATIC"),
        null(),
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        null_mut(),
        null_mut(),
        null(),
    );
    assert!(!owner.is_null());
    owner
}

pub unsafe fn stalled_relay(host: HWND) {
    use std::sync::mpsc::channel;
    use windows_sys::Win32::System::StationsAndDesktops::*;
    let desktop =
        GetThreadDesktop(windows_sys::Win32::System::Threading::GetCurrentThreadId()) as usize;
    let (tx, rx) = channel();
    let (stop, done) = channel::<()>();
    let worker = std::thread::spawn(move || {
        assert_ne!(SetThreadDesktop(desktop as HDESK), 0);
        let owner = message_window();
        tx.send(owner as usize).unwrap();
        let _ = done.recv();
        DestroyWindow(owner);
    });
    let owner = rx.recv().unwrap() as HWND;
    crate::EXPLORER.set((owner, crate::shell_pid(owner)));
    SendMessageW(host, WM_USER + 1, 0, 0);
    assert_eq!(crate::EXPLORER.get(), (null_mut(), 0));
    assert_ne!(IsWindow(host), 0);
    drop(stop);
    worker.join().unwrap();
}

pub unsafe fn exercise(host: HWND, local: bool) {
    let owner = message_window();
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: owner,
        uID: 42,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_APP + 1,
        hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
        ..Default::default()
    };
    assert!(!icon.hIcon.is_null());
    for (action, tip) in [(NIM_ADD, "Mindows"), (NIM_MODIFY, "변경")] {
        for (slot, unit) in icon.szTip.iter_mut().zip(tip.encode_utf16().chain([0])) {
            *slot = unit;
        }
        assert_ne!(Shell_NotifyIconW(action, &icon), 0);
        if local {
            assert_eq!(crate::snapshot(), [tip]);
        }
        icon.uFlags = NIF_TIP;
    }

    // Send synthetic mouse input and calculate expected coordinates in the host's pixels.
    let previous = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(host));
    assert!(!previous.is_null());
    let edge = crate::pixels(32, GetDpiForWindow(host)) - 1;
    let x = 2 * (edge + 1) + edge;
    let mut point = POINT { x, y: edge };
    assert_ne!(ClientToScreen(host, &mut point), 0);
    let screen = point.x as u16 as usize | ((point.y as u16 as usize) << 16);
    let callback = icon.uCallbackMessage;
    if local {
        crate::retain_message_icons();
        assert_eq!(crate::snapshot(), ["변경"]);
    }
    for v4 in [false, true] {
        if v4 {
            icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            assert_ne!(Shell_NotifyIconW(NIM_SETVERSION, &icon), 0);
        }
        for (mouse, event) in [
            (WM_LBUTTONUP, NIN_SELECT),
            (WM_RBUTTONUP, WM_CONTEXTMENU),
            (WM_LBUTTONDBLCLK, WM_LBUTTONDBLCLK),
        ] {
            SendMessageW(host, mouse, 0, (x | (edge << 16)) as isize);
            let mut msg = MSG::default();
            assert_ne!(
                PeekMessageW(&mut msg, owner, callback, callback, PM_REMOVE),
                0
            );
            if v4 {
                assert_eq!(msg.wParam, screen);
                assert_eq!(msg.lParam, ((icon.uID << 16) | mouse) as isize);
                if event != mouse {
                    assert_ne!(
                        PeekMessageW(&mut msg, owner, callback, callback, PM_REMOVE),
                        0
                    );
                    assert_eq!(msg.wParam, screen);
                }
                assert_eq!(msg.lParam, ((icon.uID << 16) | event) as isize);
            } else {
                assert_eq!(msg.wParam, icon.uID as usize);
                assert_eq!(msg.lParam, mouse as isize);
            }
        }
    }
    assert!(!SetThreadDpiAwarenessContext(previous).is_null());
    if local {
        icon.uFlags = NIF_ICON | NIF_MESSAGE;
        assert_ne!(Shell_NotifyIconW(NIM_ADD, &icon), 0);
        assert_eq!(crate::snapshot().len(), 1);
    }
    assert_ne!(Shell_NotifyIconW(NIM_DELETE, &icon), 0);
    if !local {
        assert_ne!(DestroyWindow(owner), 0);
        return;
    }
    assert!(crate::snapshot().is_empty());

    // Exercise the Explorer relay on the private desktop with a second window.
    SetWindowLongPtrW(owner, GWLP_WNDPROC, receiver as *const () as isize);
    crate::EXPLORER.set((owner, crate::shell_pid(owner)));
    icon.uFlags = NIF_GUID | NIF_ICON | NIF_TIP;
    icon.guidItem = windows_sys::core::GUID::from_u128(0x340ad62a_19b0_4508_bb19_7c9c6fa094ea);
    assert_ne!(Shell_NotifyIconW(NIM_ADD, &icon), 0);
    assert_eq!(crate::snapshot(), ["변경"]);
    icon.uFlags = NIF_GUID | NIF_STATE;
    icon.dwStateMask = NIS_HIDDEN;
    icon.dwState = NIS_HIDDEN;
    assert_ne!(Shell_NotifyIconW(NIM_MODIFY, &icon), 0);
    assert!(crate::snapshot().is_empty());
    icon.dwState = 0;
    assert_ne!(Shell_NotifyIconW(NIM_MODIFY, &icon), 0);
    assert_eq!(crate::snapshot(), ["변경"]);
    assert_ne!(Shell_NotifyIconW(NIM_DELETE, &icon), 0);
    assert!(crate::snapshot().is_empty());
    assert_eq!(GetWindowLongPtrW(owner, GWLP_USERDATA), 4);
    crate::EXPLORER.set((null_mut(), 0));
    icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    assert_ne!(Shell_NotifyIconW(NIM_ADD, &icon), 0);
    assert_eq!(crate::snapshot(), ["변경"]);
    assert_ne!(DestroyWindow(owner), 0);
    crate::retain_message_icons();
    assert!(crate::snapshot().is_empty());
}
