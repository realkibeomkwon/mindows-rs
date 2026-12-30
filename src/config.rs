use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

struct State {
    data: Arc<Value>,
    path: Option<PathBuf>,
    original: Option<Vec<u8>>,
}
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn defaults() -> Value {
    let desktop: Vec<_> = [
        "OemComma",
        "OemPeriod",
        "Oem2",
        "L",
        "Oem1",
        "Oem7",
        "P",
        "Oem4",
        "Oem6",
    ]
    .iter()
    .map(|key| json!({"Key":key, "Modifiers":"Alt, Control"}))
    .collect();
    json!({
        "Pinned":[], "DockIconSize":48, "DockMagnification":true,
        "MenuBarTransparent":true, "ShowBtcTicker":true, "DockAutoHide":false,
        "DockAutoHideAnimation":true, "TrayOrder":null, "UsageOrder":[], "ShowUsage":true, "HiddenUsage":[],
        "UsagePeriods":{},
        "HiddenTrayIcons":[], "MaxTrayIcons":0,
        "HotCorners":vec![json!({"Action":"None","Modifiers":"None"});4],
        "DesktopShortcuts":desktop,
        "WindowShortcuts":vec![json!({"Key":"None","Modifiers":"None"});9]
    })
}

fn initial_pins() -> Value {
    let mut pins = Vec::new();
    for (name, root, rel) in [
        ("파일 탐색기", "WINDIR", "explorer.exe"),
        (
            "Microsoft Edge",
            "ProgramFiles(x86)",
            r"Microsoft\Edge\Application\msedge.exe",
        ),
    ] {
        if let Some(path) = env::var_os(root)
            .map(|d| PathBuf::from(d).join(rel))
            .filter(|p| p.is_file())
        {
            pins.push(json!({"Name":name,"Path":path.to_string_lossy()}));
        }
    }
    for (name, id) in [
        (
            "설정",
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
        ),
        (
            "Microsoft Store",
            "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
        ),
        ("터미널", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
        ("메모장", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
        ("계산기", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
    ] {
        pins.push(json!({"Name":name,"Path":format!(r"shell:AppsFolder\{id}")}));
    }
    Value::Array(pins)
}

fn tray_tail(id: &str) -> Option<&str> {
    id.match_indices(':').find_map(|(i, _)| {
        let (uid, _) = id[i + 1..].split_once(':')?;
        (!uid.is_empty() && uid.bytes().all(|c| c.is_ascii_digit())).then_some(&id[i..])
    })
}

fn valid_id(id: &str) -> bool {
    if let Some(tail) = tray_tail(id) {
        let exe = &id[..id.len() - tail.len()];
        return exe.is_empty() || Path::new(exe).is_absolute();
    }
    let guid = id.trim_matches(['{', '}', '(', ')']);
    (guid.len() == 32
        || (guid.len() == 36 && [8, 13, 18, 23].iter().all(|&i| guid.as_bytes()[i] == b'-')))
        && guid
            .bytes()
            .filter(|&b| b != b'-')
            .filter(u8::is_ascii_hexdigit)
            .count()
            == 32
}

// ManagedShell pins by GUID, or by the executable and either its UID or title.
pub fn pinned_as(id: &str, saved: &str) -> bool {
    if id.eq_ignore_ascii_case(saved) {
        return true;
    }
    let (Some(a), Some(b)) = (tray_tail(id), tray_tail(saved)) else {
        return false;
    };
    let exe = &id[..id.len() - a.len()];
    if exe.is_empty() || !exe.eq_ignore_ascii_case(&saved[..saved.len() - b.len()]) {
        return false;
    }
    let (uid, title) = a[1..].split_once(':').unwrap();
    let (other, tip) = b[1..].split_once(':').unwrap();
    uid == other || title.eq_ignore_ascii_case(tip)
}

pub fn saved_as(id: &str, saved: &str) -> bool {
    pinned_as(id, saved)
        || tray_tail(id).is_some_and(|tail| saved.to_lowercase().ends_with(&tail.to_lowercase()))
}

fn normalize(mut data: Value) -> Value {
    for (k, v) in defaults().as_object().unwrap() {
        let item = &mut data[k];
        let valid = match k.as_str() {
            "DockIconSize" => {
                let n = item.as_f64().unwrap_or(48.).clamp(24., 96.);
                if item.as_f64() != Some(n) {
                    *item = json!(n);
                }
                true
            }
            "MaxTrayIcons" => item.as_u64().is_some_and(|n| n <= i32::MAX as u64),
            "Pinned" => item.as_array().is_some_and(|a| {
                a.iter()
                    .all(|p| p["Name"].is_string() && p["Path"].is_string())
            }),
            "UsagePeriods" => item.is_object(),
            "HiddenUsage" => item
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string)),
            "TrayOrder" | "HiddenTrayIcons" | "UsageOrder" => {
                if let Some(a) = item.as_array_mut() {
                    a.retain(|x| x.as_str().is_some_and(|s| k == "UsageOrder" || valid_id(s)));
                    true
                } else {
                    false
                }
            }
            "HotCorners" | "DesktopShortcuts" | "WindowShortcuts" => {
                let field = if k == "HotCorners" { "Action" } else { "Key" };
                item.as_array().is_some_and(|a| {
                    a.len() == v.as_array().unwrap().len()
                        && a.iter()
                            .all(|e| e[field].is_string() && e["Modifiers"].is_string())
                })
            }
            _ => item.is_boolean(),
        };
        if !valid {
            *item = v.clone();
        }
    }
    data
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        r => r.map(Some),
    }
}

