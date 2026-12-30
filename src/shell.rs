use super::*;
use std::{fs, path::PathBuf};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::{System::Registry::*, UI::Shell::*};
thread_local! {
    static SHOW_HOOK: Cell<HWINEVENTHOOK> = const {Cell::new(null_mut())};
    static SHORTCUTS: Cell<bool> = const {Cell::new(false)};
    static DISPLAY_CHANGED: Cell<bool> = const {Cell::new(false)};
    static HOST: Cell<HWND> = const {Cell::new(null_mut())};
    static PENDING: Cell<bool> = const {Cell::new(false)};
}
pub fn light() -> bool {
    let mut value = 0u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut 4,
        );
    }
    value == 1
}
pub fn refresh() {
    let h = HOST.get();
    if !h.is_null() && !PENDING.replace(true) {
        unsafe {
            PostMessageW(h, WM_APP + 1, 0, 0);
        }
    }
}
pub unsafe fn settings() {
    settings::open()
}
pub unsafe fn quit() {
    if !HOST.get().is_null() {
        PostMessageW(HOST.get(), WM_CLOSE, 0, 0);
    }
}
pub fn shortcut_failed(window: bool, index: usize) -> bool {
    actions::failed(window, index)
}
pub fn register_shortcuts(enabled: bool) {
    SHORTCUTS.set(enabled);
    if !HOST.get().is_null() {
        unsafe { actions::register(HOST.get(), enabled) }
    }
}
pub fn tray_items() -> Vec<(String, String)> {
    with_tray(|icons, _| {
        let mut items = vec![(
            "7820ae73-23e3-4229-82c1-e41cb67d5b9c".into(),
            "Volume".into(),
        )];
        for i in icons.iter().filter(|i| i.listed()) {
            let name = std::path::Path::new(i.path())
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.eq_ignore_ascii_case("explorer"))
                .unwrap_or(&i.tip);
            items.push((i.key().to_owned(), name.to_string()));
        }
        items
    })
}
pub unsafe fn tray_open(path: &str) -> bool {
    with_tray(|icons, _| {
        if let Some(i) = icons
            .iter()
            .find(|i| !path.is_empty() && i.path().eq_ignore_ascii_case(path))
        {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            for msg in [WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, WM_LBUTTONUP] {
                i.click(msg, pt);
            }
            return true;
        }
        false
    })
}
fn state_file() -> io::Result<PathBuf> {
    let dir = PathBuf::from(
        std::env::var_os("APPDATA").ok_or_else(|| io::Error::other("APPDATA unavailable"))?,
    )
    .join("Mindows");
    fs::create_dir_all(&dir)?;
    Ok(dir.join("taskbar-state.txt"))
}

fn guard_event(pid: u32) -> Vec<u16> {
    format!("Local\\Mindows.Guard.{pid}\0")
        .encode_utf16()
        .collect()
}

pub unsafe fn start_guard() -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Threading::*;
    let pid = std::process::id();
    let exe: Vec<_> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let args: Vec<_> = format!("--guard {pid}\0").encode_utf16().collect();
    let ready = CreateEventW(null(), 0, 0, guard_event(pid).as_ptr());
    if ready.is_null() {
        return Err(io::Error::last_os_error());
    }
    if GetLastError() == ERROR_ALREADY_EXISTS {
        CloseHandle(ready);
        return Err(io::Error::other("Recovery event already exists"));
    }
    // The installed UIAccess manifest requires shell activation even for our own child.
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpFile: exe.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    let result = if ShellExecuteExW(&mut info) == 0 {
        Err(io::Error::last_os_error())
    } else if WaitForSingleObject(ready, 10000) != WAIT_OBJECT_0 {
        Err(io::Error::other("Taskbar recovery guard failed to start"))
    } else {
        Ok(())
    };
    CloseHandle(ready);
    result
}

