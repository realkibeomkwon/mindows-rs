use super::{cli, date, Usage, Window};
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    core::{w, PCWSTR},
    Win32::{
        Networking::WinHttp::*,
        Security::{GetFileSecurityW, SetKernelObjectSecurity, DACL_SECURITY_INFORMATION},
        Storage::FileSystem::{ReplaceFileW, FILE_GENERIC_WRITE, WRITE_DAC},
    },
};

const CLAUDE: &str = "로그인이 필요합니다. 터미널에서 claude auth login을 실행하세요.";
const OPENCODE: &str = "로그인이 필요합니다. 터미널에서 opencode auth login을 실행하세요.";
const NETWORK: &str = "서버에 연결할 수 없습니다.";
const FORMAT: &str = "응답 형식이 예상과 다릅니다.";
const SAVE: &str = "Claude Code 로그인 정보를 저장하지 못했습니다.";

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

fn bearer(token: &str) -> bool {
    !token.is_empty() && token.len() <= 16384 && token.bytes().all(|b| b.is_ascii_graphic())
}

fn request(
    host: PCWSTR,
    path: PCWSTR,
    login: &str,
    token: &str,
    body: Option<String>,
) -> Result<Value, String> {
    let post = body.is_some();
    let claude = login == CLAUDE;
    let mut headers = if post {
        "Content-Type: application/json\r\n".to_owned()
    } else {
        if !bearer(token) {
            return Err(login.into());
        }
        format!("Authorization: Bearer {token}\r\n")
    };
    if claude && !post {
        headers.push_str("anthropic-beta: oauth-2025-04-20\r\n");
    }
    let headers: Vec<_> = headers.encode_utf16().collect();
    let body = body.unwrap_or_default();
    let len = u32::try_from(body.len()).map_err(|_| FORMAT)?;
    let handle = |h: *mut c_void| (!h.is_null()).then_some(h).map(Handle).ok_or(NETWORK);
    let started = Instant::now();
    let mut data = Vec::new();
    unsafe {
        let agent = if claude {
            w!("claude-cli/2.1.0 (external, cli)")
        } else {
            w!("Mindows")
        };
        let session = handle(WinHttpOpen(
            agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 15000) == 0 {
            return Err(NETWORK.into());
        }
        let server = handle(WinHttpConnect(session.0, host, 443, 0))?;
        let method = if post { w!("POST") } else { w!("GET") };
        let req = handle(WinHttpOpenRequest(
            server.0,
            method,
            path,
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        // Never follow a redirect with a bearer header or a refresh token.
        let disabled =
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        if WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const disabled).cast(),
            4,
        ) == 0
            || WinHttpSendRequest(
                req.0,
                headers.as_ptr(),
                headers.len() as u32,
                if post { body.as_ptr().cast() } else { null() },
                len,
                len,
                0,
            ) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            return Err(NETWORK.into());
        }
        let mut status = 0_u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut 4,
            null_mut(),
        ) == 0
        {
            return Err(NETWORK.into());
        }
        if status == 401 || (post && status == 400) || (!claude && status == 403) {
            return Err(login.into());
        }
        if !(200..300).contains(&status) {
            return Err(format!("서버 오류: HTTP {status}"));
        }
        let mut buf = [0u8; 8192];
        loop {
            let mut n = 0;
            if started.elapsed() > Duration::from_secs(20)
                || WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) == 0
            {
                return Err(NETWORK.into());
            }
            if n == 0 {
                break;
            }
            if data.len() + n as usize > 1024 * 1024 {
                return Err(FORMAT.into());
            }
            data.extend_from_slice(&buf[..n as usize]);
        }
    }
    serde_json::from_slice(&data).map_err(|_| FORMAT.into())
}

fn read(file: &Path) -> Option<Value> {
    let bytes = fs::read(file).ok()?;
    serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes)).ok()
}

fn exported_key(entries: &[Value]) -> Option<String> {
    ["opencode-go", "opencode"].iter().find_map(|id| {
        entries
            .iter()
            .filter(|c| c["active"] == true && c["integrationID"] == *id)
            .find_map(|c| {
                c["value"]["key"]
                    .as_str()
                    .filter(|s| bearer(s))
                    .map(str::to_owned)
            })
    })
}

