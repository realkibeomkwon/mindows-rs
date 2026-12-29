use super::{Usage, Window};
use serde_json::{json, Value};
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::{ChildExt, CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr::null,
    sync::mpsc,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::{JobObjects::*, Threading::*},
};

const FAILED: &str = "CLI를 실행하지 못했습니다.";
const EMPTY: &str = "사용량 정보를 받지 못했습니다.";
const MAX_REPLY: u64 = 4 * 1024 * 1024;

pub(super) fn find(id: &str) -> Option<PathBuf> {
    let fallback = match id {
        "opencode" | "grok" => {
            env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(format!(r".{id}\bin")))
        }
        "agy" => env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(r"agy\bin")),
        "codex" | "claude" => None,
        _ => return None,
    };
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .chain(fallback)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| ["exe", "cmd"].map(|ext| dir.join(format!("{id}.{ext}"))))
        .find(|p| p.is_file())
}

pub(super) fn login(id: &str) -> Result<(), String> {
    let exe = find(id).ok_or(FAILED)?;
    let exe = exe
        .to_str()
        .filter(|s| !s.contains(['"', '%', '\r', '\n']))
        .ok_or(FAILED)?;
    let args = match id {
        "opencode" | "claude" => "auth login",
        "codex" | "grok" => "login",
        "agy" => "",
        _ => return Err(FAILED.into()),
    };
    let cmd = format!(
        r"{}\System32\cmd.exe",
        env::var("SystemRoot").map_err(|_| FAILED)?
    );
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut line = wide(&format!(
        r#""{cmd}" /d /v:off /s /c ""{exe}" {args} || (pause & exit /b 1)""#
    ));
    let home = wide(&env::var("USERPROFILE").map_err(|_| FAILED)?);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut child = PROCESS_INFORMATION::default();
    let mut status = 1;
    unsafe {
        // A GUI parent can have redirected standard handles. Allocate all three in the login console.
        if CreateProcessW(
            wide(&cmd).as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NEW_CONSOLE,
            null(),
            home.as_ptr(),
            &startup,
            &mut child,
        ) == 0
        {
            return Err(FAILED.into());
        }
        CloseHandle(child.hThread);
        let process = OwnedHandle::from_raw_handle(child.hProcess);
        if WaitForSingleObject(process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(process.as_raw_handle(), &mut status) == 0
        {
            return Err(FAILED.into());
        }
    }
    if status != 0 {
        return Err("로그인을 완료하지 못했습니다.".into());
    }
    Ok(())
}

// Assign the suspended process before npm shims can create children outside the job.
fn run<T: Send + 'static>(
    exe: &Path,
    args: &[&str],
    timeout: Duration,
    read: impl FnOnce(Child) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let job = unsafe {
        let handle = CreateJobObjectW(null(), null());
        if handle.is_null() {
            return Err(FAILED.into());
        }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ) == 0
        {
            return Err(FAILED.into());
        }
        job
    };
    let mut child = Command::new(exe)
        .args(args)
        .current_dir(env::var_os("USERPROFILE").ok_or(FAILED)?)
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    unsafe {
        if AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) == 0
            || ResumeThread(child.main_thread_handle().as_raw_handle()) == u32::MAX
        {
            let _ = child.kill();
            return Err(FAILED.into());
        }
    }
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(read(child));
        })
        .map_err(|_| FAILED)?;
    rx.recv_timeout(timeout)
        .map_err(|_| "CLI 응답 시간이 초과됐습니다.")?
}

pub(super) fn output(exe: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    run(exe, args, timeout, |mut child| {
        drop(child.stdin.take());
        let mut reply = String::new();
        child
            .stdout
            .take()
            .ok_or(FAILED)?
            .take(MAX_REPLY + 1)
            .read_to_string(&mut reply)
            .map_err(|_| EMPTY)?;
        if reply.len() as u64 > MAX_REPLY || !child.wait().map_err(|_| FAILED)?.success() {
            return Err(EMPTY.into());
        }
        Ok(reply)
    })
}

