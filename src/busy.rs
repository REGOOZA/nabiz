//! Windows "Dosya Kullanılıyor" penceresini açınca bunu fark eder, dosyayı kimin tuttuğunu bulur.
//! Boşta hiçbir şey yapmaz: yalnız öne gelen pencere değişince Windows haber verir.
use crate::app::{Bus, Msg};
use crate::locks::{self, LockScan};
use crate::nt::*;
use crate::sampler::{exe_path, file_desc, windows_list, Key};
use crate::util::base;
use crate::actions;
use std::path::PathBuf;
use std::sync::{atomic::{AtomicIsize, Ordering::Relaxed}, OnceLock};
use std::time::Duration;
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Dosyayı tutan bir uygulama. st: 0 soruldu, 1 kapanıyor, 2 kendi kapanmadı, 3 yetki yok, 4 kapatılmaz.
#[derive(Clone)]
pub struct Holder { pub keys: Vec<Key>, pub name: String, pub title: String, pub file: String, pub st: u8 }
pub struct LockNote { pub hwnd: isize, pub name: String, pub path: String, pub busy: bool, pub part: bool, pub error: Option<String>, pub users: Vec<Holder>, pub closed: bool }

static BUS: OnceLock<Bus> = OnceLock::new();
static NOW: AtomicIsize = AtomicIsize::new(0);