fn backup_invalid(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut backup = fs::File::create_new(path.with_extension("json.bak"))?;
    backup.write_all(bytes)?;
    backup.sync_all()
}

pub fn init(read_only: bool) {
    use windows_sys::{core::w, Win32::UI::WindowsAndMessaging::*};
    let mut path = env::var_os("APPDATA").map(|d| PathBuf::from(d).join(r"Mindows\config.json"));
    let mut original = match path.as_deref().map(read).transpose() {
        Ok(bytes) => bytes.flatten(),
        Err(e) => {
            crate::log_error(format_args!("Config read failed: {e}"));
            path = None;
            None
        }
    };
    let mut recover = false;
    let mut data = match original.as_deref() {
        Some(bytes) => {
            serde_json::from_slice::<Value>(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))
                .ok()
                .filter(Value::is_object)
                .unwrap_or_else(|| {
                    crate::log_error("Invalid config.json");
                    if read_only || unsafe {
                        MessageBoxW(std::ptr::null_mut(),
                            w!("설정 파일을 읽을 수 없습니다. 원본을 config.json.bak으로 백업하고 기본 설정으로 복구할까요?"),
                            w!("Mindows"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING)
                    } != IDYES {
                        path = None;
                    } else {
                        recover = true;
                    }
                    defaults()
                })
        }
        None => {
            let mut d = defaults();
            d["HiddenUsage"] = Value::Null;
            d["Pinned"] = initial_pins();
            d
        }
    };
    if data["HiddenUsage"].is_null() {
        if let Some(file) =
            env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(r"UsageBar\settings.json"))
        {
            if let Some(legacy) = fs::read(file)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                data["HiddenUsage"] = legacy["hidden"].clone();
            }
        }
    }
    let data = normalize(data);
    if recover {
        let file = path.as_ref().unwrap();
        if let Err(e) = backup_invalid(file, original.as_deref().unwrap())
            .and_then(|_| save(file, &data, &mut original))
        {
            crate::log_error(format_args!("Config recovery failed: {e}"));
            path = None;
        }
    }
    if read_only {
        path = None;
    } else if path.is_none() {
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                w!("설정 원본을 유지합니다. 이번 실행 중 변경한 설정은 저장되지 않습니다."),
                w!("Mindows"),
                MB_ICONWARNING,
            );
        }
    }
    *STATE.lock().unwrap() = Some(State {
        data: Arc::new(data),
        path,
        original,
    });
}

pub fn get() -> Arc<Value> {
    let mut data = STATE
        .lock()
        .unwrap()
        .as_ref()
        .map_or_else(|| Arc::new(defaults()), |s| s.data.clone());
    if let Some(size) = PREVIEW_SIZE.get() {
        Arc::make_mut(&mut data)["DockIconSize"] = json!(size);
    }
    data
}

thread_local! {
    pub static PREVIEW_SIZE: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

pub fn writable() -> bool {
    STATE
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|s| s.path.is_some())
}

fn save(path: &Path, data: &Value, original: &mut Option<Vec<u8>>) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(data)?;
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        if &read(path)? != original {
            return Err(io::Error::other("config.json changed externally"));
        }
        fs::rename(&tmp, path)?;
        *original = Some(bytes);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn set(key: &str, value: Value) {
    change(|d| d[key] = value);
}

