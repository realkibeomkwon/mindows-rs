use crate::icons::{owner_path, pixels};
use serde::Deserialize;
use std::{
    env,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

#[cfg(test)]
#[path = "signal_test.rs"]
mod tests;

type Pair = (Vec<u8>, Vec<u8>);
struct Assets(Vec<Pair>);

fn archive(owner: HWND) -> Option<PathBuf> {
    let exe =
        PathBuf::from(env::var_os("LOCALAPPDATA")?).join(r"Programs\signal-desktop\Signal.exe");
    if !owner_path(owner)?
        .to_str()?
        .eq_ignore_ascii_case(exe.to_str()?)
    {
        return None;
    }
    Some(exe.with_file_name("resources").join("app.asar"))
}

pub fn upgrade(owner: HWND, icon: HICON) -> Option<HICON> {
    let path = archive(owner)?;
    thread_local! {
        static CACHE: std::cell::OnceCell<Option<Assets>> = const { std::cell::OnceCell::new() };
    }
    CACHE.with(|cache| cache.get_or_init(|| load(&path)).as_ref()?.upgrade(icon))
}

// Skip unrelated ASAR entries instead of allocating the entire directory tree.
fn tray_files(bytes: &[u8]) -> Option<serde_json::Value> {
    #[derive(Deserialize)]
    struct Directory<T> {
        files: T,
    }
    #[derive(Deserialize)]
    struct Root {
        images: Directory<Images>,
    }
    #[derive(Deserialize)]
    struct Images {
        #[serde(rename = "tray-icons")]
        tray_icons: Directory<serde_json::Value>,
    }
    let index: Directory<Root> = serde_json::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
    Some(index.files.images.files.tray_icons.files)
}

#[test]
fn tray_files_skip_unrelated_entries_and_require_the_real_path() {
    let bytes = br#"{"files":{"other":{"files":{"x":1}},"images":{"files":{"tray-icons":{"files":{"base":{}}}}}}}"#;
    assert_eq!(tray_files(bytes), Some(serde_json::json!({"base":{}})));
    assert!(tray_files(&bytes[..bytes.len() - 1]).is_none());
    assert!(tray_files(br#"{"files":{"tray-icons":{"files":{}}}}"#).is_none());
}

// ASAR stores a length-prefixed JSON index and offsets relative to its end.
fn read_icons(path: &Path) -> Option<Vec<Pair>> {
    let mut file = File::open(path).ok()?;
    let mut header = [0; 16];
    file.read_exact(&mut header).ok()?;
    let word = |offset| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap()) as usize;
    let len = word(12);
    let base = word(4) + 8;
    if word(0) != 4 || len > 4 * 1024 * 1024 || !(16 + len..=19 + len).contains(&base) {
        return None;
    }
    let mut bytes = vec![0; len];
    file.read_exact(&mut bytes).ok()?;
    let icons = tray_files(&bytes)?;
    drop(bytes);
    let mut pairs = Vec::new();
    for badge in ["", "1", "2", "3", "4", "5", "6", "7", "8", "9", "9+"] {
        let (folder, suffix) = if badge.is_empty() {
            ("base", "base".to_owned())
        } else {
            ("alert", format!("alert-{badge}"))
        };
        let mut read = |size| {
            let name = format!("signal-tray-icon-{size}x{size}-{suffix}.png");
            let entry = &icons[folder]["files"][name];
            let length = entry["size"].as_u64()?;
            if !(24..=65536).contains(&length) {
                return None;
            }
            let offset = entry["offset"].as_str()?.parse::<u64>().ok()?;
            file.seek(SeekFrom::Start(offset.checked_add(base as u64)?))
                .ok()?;
            let mut data = vec![0; length as usize];
            file.read_exact(&mut data).ok()?;
            Some(data)
        };
        pairs.push((read(16)?, read(48)?));
    }
    Some(pairs)
}

pub(crate) fn decode(data: &[u8], size: i32) -> Option<HICON> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || data.get(16..20)? != size.to_be_bytes()
        || data.get(20..24)? != size.to_be_bytes()
    {
        return None;
    }
    let icon = unsafe {
        CreateIconFromResourceEx(data.as_ptr(), data.len() as u32, 1, 0x30000, size, size, 0)
    };
    (!icon.is_null()).then_some(icon)
}

fn load(path: &Path) -> Option<Assets> {
    let mut pairs = read_icons(path)?;
    for (small, _) in &mut pairs {
        let icon = decode(small, 16)?;
        let data = pixels(icon, 16);
        unsafe {
            DestroyIcon(icon);
        }
        *small = data?;
    }
    Some(Assets(pairs))
}

impl Assets {
    fn upgrade(&self, icon: HICON) -> Option<HICON> {
        decode(self.match_icon(&pixels(icon, 16)?)?, 48)
    }

    fn match_icon(&self, input: &[u8]) -> Option<&[u8]> {
        let mut matches = self.0.iter().filter(|(reference, _)| {
            // Electron and Windows can differ in premultiplication at transparent edges.
            input.len() == reference.len()
                && input
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(reference.as_chunks::<4>().0)
                    .all(|(a, b)| {
                        a[3] == b[3]
                            && (a[3] == 0
                                || (0..3).all(|c| {
                                    let premul =
                                        ((u16::from(b[c]) * u16::from(b[3]) + 127) / 255) as u8;
                                    a[c].abs_diff(b[c]) <= 1 || a[c].abs_diff(premul) <= 1
                                }))
                    })
        });
        let (_, large) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(large)
    }
}
