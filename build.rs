//! Simge, sürüm bilgisi ve manifesti rc.exe ile programa gömer.
use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=kaynak");
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut v: Vec<_> = fs::read_dir(&kits).map(|d| d.flatten().map(|e| e.path().join(r"x64\rc.exe")).filter(|p| p.exists()).collect()).unwrap_or_default();
    v.sort();
    let Some(rc) = v.pop() else { println!("cargo:warning=rc.exe yok, simge eklenmedi"); return };
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("nabiz.res");
    let ok = Command::new(rc).current_dir("kaynak").arg("/nologo").arg("/fo").arg(&out).arg("nabiz.rc").status().is_ok_and(|s| s.success());
    if ok { println!("cargo:rustc-link-arg-bins={}", out.display()); } else { println!("cargo:warning=rc.exe hata verdi, simge eklenmedi"); }
}