use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=Mindows.rc");
    println!("cargo:rerun-if-changed=Mindows.ico");
    let bin = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap()).join(r"Windows Kits\10\bin");
    let rc = fs::read_dir(bin)
        .unwrap()
        .flatten()
        .map(|entry| entry.path().join(r"x64\rc.exe"))
        .filter(|p| p.is_file())
        .max()
        .expect("Windows SDK x64 required");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("Mindows.res");
    assert!(Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg("Mindows.rc")
        .status()
        .unwrap()
        .success());
    println!("cargo:rustc-link-arg={}", output.display());
}
