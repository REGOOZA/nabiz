//! Süreçlere yapılan işlemler. Hepsi arka plan iş parçacığında çağrılır.
use crate::lang::tl;
use crate::locks::{open_files, OpenFile};
use crate::nt::*;
use crate::sampler::{windows_list, Key, Proc, Snapshot, Win};
use crate::{services, util};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const VITAL: [&str; 12] = ["system", "registry", "memory compression", "memcompression", "secure system", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "lsaiso.exe"];

pub fn is_vital_name(n: &str) -> bool { VITAL.contains(&n) }
/// Kapanırsa Windows'un çökeceği süreçler.
pub fn is_vital(pid: u32, name: &str) -> bool {
    if pid <= 4 || VITAL.contains(&name.to_lowercase().as_str()) { return true; }
    let Ok(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    let mut b = BOOL::default();
    unsafe { IsProcessCritical(h.0, &mut b).is_ok() && b.as_bool() }
}

#[derive(Default, Clone)]
pub struct Plan {
    pub targets: Vec<(Key, String)>, pub children: Vec<(Key, String)>, pub windows: Vec<Win>, pub files: Vec<OpenFile>, pub files_partial: bool,
    pub ports: Vec<String>, pub services: Vec<String>, pub vital: Option<String>, pub shell: bool, pub is_self: bool, pub mem: u64, pub path: String,
}
impl Plan { pub fn clean(&self) -> bool { self.children.is_empty() && self.windows.is_empty() && self.files.is_empty() && self.ports.is_empty() && self.services.is_empty() && self.vital.is_none() && !self.shell && !self.is_self } }

/// Başlığa bakarak kaydedilmemiş değişiklik tahmini (çoğu düzenleyici * veya ● koyar).
pub fn looks_unsaved(t: &str) -> bool { let t = t.trim(); t.starts_with(['*', '●']) || t.contains(" ●") || t.contains("* - ") || t.contains("*) - ") || t.ends_with('*') }

pub fn descendants(procs: &[Proc], roots: &[Key]) -> Vec<Key> {
    let mut kids: HashMap<u32, Vec<&Proc>> = HashMap::new();
    for p in procs { kids.entry(p.ppid).or_default().push(p); }
    let mut seen: HashSet<Key> = roots.iter().copied().collect();
    let (mut st, mut out) = (roots.to_vec(), vec![]);
    while let Some((pid, ct)) = st.pop() {
        for c in kids.get(&pid).into_iter().flatten() {
            // Ebeveynden önce açılmışsa PID yeniden kullanılmıştır, gerçek alt süreç değildir.
            if c.ctime >= ct && seen.insert(c.key()) { out.push(c.key()); st.push(c.key()); }
        }
    }
    out
}

/// "Bunu kapatırsam ne gider?" sorusunun cevabını toplar.
pub fn plan(s: &Snapshot, keys: &[Key]) -> Plan {
    let by: HashMap<Key, &Proc> = s.procs.iter().map(|p| (p.key(), p)).collect();
    let mut pl = Plan::default();
    for k in keys {
        let Some(p) = by.get(k) else { continue };
        pl.targets.push((*k, p.name.to_string()));
        pl.mem += p.mem;
        if pl.path.is_empty() { pl.path = p.path.to_string(); }
        if pl.vital.is_none() && is_vital(p.pid, &p.name) { pl.vital = Some(p.name.to_string()); }
        pl.shell |= p.name.eq_ignore_ascii_case("explorer.exe");
        pl.is_self |= p.pid == std::process::id();
    }
    if pl.vital.is_some() { return pl; }
    // Gezgin'in alt süreçleri kullanıcının açtığı bütün programlardır; onlara dokunma.
    if !pl.shell { for k in descendants(&s.procs, keys) { if let Some(p) = by.get(&k) { if !is_vital(p.pid, &p.name) && p.pid != std::process::id() { pl.children.push((k, p.name.to_string())); } } } }
    let all: HashSet<u32> = pl.targets.iter().chain(&pl.children).map(|x| x.0 .0).collect();
    pl.windows = windows_list().into_iter().filter(|w| all.contains(&w.pid)).collect();
    for c in services::connections() {
        if all.contains(&c.pid) && c.state == tl("Dinliyor", "Listening") { let t = format!("{} {}", c.proto.trim_end_matches('6'), c.lport); if !pl.ports.contains(&t) { pl.ports.push(t); } }
    }
    pl.services = services::list(false).into_iter().filter(|x| x.pid != 0 && all.contains(&x.pid)).map(|x| x.disp).collect();
    let (f, part) = open_files(all.into_iter().collect(), false, Duration::from_millis(1500));
    pl.files = f; pl.files_partial = part;
    pl.files.sort_by_key(|f| (!f.write, f.path.to_lowercase()));
    pl
}

pub fn alive(k: Key) -> bool {
    let Ok(h) = open(k.0, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) else { return raw_alive(k) };
    create_time(h.0) == Some(k.1) && unsafe { WaitForSingleObject(h.0, 0) } == WAIT_TIMEOUT
}
fn raw_alive(k: Key) -> bool {
    let Ok(h) = open(k.0, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    let mut c = 0;
    create_time(h.0) == Some(k.1) && unsafe { GetExitCodeProcess(h.0, &mut c) }.is_ok() && c == 259
}

/// Pencerelere "kapan" der, uygulamanın kaydetme sorusu sormasına izin verir. Dönen: hâlâ yaşayanlar ve pencereleri.
pub fn close_nicely(ids: &[Key], wait: Duration) -> (Vec<Key>, Vec<Win>) {
    let pids: HashSet<u32> = ids.iter().filter(|k| alive(**k)).map(|k| k.0).collect();
    for w in windows_list().into_iter().filter(|w| pids.contains(&w.pid) && !w.owned) {
        unsafe { let _ = PostMessageW(Some(HWND(w.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0)); }
    }
    wait_gone(ids, wait)
}
pub fn wait_gone(ids: &[Key], wait: Duration) -> (Vec<Key>, Vec<Win>) {
    let t = std::time::Instant::now();
    loop {
        let left: Vec<Key> = ids.iter().copied().filter(|k| alive(*k)).collect();
        if left.is_empty() { return (left, vec![]); }
        let ws: Vec<Win> = windows_list().into_iter().filter(|w| left.iter().any(|k| k.0 == w.pid)).collect();
        // Kaydetme sorusu açıldıysa (sahipli pencere) beklemeyi uzatma, hemen söyle.
        let el = t.elapsed();
        if el > wait || (el > Duration::from_millis(1200) && (ws.is_empty() || ws.iter().any(|w| w.owned))) { return (left, ws); }
        std::thread::sleep(Duration::from_millis(150));
    }
}

pub struct KillFail { pub key: Key, pub why: String, pub denied: bool }
pub fn kill(ids: &[Key]) -> Vec<KillFail> {
    let mut hs = vec![];
    let mut bad = vec![];
    for &k in ids {
        match open(k.0, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) {
            Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => {} // zaten kapanmış
            Err(e) => { let d = e.code() == E_ACCESSDENIED; bad.push(KillFail { key: k, why: if d { tl("yetki yok", "no permission").into() } else { err_text(&e) }, denied: d }); }
            Ok(h) => {
                if create_time(h.0) != Some(k.1) { continue; } // aynı numarayı başka süreç almış, dokunma
                let mut b = BOOL::default();
                if unsafe { IsProcessCritical(h.0, &mut b).is_ok() && b.as_bool() } { bad.push(KillFail { key: k, why: tl("Windows için hayati, kapatılırsa bilgisayar çöker", "vital to Windows; closing it would crash the PC").into(), denied: false }); continue; }
                if let Err(e) = unsafe { TerminateProcess(h.0, 1) } {
                    if unsafe { WaitForSingleObject(h.0, 0) } == WAIT_OBJECT_0 { continue; }
                    let d = e.code() == E_ACCESSDENIED;
                    bad.push(KillFail { key: k, why: if d { tl("yetki yok ya da korumalı süreç", "no permission, or a protected process").into() } else { err_text(&e) }, denied: d });
                } else { hs.push((k, h)); }
            }
        }
    }
    for (k, h) in hs {
        if unsafe { WaitForSingleObject(h.0, 4000) } != WAIT_OBJECT_0 {
            bad.push(KillFail { key: k, why: tl("kapatma isteği verildi ama bir sürücü işlemi bitmediği için Windows süreci bırakmıyor", "asked to close, but Windows is still waiting for a driver operation").into(), denied: false });
        }
    }
    bad
}

pub fn suspend(ids: &[Key], on: bool) -> Result<(), String> {
    for &k in ids {
        let h = open(k.0, PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION).map_err(|e| err_text(&e))?;
        if create_time(h.0) != Some(k.1) { continue; }
        let s = unsafe { if on { NtSuspendProcess(h.0) } else { NtResumeProcess(h.0) } };
        if s < 0 { return Err(lf!("Windows kodu 0x{s:08X}", "Windows code 0x{s:08X}")); }
    }
    Ok(())
}

pub const PRIOS: [(&str, PROCESS_CREATION_FLAGS); 5] = [("Yüksek", HIGH_PRIORITY_CLASS), ("Normalin üstü", ABOVE_NORMAL_PRIORITY_CLASS), ("Normal", NORMAL_PRIORITY_CLASS), ("Normalin altı", BELOW_NORMAL_PRIORITY_CLASS), ("Düşük", IDLE_PRIORITY_CLASS)];
pub fn priority(ids: &[Key], c: PROCESS_CREATION_FLAGS) -> Result<(), String> {
    for &k in ids {
        let h = open(k.0, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION).map_err(|e| err_text(&e))?;
        if create_time(h.0) == Some(k.1) { unsafe { SetPriorityClass(h.0, c) }.map_err(|e| err_text(&e))?; }
    }
    Ok(())
}
/// Verimlilik modu: düşük öncelik + EcoQoS (tasarruflu çekirdekler).
pub fn eco(ids: &[Key], on: bool) -> Result<(), String> {
    priority(ids, if on { IDLE_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS })?;
    for &k in ids {
        let h = open(k.0, PROCESS_SET_INFORMATION).map_err(|e| err_text(&e))?;
        let s = PROCESS_POWER_THROTTLING_STATE { Version: 1, ControlMask: if on { 1 } else { 0 }, StateMask: on as u32 };
        unsafe { SetProcessInformation(h.0, ProcessPowerThrottling, &s as *const _ as _, std::mem::size_of_val(&s) as u32) }.map_err(|e| err_text(&e))?;
    }
    Ok(())
}
pub fn affinity(k: Key) -> Option<(usize, usize)> {
    let h = open(k.0, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let (mut p, mut s) = (0, 0);
    unsafe { GetProcessAffinityMask(h.0, &mut p, &mut s).ok()?; }
    Some((p, s))
}
pub fn set_affinity(ids: &[Key], m: usize) -> Result<(), String> {
    for &k in ids {
        let h = open(k.0, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION).map_err(|e| err_text(&e))?;
        if create_time(h.0) == Some(k.1) { unsafe { SetProcessAffinityMask(h.0, m) }.map_err(|e| err_text(&e))?; }
    }
    Ok(())
}

pub fn cmdline(pid: u32) -> String {
    let Ok(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return String::new() };
    let mut b = vec![0u64; 9000];
    let mut n = 0;
    unsafe { if NtQueryInformationProcess(h.0, 60, b.as_mut_ptr() as _, 72000, &mut n) < 0 { return String::new(); } (*(b.as_ptr() as *const UStr)).get() }
}

#[derive(Clone, Default)]
pub struct Detail { pub key: Key, pub cmd: String, pub parent: String, pub age: u64, pub services: Vec<String>, pub ports: Vec<String>, pub windows: Vec<Win>, pub prio: &'static str }
pub fn detail(s: &Snapshot, k: Key) -> Detail {
    let mut d = Detail { key: k, cmd: cmdline(k.0), ..Default::default() };
    if let Some(p) = s.procs.iter().find(|p| p.key() == k) {
        d.parent = s.procs.iter().find(|q| q.pid == p.ppid && q.ctime <= p.ctime).map(|q| format!("{} ({})", q.name, q.pid)).unwrap_or_else(|| tl("kapanmış", "closed").into());
        let now = unsafe { ft(&windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime()) };
        d.age = ((now - p.ctime).max(0) / 10_000_000) as u64;
    }
    d.services = services::list(false).into_iter().filter(|x| x.pid == k.0).map(|x| x.disp).collect();
    for c in services::connections().into_iter().filter(|c| c.pid == k.0) {
        let t = if c.state == tl("Dinliyor", "Listening") { lf!("{} dinliyor", "{} listening", c.lport) } else if c.state == tl("Bağlı", "Connected") { format!("→ {}", c.remote) } else { continue };
        if !d.ports.contains(&t) { d.ports.push(t); }
    }
    d.windows = windows_list().into_iter().filter(|w| w.pid == k.0).collect();
    if let Ok(h) = open(k.0, PROCESS_QUERY_LIMITED_INFORMATION) {
        let c = unsafe { GetPriorityClass(h.0) };
        d.prio = PRIOS.iter().find(|p| p.1 .0 == c).map(|p| crate::lang::w(p.0)).unwrap_or(if c == REALTIME_PRIORITY_CLASS.0 { tl("Gerçek zamanlı", "Realtime") } else { "—" });
    }
    d
}

pub fn show_window(h: isize) {
    let h = HWND(h as _);
    unsafe { if IsIconic(h).as_bool() { let _ = ShowWindowAsync(h, SW_RESTORE); } else if !IsWindowVisible(h).as_bool() { let _ = ShowWindowAsync(h, SW_SHOW); } let _ = SetForegroundWindow(h); }
}

/// Windows komut satırı kurallarına göre tırnaklar.
pub fn quote(a: &str) -> String {
    let mut o = String::from("\"");
    let mut bs = 0;
    for c in a.chars() {
        if c == '\\' { bs += 1; continue; }
        o.push_str(&"\\".repeat(if c == '"' { bs * 2 + 1 } else { bs }));
        bs = 0;
        o.push(c);
    }
    o.push_str(&"\\".repeat(bs * 2));
    o.push('"');
    o
}
/// Yalnız bu işlem için yönetici izni ister, bitince çıkış kodunu döner. None: kullanıcı izni reddetti.
pub fn elevated(args: &[&str]) -> Option<u32> { elevated_exe(&std::env::current_exe().ok()?, args) }
pub fn elevated_exe(exe: &std::path::Path, args: &[&str]) -> Option<u32> {
    let exe = wide(&exe.to_string_lossy());
    let a = wide(&args.iter().map(|x| quote(x)).collect::<Vec<_>>().join(" "));
    unsafe {
        let mut i = SHELLEXECUTEINFOW { cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOCLOSEPROCESS, lpVerb: windows::core::w!("runas"), lpFile: pw(&exe), lpParameters: pw(&a), nShow: 0, ..Default::default() };
        ShellExecuteExW(&mut i).ok()?;
        let h = H(i.hProcess);
        WaitForSingleObject(h.0, 60000);
        let mut c = 1;
        let _ = GetExitCodeProcess(h.0, &mut c);
        Some(c)
    }
}
pub fn shell(verb: &str, file: &str, args: &str) -> bool {
    let (v, f, a) = (wide(verb), wide(file), wide(args));
    unsafe { ShellExecuteW(None, pw(&v), pw(&f), pw(&a), None, SW_SHOWNORMAL).0 as isize > 32 }
}
pub fn sysdir() -> String { let mut b = [0u16; 260]; let n = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut b)) } as usize; String::from_utf16_lossy(&b[..n.min(260)]) }
pub fn explorer() -> String { format!("{}\\explorer.exe", std::env::var("SystemRoot").unwrap_or("C:\\Windows".into())) }
/// Komut penceresi. Nabız yöneticiyken "normal" istenirse Gezgin üzerinden açılır, yetki geçmez.
pub fn terminal(exe: &str, adm: bool, me: bool) -> bool {
    let p = format!("{}\\{exe}", sysdir());
    if adm { return shell("runas", &p, ""); }
    if me { return shell("open", &explorer(), &format!("\"{p}\"")); }
    let (v, f, d) = (wide("open"), wide(&p), wide(&std::env::var("USERPROFILE").unwrap_or_default()));
    unsafe { ShellExecuteW(None, pw(&v), pw(&f), None, pw(&d), SW_SHOWNORMAL).0 as isize > 32 }
}
pub fn tool(i: usize) -> bool {
    match i {
        0 => shell("open", &explorer(), ""),
        1 => shell("open", &explorer(), "shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}"),
        2 => shell("open", "ms-settings:", ""),
        3 => shell("open", &format!("{}\\devmgmt.msc", sysdir()), ""),
        _ => shell("open", &explorer().replace("explorer.exe", "regedit.exe"), ""),
    }
}
pub fn reveal(path: &str) { shell("open", "explorer.exe", &format!("/select,\"{path}\"")); }
pub fn restart_shell() { shell("open", &format!("{}\\explorer.exe", std::env::var("SystemRoot").unwrap_or("C:\\Windows".into())), ""); }

pub fn report(s: &Snapshot) -> String {
    let mut o = String::from(tl("\u{feff}Ad;Açıklama;PID;CPU %;GPU %;RAM MB;Ayrılan MB;G/Ç KB/sn;İş parçacığı;Tutamaç;Kullanıcı;Yol\r\n", "\u{feff}Name;Description;PID;CPU %;GPU %;RAM MB;Committed MB;I/O KB/s;Threads;Handles;User;Path\r\n"));
    let c = |x: &str| x.replace([';', '\r', '\n'], " ");
    for p in &s.procs {
        o += &format!("{};{};{};{};{};{};{};{};{};{};{};{}\r\n", c(&p.name), c(&p.desc), p.pid, util::num(p.cpu as f64, 1), util::num(p.gpu as f64, 1),
            util::num(p.mem as f64 / 1048576.0, 1), util::num(p.commit as f64 / 1048576.0, 1), p.io / 1024, p.threads, p.handles, c(&p.user), c(&p.path));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn tirnak() { assert_eq!(quote("a\"b"), "\"a\\\"b\""); assert_eq!(quote("E:\\"), "\"E:\\\\\""); }
    #[test] fn kaydedilmemis() { assert!(looks_unsaved("*not.txt - Not Defteri")); assert!(!looks_unsaved("Chrome")); }
    #[test] fn hayati_surec_korunur() { assert!(is_vital(4, "System")); assert!(is_vital(9999999, "csrss.exe")); }
    #[test] fn kapatma_ve_pid_koruması() {
        let mut c = std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let ct = create_time(open(c.id(), PROCESS_QUERY_LIMITED_INFORMATION).unwrap().0).unwrap();
        assert!(kill(&[(c.id(), ct + 1)]).is_empty()); assert!(alive((c.id(), ct)), "yanlış kimlikle kapatmamalı");
        assert!(kill(&[(c.id(), ct)]).is_empty()); assert!(!alive((c.id(), ct))); c.wait().unwrap();
    }
}
