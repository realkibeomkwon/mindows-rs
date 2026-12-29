use super::*;
pub(super) unsafe fn search_shown() -> bool {
    let mut h = null_mut();
    loop {
        h = FindWindowExW(null_mut(), h, w!("Windows.UI.Core.CoreWindow"), null());
        if h.is_null() {
            return false;
        }
        if IsWindowVisible(h) != 0
            && resolve(h).is_some_and(|a| filename(&a.exe) == "searchhost.exe")
        {
            let mut cloak = 0u32;
            if DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, (&mut cloak as *mut u32).cast(), 4)
                == 0
                && cloak == 0
            {
                return true;
            }
        }
    }
}
use windows_sys::Win32::{
    Graphics::Dwm::*,
    Storage::{FileSystem::*, Packaging::Appx::GetApplicationUserModelId},
    System::Threading::*,
};

pub unsafe fn is_app(h: HWND) -> bool {
    is_candidate(h) && !resolve(h).is_some_and(|app| is_shell_host(&app.exe))
}

unsafe fn is_candidate(h: HWND) -> bool {
    if IsWindowVisible(h) == 0 || !GetWindow(h, GW_OWNER).is_null() {
        return false;
    }
    let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
    if ex & WS_EX_APPWINDOW == 0
        && (ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 || GetWindowTextLengthW(h) == 0)
    {
        return false;
    }
    let mut cloak = 0u32;
    if DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, (&mut cloak as *mut u32).cast(), 4) == 0
        && cloak != 0
    {
        return false;
    }
    let mut b = [0; 64];
    let n = GetClassNameW(h, b.as_mut_ptr(), 64);
    !matches!(
        String::from_utf16_lossy(&b[..n as usize]).as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

pub(super) unsafe fn title(h: HWND) -> String {
    let mut buf = [0; 512];
    let n = GetWindowTextW(h, buf.as_mut_ptr(), 512);
    String::from_utf16_lossy(&buf[..n as usize])
}

unsafe fn version_name(path: &str) -> Option<String> {
    let p = wide(path);
    let size = GetFileVersionInfoSizeW(p.as_ptr(), null_mut());
    if size == 0 || size > 4_194_304 {
        return None;
    }
    let mut b = vec![0u8; size as usize];
    let buf = b.as_mut_ptr().cast();
    if GetFileVersionInfoW(p.as_ptr(), 0, size, buf) == 0 {
        return None;
    }
    let mut data = null_mut();
    let mut n = 0;
    if VerQueryValueW(buf, w!(r"\VarFileInfo\Translation"), &mut data, &mut n) == 0 || n < 4 {
        return None;
    }
    let [lang, page] = data.cast::<[u16; 2]>().read_unaligned();
    let key = wide(&format!(
        r"\StringFileInfo\{lang:04X}{page:04X}\FileDescription"
    ));
    if VerQueryValueW(buf, key.as_ptr(), &mut data, &mut n) == 0 || n < 2 {
        return None;
    }
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(data.cast(), n as usize - 1));
    Some(text.trim().to_owned()).filter(|v| !v.is_empty())
}

unsafe fn appid(h: HWND) -> Option<String> {
    use windows::{
        core::GUID,
        Win32::{
            Foundation::{HWND, PROPERTYKEY},
            System::Com::{CoTaskMemFree, StructuredStorage::PropVariantToStringAlloc},
            UI::Shell::PropertiesSystem::*,
        },
    };
    let store: IPropertyStore = SHGetPropertyStoreForWindow(HWND(h)).ok()?;
    let v = store
        .GetValue(&PROPERTYKEY {
            fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
            pid: 5,
        })
        .ok()?;
    let s = PropVariantToStringAlloc(&v).ok()?;
    let out = s.to_string().ok().filter(|s| !s.is_empty());
    CoTaskMemFree(Some(s.0.cast()));
    out
}

unsafe fn process(pid: u32) -> Option<(String, Option<String>)> {
    let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if p.is_null() {
        return None;
    }
    let mut b = [0; 4096];
    let mut n = b.len() as u32;
    let success = QueryFullProcessImageNameW(p, 0, b.as_mut_ptr(), &mut n) != 0;
    let mut a = [0; 512];
    let mut m = 512;
    let packaged = GetApplicationUserModelId(p, &mut m, a.as_mut_ptr()) == 0 && m > 1;
    CloseHandle(p);
    success.then(|| {
        (
            String::from_utf16_lossy(&b[..n as usize]),
            packaged.then(|| String::from_utf16_lossy(&a[..m as usize - 1])),
        )
    })
}
unsafe extern "system" fn child(h: HWND, p: isize) -> i32 {
    let mut owner = 0;
    GetWindowThreadProcessId(h, &mut owner);
    let pid = &mut *(p as *mut u32);
    if owner != *pid {
        *pid = owner;
        0
    } else {
        1
    }
}