fn rpc(exe: &Path, args: &[&str], messages: Vec<Value>) -> Result<Value, String> {
    run(exe, args, Duration::from_secs(30), move |mut child| {
        let mut input = child.stdin.take().ok_or(FAILED)?;
        let mut lines = BufReader::new(child.stdout.take().ok_or(FAILED)?.take(MAX_REPLY)).lines();
        let mut result = Value::Null;
        for msg in messages {
            writeln!(input, "{msg}").map_err(|_| EMPTY)?;
            let Some(id) = msg.get("id") else { continue };
            loop {
                let line = lines.next().ok_or(EMPTY)?.map_err(|_| EMPTY)?;
                let Ok(mut answer) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if answer.get("id") != Some(id) {
                    continue;
                }
                if let Some(error) = answer.get("error").filter(|e| !e.is_null()) {
                    let message = error["message"].as_str().unwrap_or_default();
                    return Err(
                        if message.contains("401") || message.contains("grok login") {
                            "로그인이 필요합니다."
                        } else {
                            EMPTY
                        }
                        .into(),
                    );
                }
                result = answer["result"].take();
                break;
            }
        }
        Ok(result)
    })
}

pub(super) fn fetch(id: &str) -> Result<Usage, String> {
    let exe = find(id).ok_or(FAILED)?;
    match id {
        "codex" => codex(&rpc(
            &exe,
            &["-s", "read-only", "-a", "never", "app-server"],
            vec![
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"Mindows","version":env!("CARGO_PKG_VERSION")}}}),
                json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
                json!({"jsonrpc":"2.0","id":2,"method":"account/rateLimits/read","params":{}}),
            ],
        )?),
        "grok" => grok(&rpc(
            &exe,
            &["agent", "stdio"],
            vec![
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}}),
                json!({"jsonrpc":"2.0","id":2,"method":"_x.ai/account/usage","params":{}}),
            ],
        )?),
        "agy" => {
            let reply = output(
                &exe,
                &[
                    "-p",
                    "/quota",
                    "--output-format",
                    "json",
                    "--print-timeout",
                    "60s",
                    "--log-file",
                    "NUL",
                ],
                Duration::from_secs(75),
            )?;
            antigravity(&serde_json::from_str(&reply).map_err(|_| EMPTY)?)
        }
        _ => Err(FAILED.into()),
    }
}

