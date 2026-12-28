use std::{
    collections::HashMap,
    ffi::{c_void, CStr, CString},
    ptr::{null, null_mut},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
type Handle = *mut c_void;

#[link(name = "winsqlite3")]
extern "C" {
    fn sqlite3_open_v2(file: *const i8, db: *mut Handle, flags: i32, vfs: *const i8) -> i32;
    fn sqlite3_close(db: Handle) -> i32;
    fn sqlite3_prepare_v2(
        db: Handle,
        sql: *const i8,
        len: i32,
        s: *mut Handle,
        tail: *mut *const i8,
    ) -> i32;
    fn sqlite3_finalize(s: Handle) -> i32;
    fn sqlite3_step(s: Handle) -> i32;
    fn sqlite3_column_text(s: Handle, i: i32) -> *const i8;
    fn sqlite3_column_int64(s: Handle, i: i32) -> i64;
}

fn value(xml: &str) -> i32 {
    let raw = xml
        .split_once("value=\"")
        .and_then(|(_, s)| s.split_once('"'))
        .map_or("", |(v, _)| v);
    match raw {
        "" | "none" => 0,
        _ => raw.parse::<i32>().map(|n| n.max(0)).unwrap_or(-1),
    }
}

#[derive(Default)]
pub struct Badges {
    pub counts: HashMap<String, i32>,
    stamp: [Option<SystemTime>; 2],
    read: Option<Instant>,
}
impl Badges {
    pub unsafe fn update(&mut self) {
        let Some(dir) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let path = format!(
            r"{}\Microsoft\Windows\Notifications\wpndatabase.db",
            dir.to_string_lossy()
        );
        let stamp = [path.clone(), format!("{path}-wal")]
            .map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        if stamp == self.stamp && self.read.is_some_and(|v| v.elapsed().as_secs() < 60) {
            return;
        }
        let Ok(file) = CString::new(path) else { return };
        let mut db = null_mut();
        let mut s = null_mut();
        // Only badge XML is read. Toast messages stay in Windows.
        let sql=c"select h.PrimaryId,n.Type,n.ExpiryTime,case when n.Type='badge' then n.Payload end from Notification n join NotificationHandler h on n.HandlerId=h.RecordId where n.Type in ('toast','badge')";
        if sqlite3_open_v2(file.as_ptr(), &mut db, 1, null()) == 0
            && sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut s, null_mut()) == 0
        {
            let mut toasts = HashMap::new();
            let mut badges = HashMap::new();
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as i64
                / 100
                + 116444736000000000;
            let text = |i| {
                let p = sqlite3_column_text(s, i);
                if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            loop {
                match sqlite3_step(s) {
                    100 => {
                        let key = text(0).to_lowercase();
                        if text(1) == "badge" {
                            badges.insert(key, value(&text(3)));
                        } else if sqlite3_column_int64(s, 2) > now {
                            *toasts.entry(key).or_insert(0) += 1
                        }
                    }
                    101 => {
                        toasts.extend(badges);
                        self.counts.clear();
                        for (key, count) in toasts {
                            self.counts
                                .insert(format!(r"shell:appsfolder\{key}"), count);
                            if key.contains('/') {
                                self.counts.insert(key.replace('/', "\\"), count);
                            }
                        }
                        self.read = Some(Instant::now());
                        self.stamp = stamp;
                        break;
                    }
                    _ => break,
                }
            }
        }
        if !s.is_null() {
            sqlite3_finalize(s);
        }
        if !db.is_null() {
            sqlite3_close(db);
        }
    }
}
#[test]
fn distinguish_glyph_and_cleared_count() {
    assert_eq!(value(r#"<badge value="none"/>"#), 0);
    assert_eq!(value(r#"<badge value="newMessage"/>"#), -1);
    assert_eq!(value(r#"<badge value="17"/>"#), 17);
}