fn change(update: impl FnOnce(&mut Value)) {
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    let mut data = state.data.clone();
    update(Arc::make_mut(&mut data));
    if let Some(path) = &state.path {
        if let Err(e) = save(path, &data, &mut state.original) {
            drop(guard);
            crate::log_error(format_args!("Config save failed: {e}"));
            unsafe {
                use windows_sys::{core::w, Win32::UI::WindowsAndMessaging::*};
                MessageBoxW(
                    std::ptr::null_mut(),
                    w!("설정을 저장할 수 없습니다. 파일 변경 여부와 쓰기 권한을 확인하세요."),
                    w!("Mindows"),
                    MB_ICONWARNING,
                );
            }
            return;
        }
    }
    state.data = data;
    drop(guard);
    crate::shell::refresh();
}

pub fn modifiers(name: &str) -> u32 {
    name.split(',').fold(0, |m, part| {
        m | match part.trim() {
            "Alt" => 1,
            "Control" => 2,
            "Shift" => 4,
            "Windows" => 8,
            _ => 0,
        }
    })
}

pub fn modifier_name(mask: u32) -> String {
    if mask == 0 {
        return "None".into();
    }
    ["Alt", "Control", "Shift", "Windows"]
        .into_iter()
        .enumerate()
        .filter_map(|(i, n)| (mask & (1 << i) != 0).then_some(n))
        .collect::<Vec<_>>()
        .join(", ")
}

const KEYS: &[(u32, &str)] = &[
    (8, "Back"),
    (9, "Tab"),
    (12, "Clear"),
    (13, "Return"),
    (19, "Pause"),
    (20, "Capital"),
    (27, "Escape"),
    (32, "Space"),
    (33, "Prior"),
    (34, "Next"),
    (35, "End"),
    (36, "Home"),
    (37, "Left"),
    (38, "Up"),
    (39, "Right"),
    (40, "Down"),
    (41, "Select"),
    (42, "Print"),
    (43, "Execute"),
    (44, "Snapshot"),
    (45, "Insert"),
    (46, "Delete"),
    (47, "Help"),
    (93, "Apps"),
    (106, "Multiply"),
    (107, "Add"),
    (108, "Separator"),
    (109, "Subtract"),
    (110, "Decimal"),
    (111, "Divide"),
    (144, "NumLock"),
    (145, "Scroll"),
    (166, "BrowserBack"),
    (167, "BrowserForward"),
    (168, "BrowserRefresh"),
    (169, "BrowserStop"),
    (170, "BrowserSearch"),
    (171, "BrowserFavorites"),
    (172, "BrowserHome"),
    (173, "VolumeMute"),
    (174, "VolumeDown"),
    (175, "VolumeUp"),
    (176, "MediaNextTrack"),
    (177, "MediaPreviousTrack"),
    (178, "MediaStop"),
    (179, "MediaPlayPause"),
    (180, "LaunchMail"),
    (181, "SelectMedia"),
    (182, "LaunchApplication1"),
    (183, "LaunchApplication2"),
    (186, "Oem1"),
    (187, "OemPlus"),
    (188, "OemComma"),
    (189, "OemMinus"),
    (190, "OemPeriod"),
    (191, "Oem2"),
    (192, "Oem3"),
    (219, "Oem4"),
    (220, "Oem5"),
    (221, "Oem6"),
    (222, "Oem7"),
    (223, "Oem8"),
    (226, "Oem102"),
    (186, "OemSemicolon"),
    (191, "OemQuestion"),
    (192, "OemTilde"),
    (219, "OemOpenBrackets"),
    (220, "OemPipe"),
    (221, "OemCloseBrackets"),
    (222, "OemQuotes"),
    (226, "OemBackslash"),
    (13, "Enter"),
    (33, "PageUp"),
    (34, "PageDown"),
    (20, "CapsLock"),
    (44, "PrintScreen"),
];

pub fn key_code(name: &str) -> u32 {
    if let [c @ b'A'..=b'Z'] = name.as_bytes() {
        return *c as u32;
    }
    for (prefix, base, range) in [("D", 48, 0..=9), ("NumPad", 96, 0..=9), ("F", 111, 1..=24)] {
        if let Some(n) = name
            .strip_prefix(prefix)
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| range.contains(n))
        {
            return base + n;
        }
    }
    KEYS.iter().find(|(_, n)| *n == name).map_or(0, |(k, _)| *k)
}

