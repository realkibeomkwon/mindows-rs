#![cfg_attr(not(test), windows_subsystem = "windows")]
mod actions;
mod bar;
mod config;
mod dock;
mod icons;
mod launch;
mod popup;
mod protocol;
mod rex;
mod settings;
mod shell;
mod signal;
#[cfg(test)]
mod smoke;
mod system;
mod usage;

use icons::Icon;
use std::{
    cell::{Cell, RefCell},
    io,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW,
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};

const CLASS: *const u16 = w!("Shell_TrayWnd");
const MONITOR: usize = 1;
const CLEANUP: usize = 2;
const USAGE_CELLS: usize = 3;
thread_local! {
    static FULL: Cell<bool> = const { Cell::new(false) };
    static USAGE: RefCell<Vec<usage::Item>> = const { RefCell::new(Vec::new()) };
    static ICONS: RefCell<Vec<Icon>> = const { RefCell::new(Vec::new()) };
    static EXPLORER: Cell<(HWND,u32)> = const { Cell::new((null_mut(),0)) };
    static NEEDS_ICONS: Cell<bool> = const { Cell::new(false) };
    static LAST_ANNOUNCE: Cell<Option<Instant>> = const { Cell::new(None) };
    static SLOW_MONITOR: Cell<bool> = const { Cell::new(false) };
}

fn with_tray<T>(f: impl FnOnce(&[Icon], &[usage::Item]) -> T) -> T {
    ICONS.with_borrow(|icons| USAGE.with_borrow(|usage| f(icons, usage)))
}

unsafe fn refresh(h: HWND) {
    let changed = system::refresh();
    let items = usage::tick(system::online());
    if changed || items.is_some() {
        InvalidateRect(h, null(), 1);
    }
    if let Some(items) = items {
        USAGE.set(items);
    }
}

unsafe fn arm_clock(h: HWND) -> bool {
    use windows_sys::Win32::{
        System::SystemInformation::GetTickCount, UI::Input::KeyboardAndMouse::*,
    };
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as _,
        dwTime: 0,
    };
    let idle = !actions::corners_enabled()
        && !NEEDS_ICONS.get()
        && GetLastInputInfo(&mut input) != 0
        && GetTickCount().wrapping_sub(input.dwTime) >= 30_000;
    if SLOW_MONITOR.get() != idle && SetTimer(h, MONITOR, if idle { 500 } else { 100 }, None) != 0 {
        SLOW_MONITOR.set(idle);
    }
    let mut now = SYSTEMTIME::default();
    windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now);
    SetTimer(h, CLEANUP, 1020 - u32::from(now.wMilliseconds), None) != 0
}

unsafe fn shell_pid(window: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(window, &mut pid);
    pid
}

unsafe fn valid_shell(window: HWND, pid: u32) -> bool {
    pid != 0 && shell_pid(window) == pid && pid == shell_pid(GetShellWindow())
}

fn pixels(dip: i32, dpi: u32) -> i32 {
    (dip * dpi as i32 + 48) / 96
}

unsafe fn keep_first(h: HWND, explorer: HWND) -> bool {
    let first = FindWindowW(CLASS, null());
    if first == h {
        return true;
    }
    // Only reclaim priority from the original Explorer, never another tray host.
    if explorer.is_null() || first != explorer {
        return false;
    }
    NEEDS_ICONS.set(true);
    let flags = SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE;
    if FULL.get() && GetWindowLongW(explorer, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 {
        // Keep Explorer in the topmost group, directly behind the hidden host.
        SetWindowPos(explorer, h, 0, 0, 0, 0, flags | SWP_ASYNCWINDOWPOS);
    }
    SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, flags) != 0 && FindWindowW(CLASS, null()) == h
}