pub fn hook(bus: Bus) {
    let _ = BUS.set(bus);
    unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(front), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS); }
}
unsafe extern "system" fn front(_: HWINEVENTHOOK, _: u32, h: HWND, _: i32, _: i32, _: u32, _: u32) {
    let mut b = [0u16; 32];
    let n = GetClassNameW(h, &mut b) as usize;
    if String::from_utf16_lossy(&b[..n]) != "OperationStatusWindow" || NOW.swap(h.0 as isize, Relaxed) == h.0 as isize { return; }
    if let Some(bus) = BUS.get() { let w = h.0 as isize; bus.run(move |b| watch(b, w)); }
}
fn in_use(title: &str) -> bool {
    let t = title.to_lowercase();
    ["dosya kullanılıyor", "klasör kullanılıyor", "dosya kullanımda", "klasör kullanımda", "file in use", "folder in use"].iter().any(|x| t.starts_with(x))
}
/// Kopyalama/silme penceresi açık kaldığı sürece yarım saniyede bir başlığına bakar.
fn watch(bus: &Bus, w: isize) {
    let h = HWND(w as _);
    let mut last = String::new();
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    while unsafe { IsWindow(Some(h)).as_bool() } && NOW.load(Relaxed) == w {
        let mut b = [0u16; 128];
        let n = unsafe { GetWindowTextW(h, &mut b) } as usize;
        if !in_use(&String::from_utf16_lossy(&b[..n])) { last.clear(); }
        else if let Some(n) = item(h).filter(|n| *n != last) {
            last = n.clone();
            bus.send(Msg::Held(w, n.clone()));
            let l = locate(&n);
            let u = holders(&l);
            bus.send(Msg::Locks(w, l, u));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let _ = NOW.compare_exchange(w, 0, Relaxed, Relaxed);
    bus.send(Msg::HeldGone(w));
    unsafe { CoUninitialize(); }
}
/// Penceredeki dosya adı. Yalnız bu pencerenin tek bir yazısı okunur.
fn item(h: HWND) -> Option<String> {
    unsafe {
        let u: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let c = u.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from("eltItemName")).ok()?;
        let s = u.ElementFromHandle(h).ok()?.FindFirst(TreeScope_Descendants, &c).ok()?.CurrentName().ok()?.to_string();
        (!s.trim().is_empty()).then(|| s.trim().to_string())
    }
}
/// Açık Gezgin klasörleri ve masaüstü.
fn folders() -> Vec<PathBuf> {
    let mut v = vec![];
    unsafe {
        if let Ok(s) = CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) {
            for i in 0..s.Count().unwrap_or(0).min(100) {
                let Some(u) = s.Item(&VARIANT::from(i)).ok().and_then(|d| d.cast::<IWebBrowser2>().ok()).and_then(|b| b.LocationURL().ok()) else { continue };
                let (mut b, mut n) = ([0u16; 2084], 2084u32);
                if PathCreateFromUrlW(&u, PWSTR(b.as_mut_ptr()), &mut n, 0).is_ok() { v.push(PathBuf::from(from_wide(&b))); }
            }
        }
    }
    v.push(crate::desktop());
    if let Some(p) = std::env::var_os("PUBLIC") { v.push(PathBuf::from(p).join("Desktop")); }
    v.dedup();
    v
}
/// Klasördeki adı eşleşen öğeler. Gezgin uzantıyı gizliyorsa uzantısız ad da kabul edilir.
fn matches(dir: &std::path::Path, name: &str) -> Vec<String> {
    let low = name.to_lowercase();
    let mut v: Vec<(bool, String)> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let p = e.path();
        let full = p.file_name()?.to_string_lossy().to_lowercase() == low;
        (full || p.file_stem()?.to_string_lossy().to_lowercase() == low).then(|| (!full, p.to_string_lossy().into_owned()))
    }).collect();
    v.sort();
    v.into_iter().map(|x| x.1).collect()
}
fn locate(name: &str) -> LockScan {
    let mut first = None;
    for p in folders().iter().flat_map(|d| matches(d, name)) {
        let l = locks::who_uses(&p);
        if !l.users.is_empty() { return l; }
        first.get_or_insert(l);
    }
    // Klasör bulunamadıysa (başka dosya yöneticisi, arama sonucu) açık dosyaların adına bakılır.
    if first.is_none() {
        let pids: Vec<u32> = all_pids();
        let (f, part) = locks::open_files(pids, true, Duration::from_secs(5));
        let low = name.to_lowercase();
        let hit = |p: &str| { let b = base(p).to_lowercase(); b == low || b.rsplit_once('.').is_some_and(|x| x.0 == low) };
        let v: Vec<_> = f.into_iter().filter(|f| f.path.split('\\').skip(1).any(hit)).collect();
        let mut l = LockScan { path: name.into(), users: vec![], scanned: 0, partial: part, error: None };
        for x in v { match l.users.iter_mut().find(|u| u.0 == x.pid) { Some(u) => u.1.push(x.path), None => l.users.push((x.pid, vec![x.path])) } }
        return l;
    }
    first.unwrap()
}
fn all_pids() -> Vec<u32> {
    use windows::Win32::System::ProcessStatus::EnumProcesses;
    let (mut b, mut n) = (vec![0u32; 4096], 0u32);
    unsafe { let _ = EnumProcesses(b.as_mut_ptr(), 16384, &mut n); }
    b.truncate(n as usize / 4);
    let me = std::process::id();
    b.retain(|p| *p > 4 && *p != me);
    b
}
/// Aynı programın süreçleri tek satırda toplanır.
pub fn holders(l: &LockScan) -> Vec<Holder> {
    let ws = windows_list();
    let mut v: Vec<(String, Holder)> = vec![];
    for (pid, files) in &l.users {
        let ct = open(*pid, PROCESS_QUERY_LIMITED_INFORMATION).ok().and_then(|h| create_time(h.0));
        let path = exe_path(*pid).unwrap_or_default();
        let exe = base(&path).to_lowercase();
        let title = ws.iter().find(|w| w.pid == *pid && !w.owned && !w.title.is_empty()).map(|w| w.title.clone()).unwrap_or_default();
        let id = if path.is_empty() { pid.to_string() } else { path.clone() };
        if let Some((_, h)) = v.iter_mut().find(|x| x.0 == id) { if let Some(c) = ct { h.keys.push((*pid, c)); } if h.title.is_empty() { h.title = title; } continue; }
        let name = if path.is_empty() { format!("PID {pid}") } else { file_desc(&path).unwrap_or_else(|| base(&path).to_string()) };
        let st = if ct.is_none() || exe == "explorer.exe" || actions::is_vital(*pid, &exe) { 4 } else { 0 };
        v.push((id, Holder { keys: ct.map(|c| (*pid, c)).into_iter().collect(), name, title, file: files.first().cloned().unwrap_or_default(), st }));
    }
    v.into_iter().map(|x| x.1).collect()
}
/// Önce kibarca kapatır; zorla kapatma yalnız kullanıcı ikinci kez isterse yapılır. Dönüş: yeni durum, 0 kapandı.
pub fn close(h: &Holder, force: bool, admin: bool) -> u8 {
    if admin {
        let l = h.keys.iter().map(|k| format!("{}:{}", k.0, k.1)).collect::<Vec<_>>().join(",");
        actions::elevated(&["--bitir", &l]);
        return if h.keys.iter().any(|k| actions::alive(*k)) { 3 } else { 0 };
    }
    if force { let b = actions::kill(&h.keys); return if b.is_empty() { 0 } else if b.iter().any(|x| x.denied) { 3 } else { 2 }; }
    // Penceresi olmayan program kapanma isteği alamaz.
    if !windows_list().iter().any(|w| !w.owned && h.keys.iter().any(|k| k.0 == w.pid)) { return if h.keys.iter().any(|k| actions::alive(*k)) { 2 } else { 0 }; }
    if actions::close_nicely(&h.keys, Duration::from_secs(6)).0.is_empty() { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn baslik_taninir() { assert!(in_use("Dosya Kullanılıyor") && in_use("Klasör Kullanılıyor") && in_use("File In Use") && !in_use("%40 tamamlandı") && !in_use("Dosyaları Değiştir veya Atla")); }
    #[test] fn uzantisiz_ad_bulunur() {
        let d = std::env::temp_dir().join(format!("nabiz_busy_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["Ödev.docx", "Ödev", "başka.txt"] { std::fs::write(d.join(f), "x").unwrap(); }
        let v = matches(&d, "ödev");
        assert_eq!(v.len(), 2); assert!(v[0].ends_with("Ödev")); assert!(matches(&d, "başka.txt").len() == 1 && matches(&d, "yok").is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test] fn acik_dosyayi_tutan_bulunur() {
        let f = std::env::temp_dir().join(format!("nabiz_tut_{}.txt", std::process::id()));
        std::fs::write(&f, "x").unwrap();
        let mut c = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("$f=[IO.File]::Open('{}','Open','ReadWrite','None');Start-Sleep 30", f.display())]).spawn().unwrap();
        let mut ok = false;
        for _ in 0..60 { std::thread::sleep(Duration::from_millis(250)); let h = holders(&locks::who_uses(&f.to_string_lossy())); if h.iter().any(|h| h.keys.iter().any(|k| k.0 == c.id()) && h.st == 0) { ok = true; break; } }
        c.kill().unwrap(); c.wait().unwrap(); let _ = std::fs::remove_file(&f);
        assert!(ok);
    }
}
