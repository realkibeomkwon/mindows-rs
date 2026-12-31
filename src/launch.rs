use std::ptr::{null, null_mut};
use windows::{
    core::{Interface, BSTR},
    Win32::{
        Foundation::DISP_E_PARAMNOTFOUND,
        System::{
            Com::{CoCreateInstance, CLSCTX_LOCAL_SERVER},
            Variant::{VARIANT, VT_ERROR},
        },
        UI::Shell::{
            IShellDispatch2, IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows,
            CSIDL_DESKTOP, SWC_DESKTOP, SWFO_NEEDDISPATCH,
        },
    },
};
use windows_sys::{
    core::w,
    Win32::UI::{
        Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW},
        WindowsAndMessaging::*,
    },
};

unsafe fn explorer() -> windows::core::Result<IShellDispatch2> {
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
    let mut missing = VARIANT::from(DISP_E_PARAMNOTFOUND.0);
    (*missing.Anonymous.Anonymous).vt = VT_ERROR;
    let desktop: IWebBrowser2 = windows
        .FindWindowSW(
            &VARIANT::from(CSIDL_DESKTOP as i32),
            &missing,
            SWC_DESKTOP,
            &mut 0,
            SWFO_NEEDDISPATCH,
        )?
        .cast()?;
    let view: IShellFolderViewDual = desktop.Document()?.cast()?;
    let shell: IShellDispatch2 = view.Application()?.cast()?;
    let pid = crate::shell_pid(GetShellWindow());
    if pid != 0 {
        AllowSetForegroundWindow(pid);
    }
    Ok(shell)
}

pub unsafe fn shutdown_dialog(owner: windows_sys::Win32::Foundation::HWND) {
    if let Err(error) = explorer().and_then(|shell| shell.ShutdownWindows()) {
        MessageBoxW(
            owner,
            wide(&format!("시스템 종료 창을 열 수 없습니다.\n\n{error}")).as_ptr(),
            w!("Mindows"),
            MB_ICONWARNING,
        );
    }
}

// Explorer launches ordinary apps with the desktop user's token, without inheriting UIAccess.
unsafe fn via_explorer(path: &str, args: &str, admin: bool) -> windows::core::Result<()> {
    let shell = explorer()?;
    let verb = if admin {
        VARIANT::from("runas")
    } else {
        VARIANT::default()
    };
    shell.ShellExecute(
        &BSTR::from(path),
        &VARIANT::from(args),
        &VARIANT::default(),
        &verb,
        &VARIANT::from(SW_SHOWNORMAL),
    )
}

fn fallback<'a>(path: &'a str, args: &'a str, admin: bool) -> (&'a str, &'a str, bool) {
    if path.starts_with("::")
        || path
            .get(..6)
            .is_some_and(|s| s.eq_ignore_ascii_case("shell:"))
    {
        ("explorer.exe", path, false)
    } else {
        (path, args, admin)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub unsafe fn open(path: &str, args: &str, admin: bool) {
    if path.is_empty()
        || path.contains('\0')
        || args.contains('\0')
        || via_explorer(path, args, admin).is_ok()
    {
        return;
    }
    let (file, params, runas) = fallback(path, args, admin);
    let file = wide(file);
    let params = wide(params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: if runas { w!("runas") } else { null() },
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    if ShellExecuteExW(&mut info) == 0 {
        let error = std::io::Error::last_os_error();
        MessageBoxW(
            null_mut(),
            wide(&format!("{path}\n\n{error}")).as_ptr(),
            w!("Mindows"),
            MB_ICONWARNING,
        );
    }
}

#[test]
fn fallback_routes_shell_items_to_explorer_only() {
    for path in [
        r"Shell:AppsFolder\Publisher_app!App",
        "::{abc}",
        "shell:RecycleBinFolder",
    ] {
        assert_eq!(fallback(path, "", false), ("explorer.exe", path, false));
    }
    for (path, args, admin) in [
        ("wt.exe", "", true),
        ("ms-settings:about", "", false),
        (r"C:\브라우저\app.exe", "--new-window", false),
    ] {
        assert_eq!(fallback(path, args, admin), (path, args, admin));
    }
}
