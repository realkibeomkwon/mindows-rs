use super::*;
use windows_sys::Win32::UI::{
    Controls::{
        TBM_SETLINESIZE, TBM_SETPAGESIZE, TBM_SETPOS, TBM_SETPOSNOTIFY, TBM_SETRANGE,
        TRACKBAR_CLASSW,
    },
    Shell::{DefSubclassProc, SetWindowSubclass},
};

// Keep the Win32 accessibility providers while the parent paints the WPF-style controls.
const SLIDER: usize = TABS.len() + 1;
const TBM_GETPOS: u32 = WM_USER;
const NUMBER: usize = SLIDER + 1;
const ROW: usize = NUMBER + 1;
thread_local! {
    static SYNC_NUMBER: Cell<bool> = const { Cell::new(false) };
}

pub(super) unsafe fn focus(h: HWND, pos: i32) {
    let id = match pos {
        -1 => PAGE.get() + 1,
        0 if matches!(PAGE.get(), 2 | 3) => NUMBER,
        _ => ROW + pos as usize,
    };
    let child = GetDlgItem(h, id as i32);
    if !child.is_null() && IsWindowVisible(child) != 0 && IsWindowEnabled(child) != 0 {
        SetFocus(child);
    }
    FOCUS.set(pos);
}

pub(super) unsafe fn clear_rows(h: HWND) {
    for id in SLIDER..ROW + row_count() {
        let child = GetDlgItem(h, id as i32);
        if !child.is_null() {
            DestroyWindow(child);
        }
    }
}

unsafe extern "system" fn child_proc(
    child: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    let h = GetParent(child);
    let index = id.saturating_sub(ROW);
    match m {
        WM_NCHITTEST => return HTTRANSPARENT as isize,
        WM_PAINT => {
            ValidateRect(child, null());
            return 0;
        }
        WM_ERASEBKGND | WM_PRINTCLIENT | WM_CHAR => return 1,
        WM_SETFOCUS => {
            FOCUS.set(if id < SLIDER { -1 } else { index as i32 });
            if id >= SLIDER {
                let y = row_y(index);
                scroll(h, SCROLL.get() + y.min(0) + (y + 50 - size(h).1).max(0));
            }
            return 0;
        }
        WM_KILLFOCUS => {
            finish();
            InvalidateRect(h, null(), 0);
            return 0;
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if id == NUMBER
                && FOCUS.get() == 0
                && matches!(w, 48..=57 | 96..=105)
                && EDIT.with_borrow(Option::is_none)
            {
                EDIT.set(Some(String::new()));
            }
            return SendMessageW(h, m, w, l);
        }
        WM_LBUTTONDOWN if id != SLIDER && id != NUMBER => return 0,
        BM_CLICK | WM_LBUTTONUP if id != SLIDER && id != NUMBER => {
            if IsWindowEnabled(child) != 0 {
                if id < SLIDER {
                    select(h, id - 1);
                } else {
                    activate(h, index);
                }
            }
            return 0;
        }
        TBM_SETPOS | TBM_SETPOSNOTIFY if id == SLIDER => {
            let n = l.clamp(24, 96);
            if config::get()["DockIconSize"]
                .as_f64()
                .unwrap_or(48.)
                .round() as isize
                != n
            {
                config::set("DockIconSize", json!(n));
                InvalidateRect(h, null(), 0);
            }
        }
        WM_SETTEXT if id == NUMBER && !SYNC_NUMBER.get() => {
            let result = DefSubclassProc(child, m, w, l);
            let mut buf = [0; 5];
            let len = GetWindowTextW(child, buf.as_mut_ptr(), 5) as usize;
            let value = String::from_utf16_lossy(&buf[..len]);
            let dock = PAGE.get() == 2;
            if len > 0
                && len <= if dock { 3 } else { 2 }
                && value.bytes().all(|b| b.is_ascii_digit())
            {
                let key = ROWS[PAGE.get()][0].1;
                EDIT.set(None);
                if config::get()[key].as_f64().unwrap_or(0.).round() as i32
                    != value.parse::<i32>().unwrap()
                {
                    EDIT.set(Some(value));
                    finish();
                }
            }
            InvalidateRect(h, null(), 0);
            return result;
        }
        _ => {}
    }
    DefSubclassProc(child, m, w, l)
}

unsafe fn control(
    id: usize,
    label: &str,
    bounds: [i32; 4],
    checked: Option<bool>,
    enabled: bool,
) -> HWND {
    let h = HWND_SETTINGS.get();
    if h.is_null() {
        return null_mut();
    }
    let mut child = GetDlgItem(h, id as i32);
    if child.is_null() {
        let (class, style) = match id {
            SLIDER => (TRACKBAR_CLASSW, 0),
            NUMBER => (w!("EDIT"), ES_CENTER | ES_NUMBER),
            _ if id < SLIDER => (w!("BUTTON"), BS_RADIOBUTTON),
            _ if checked.is_some() => (w!("BUTTON"), BS_CHECKBOX),
            _ => (w!("BUTTON"), BS_PUSHBUTTON),
        };
        child = CreateWindowExW(
            0,
            class,
            wide(label).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | style as u32,
            0,
            0,
            0,
            0,
            h,
            id as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        if child.is_null() {
            return null_mut();
        }
        if SetWindowSubclass(child, Some(child_proc), id, 0) == 0 {
            DestroyWindow(child);
            return null_mut();
        }
        if id == SLIDER {
            SendMessageW(child, TBM_SETRANGE, 0, 24 | 96 << 16);
            SendMessageW(child, TBM_SETLINESIZE, 0, 4);
            SendMessageW(child, TBM_SETPAGESIZE, 0, 8);
        }
    }
    let dpi = scale(h);
    let [x, y, w, height] = bounds.map(|v| (v as f32 * dpi).round() as i32);
    SetWindowPos(
        child,
        null_mut(),
        x,
        y,
        w,
        height,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW,
    );
    EnableWindow(child, enabled as i32);
    if let Some(on) = checked {
        if SendMessageW(child, BM_GETCHECK, 0, 0) != on as isize {
            SendMessageW(child, BM_SETCHECK, on as usize, 0);
        }
    }
    child
}

pub(super) unsafe fn tab(i: usize, y: i32) {
    control(
        i + 1,
        TABS[i],
        [12, y, 196, 38],
        Some(PAGE.get() == i),
        true,
    );
}
pub(super) unsafe fn row(
    i: usize,
    name: &str,
    bounds: [i32; 4],
    checked: Option<bool>,
    enabled: bool,
) {
    control(ROW + i, name, bounds, checked, enabled);
}
pub(super) unsafe fn number(bounds: [i32; 4], value: &str) {
    let child = control(NUMBER, value, bounds, None, true);
    if !child.is_null() {
        let mut buf = [0; 12];
        let len = GetWindowTextW(child, buf.as_mut_ptr(), 12) as usize;
        if !buf[..len].iter().copied().eq(value.encode_utf16()) {
            SYNC_NUMBER.set(true);
            SetWindowTextW(child, wide(value).as_ptr());
            SYNC_NUMBER.set(false);
        }
    }
}
pub(super) unsafe fn slider(bounds: [i32; 4], n: i32) {
    let child = control(SLIDER, "크기", bounds, None, true);
    if !child.is_null() && SendMessageW(child, TBM_GETPOS, 0, 0) != n as isize {
        SendMessageW(child, TBM_SETPOS, 0, n as isize);
    }
}
