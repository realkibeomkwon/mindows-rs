use crate::{
    icons::{self, Icon},
    protocol::Request,
};
use std::{
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        System::Registry::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

// Rex's message-only window misses TaskbarCreated. Restore only our local entry.
pub fn restore(items: &mut Vec<Icon>) {
    let owner = unsafe { FindWindowExW(HWND_MESSAGE, null_mut(), w!("RexTrayClass"), null()) };
    if owner.is_null() || items.iter().any(|i| i.owner == owner) {
        return;
    }
    let Some(root) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let exe = PathBuf::from(root).join(r"Superlogical\Rex\rexapp.exe");
    let Some(path) = icons::owner_path(owner) else {
        return;
    };
    if !path.as_os_str().eq_ignore_ascii_case(exe.as_os_str()) {
        return;
    }
    let Some((image, tip)) = (unsafe { snapshot(&exe.to_string_lossy()) }) else {
        return;
    };
    // Rex Server registers UID 1 with WM_APP + 1 and legacy mouse callbacks.
    icons::update(
        items,
        Request {
            op: NIM_ADD,
            hwnd: owner as isize,
            id: 1,
            flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            callback: WM_APP + 1,
            icon: image as isize,
            tip,
            state: 0,
            mask: 0,
            version: 0,
            guid: 0,
        },
    );
    unsafe {
        DestroyIcon(image);
    }
}

unsafe fn snapshot(exe: &str) -> Option<(HICON, String)> {
    let mut key = null_mut();
    if RegOpenKeyExW(
        HKEY_CURRENT_USER,
        w!(r"Control Panel\NotifyIconSettings"),
        0,
        KEY_READ,
        &mut key,
    ) != 0
    {
        return None;
    }
    let mut name = [0u16; 256];
    let mut index = 0;
    let mut found = None;
    while RegEnumKeyW(key, index, name.as_mut_ptr(), name.len() as u32) == 0 {
        index += 1;
        let read = |field, kind, data, len: &mut u32| {
            RegGetValueW(key, name.as_ptr(), field, kind, null_mut(), data, len) == 0
        };
        let string = |field| {
            let mut buf = [0u16; 1024];
            let mut len = size_of_val(&buf) as u32;
            if !read(field, RRF_RT_REG_SZ, buf.as_mut_ptr().cast(), &mut len) {
                return None;
            }
            String::from_utf16(&buf[..buf.iter().position(|&c| c == 0)?]).ok()
        };
        if !string(w!("ExecutablePath")).is_some_and(|p| p.eq_ignore_ascii_case(exe)) {
            continue;
        }
        let mut id = 0u32;
        if !read(w!("UID"), RRF_RT_REG_DWORD, (&raw mut id).cast(), &mut 4) || id != 1 {
            continue;
        }
        let mut png = vec![0u8; 65536];
        let mut len = png.len() as u32;
        if !read(
            w!("IconSnapshot"),
            RRF_RT_REG_BINARY,
            png.as_mut_ptr().cast(),
            &mut len,
        ) || len < 24
        {
            continue;
        }
        let size = i32::from_be_bytes(png[16..20].try_into().unwrap());
        if (1..=256).contains(&size) {
            if let Some(icon) = crate::signal::decode(&png[..len as usize], size) {
                found = Some((
                    icon,
                    string(w!("InitialTooltip")).unwrap_or_else(|| "Rex Server".into()),
                ));
                break;
            }
        }
    }
    RegCloseKey(key);
    found
}

#[test]
#[ignore = "requires a running Rex Server tray and its Windows notification icon"]
fn existing_rex_tray_survives_fresh_host() {
    let mut icons = Vec::new();
    restore(&mut icons);
    assert_eq!(icons.len(), 1);
    assert!(icons[0].alive() && icons[0].listed());
    assert!(icons[0].path().ends_with("rexapp.exe"));
    let owner = icons[0].owner;
    icons[0].tip = "Live registration".into();
    restore(&mut icons);
    assert_eq!(icons.len(), 1);
    assert_eq!(icons[0].tip, "Live registration");
    icons.clear();
    restore(&mut icons);
    assert_eq!(icons[0].owner, owner);
}
