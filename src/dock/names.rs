use std::collections::HashMap;
use windows::{
    core::{w, Interface, GUID, PWSTR},
    Win32::{Foundation::PROPERTYKEY, System::Com::CoTaskMemFree, UI::Shell::*},
};

const PKEY_LINK_TARGET_PARSING_PATH: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25),
    pid: 2,
};

unsafe fn take(value: windows::core::Result<PWSTR>) -> Option<String> {
    let ptr = value.ok()?;
    let text = ptr.to_string().ok().filter(|s| !s.is_empty());
    CoTaskMemFree(Some(ptr.0.cast()));
    text
}

fn add_target(names: &mut HashMap<String, String>, path: String, name: String) {
    let path = path.to_ascii_lowercase();
    if path.ends_with(".exe") {
        // Keep ambiguous targets empty until enumeration ends, even for a third shortcut.
        names
            .entry(path)
            .and_modify(|old| {
                if *old != name {
                    old.clear();
                }
            })
            .or_insert(name);
    }
}

pub(super) unsafe fn load() -> HashMap<String, String> {
    let mut names = HashMap::new();
    let Ok(items) = SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None)
        .and_then(|folder| folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems))
    else {
        return names;
    };
    let mut next = [None];
    while items.Next(&mut next, None).is_ok() {
        let Some(item) = next[0].take() else { break };
        let Some(name) = take(item.GetDisplayName(SIGDN_NORMALDISPLAY)) else {
            continue;
        };
        if let Some(id) = take(item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)) {
            names.insert(
                format!(r"shell:appsfolder\{}", id.to_ascii_lowercase()),
                name.clone(),
            );
        }
        if let Some(path) = take(
            item.cast::<IShellItem2>()
                .and_then(|i| i.GetString(&PKEY_LINK_TARGET_PARSING_PATH)),
        ) {
            add_target(&mut names, path, name);
        }
    }
    names.retain(|_, name| !name.is_empty());
    names
}

#[test]
fn shared_executable_does_not_inherit_a_web_app_name() {
    let mut names = HashMap::new();
    let path = r"c:\firefox.exe";
    add_target(&mut names, path.to_ascii_uppercase(), "Firefox".into());
    assert_eq!(names[path], "Firefox");
    add_target(&mut names, path.into(), "YouTube".into());
    add_target(&mut names, path.into(), "Firefox".into());
    assert!(names[path].is_empty());
}
