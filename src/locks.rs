//! "Bu dosyayı/klasörü/sürücüyü kim açık tutuyor?" ve "bu süreç hangi dosyaları açık tutuyor?"
use crate::lang::tl;
use crate::nt::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc::channel, Arc};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::CancelSynchronousIo;
use windows::Win32::System::RestartManager::*;
use windows::Win32::System::Threading::*;

/// NTFS/exFAT sürücüsüne "bu dosyayı hangi süreçler açtı" diye sorar. Yönetici gerekmez, klasörde de çalışır.
fn pids_using(path: &str) -> Vec<u32> {
    let long = if path.starts_with("\\\\") { path.to_string() } else { format!("\\\\?\\{path}") };
    unsafe {
        let Ok(h) = CreateFileW(pw(&wide(&long)), FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, None) else { return vec![] };
        let h = H(h);
        let mut b = [0usize; 1024];
        let mut io = [0usize; 2];
        if NtQueryInformationFile(h.0, &mut io, b.as_mut_ptr() as _, 8192, 47) < 0 { return vec![]; }
        let n = (b[0] as u32 as usize).min(1023);
        let me = std::process::id();
        b[1..=n].iter().map(|&p| p as u32).filter(|&p| p != me && p != 0).collect()
    }
}

/// Restart Manager: exe/dll gibi belleğe yüklenmiş dosyaları da görür.
fn rm_users(files: &[String]) -> Vec<u32> {
    let mut out = vec![];
    unsafe {
        let mut s = 0u32;
        let mut key = [0u16; 64];
        if RmStartSession(&mut s, None, windows::core::PWSTR(key.as_mut_ptr())) != ERROR_SUCCESS { return out; }
        let w: Vec<Vec<u16>> = files.iter().map(|f| wide(f)).collect();
        let p: Vec<PCWSTR> = w.iter().map(|x| pw(x)).collect();
        if RmRegisterResources(s, Some(&p), None, None) == ERROR_SUCCESS {
            let (mut need, mut n, mut why) = (0u32, 64u32, 0u32);
            let mut v = vec![RM_PROCESS_INFO::default(); 64];
            let mut r = RmGetList(s, &mut need, &mut n, Some(v.as_mut_ptr()), &mut why);
            if r == ERROR_MORE_DATA {
                n = need + 16; v = vec![RM_PROCESS_INFO::default(); n as usize];
                r = RmGetList(s, &mut need, &mut n, Some(v.as_mut_ptr()), &mut why);
            }
            if r == ERROR_SUCCESS { out.extend(v[..n as usize].iter().map(|i| i.Process.dwProcessId)); }
        }
        let _ = RmEndSession(s);
    }
    out
}

pub struct LockScan { pub path: String, pub users: Vec<(u32, Vec<String>)>, pub scanned: usize, pub partial: bool, pub error: Option<String> }