pub fn wait_for_host() -> io::Result<bool> {
    use windows_sys::Win32::System::Threading::*;
    let pid = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| io::Error::other("Missing host PID"))?;
    unsafe {
        let host = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if host.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ready = OpenEventW(EVENT_MODIFY_STATE, 0, guard_event(pid).as_ptr());
        let signaled = !ready.is_null() && SetEvent(ready) != 0;
        if !ready.is_null() {
            CloseHandle(ready);
        }
        let ended = signaled && WaitForSingleObject(host, INFINITE) == WAIT_OBJECT_0;
        CloseHandle(host);
        if !ended {
            return Err(io::Error::other("Recovery guard synchronization failed"));
        }
        state_file()?.try_exists()
    }
}

pub unsafe fn recover(automatic: bool) -> io::Result<()> {
    if automatic && !state_file()?.try_exists()? {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut result = restore();
    while automatic && result.is_err() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        result = restore();
    }
    announce(RegisterWindowMessageW(w!("TaskbarCreated")));
    if automatic {
        if result.is_ok() {
            log_error("Restored taskbar after unexpected exit");
        } else {
            MessageBoxW(null_mut(), w!("작업 표시줄을 복원하지 못했습니다. 탐색기를 다시 시작한 후 시작 메뉴에서 Mindows 작업 표시줄 복원을 실행하세요."), w!("Mindows"), MB_ICONWARNING);
        }
    }
    result
}
unsafe fn trays(pid: u32, mut f: impl FnMut(HWND)) {
    for class in [CLASS, w!("Shell_SecondaryTrayWnd")] {
        let mut h = null_mut();
        loop {
            h = FindWindowExW(null_mut(), h, class, null());
            if h.is_null() {
                break;
            }
            if pid != 0 && shell_pid(h) == pid {
                f(h);
            }
        }
    }
}
unsafe fn appbar(h: HWND, cmd: u32, state: isize) -> usize {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: h,
        lParam: state,
        ..Default::default()
    };
    SHAppBarMessage(cmd, &mut data)
}
pub unsafe fn hide(h: HWND) -> io::Result<()> {
    let file = state_file()?;
    if !file.try_exists()? {
        use std::io::Write;
        let state = appbar(h, ABM_GETSTATE, 0);
        let mut output = fs::File::create_new(&file)?;
        write!(output, "{state}")?;
        output.sync_all()?;
    }
    read_state(&file)?;
    appbar(h, ABM_SETSTATE, 1);
    trays(shell_pid(GetShellWindow()), |t| {
        ShowWindowAsync(t, SW_HIDE);
    });
    Ok(())
}
fn read_state(file: &std::path::Path) -> io::Result<isize> {
    fs::read_to_string(file)?
        .trim()
        .parse()
        .ok()
        .filter(|s| (0..=3).contains(s))
        .ok_or_else(|| io::Error::other("Invalid taskbar state"))
}

