use super::{decode, pixels, read_icons};
use crate::{icons, protocol::Request};
use std::{fs, ptr::null_mut};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};

#[test]
fn accepts_darkened_edges_but_rejects_changed_or_ambiguous_badges() {
    let mut icons = super::Assets(vec![(vec![120, 80, 10, 128, 0, 0, 255, 255], vec![1])]);
    let mut input = [60, 40, 5, 128, 0, 0, 255, 255];
    assert_eq!(icons.match_icon(&input), Some([1].as_slice()));
    input[4] = 255;
    assert!(icons.match_icon(&input).is_none());
    input[4] = 0;
    icons.0.push((input.to_vec(), vec![2]));
    assert!(icons.match_icon(&input).is_none());
}

#[test]
#[ignore = "requires Signal Desktop running from the default installation"]
fn installed_signal_badges() {
    let _gdiplus = icons::GdiPlus::start().unwrap();
    let mut owner = null_mut();
    let path = loop {
        owner = unsafe { FindWindowExW(null_mut(), owner, null_mut(), null_mut()) };
        assert!(!owner.is_null(), "No running Signal window");
        if let Some(path) = super::archive(owner) {
            break path;
        }
    };
    let pairs = read_icons(&path).unwrap();
    assert_eq!(pairs.len(), 11);
    let mut tray = Vec::new();
    let mut frames = Vec::new();
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let bitmap = CreateBitmap(32, 32, 1, 32, null_mut());
        assert!(!SelectObject(dc, bitmap).is_null());
        let mut update = |input: HICON| {
            let request = Request {
                op: if tray.is_empty() { NIM_ADD } else { NIM_MODIFY },
                hwnd: owner as isize,
                id: 1,
                flags: NIF_ICON,
                icon: input as isize,
                callback: 0,
                tip: String::new(),
                state: 0,
                mask: 0,
                version: 0,
                guid: 0,
            };
            assert!(icons::update(&mut tray, request));
            DestroyIcon(input);
            assert_eq!(tray.len(), 1);
            assert!(tray[0].visible());
            PatBlt(dc, 0, 0, 32, 32, WHITENESS);
            tray[0].draw(dc, 0, 32, 24);
            tray[0].large_image()
        };
        for state in (0..=10).chain([0]) {
            let (small, large) = &pairs[state];
            let upgraded = update(decode(small, 16).unwrap());
            let expected = decode(large, 48).unwrap();
            assert_eq!(pixels(upgraded, 48).unwrap(), pixels(expected, 48).unwrap());
            DestroyIcon(expected);
            let mut frame = Vec::new();
            for y in 0..32 {
                for x in 0..32 {
                    frame.extend_from_slice(&GetPixel(dc, x, y).to_le_bytes()[..3]);
                }
            }
            let red = frame
                .as_chunks::<3>()
                .0
                .iter()
                .any(|p| p[0] > 200 && p[1] < 120 && p[2] < 120);
            assert_eq!(red, state != 0, "badge state {state}");
            if frames.len() == 11 {
                assert_eq!(frame, frames[0]);
            } else {
                assert!(!frames.contains(&frame), "indistinguishable badge {state}");
            }
            frames.push(frame);
        }
        // An unrecognized 32-bit icon must not keep a previous badge.
        let unknown = CreateIcon(
            null_mut(),
            16,
            16,
            1,
            32,
            [0; 32].as_ptr(),
            [255; 1024].as_ptr(),
        );
        assert!(!unknown.is_null());
        assert!(update(unknown).is_null());
        DeleteDC(dc);
        DeleteObject(bitmap);
    }
    let mut strip = format!("P6\n{} 32\n255\n", frames.len() * 32).into_bytes();
    for y in 0..32 {
        for frame in &frames {
            strip.extend_from_slice(&frame[y * 96..(y + 1) * 96]);
        }
    }
    fs::write("target/signal-badges.ppm", strip).unwrap();
}