pub fn who_uses(path: &str) -> LockScan {
    let mut p = path.trim().trim_matches('"').to_string();
    if p.len() == 2 && p.ends_with(':') { p.push('\\'); }
    if p.len() > 3 { p = p.trim_end_matches(['\\', '/']).to_string(); }
    let mut r = LockScan { path: p.clone(), users: vec![], scanned: 0, partial: false, error: None };
    let md = match std::fs::metadata(&p) { Ok(m) => m, Err(e) => {
        r.error = Some(if e.kind() == std::io::ErrorKind::NotFound { tl("Böyle bir dosya veya klasör yok.", "There is no such file or folder.").into() } else { lf!("Açılamadı: {e}", "Could not open: {e}") });
        return r;
    } };
    let mut map: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    let mut add = |pid: u32, f: &str| { let v = map.entry(pid).or_default(); if v.len() < 50 && !v.iter().any(|x| x == f) { v.push(f.to_string()); } };
    let start = Instant::now();
    let mut stack = vec![p.clone()];
    let mut files: Vec<String> = vec![];
    if md.is_file() { files.push(p.clone()); }
    // Klasör/sürücü: en çok 20 saniye tara, yetmezse yarım kaldığını söyle.
    while let Some(d) = stack.pop() {
        if start.elapsed() > Duration::from_secs(20) { r.partial = true; break; }
        r.scanned += 1;
        for pid in pids_using(&d) { add(pid, &d); }
        if !md.is_dir() { break; }
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let f = e.path().to_string_lossy().into_owned();
            if t.is_symlink() { continue; }
            if t.is_dir() { stack.push(f); continue; }
            r.scanned += 1;
            for pid in pids_using(&f) { add(pid, &f); }
            let l = f.to_lowercase();
            if files.len() < 400 && (l.ends_with(".exe") || l.ends_with(".dll")) { files.push(f); }
        }
    }
    for chunk in files.chunks(100) {
        for pid in rm_users(chunk) {
            if chunk.len() == 1 { add(pid, &chunk[0]); }
            else { for f in chunk { if rm_users(std::slice::from_ref(f)).contains(&pid) { add(pid, f); break; } } }
        }
    }
    r.users = map.into_iter().collect();
    r
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HEntry { obj: usize, pid: usize, val: usize, acc: u32, bt: u16, ty: u16, attr: u32, res: u32 }

#[derive(Clone, Debug)]
pub struct OpenFile { pub pid: u32, pub path: String, pub write: bool }

/// Süreçlerin açık tuttuğu dosyalar. Bazı tutamaçlar (boş bekleyen borular) sorgulanırken takılabilir;
/// takılan sorgu 200 ms sonra bırakılıp sıradaki tutamaçla yeni iş parçacığında devam edilir.
pub fn open_files(pids: Vec<u32>, all: bool, limit: Duration) -> (Vec<OpenFile>, bool) {
    let Some(es) = handles(&pids) else { return (vec![], true) };
    let es = Arc::new(es);
    let end = Instant::now() + limit;
    let mut v: Vec<OpenFile> = vec![];
    let (mut from, mut stuck) = (0usize, 0);
    while from < es.len() {
        let (tx, rx) = channel();
        let (e2, stop) = (es.clone(), Arc::new(AtomicBool::new(false)));
        let s2 = stop.clone();
        let th = std::thread::spawn(move || {
            let mut hs: HashMap<u32, Option<H>> = HashMap::new();
            for (i, e) in e2.iter().enumerate().skip(from) {
                if s2.load(Relaxed) || tx.send((i, None)).is_err() { return; }
                let pid = e.pid as u32;
                let Some(ph) = hs.entry(pid).or_insert_with(|| open(pid, PROCESS_DUP_HANDLE).ok()) else { continue };
                if let Some(f) = describe(ph, e, all) { if tx.send((i, Some(f))).is_err() { return; } }
            }
        });
        let mut at = from;
        loop {
            let now = Instant::now();
            if now >= end { stop.store(true, Relaxed); return (v, true); }
            match rx.recv_timeout(Duration::from_millis(200).min(end - now)) {
                Ok((i, f)) => { at = i; if let Some(f) = f { match v.iter_mut().find(|x| x.pid == f.pid && x.path == f.path) { Some(x) => x.write |= f.write, None => v.push(f) } } }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return (v, stuck > 8),
                Err(_) => break,
            }
        }
        stop.store(true, Relaxed);
        unsafe { let _ = CancelSynchronousIo(HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&th) as _)); }
        stuck += 1;
        if stuck > 20 { return (v, true); }
        from = at + 1;
    }
    (v, false)
}
fn handles(pids: &[u32]) -> Option<Vec<HEntry>> {
    let mut buf: Vec<u64> = vec![0; 1 << 20];
    let me = std::process::id();
    let probe = unsafe { CreateFileW(windows::core::w!("NUL"), FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) }.ok()?;
    let probe = H(probe);
    if !query_system(64, &mut buf) { return None; }
    let n = (buf[0] as usize).min((buf.len() * 8 - 16) / 40);
    let s = unsafe { std::slice::from_raw_parts(buf.as_ptr().add(2) as *const HEntry, n) };
    let ty = s.iter().find(|e| e.pid as u32 == me && e.val == probe.0 .0 as usize)?.ty;
    Some(s.iter().filter(|e| e.ty == ty && pids.contains(&(e.pid as u32))).copied().collect())
}
fn describe(ph: &H, e: &HEntry, all: bool) -> Option<OpenFile> {
    unsafe {
        let mut d = HANDLE::default();
        DuplicateHandle(ph.0, HANDLE(e.val as _), GetCurrentProcess(), &mut d, 0, false, DUPLICATE_SAME_ACCESS).ok()?;
        let d = H(d);
        if GetFileType(d.0) != FILE_TYPE_DISK { return None; }
        let mut b = [0u16; 1024];
        let n = GetFinalPathNameByHandleW(d.0, &mut b, FILE_NAME_NORMALIZED) as usize;
        if n == 0 || n >= 1024 { return None; }
        let mut fi = BY_HANDLE_FILE_INFORMATION::default();
        let known = GetFileInformationByHandle(d.0, &mut fi).is_ok();
        let s = String::from_utf16_lossy(&b[..n]);
        let dir = if known { fi.dwFileAttributes & 0x10 != 0 } else { std::fs::metadata(&s).is_ok_and(|m| m.is_dir()) };
        let s = s.strip_prefix("\\\\?\\UNC\\").map(|x| format!("\\\\{x}")).unwrap_or_else(|| s.trim_start_matches("\\\\?\\").to_string());
        if !all && (dir || !interesting(&s)) { return None; }
        Some(OpenFile { pid: e.pid as u32, path: s, write: !dir && e.acc & 2 != 0 })
    }
}