unsafe extern "system" fn window(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if FULL.get() && shell::event(h, m, w) {
        return 0;
    }
    let (explorer, pid) = EXPLORER.get();
    if m == WM_COMMAND {
        // Shell.Application.ShutdownWindows posts command 506 to the first Shell_TrayWnd.
        if w == 506 && l == 0 && valid_shell(explorer, pid) {
            AllowSetForegroundWindow(pid);
            PostMessageW(explorer, m, w, l);
        }
        return 0;
    }
    let mut result = 0;
    if (m == WM_COPYDATA || (WM_USER..0xc000).contains(&m)) && !explorer.is_null() {
        // Relay first, including AppBar messages. Never keep a COPYDATA pointer after return.
        if shell_pid(explorer) != pid {
            return 0;
        }
        if SendMessageTimeoutW(
            explorer,
            m,
            w,
            l,
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            500,
            &mut result,
        ) == 0
        {
            if GetLastError() == ERROR_TIMEOUT || !valid_shell(explorer, pid) {
                // Let the monitor tear down the host outside this nested message.
                log_error(format_args!(
                    "Explorer relay {m} failed: {}",
                    GetLastError()
                ));
                EXPLORER.set((null_mut(), 0));
            } else {
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
            return 0;
        }
        if m != WM_COPYDATA {
            return result as isize;
        }
    }
    match m {
        WM_COPYDATA if l != 0 => {
            let c = &*(l as *const COPYDATASTRUCT);
            if c.dwData == 1 && !c.lpData.is_null() && c.cbData <= 4096 {
                let bytes = std::slice::from_raw_parts(c.lpData.cast::<u8>(), c.cbData as usize);
                if let Some(r) = protocol::parse(bytes) {
                    let ok = ICONS.with_borrow_mut(|v| icons::update(v, r));
                    if ok {
                        InvalidateRect(h, null(), 1);
                    }
                    if explorer.is_null() {
                        return ok as isize;
                    }
                }
            }
            return result as isize;
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let dpi = GetDpiForWindow(h);
            let cell = pixels(32, dpi);
            let size = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
            system::draw(dc, cell);
            USAGE.with_borrow(|items| {
                let width = USAGE_CELLS as i32 * cell;
                for (n, item) in items.iter().enumerate() {
                    item.draw(dc, 2 * cell + n as i32 * width, width, cell);
                }
                let first = 2 + items.len() * USAGE_CELLS;
                ICONS.with_borrow(|v| {
                    for (n, i) in v.iter().filter(|i| i.listed()).enumerate() {
                        i.draw(dc, (first + n) as i32, cell, size);
                    }
                });
            });
            EndPaint(h, &ps);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let mut p = POINT {
                x: l as i16 as i32,
                y: (l >> 16) as i16 as i32,
            };
            let cell = pixels(32, GetDpiForWindow(h));
            if p.x < 0 || !(0..cell).contains(&p.y) {
                return 0;
            }
            let n = (p.x / cell) as usize;
            if n < 2 {
                if ClientToScreen(h, &mut p) != 0 {
                    system::click(n, m, p);
                }
                return 0;
            }
            USAGE.with_borrow(|items| {
                let index = (n - 2) / USAGE_CELLS;
                if let Some(item) = items.get(index) {
                    p.x = (2 + index * USAGE_CELLS) as i32 * cell;
                    p.y = cell;
                    if m == WM_LBUTTONUP && ClientToScreen(h, &mut p) != 0 {
                        item.click(p);
                    }
                } else if ClientToScreen(h, &mut p) != 0 {
                    let slot = n - 2 - items.len() * USAGE_CELLS;
                    ICONS.with_borrow(|v| {
                        if let Some(i) = v.iter().filter(|i| i.listed()).nth(slot) {
                            i.click(m, p)
                        }
                    });
                }
            });
        }
        WM_MOUSEWHEEL => {
            let mut p = POINT {
                x: l as i16 as i32,
                y: (l >> 16) as i16 as i32,
            };
            let cell = pixels(32, GetDpiForWindow(h));
            if ScreenToClient(h, &mut p) != 0
                && (cell..2 * cell).contains(&p.x)
                && (0..cell).contains(&p.y)
            {
                system::wheel((w >> 16) as i16);
            }
        }
        WM_DPICHANGED if l != 0 => {
            let rect = *(l as *const RECT);
            SetWindowPos(
                h,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            InvalidateRect(h, null(), 1);
        }
        WM_TIMER if w == MONITOR => {
            if !valid_shell(explorer, pid) {
                log_error("Explorer tray disconnected");
                EXPLORER.set((null_mut(), 0));
                DestroyWindow(h);
            } else if keep_first(h, explorer) {
                if NEEDS_ICONS.get()
                    && LAST_ANNOUNCE
                        .get()
                        .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
                {
                    NEEDS_ICONS.set(false);
                    announce(RegisterWindowMessageW(w!("TaskbarCreated")));
                }
            } else {
                let first = FindWindowW(CLASS, null());
                // Explorer can hold the top position while a system flyout is open.
                if FULL.get() && (first == explorer || first == h) {
                    NEEDS_ICONS.set(true);
                    return 0;
                }
                if first != explorer && valid_shell(first, shell_pid(GetShellWindow())) {
                    log_error("Explorer tray replaced");
                    EXPLORER.set((null_mut(), 0));
                } else {
                    log_error(format_args!(
                        "Lost tray priority to PID {}. Stopping tray host.",
                        shell_pid(first)
                    ));
                }
                DestroyWindow(h);
            }
        }
        WM_TIMER if w == CLEANUP => {
            refresh(h);
            ICONS.with_borrow_mut(|v| {
                let old = v.len();
                v.retain(Icon::alive);
                if old != v.len() {
                    InvalidateRect(h, null(), 1);
                }
            });
            if FULL.get() {
                bar::refresh();
            }
            arm_clock(h);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

unsafe fn host() -> io::Result<HWND> {
    let instance = GetModuleHandleW(null());
    let class = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(window),
        hInstance: instance,
        lpszClassName: CLASS,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        ..Default::default()
    };
    if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
        return Err(io::Error::last_os_error());
    }
    let dpi = GetDpiForSystem();
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        CLASS,
        if FULL.get() {
            null()
        } else {
            w!("Mindows RS - Tray preview")
        },
        if FULL.get() {
            WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS
        } else {
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME
        },
        if FULL.get() { 0 } else { 64 },
        if FULL.get() { 0 } else { 64 },
        if FULL.get() {
            GetSystemMetrics(SM_CXSCREEN)
        } else {
            pixels(1080, dpi).min(GetSystemMetrics(SM_CXSCREEN) - 64)
        },
        if FULL.get() {
            pixels(23, dpi)
        } else {
            pixels(90, dpi)
        },
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(h)
}

unsafe fn announce(msg: u32) {
    if msg != 0 {
        LAST_ANNOUNCE.set(Some(Instant::now()));
        PostMessageW(HWND_BROADCAST, msg, 0, 0);
    }
}

unsafe fn run(mode: &str) -> io::Result<()> {
    if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0
        && AreDpiAwarenessContextsEqual(
            GetThreadDpiAwarenessContext(),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        ) == 0
    {
        return Err(io::Error::last_os_error());
    }
    // Share the C# instance lock so the two hosts cannot take over each other's icons.
    let lock = CreateMutexW(null(), 0, w!("Mindows.SingleInstance"));
    if lock.is_null() {
        return Err(io::Error::last_os_error());
    }
    if GetLastError() == ERROR_ALREADY_EXISTS {
        CloseHandle(lock);
        if mode == "--guard" {
            return Ok(());
        }
        return Err(io::Error::other(
            "Mindows is already running. Tray unchanged.",
        ));
    }
    FULL.set(mode != "--preview");
    let result = if matches!(mode, "--restore" | "--guard") {
        shell::recover(mode == "--guard")
    } else {
        if FULL.get() {
            config::init(mode == "--test-ui");
        }
        run_host()
    };
    CloseHandle(lock);
    result
}

unsafe fn run_host() -> io::Result<()> {
    let created = RegisterWindowMessageW(w!("TaskbarCreated"));
    if created == 0 {
        return Err(io::Error::last_os_error());
    }

    let _gdiplus = icons::GdiPlus::start();
    let _audio = system::Audio::start();
    if FULL.get() {
        shell::start_guard()?;
    }
    let mut deadline = FULL.get().then(|| Instant::now() + Duration::from_secs(30));
    let mut reconnecting = false;
    loop {
        let explorer = FindWindowW(CLASS, null());
        let pid = shell_pid(GetShellWindow());
        // Explorer can replace its first tray window while starting up.
        if reconnecting && valid_shell(explorer, pid) {
            std::thread::sleep(Duration::from_secs(2));
        }
        if valid_shell(explorer, pid)
            && FindWindowW(CLASS, null()) == explorer
            && SendMessageTimeoutW(explorer, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 500, null_mut()) != 0
        {
            let start = Instant::now();
            if FULL.get() {
                shell::hide(explorer)?;
            }
            if reconnecting {
                retain_message_icons();
            } else if FULL.get() {
                ICONS.with_borrow_mut(rex::restore);
            }
            let outcome = session(explorer, pid, created);

            if FULL.get() {
                shell::stop();
                if (outcome.is_err() || !EXPLORER.get().0.is_null())
                    && !shell::explorer_tray().is_null()
                {
                    shell::restore()?;
                }
            }
            let started = outcome?;
            if started && !EXPLORER.get().0.is_null() {
                ICONS.with_borrow_mut(Vec::clear);
                if valid_shell(FindWindowW(CLASS, null()), shell_pid(GetShellWindow())) {
                    announce(created);
                }
                return Ok(());
            }
            if !started && !reconnecting {
                return Err(io::Error::other(
                    "Tray host did not acquire the first position",
                ));
            }
            if started && (!reconnecting || start.elapsed() >= Duration::from_secs(10)) {
                reconnecting = true;
                // Restart Manager can take over 30 seconds to release the old shell.
                deadline = Some(Instant::now() + Duration::from_secs(120));
            }
        }
        if deadline.is_none_or(|end| Instant::now() >= end) {
            return Err(io::Error::other(
                "Expected Explorer as the active tray host",
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

unsafe fn retain_message_icons() {
    // HWND_BROADCAST skips message-only owners such as RexTrayClass.
    let mut owners = Vec::new();
    let mut h = null_mut();
    loop {
        h = FindWindowExW(HWND_MESSAGE, h, null(), null());
        if h.is_null() {
            break;
        }
        owners.push(h);
    }
    ICONS.with_borrow_mut(|icons| {
        icons.retain(|i| {
            owners.contains(&i.owner)
                && icons::owner_path(i.owner).is_some_and(|p| p.to_string_lossy() == i.path())
        });
    });
}

unsafe fn session(explorer: HWND, pid: u32, created: u32) -> io::Result<bool> {
    // Register while Explorer is first so SHAppBarMessage reaches it directly.
    if FULL.get() && !(bar::start() && dock::start()) {
        return Err(io::Error::other("Cannot start menu bar or Dock"));
    }
    let h = host()?;

    ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, null_mut());
    ChangeWindowMessageFilterEx(h, WM_COMMAND, MSGFLT_ALLOW, null_mut());
    ChangeWindowMessageFilterEx(h, created, MSGFLT_ALLOW, null_mut());
    EXPLORER.set((explorer, pid));
    refresh(h);
    if !FULL.get() {
        ShowWindow(h, SW_SHOWNOACTIVATE);
    }
    let ready = valid_shell(explorer, pid) && keep_first(h, explorer);
    NEEDS_ICONS.set(!ready);
    if !ready
        && !(FULL.get() && valid_shell(explorer, pid) && FindWindowW(CLASS, null()) == explorer)
    {
        DestroyWindow(h);
        PeekMessageW(&mut MSG::default(), null_mut(), WM_QUIT, WM_QUIT, PM_REMOVE);
        return Ok(false);
    }
    SLOW_MONITOR.set(false);
    if SetTimer(h, MONITOR, 100, None) == 0 || !arm_clock(h) {
        let err = io::Error::last_os_error();
        DestroyWindow(h);
        return Err(err);
    }

    if FULL.get() {
        shell::attach(h);
    }

    if ready {
        announce(created);
    }
    let mut msg = MSG::default();
    let status = loop {
        match GetMessageW(&mut msg, null_mut(), 0, 0) {
            -1 => break Err(io::Error::last_os_error()),
            0 => break Ok(true),
            _ => {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };
    usage::close();
    if IsWindow(h) != 0 {
        DestroyWindow(h);
    }
    if std::env::args_os().any(|arg| arg == "--test-ui") {
        with_tray(|icons, usage| {
            let names = [
                "Discord.exe",
                "OneDrive.exe",
                "SecurityHealthSystray.exe",
                "KakaoTalk.exe",
                "tailscale-ipn.exe",
                "Signal.exe",
                "GeminiAppLauncher.exe",
            ];
            let cfg = config::get();
            for name in names {
                let count = icons
                    .iter()
                    .filter(|i| {
                        std::path::Path::new(i.path())
                            .file_name()
                            .is_some_and(|f| f.eq_ignore_ascii_case(name))
                    })
                    .inspect(|i| {
                        let key = i.key();
                        let matched = |field: &str, compare: fn(&str, &str) -> bool| {
                            cfg[field]
                                .as_array()?
                                .iter()
                                .position(|s| s.as_str().is_some_and(|v| compare(key, v)))
                        };
                        eprintln!(
                            "{name} listed={} tip_empty={} order={:?} hidden={:?}",
                            i.listed(),
                            i.tip.is_empty(),
                            matched("TrayOrder", config::pinned_as),
                            matched("HiddenTrayIcons", config::saved_as)
                        );
                    })
                    .count();
                eprintln!("{name}: {count} tray registrations");
            }
            eprintln!("icons={} providers={}", icons.len(), usage.len());
        });
    }
    status
}

fn log_error(message: impl std::fmt::Display) {
    use std::io::Write;
    if let Some(dir) = std::env::var_os("APPDATA") {
        let dir = std::path::PathBuf::from(dir).join("Mindows");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("crash.log");
        if path.metadata().is_ok_and(|m| m.len() >= 1024 * 1024) {
            let _ = std::fs::rename(&path, path.with_extension("log.old"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(
                f,
                "{:?} {}: {message}",
                std::time::SystemTime::now(),
                env!("CARGO_PKG_VERSION")
            );
        }
    }
}

fn main() -> io::Result<()> {
    std::panic::set_hook(Box::new(|info| {
        if let Some(location) = info.location() {
            log_error(format_args!("panic at {location}"));
        }
    }));
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "--guard" {
        if !shell::wait_for_host()? {
            return Ok(());
        }
    } else if !matches!(mode.as_str(), "" | "--restore" | "--preview" | "--test-ui") {
        return Err(io::Error::other("Unknown argument"));
    }
    let result = unsafe { run(&mode) };
    if let Err(e) = &result {
        log_error(e);
    }
    result
}

#[cfg(test)]
fn snapshot() -> Vec<String> {
    ICONS.with_borrow(|v| {
        v.iter()
            .filter(|i| i.visible())
            .map(|i| i.tip.clone())
            .collect()
    })
}

#[test]
fn isolated_tray() {
    use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
    std::thread::spawn(|| unsafe {
        let original = GetThreadDesktop(GetCurrentThreadId());
        let parent = std::env::var("MINDOWS_TEST_PARENT")
            .ok()
            .map(|s| s.parse::<u32>().unwrap());
        let name: Vec<_> = format!("MindowsTest-{}", parent.unwrap_or_else(std::process::id))
            .encode_utf16()
            .chain([0])
            .collect();
        let access = DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS;
        if let Some(pid) = parent {
            let desk = OpenDesktopW(name.as_ptr(), 0, 0, access);
            assert!(!desk.is_null());
            assert_ne!(SetThreadDesktop(desk), 0);
            let h = FindWindowW(CLASS, null());
            assert!(!h.is_null());
            assert_eq!(shell_pid(h), pid);
            smoke::exercise(h, false);
            smoke::placement(pid);
            smoke::shortcuts();
            assert_ne!(SetThreadDesktop(original), 0);
            CloseDesktop(desk);
            return;
        }
        let desk = CreateDesktopW(name.as_ptr(), null(), null(), 0, access, null());
        assert!(!desk.is_null(), "{}", io::Error::last_os_error());
        assert_ne!(SetThreadDesktop(desk), 0);
        assert!(FindWindowW(CLASS, null()).is_null());
        assert!(
            !SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null()
        );
        let h = host().unwrap();
        smoke::priority(h);
        smoke::exercise(h, true);
        smoke::cross_process();
        assert!(snapshot().is_empty());
        smoke::stalled_relay(h);
        SendMessageW(h, WM_TIMER, MONITOR, 0);
        assert_eq!(IsWindow(h), 0);
        assert_eq!(EXPLORER.get(), (null_mut(), 0));
        let mut quit = MSG::default();
        assert_ne!(
            PeekMessageW(&mut quit, null_mut(), WM_QUIT, WM_QUIT, PM_REMOVE),
            0
        );
        let next = host().unwrap();
        smoke::exercise(next, true);
        DestroyWindow(next);
        smoke::hidden_priority();
        assert_ne!(SetThreadDesktop(original), 0);
        CloseDesktop(desk);
    })
    .join()
    .unwrap();
}