#[derive(Clone)]
struct App {
    exe: String,
    key: String,
    name: String,
}
thread_local! {static CACHE:RefCell<HashMap<HWND,(u32,App)>>=RefCell::default();}
unsafe fn resolve(h: HWND) -> Option<App> {
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    if pid == 0 || pid == GetCurrentProcessId() {
        return None;
    }
    if let Some(v) = CACHE.with(|c| c.borrow().get(&h).filter(|(p, _)| *p == pid).cloned()) {
        return Some(v.1);
    }
    let (mut exe, mut id) = process(pid)?;
    let file = filename(&exe);
    let frame = file == "applicationframehost.exe";
    if frame {
        let mut other = pid;
        EnumChildWindows(h, Some(child), (&mut other as *mut u32) as isize);
        if let Some(app) = (other != pid).then(|| process(other)).flatten() {
            (exe, id) = app
        } else {
            id = appid(h)
        }
    }
    let chrome = file == "chrome.exe" && id.is_none();
    if chrome {
        id = appid(h).filter(|s| s.contains("._crx_"))
    }
    let key = id
        .as_ref()
        .map(|s| format!(r"shell:AppsFolder\{s}"))
        .unwrap_or_else(|| exe.clone());
    let name = if (frame || chrome) && id.is_some() {
        title(h)
    } else {
        version_name(&exe).unwrap_or_else(|| {
            std::path::Path::new(&exe)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
    };
    let app = App { exe, key, name };
    if !frame && !chrome {
        CACHE.with(|c| c.borrow_mut().insert(h, (pid, app.clone())));
    }
    Some(app)
}

pub unsafe fn app_name(h: HWND) -> String {
    resolve(h).map_or_else(|| title(h), |v| v.name)
}

pub(super) unsafe fn collect(
    cfg: &serde_json::Value,
    badges: &badges::Badges,
    previous: &[Slot],
) -> Vec<Slot> {
    unsafe extern "system" fn scan(h: HWND, p: isize) -> i32 {
        if is_candidate(h) {
            (*(p as *mut Vec<HWND>)).push(h);
        }
        1
    }
    let mut handles: Vec<HWND> = vec![];
    EnumWindows(Some(scan), (&mut handles as *mut Vec<HWND>) as isize);
    CACHE.with(|c| c.borrow_mut().retain(|h, _| IsWindow(*h) != 0));
    let mut slots = vec![Slot::new(SEARCH, "검색")];
    if let Some(items) = cfg["Pinned"].as_array() {
        for item in items {
            if let Some(path) = item["Path"]
                .as_str()
                .filter(|p| !p.is_empty() && !slots.iter().any(|s| s.key.eq_ignore_ascii_case(p)))
            {
                let mut s = Slot::new(path, item["Name"].as_str().unwrap_or(path));
                s.pinned = true;
                slots.push(s);
            }
        }
    }
    let pinned = slots.len();
    for h in handles {
        let Some(app) = resolve(h) else { continue };
        if is_shell_host(&app.exe) {
            continue;
        }
        let idx = slots
            .iter()
            .position(|s| s.key.eq_ignore_ascii_case(&app.key))
            .unwrap_or_else(|| {
                slots.push(Slot::new(&app.key, &app.name));
                slots.len() - 1
            });
        let s = &mut slots[idx];
        s.exe = app.exe;
        s.windows.push(h);
        if let Some(n) = title(h)
            .strip_prefix('(')
            .and_then(|s| s.split_once(')'))
            .and_then(|(n, _)| n.parse::<i32>().ok())
            .filter(|n| *n > 0)
        {
            s.count = s.count.saturating_add(n);
        }
    }
    if slots.len() > pinned {
        slots[pinned..].sort_by_key(|s| {
            previous
                .iter()
                .position(|o| o.key == s.key)
                .unwrap_or(usize::MAX)
        });
    }
    for s in &mut slots {
        if let Some(n) = badges.counts.get(&s.key.to_lowercase()) {
            s.count = *n
        }
    }
    slots.push(Slot::new(TRASH, "휴지통"));
    slots
}