/// Kullanıcıyı ilgilendirmeyen program/önbellek dosyalarını eler.
fn interesting(p: &str) -> bool {
    let l = p.to_lowercase();
    if ["\\windows\\", "\\program files", "\\programdata\\", "\\appdata\\", "\\$recycle", "\\.cache\\", "\\node_modules\\"].iter().any(|x| l.contains(x)) { return false; }
    let ext = l.rsplit('.').next().unwrap_or("");
    !["dll", "exe", "mui", "ttf", "ttc", "otf", "pak", "nls", "winmd", "node", "pdb", "tmp", "etl", "lock"].contains(&ext)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn ayiklama() {
        assert!(interesting("D:\\Ödev\\rapor.docx"));
        assert!(!interesting("C:\\Windows\\Fonts\\a.dat"));
        assert!(!interesting("C:\\Users\\x\\AppData\\Local\\a.db"));
    }
    #[test] fn kilidi_ve_acik_dosyayi_bulur() {
        // Dosyayı açık tutan ayrı bir süreç başlat, sonra her iki yönden de bul.
        let d = std::env::current_exe().unwrap().parent().unwrap().join("kilit_deneme");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("belge.txt"); std::fs::write(&f, "x").unwrap();
        let mut c = std::process::Command::new("powershell").args(["-NoProfile", "-Command",
            &format!("$f=[IO.File]::Open('{}','Open','ReadWrite','Read'); 'hazir'; Start-Sleep 30", f.display())])
            .stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut b = [0u8; 5]; std::io::Read::read_exact(c.stdout.as_mut().unwrap(), &mut b).unwrap();
        let a = who_uses(f.to_str().unwrap()); let k = who_uses(d.to_str().unwrap());
        let (o, t) = open_files(vec![c.id()], true, Duration::from_secs(5));
        let id = c.id(); c.kill().unwrap(); c.wait().unwrap();
        assert!(a.users.iter().any(|u| u.0 == id), "dosya");
        assert!(k.users.iter().any(|u| u.0 == id && u.1.iter().any(|x| x.ends_with("belge.txt"))), "klasör");
        assert!(!t && o.iter().any(|x| x.path.ends_with("belge.txt") && x.write), "açık dosyalar {o:?}");
    }
}