#[test]
fn taskbar_state_rejects_corrupt_recovery_files() {
    let path = std::env::temp_dir().join(format!("mindows-state-{}", std::process::id()));
    fs::File::create_new(&path).unwrap();
    for state in 0..=3 {
        fs::write(&path, format!("{state}\r\n")).unwrap();
        assert_eq!(read_state(&path).unwrap(), state);
    }
    for invalid in ["", "-1", "4", "0\n1"] {
        fs::write(&path, invalid).unwrap();
        assert!(read_state(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    }
    fs::remove_file(path).unwrap();
}
pub unsafe fn explorer_tray() -> HWND {
    let mut h = null_mut();
    let pid = shell_pid(GetShellWindow());
    loop {
        h = FindWindowExW(null_mut(), h, CLASS, null());
        if h.is_null() || valid_shell(h, pid) {
            return h;
        }
    }
}
pub unsafe fn restore() -> io::Result<()> {
    let h = explorer_tray();
    if h.is_null() {
        return Err(io::Error::other("Explorer tray unavailable"));
    }
    let file = state_file()?;
    let pid = shell_pid(h);
    trays(pid, |t| {
        ShowWindowAsync(t, SW_SHOWNOACTIVATE);
    });
    restore_state(&file, |state| {
        appbar(h, ABM_SETSTATE, state);
        appbar(h, ABM_GETSTATE, 0) & 1 == state as usize & 1 && valid_shell(h, pid)
    })
}

fn restore_state(file: &std::path::Path, apply: impl FnOnce(isize) -> bool) -> io::Result<()> {
    if file.try_exists()? {
        if !apply(read_state(file)?) {
            return Err(io::Error::other("Taskbar state not restored"));
        }
        fs::remove_file(file)?;
    }
    Ok(())
}

#[test]
fn failed_restore_keeps_the_original_state_for_retry() {
    let file = std::env::temp_dir().join(format!("mindows-retry-{}", std::process::id()));
    fs::File::create_new(&file).unwrap();
    fs::write(&file, "3").unwrap();
    assert!(restore_state(&file, |_| false).is_err());
    assert_eq!(read_state(&file).unwrap(), 3);
    restore_state(&file, |state| state == 3).unwrap();
    assert!(!file.exists());
    restore_state(&file, |_| panic!("no recovery needed")).unwrap();
}
unsafe fn recheck() {
    trays(EXPLORER.get().1, |t| {
        if IsWindowVisible(t) != 0 {
            ShowWindowAsync(t, SW_HIDE);
        }
    });
}
unsafe extern "system" fn shown(
    hook: HWINEVENTHOOK,
    _: u32,
    h: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW && hook == SHOW_HOOK.get() && GetAncestor(h, GA_ROOT) == h {
        recheck();
    }
}
unsafe fn watch_trays() {
    let pid = EXPLORER.get().1;
    if pid != 0 {
        SHOW_HOOK.set(SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            null_mut(),
            Some(shown),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT,
        ));
        // Explorer may have shown a tray during startup, before the hook was installed.
        recheck();
    }
}
unsafe fn unwatch_trays() {
    let hook = SHOW_HOOK.take();
    if !hook.is_null() {
        UnhookWinEvent(hook);
    }
}
#[cfg(test)]
pub unsafe fn exercise_reshow(tray: HWND) {
    EXPLORER.set((tray, std::process::id()));
    watch_trays();
    assert!(!SHOW_HOOK.get().is_null());
    ShowWindow(tray, SW_SHOWNOACTIVATE);
    assert_ne!(IsWindowVisible(tray), 0);
    let end = Instant::now() + Duration::from_millis(500);
    while IsWindowVisible(tray) != 0 && Instant::now() < end {
        let mut msg = MSG::default();
        if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    unwatch_trays();
    EXPLORER.set((null_mut(), 0));
    assert_eq!(IsWindowVisible(tray), 0);
}
pub unsafe fn attach(h: HWND) {
    HOST.set(h);
    watch_trays();
    register_shortcuts(true);
}
pub unsafe fn stop() {
    unwatch_trays();
    register_shortcuts(false);
    actions::stop();
    HOST.set(null_mut());
    PENDING.set(false);
    settings::stop();
    dock::stop();
    bar::stop();
}
pub unsafe fn event(h: HWND, m: u32, w: usize) -> bool {
    if HOST.get() != h {
        return false;
    }
    match m {
        WM_HOTKEY => actions::hotkey(w),
        WM_TIMER if w == MONITOR => actions::poll(),
        WM_TIMER if w == CLEANUP => {
            thread_local! { static LAST_CHECK: Cell<Option<Instant>> = const { Cell::new(None) }; }
            if SHOW_HOOK.get().is_null()
                || LAST_CHECK
                    .get()
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
            {
                LAST_CHECK.set(Some(Instant::now()));
                recheck();
            }
        }
        WM_DISPLAYCHANGE => {
            recheck();
            DISPLAY_CHANGED.set(true);
            refresh();
        }
        WM_SETTINGCHANGE if w as u32 == SPI_SETWORKAREA => {}
        WM_SETTINGCHANGE | WM_THEMECHANGED => refresh(),
        WM_ENDSESSION if w != 0 => {
            stop();
            DestroyWindow(h);
            let _ = restore();
            return true;
        }
        _ if m == WM_APP + 1 && PENDING.replace(false) => {
            if SHORTCUTS.get() {
                register_shortcuts(true);
            }
            if DISPLAY_CHANGED.take() {
                bar::stop();
                if !bar::start() {
                    quit();
                }
            } else {
                bar::refresh();
            }
            dock::refresh();
            return true;
        }
        _ => {}
    }
    false
}
