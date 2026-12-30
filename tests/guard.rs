use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn guard_waits_for_host_and_leaves_clean_exit_alone() {
    if std::env::var_os("MINDOWS_TEST_HOST").is_some() {
        std::thread::sleep(Duration::from_secs(15));
        return;
    }
    let dir = std::env::temp_dir().join(format!("mindows-guard-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut host = Command::new(std::env::current_exe().unwrap())
        .env("MINDOWS_TEST_HOST", "1")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    use windows_sys::Win32::{Foundation::*, System::Threading::*};
    let name: Vec<_> = format!("Local\\Mindows.Guard.{}\0", host.id())
        .encode_utf16()
        .collect();
    let ready = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
    assert!(!ready.is_null());
    let mut guard = Command::new(env!("CARGO_BIN_EXE_mindows-rs"))
        .env("APPDATA", &dir)
        .arg("--guard")
        .arg(host.id().to_string())
        .spawn()
        .unwrap();
    unsafe {
        assert_eq!(WaitForSingleObject(ready, 5000), WAIT_OBJECT_0);
        CloseHandle(ready);
    }
    assert!(guard.try_wait().unwrap().is_none());
    host.kill().unwrap();
    host.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while guard.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(guard.wait().unwrap().success());
    assert!(!dir.join("Mindows/crash.log").exists());
    std::fs::remove_dir(dir.join("Mindows")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