pub fn key_name(vk: u32) -> Option<String> {
    Some(match vk {
        65..=90 => (vk as u8 as char).to_string(),
        48..=57 => format!("D{}", vk - 48),
        96..=105 => format!("NumPad{}", vk - 96),
        112..=135 => format!("F{}", vk - 111),
        _ => KEYS.iter().find(|(k, _)| *k == vk)?.1.into(),
    })
}

fn assign(d: &mut Value, list: &str, index: usize, key: &str, mask: u32) {
    if key != "None" {
        for field in ["DesktopShortcuts", "WindowShortcuts"] {
            for s in d[field].as_array_mut().unwrap() {
                if key_code(s["Key"].as_str().unwrap()) == key_code(key)
                    && modifiers(s["Modifiers"].as_str().unwrap()) == mask
                {
                    s["Key"] = json!("None");
                }
            }
        }
    }
    d[list][index] = json!({"Key":key,"Modifiers":modifier_name(mask)});
}

pub fn shortcut(list: &str, index: usize, key: &str, mask: u32) {
    change(|d| assign(d, list, index, key, mask));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dock_preview_isolated_from_other_snapshots() {
        let before = get();
        let original = before["DockIconSize"].clone();
        let size = if original == 64 { 72 } else { 64 };
        PREVIEW_SIZE.set(Some(size));
        let preview = get();
        PREVIEW_SIZE.set(None);
        assert_eq!(preview["DockIconSize"], size);
        assert_eq!(before["DockIconSize"], original);
        assert_eq!(get()["DockIconSize"], original);
    }

    #[test]
    fn compatibility() {
        let mut d = normalize(
            json!({"Unknown":42,"DockIconSize":105,"MaxTrayIcons":-2,"HotCorners":[null],
            "HiddenTrayIcons":["junk","떇翾:151:t",":151:t",r"C:\a\b.exe:1:x:y","489e4494-0a9d-49b5-b9a0-c53c469d4aa3"]}),
        );
        assert_eq!(d["Unknown"], 42);
        assert_eq!(d["ShowUsage"], true);
        assert_eq!(normalize(json!({"ShowUsage":false}))["ShowUsage"], false);
        assert_eq!(d["DockIconSize"], 96.);
        assert_eq!(d["MaxTrayIcons"], 0);
        assert_eq!(d["HotCorners"].as_array().unwrap().len(), 4);
        assert_eq!(d["HiddenTrayIcons"].as_array().unwrap().len(), 3);
        assert!(saved_as(r"C:\abc.exe:151:T", ":151:t"));
        assert!(!pinned_as(r"C:\abc.exe:151:T", ":151:t"));
        assert!(pinned_as(r"C:\abc.exe:3:new", r"c:\ABC.exe:3:old"));
        assert!(saved_as(r"C:\abc.exe:84:intel", r"C:\abc.exe:14:Intel"));
        assert!(!saved_as(r"C:\abc.exe:84:intel", r"C:\abc.exe:8:other"));
        assign(&mut d, "WindowShortcuts", 1, "OemQuestion", 3);
        assert_eq!(d["DesktopShortcuts"][2]["Key"], "None");
        assert_eq!(d["WindowShortcuts"][1]["Modifiers"], "Alt, Control");
        for vk in 1..=255 {
            if let Some(n) = key_name(vk) {
                assert_eq!(key_code(&n), vk)
            }
        }
    }
    #[test]
    fn damaged_config_backup_never_overwrites_an_earlier_copy() {
        let file = env::temp_dir().join(format!("mindows-damaged-{}.json", std::process::id()));
        backup_invalid(&file, b"{bad").unwrap();
        assert!(backup_invalid(&file, b"other").is_err());
        let backup = file.with_extension("json.bak");
        assert_eq!(fs::read(&backup).unwrap(), b"{bad");
        fs::remove_file(backup).unwrap();
    }

    #[test]
    fn external_changes_survive() {
        let p = env::temp_dir().join(format!(
            "mindows-config-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut old = None;
        save(&p, &defaults(), &mut old).unwrap();
        fs::write(&p, b"{}").unwrap();
        assert!(save(&p, &defaults(), &mut old).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"{}");
        fs::remove_file(p).unwrap();
    }
}