fn legacy_opencode(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    parts.next() == Some("1")
        && (0..2).all(|_| {
            parts
                .next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
        && parts.next().is_none()
}

fn opencode_key(home: &Path) -> Result<String, String> {
    let exe = cli::find("opencode").ok_or(OPENCODE)?;
    let run = |args: &[&str]| cli::output(&exe, args, Duration::from_secs(10));
    match run(&["auth", "export"]) {
        Ok(output) => {
            let entries = serde_json::from_str::<Vec<Value>>(&output).map_err(|_| FORMAT)?;
            return exported_key(&entries).ok_or_else(|| OPENCODE.into());
        }
        Err(error) => {
            if !legacy_opencode(&run(&["--version"])?) {
                return Err(error);
            }
        }
    }
    let auth = read(&home.join(".local/share/opencode/auth.json")).ok_or(OPENCODE)?;
    auth["opencode-go"]["key"]
        .as_str()
        .or_else(|| auth["opencode"]["key"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| OPENCODE.into())
}

struct Lock(PathBuf);
impl Lock {
    fn take(path: PathBuf) -> Result<Self, String> {
        if fs::create_dir(&path).is_err() {
            let stale = fs::symlink_metadata(&path).is_ok_and(|m| {
                m.is_dir()
                    && !m.is_symlink()
                    && m.modified()
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age >= Duration::from_secs(60))
            });
            if !stale || fs::remove_dir(&path).is_err() || fs::create_dir(&path).is_err() {
                return Err("Claude Code가 로그인을 갱신하는 중입니다.".into());
            }
        }
        Ok(Self(path))
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn wide(file: &Path) -> Vec<u16> {
    file.as_os_str().encode_wide().chain([0]).collect()
}

// Apply the original DACL before writing any bytes, including on failed replacement.
fn prepare(file: &Path, temp: &Path) -> Result<File, String> {
    let original = wide(file);
    let handle = OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(FILE_GENERIC_WRITE | WRITE_DAC)
        .share_mode(0)
        .open(temp)
        .map_err(|_| SAVE)?;
    let mut len = 0;
    unsafe {
        GetFileSecurityW(
            original.as_ptr(),
            DACL_SECURITY_INFORMATION,
            null_mut(),
            0,
            &mut len,
        );
        let mut desc = vec![0u32; (len as usize).div_ceil(4)];
        if len == 0
            || GetFileSecurityW(
                original.as_ptr(),
                DACL_SECURITY_INFORMATION,
                desc.as_mut_ptr().cast(),
                len,
                &mut len,
            ) == 0
            || SetKernelObjectSecurity(
                handle.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                desc.as_mut_ptr().cast(),
            ) == 0
        {
            drop(handle);
            let _ = fs::remove_file(temp);
            return Err(SAVE.into());
        }
    }
    Ok(handle)
}

fn replace(
    file: &Path,
    temp: &Path,
    mut handle: File,
    before: &Value,
    root: &Value,
) -> Result<(), String> {
    handle
        .write_all(root.to_string().as_bytes())
        .and_then(|_| handle.sync_all())
        .map_err(|_| SAVE)?;
    drop(handle);
    let (original, replacement) = (wide(file), wide(temp));
    for delay in [0, 100, 200, 300] {
        std::thread::sleep(Duration::from_millis(delay));
        // A login may have changed the account without taking either refresh lock.
        match read(file) {
            Some(current) if current != *before => return Err(SAVE.into()),
            None => continue,
            _ => {}
        }
        if unsafe {
            ReplaceFileW(
                original.as_ptr(),
                replacement.as_ptr(),
                null(),
                0,
                null(),
                null(),
            )
        } != 0
        {
            return Ok(());
        }
    }
    // A rotated refresh token cannot be obtained again. Keep its protected copy.
    Err(SAVE.into())
}

fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn apply_tokens(oauth: &mut Value, tokens: &Value, now: u64) -> Result<(), String> {
    let expires = |k: &str| {
        tokens[k]
            .as_u64()
            .filter(|n| *n > 0)
            .and_then(|n| n.checked_mul(1000))
            .and_then(|n| now.checked_add(n))
            .ok_or(FORMAT)
    };
    let token = |k: &str| tokens[k].as_str().filter(|s| bearer(s)).ok_or(FORMAT);
    let fields = oauth.as_object_mut().ok_or(FORMAT)?;
    fields.insert("accessToken".into(), json!(token("access_token")?));
    fields.insert("expiresAt".into(), json!(expires("expires_in")?));
    if !tokens["refresh_token"].is_null() {
        fields.insert("refreshToken".into(), json!(token("refresh_token")?));
    }
    if !tokens["refresh_token_expires_in"].is_null() {
        fields.insert(
            "refreshTokenExpiresAt".into(),
            json!(expires("refresh_token_expires_in")?),
        );
    } else {
        fields.remove("refreshTokenExpiresAt");
    }
    if let Some(scope) = tokens["scope"].as_str().filter(|s| !s.trim().is_empty()) {
        fields.insert(
            "scopes".into(),
            json!(scope.split_whitespace().collect::<Vec<_>>()),
        );
    }
    Ok(())
}

fn claude_auth(home: &Path) -> Result<Value, String> {
    let dir = home.join(".claude");
    let file = dir.join(".credentials.json");
    let load = || {
        read(&file)
            .filter(|root| root["claudeAiOauth"]["expiresAt"].is_u64())
            .ok_or(CLAUDE)
    };
    let valid = |v: &Value| {
        v["claudeAiOauth"]["expiresAt"]
            .as_u64()
            .is_some_and(|t| t > millis())
    };
    let mut root = load()?;
    if !valid(&root) {
        let _current = Lock::take(dir.join(".oauth_refresh.lock"))?;
        let _legacy = Lock::take(home.join(".claude.lock"))?;
        root = load()?;
        if !valid(&root) {
            let before = root.clone();
            let oauth = &mut root["claudeAiOauth"];
            if oauth["refreshTokenExpiresAt"]
                .as_u64()
                .is_some_and(|t| t <= millis())
            {
                return Err(CLAUDE.into());
            }
            let scopes = oauth["scopes"]
                .as_array()
                .ok_or(CLAUDE)?
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .ok_or(CLAUDE)?;
            let body = json!({
                "grant_type":"refresh_token",
                "refresh_token":oauth["refreshToken"].as_str().filter(|s|bearer(s)).ok_or(CLAUDE)?,
                "client_id":oauth["clientId"].as_str().unwrap_or("9d1c250a-e61b-44d9-88ed-5944d1962f5e"),
                "scope":scopes.join(" "),
            });
            let temp = dir.join(format!(".credentials.json.mindows-{}", millis()));
            let handle = prepare(&file, &temp)?;
            let response = request(
                w!("platform.claude.com"),
                w!("/v1/oauth/token"),
                CLAUDE,
                "",
                Some(body.to_string()),
            )
            .and_then(|tokens| apply_tokens(oauth, &tokens, millis()));
            if let Err(err) = response {
                drop(handle);
                let _ = fs::remove_file(temp);
                return Err(err);
            }
            replace(&file, &temp, handle, &before, &root)?;
        }
    }
    Ok(root["claudeAiOauth"].take())
}

fn plan(oauth: &Value) -> String {
    let mut name = oauth["subscriptionType"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Some(initial) = name.get_mut(..1) {
        initial.make_ascii_uppercase();
    }
    if let Some((_, suffix)) = oauth["rateLimitTier"]
        .as_str()
        .and_then(|s| s.rsplit_once('_'))
    {
        if !name.is_empty()
            && suffix
                .strip_suffix('x')
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            name.push(' ');
            name.push_str(suffix);
        }
    }
    name
}

fn windows(data: &Value, claude: bool) -> Result<Vec<Window>, String> {
    let (keys, percent, reset): (&[(&str, &str)], _, _) = if claude {
        (
            &[
                ("five_hour", "세션"),
                ("seven_day", "주간"),
                ("seven_day_opus", "주간 (Opus)"),
                ("seven_day_sonnet", "주간 (Sonnet)"),
            ],
            "utilization",
            "resets_at",
        )
    } else {
        (
            &[("rolling", "세션"), ("weekly", "주간"), ("monthly", "월간")],
            "percent",
            "resetsAt",
        )
    };
    let mut result = Vec::new();
    for &(key, label) in keys {
        let window = &data[key];
        if window[percent].is_null() {
            continue;
        }
        result.push(Window {
            minutes: match key {
                "five_hour" | "rolling" => Some(300),
                "weekly" | "seven_day" | "seven_day_opus" | "seven_day_sonnet" => Some(10080),
                _ => None,
            },
            label: label.into(),
            used: window[percent].as_f64().ok_or(FORMAT)?,
            reset: window[reset].as_str().and_then(date),
        });
    }
    Ok(result)
}

pub(super) fn fetch(id: &str) -> Result<Usage, String> {
    let home =
        PathBuf::from(std::env::var_os("USERPROFILE").ok_or("사용자 폴더를 찾을 수 없습니다.")?);
    match id {
        "claude" => {
            let oauth = claude_auth(&home)?;
            let data = request(
                w!("api.anthropic.com"),
                w!("/api/oauth/usage"),
                CLAUDE,
                oauth["accessToken"].as_str().ok_or(CLAUDE)?,
                None,
            )?;
            Ok(Usage {
                plan: plan(&oauth),
                windows: windows(&data, true)?,
                ..Default::default()
            })
        }
        "opencode" => {
            let key = opencode_key(&home)?;
            let data = request(
                w!("opencode.ai"),
                w!("/zen/go/v1/usage"),
                OPENCODE,
                &key,
                None,
            )?;
            if !data["usage"].is_object() {
                return Err(FORMAT.into());
            }
            Ok(Usage {
                plan: "Go".into(),
                windows: windows(&data["usage"], false)?,
                ..Default::default()
            })
        }
        _ => Err(FORMAT.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recognized_opencode_1_x_can_use_legacy_keys() {
        assert!(legacy_opencode("1.14.23\r\n"));
        for version in ["", "1", "1..2", "1.x.2", "1.2.3.4", "2.1.0", "error 1.2.3"] {
            assert!(!legacy_opencode(version));
        }
    }

    #[test]
    fn selects_active_go_and_only_usage_windows() {
        let entries = json!([
            {"active":true,"integrationID":"other","value":{"key":"other"}},
            {"active":false,"integrationID":"opencode-go","value":{"key":"old"}},
            {"active":true,"integrationID":"opencode","value":{"key":"default"}},
            {"active":true,"integrationID":"opencode-go","value":{"key":"go"}}
        ]);
        let rows = entries.as_array().unwrap();
        assert_eq!(exported_key(&rows[..2]), None);
        assert_eq!(exported_key(rows).as_deref(), Some("go"));
        assert!(!bearer("x\r\nCookie: test"));
        let data = json!({"rolling":{"percent":23.4},"monthly":{"percent":10}});
        let parsed = windows(&data, false).unwrap();
        assert_eq!(parsed[0].used, 23.4);
        assert_eq!(parsed[1].label, "월간");
        let data = json!({"five_hour":{"utilization":14},"seven_day_opus":null,"seven_day_sonnet":{"utilization":8}});
        assert_eq!(windows(&data, true).unwrap()[1].label, "주간 (Sonnet)");
    }

    #[test]
    fn refresh_keeps_unrelated_fields_and_does_not_overwrite_staged_tokens() {
        let dir = std::env::temp_dir().join(format!(
            "mindows-oauth-test-{}-{}",
            std::process::id(),
            millis()
        ));
        fs::create_dir(&dir).unwrap();
        let lock = dir.join(".refresh.lock");
        let guard = Lock::take(lock.clone()).unwrap();
        assert!(Lock::take(lock.clone()).is_err());
        let file = dir.join("fake.json");
        let temp = dir.join("fake.tmp");
        let mut root = json!({"other":1,"claudeAiOauth":{"subscriptionType":"max","rateLimitTier":"default_claude_max_20x","refreshToken":"old","refreshTokenExpiresAt":7}});
        fs::write(&file, root.to_string()).unwrap();
        let before = root.clone();
        let handle = prepare(&file, &temp).unwrap();
        assert!(prepare(&file, &temp).is_err());
        apply_tokens(
            &mut root["claudeAiOauth"],
            &json!({"access_token":"new","expires_in":30,"scope":"profile usage"}),
            500,
        )
        .unwrap();
        replace(&file, &temp, handle, &before, &root).unwrap();
        let handle = prepare(&file, &temp).unwrap();
        assert!(replace(&file, &temp, handle, &before, &before).is_err());
        fs::remove_file(temp).unwrap();
        let root = read(&file).unwrap();
        assert_eq!(root["other"], 1);
        let oauth = &root["claudeAiOauth"];
        assert_eq!(oauth["refreshToken"], "old");
        assert_eq!(oauth["expiresAt"], 30500);
        assert_eq!(oauth["scopes"], json!(["profile", "usage"]));
        assert!(oauth.get("refreshTokenExpiresAt").is_none());
        assert_eq!(plan(oauth), "Max 20x");
        drop(guard);
        assert!(!lock.exists());
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
