use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};
use windows_sys::{core::w, Win32::Networking::WinHttp::*};

static SESSION: AtomicUsize = AtomicUsize::new(0);
static PRICE: Mutex<Option<(String, u32)>> = Mutex::new(None);
pub fn price() -> Option<(String, u32)> {
    PRICE.lock().ok()?.clone()
}

pub fn enable(enabled: bool) {
    if SESSION.load(Ordering::Relaxed) % 2 == enabled as usize {
        return;
    }
    let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    if !enabled {
        *PRICE.lock().unwrap() = None;
        return;
    }
    std::thread::spawn(move || {
        while SESSION.load(Ordering::SeqCst) == session {
            unsafe {
                stream(session);
            }
            {
                let mut price = PRICE.lock().unwrap();
                if SESSION.load(Ordering::SeqCst) != session {
                    return;
                }
                *price = None;
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

fn parse(data: &[u8]) -> Option<(String, u32)> {
    let obj: serde_json::Value = serde_json::from_slice(data).ok()?;
    let field = |k: &str| {
        obj[k]
            .as_str()?
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x > 0.0)
    };
    let close = field("c")?;
    let change = ((close / field("o")? - 1.) * 10000.).round() / 100.;
    let arrow = if change > 0. {
        "↑"
    } else if change < 0. {
        "↓"
    } else {
        ""
    };
    let delta = if change == 0. {
        "0.00".to_owned()
    } else {
        format!("{change:+.2}")
    };
    Some((
        format!("{close:.2} {delta}%{arrow}"),
        if change > 0. {
            0x32cd32
        } else if change < 0. {
            0xff
        } else {
            u32::MAX
        },
    ))
}
struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
unsafe fn stream(generation: usize) -> Option<()> {
    let handle = |h: *mut c_void| (!h.is_null()).then_some(h).map(Handle);
    let session = handle(WinHttpOpen(
        w!("Mindows"),
        WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        null(),
        null(),
        0,
    ))?;
    WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 15000);
    let server = handle(WinHttpConnect(session.0, w!("stream.binance.com"), 9443, 0))?;
    let req = handle(WinHttpOpenRequest(
        server.0,
        w!("GET"),
        w!("/ws/btcusdt@miniTicker"),
        null(),
        null(),
        null(),
        WINHTTP_FLAG_SECURE,
    ))?;
    if WinHttpSetOption(req.0, WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, null(), 0) == 0
        || WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0
        || WinHttpReceiveResponse(req.0, null_mut()) == 0
    {
        return None;
    }
    let ws = handle(WinHttpWebSocketCompleteUpgrade(req.0, 0))?;
    drop(req);
    let mut data = [0u8; 4096];
    let mut at = 0;
    while SESSION.load(Ordering::SeqCst) == generation && at < data.len() {
        let (mut n, mut kind) = (0, 0);
        if WinHttpWebSocketReceive(
            ws.0,
            data[at..].as_mut_ptr().cast(),
            (data.len() - at) as u32,
            &mut n,
            &mut kind,
        ) != 0
        {
            return None;
        }
        at += n as usize;
        match kind {
            WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE => continue,
            WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE => {
                let value = parse(&data[..at])?;
                let mut price = PRICE.lock().ok()?;
                if SESSION.load(Ordering::SeqCst) == generation {
                    *price = Some(value);
                }
                at = 0;
            }
            _ => break,
        }
    }
    None
}
#[test]
fn mini_ticker() {
    assert_eq!(
        parse(br#"{"c":"110000","o":"100000"}"#).unwrap().0,
        "110000.00 +10.00%↑"
    );
    assert_eq!(
        parse(br#"{"c":"95","o":"100"}"#).unwrap().0,
        "95.00 -5.00%↓"
    );
    assert!(parse(br#"{"c":"1","o":"0"}"#).is_none());
}