fn codex(result: &Value) -> Result<Usage, String> {
    let limits = result["rateLimits"].as_object().ok_or(EMPTY)?;
    let mut plan = limits
        .get("planType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(first) = plan.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let mut windows = Vec::new();
    for item in ["primary", "secondary"]
        .iter()
        .filter_map(|&key| limits.get(key))
        .filter(|w| !w.is_null())
    {
        let label = match item["windowDurationMins"].as_u64() {
            None => "한도".into(),
            Some(0..=300) => "세션".into(),
            Some(10080) => "주간".into(),
            Some(n) if n % 1440 == 0 => format!("{}일", n / 1440),
            Some(n) => format!("{}시간", n / 60),
        };
        windows.push(Window {
            minutes: item["windowDurationMins"].as_u64(),
            label,
            used: item["usedPercent"].as_f64().ok_or(EMPTY)?,
            reset: item["resetsAt"].as_u64(),
        });
    }
    Ok(Usage {
        plan,
        windows,
        ..Default::default()
    })
}

fn grok(result: &Value) -> Result<Usage, String> {
    if result["kind"] != "planUsage" {
        return Err(EMPTY.into());
    }
    let plan = match result["plan"].as_str().unwrap_or_default() {
        "SuperGrok Heavy" => "Ultra",
        "SuperGrok" => "Super",
        value => value,
    }
    .to_owned();
    let mut windows = Vec::new();
    if !result["usedPercent"].is_null() {
        let (label, minutes) = match result["period"].as_str() {
            Some("5h") => ("세션", Some(300)),
            Some("weekly") => ("주간", Some(10080)),
            Some("monthly") => ("월간", None),
            _ => ("크레딧", None),
        };
        windows.push(Window {
            minutes,
            label: label.into(),
            used: result["usedPercent"].as_f64().ok_or(EMPTY)?,
            reset: result["resetsAtMs"].as_u64().map(|ms| ms / 1000),
        });
    }
    Ok(Usage {
        plan,
        windows,
        ..Default::default()
    })
}

fn antigravity(result: &Value) -> Result<Usage, String> {
    let mut usage = Usage::default();
    for group in result["command"]["data"]["groups"]
        .as_array()
        .ok_or(EMPTY)?
    {
        let name = group["name"].as_str().ok_or(EMPTY)?;
        let name = name
            .rsplit_once(char::is_whitespace)
            .filter(|(_, end)| end.eq_ignore_ascii_case("models"))
            .map_or(name, |(prefix, _)| prefix.trim_end())
            .replace(" and ", ", ");
        for bucket in group["buckets"].as_array().ok_or(EMPTY)? {
            let (period, minutes) = match bucket["window"].as_str().ok_or(EMPTY)? {
                "5h" => ("세션", Some(300)),
                "weekly" => ("주간", Some(10080)),
                other => (other, None),
            };
            let remaining = bucket["remaining_fraction"]
                .as_f64()
                .filter(|v| (0.0..=1.).contains(v))
                .ok_or(EMPTY)?;
            let windows = if bucket["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("gemini-"))
                || name.eq_ignore_ascii_case("gemini")
            {
                &mut usage.gemini
            } else {
                &mut usage.windows
            };
            windows.push(Window {
                minutes,
                label: format!("{period} ({name})"),
                used: ((1. - remaining) * 1000.).round_ties_even() / 10.,
                reset: bucket["reset_time"].as_str().and_then(super::date),
            });
        }
    }
    Ok(usage)
}

#[test]
fn cli_windows_preserve_periods_plans_and_units() {
    use super::settings::Period::*;
    let chat = codex(&json!({"rateLimits":{
        "planType":"plus",
        "primary":{"windowDurationMins":300,"usedPercent":47},
        "secondary":{"windowDurationMins":10080,"usedPercent":24,"resetsAt":10000}
    }}))
    .unwrap();
    assert_eq!(chat.plan, "Plus");
    assert_eq!(chat.windows[0].label, "세션");
    assert_eq!(chat.windows[1].label, "주간");
    assert_eq!(chat.windows[1].reset, Some(10000));
    assert_eq!(Weekly.remaining(&chat.windows), "76%");
    assert_eq!(FiveHour.remaining(&chat.windows), "53%");
    let g = grok(&json!({
        "kind":"planUsage","plan":"SuperGrok Heavy","period":"monthly",
        "usedPercent":35,"resetsAtMs":55000
    }))
    .unwrap();
    assert_eq!(g.plan, "Ultra");
    assert_eq!(g.windows[0].reset, Some(55));
    assert_eq!(FiveHour.remaining(&g.windows), "–");
    assert_eq!(Weekly.remaining(&g.windows), "–");
    assert_eq!(Auto.remaining(&g.windows), "65%");
    let a = antigravity(&json!({"command":{"data":{"groups":[
        {"name":"Gemini Models","buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.25},
            {"id":"gemini-5h","window":"5h","remaining_fraction":0.9}
        ]},
        {"name":"Claude and GPT Models","buckets":[
            {"id":"3p-weekly","window":"weekly","remaining_fraction":0.839},
            {"id":"3p-5h","window":"5h","remaining_fraction":0.67}
        ]}
    ]}}}))
    .unwrap();
    assert_eq!(a.windows[0].label, "주간 (Claude, GPT)");
    assert_eq!(a.windows[0].used, 16.1);
    assert_eq!(Auto.remaining(&a.gemini), "25%");
    assert_eq!(FiveHour.remaining(&a.gemini), "90%");
    assert_eq!(Weekly.remaining(&a.windows), "84%");
    assert_eq!(Auto.remaining(&a.windows), "67%");
    assert!(grok(&json!({"kind":"unknown"})).is_err());
    assert!(codex(&json!({"rateLimits":{"primary":{"usedPercent":"?"}}})).is_err());
}

#[test]
fn background_command_reads_stdout_and_rejects_nonzero_exit() {
    let exe = PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
    let run = |args: &[&str]| output(&exe, args, Duration::from_secs(5));
    assert_eq!(run(&["/d", "/c", "echo", "ok"]).unwrap().trim(), "ok");
    assert!(run(&["/d", "/c", "exit", "1"]).is_err());
}
