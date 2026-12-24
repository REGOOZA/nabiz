//! Arka plan ölçümü. Arayüz hiçbir zaman bunu beklemez; hazır olan son fotoğrafı çizer.
use crate::lang::tl;
use crate::nt::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub type Key = (u32, i64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cat { App, Back, Sys }

#[derive(Clone)]
pub struct Proc {
    pub pid: u32, pub ppid: u32, pub ctime: i64, pub name: Arc<str>, pub desc: Arc<str>, pub path: Arc<str>,
    pub user: Arc<str>, pub title: Arc<str>, pub cpu: f32, pub gpu: f32, pub mem: u64, pub commit: u64, pub io: u64,
    /// İnternet: (saniyede, açıldığından beri), indirilen ve gönderilen birlikte. None: okunamadı.
    pub net: Option<(u64, u64)>,
    pub threads: u32, pub handles: u32, pub suspended: bool, pub hung: bool, pub cat: Cat,
}
impl Proc { pub fn key(&self) -> Key { (self.pid, self.ctime) } }

#[derive(Clone, Default)]
pub struct Disk { pub name: String, pub active: f32, pub read: u64, pub write: u64 }
#[derive(Clone, Default)]
pub struct Net { pub id: u64, pub name: String, pub desc: String, pub rx: u64, pub tx: u64, pub speed: u64 }
#[derive(Clone, Default)]
pub struct Sys {
    pub cpu: f32, pub cores: Vec<f32>, pub perf: f32, pub mem_total: u64, pub mem_avail: u64, pub commit: u64, pub commit_max: u64,
    pub cached: u64, pub paged: u64, pub nonpaged: u64, pub procs: u32, pub threads: u32, pub handles: u32, pub uptime: u64,
    pub disks: Vec<Disk>, pub nets: Vec<Net>, pub gpu: f32, pub gpu_engines: Vec<(String, f32)>, pub gpu_mem: u64, pub gpu_shared: u64,
}
impl Sys { pub fn mem_used(&self) -> u64 { self.mem_total.saturating_sub(self.mem_avail) } }
pub struct Snapshot { pub procs: Vec<Proc>, pub sys: Sys }

/// PDH sayaçlarının son değerleri (ekran kartı, disk). Ayrı iş parçacığı doldurur.
#[derive(Default, Clone)]
struct Pdh { gpu: HashMap<u32, f32>, engines: Vec<(String, f32)>, gpu_mem: u64, gpu_shared: u64, disks: Vec<Disk>, perf: f32 }

pub struct Shared {
    pub snap: Mutex<Option<Arc<Snapshot>>>, pub ms: AtomicU32, pub idle: AtomicBool, pub paused: AtomicBool, pdh: Mutex<Pdh>,
}
impl Shared {
    pub fn new(ms: u32) -> Self {
        Shared { snap: Mutex::new(None), ms: AtomicU32::new(ms), idle: AtomicBool::new(false), paused: AtomicBool::new(false), pdh: Default::default() }
    }
}

/** net: ham sayaç, sum: düzeltilmiş toplam */
struct Prev { cpu: i64, io: i64, net: Option<u64>, sum: u64 }
/// Windows'un süreç başına tuttuğu ağ sayacı (ProcessEnergyValues içindeki NetworkTxRxBytes).
/// Birleştirilen paketleri eksik sayar (hızlı indirmede üçte birine kadar); `sample` ağ kartının trafiğiyle düzeltir.
pub fn net_bytes(pid: u32) -> Option<u64> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let (mut b, mut n) = ([0u64; 34], 0u32);
    if unsafe { NtQueryInformationProcess(h.0, 76, b.as_mut_ptr() as _, 272, &mut n) } < 0 { return None; }
    Some(b[11])
}
struct Stat { path: Arc<str>, desc: Option<Arc<str>>, user: Arc<str> }

pub struct Sampler {
    /// Ağ kartı ve süreç sayaçlarının son saniyelerdeki toplamları.
    ratio: (f64, f64),
    buf: Vec<u64>, prev: HashMap<Key, Prev>, stat: HashMap<Key, Stat>, descs: Arc<Mutex<HashMap<Arc<str>, Arc<str>>>>, ask: std::sync::mpsc::Sender<Arc<str>>, asked: HashSet<Arc<str>>,
    users: HashMap<Vec<u8>, Arc<str>>, devs: Vec<(String, String)>, last: Instant, cores: Vec<[i64; 2]>,
    nets: HashMap<u64, (u64, u64)>, win: String,
}

#[derive(Clone, Debug)]
pub struct Win { pub hwnd: isize, pub pid: u32, pub title: String, pub owned: bool, pub hung: bool }

/// Pencerenin gerçek süreci. Mağaza uygulamalarının penceresi ApplicationFrameHost'a ait görünür; asıl süreç içteki pencerededir.
pub unsafe fn window_pid(h: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(h, Some(&mut pid));
    let mut cls = [0u16; 64];
    let cn = GetClassNameW(h, &mut cls);
    if String::from_utf16_lossy(&cls[..cn.max(0) as usize]) == "ApplicationFrameWindow" {
        if let Ok(c) = FindWindowExW(Some(h), None, windows::core::w!("Windows.UI.Core.CoreWindow"), None) {
            let mut p2 = 0;
            GetWindowThreadProcessId(c, Some(&mut p2));
            if p2 != 0 { pid = p2; }
        }
    }
    pid
}
pub fn exe_path(pid: u32) -> Option<String> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut b = [0u16; 1024];
    let mut n = 1024u32;
    unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).ok()?; }
    Some(String::from_utf16_lossy(&b[..n as usize]))
}

unsafe extern "system" fn enum_cb(h: HWND, l: LPARAM) -> BOOL {
    let v = &mut *(l.0 as *mut Vec<Win>);
    if !IsWindowVisible(h).as_bool() { return true.into(); }
    let mut t = [0u16; 256];
    let n = GetWindowTextW(h, &mut t);
    if n == 0 { return true.into(); }
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
    if cloaked != 0 { return true.into(); }
    if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 { return true.into(); }
    let pid = window_pid(h);
    let owned = GetWindow(h, GW_OWNER).map(|o| !o.is_invalid()).unwrap_or(false);
    v.push(Win { hwnd: h.0 as isize, pid, title: String::from_utf16_lossy(&t[..n as usize]), owned, hung: IsHungAppWindow(h).as_bool() });
    true.into()
}
pub fn windows_list() -> Vec<Win> {
    let mut v: Vec<Win> = Vec::new();
    unsafe { let _ = EnumWindows(Some(enum_cb), LPARAM(&mut v as *mut _ as isize)); }
    v.retain(|w| w.title != "Program Manager");
    v
}

pub fn device_map() -> Vec<(String, String)> {
    let mut v = Vec::new();
    for c in b'A'..=b'Z' {
        let d = format!("{}:", c as char);
        let mut b = [0u16; 512];
        if unsafe { QueryDosDeviceW(pw(&wide(&d)), Some(&mut b)) } > 0 { v.push((from_wide(&b), d)); }
    }
    v
}

pub fn file_desc(path: &str) -> Option<String> {
    unsafe {
        let p = wide(path);
        let n = GetFileVersionInfoSizeW(pw(&p), None);
        if n == 0 { return None; }
        let mut b = vec![0u8; n as usize];
        GetFileVersionInfoW(pw(&p), None, n, b.as_mut_ptr() as _).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let tr = wide("\\VarFileInfo\\Translation");
        if !VerQueryValueW(b.as_ptr() as _, pw(&tr), &mut ptr, &mut len).as_bool() || len < 4 { return None; }
        let t = std::ptr::read_unaligned(ptr as *const [u16; 2]);
        let q = wide(&format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", t[0], t[1]));
        if !VerQueryValueW(b.as_ptr() as _, pw(&q), &mut ptr, &mut len).as_bool() || len < 2 { return None; }
        let s = from_wide(std::slice::from_raw_parts(ptr as *const u16, len as usize));
        let s = s.trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

impl Sampler {
    pub fn new() -> Self {
        // Dosya açıklamaları diskten okunur (virüs tarayıcı yüzünden yavaş olabilir); ölçümü bekletmesin.
        let descs: Arc<Mutex<HashMap<Arc<str>, Arc<str>>>> = Default::default();
        let (ask, rx) = std::sync::mpsc::channel::<Arc<str>>();
        let d2 = descs.clone();
        std::thread::spawn(move || for p in rx {
            let d: Arc<str> = file_desc(&p).unwrap_or_else(|| { let b = crate::util::base(&p); b.strip_suffix(".exe").unwrap_or(b).to_string() }).into();
            d2.lock().unwrap().insert(p, d);
        });
        Sampler {
            buf: vec![], prev: HashMap::new(), stat: HashMap::new(), descs, ask, asked: HashSet::new(), users: HashMap::new(),
            devs: device_map(), last: Instant::now(), ratio: (0.0, 0.0), cores: vec![], nets: HashMap::new(),
            win: std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()).to_lowercase() + "\\",
        }
    }

    fn image_path(&mut self, pid: u32) -> String {
        if pid <= 4 { return String::new(); }
        if let Some(p) = exe_path(pid) { return p; }
        // Yetki yoksa çekirdekten yalnızca dosya yolunu iste (class 88, süreci açmadan çalışır).
        #[repr(C)]
        struct Q { pid: usize, name: UStr }
        let mut b = [0u16; 1024];
        let mut q = Q { pid: pid as usize, name: UStr { len: 0, max: 2048, buf: b.as_mut_ptr() } };
        let s = unsafe { NtQuerySystemInformation(88, &mut q as *mut _ as _, std::mem::size_of::<Q>() as u32, std::ptr::null_mut()) };
        if s != 0 { return String::new(); }
        let p = unsafe { q.name.get() };
        for (dev, d) in &self.devs {
            if let Some(r) = p.strip_prefix(dev.as_str()) { if r.starts_with('\\') { return format!("{d}{r}"); } }
        }
        p
    }

    fn user_of(&mut self, pid: u32) -> Arc<str> {
        let empty: Arc<str> = "".into();
        let Ok(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return empty };
        unsafe {
            let mut t = HANDLE::default();
            if OpenProcessToken(h.0, TOKEN_QUERY, &mut t).is_err() { return empty; }
            let t = H(t);
            let mut b = [0u64; 32];
            let mut n = 0;
            if GetTokenInformation(t.0, TokenUser, Some(b.as_mut_ptr() as _), 256, &mut n).is_err() { return empty; }
            let sid = (*(b.as_ptr() as *const TOKEN_USER)).User.Sid;
            let k = std::slice::from_raw_parts(sid.0 as *const u8, GetLengthSid(sid) as usize).to_vec();
            if let Some(u) = self.users.get(&k) { return u.clone(); }
            let (mut name, mut dom) = ([0u16; 128], [0u16; 128]);
            let (mut a, mut c, mut us) = (128u32, 128u32, SID_NAME_USE::default());
            let r = LookupAccountSidW(None, sid, Some(PWSTR(name.as_mut_ptr())), &mut a, Some(PWSTR(dom.as_mut_ptr())), &mut c, &mut us);
            let u: Arc<str> = if r.is_ok() { from_wide(&name).into() } else { "".into() };
            self.users.insert(k, u.clone());
            u
        }
    }

    pub fn sample(&mut self, sh: &Shared) -> Option<Snapshot> {
        let mut buf = std::mem::take(&mut self.buf);
        if !query_system(5, &mut buf) { drop(buf); return None; }
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64().max(0.001);
        self.last = now;
        let pdh = sh.pdh.lock().unwrap().clone();
        let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).max(self.cores.len()) as f64;

        let mut titles: HashMap<u32, (String, bool)> = HashMap::new();
        for w in windows_list() {
            let e = titles.entry(w.pid).or_insert_with(|| (w.title.clone(), false));
            e.1 |= w.hung;
        }

        let mut procs = Vec::with_capacity(self.prev.len() + 32);
        let mut seen: HashSet<Key> = HashSet::with_capacity(self.prev.len() + 32);
        let (mut nt, mut nh) = (0, 0);
        let mut off = 0usize;
        loop {
            let p = unsafe { &*((buf.as_ptr() as *const u8).add(off) as *const Spi) };
            let pid = p.pid as u32;
            nt += p.nthreads; nh += p.handles;
            if pid != 0 {
                let key = (pid, p.create);
                seen.insert(key);
                let cpu = p.user + p.kernel;
                let io = p.rb + p.wb;
                let (mut c, mut i) = (0.0, 0);
                let total = net_bytes(pid);
                let mut sum = total.unwrap_or(0);
                let mut speed = 0;
                if let Some(q) = self.prev.get(&key) {
                    c = ((cpu - q.cpu) as f64 / 1e7 / dt / ncpu * 100.0).clamp(0.0, 100.0) as f32;
                    i = ((io - q.io).max(0) as f64 / dt) as u64;
                    if let (Some(a), Some(b)) = (q.net, total) { speed = b.saturating_sub(a); sum = q.sum; }
                }
                self.prev.insert(key, Prev { cpu, io, net: total, sum });
                let mut name = unsafe { p.name.get() };
                if name.is_empty() { name = "System".into(); }
                if !self.stat.contains_key(&key) {
                    let path: Arc<str> = self.image_path(pid).into();
                    let user = self.user_of(pid);
                    self.stat.insert(key, Stat { path, desc: None, user });
                }
                let st = self.stat.get_mut(&key).unwrap();
                if st.desc.is_none() {
                    if st.path.is_empty() {
                        st.desc = Some(match &*name { "System" => tl("Windows çekirdeği", "Windows kernel"), "Memory Compression" | "MemCompression" => tl("Bellek sıkıştırma", "Memory compression"), "Registry" => tl("Kayıt defteri", "Registry"), n => n }.into());
                    } else if let Some(d) = self.descs.lock().unwrap().get(&st.path) { st.desc = Some(d.clone()); }
                    else if self.asked.insert(st.path.clone()) { let _ = self.ask.send(st.path.clone()); }
                }
                let ths = unsafe { std::slice::from_raw_parts((p as *const Spi).add(1) as *const Sti, p.nthreads as usize) };
                let suspended = !ths.is_empty() && ths.iter().all(|t| t.state == 5 && t.reason == 5);
                let (title, hung) = titles.remove(&pid).unwrap_or_default();
                let low = st.path.to_lowercase();
                let cat = if !title.is_empty() { Cat::App } else if low.is_empty() || low.starts_with(&self.win) { Cat::Sys } else { Cat::Back };
                // Sıkıştırılmış bellek özel sayfa sayılmaz, tüm çalışma kümesine bakılır.
                let mem = if name == "Memory Compression" || name == "MemCompression" { p.ws as u64 } else { p.ws_private.max(0) as u64 };
                let name: Arc<str> = name.into();
                procs.push(Proc {
                    pid, ppid: p.ppid as u32, ctime: p.create, desc: st.desc.clone().unwrap_or_else(|| name.clone()), name,
                    path: st.path.clone(), user: st.user.clone(), title: title.into(), cpu: c, gpu: pdh.gpu.get(&pid).copied().unwrap_or(0.0),
                    mem, commit: p.private as u64, io: i, net: total.map(|_| (speed, sum)), threads: p.nthreads, handles: p.handles, suspended, hung: hung && !suspended, cat,
                });
            }
            if p.next == 0 { break; }
            off += p.next as usize;
        }
        drop(buf);
        self.prev.retain(|k, _| seen.contains(k));
        self.stat.retain(|k, _| seen.contains(k));

        let mut sys = Sys { procs: procs.len() as u32, threads: nt, handles: nh, ..Default::default() };
        self.cpu(&mut sys);
        unsafe {
            let mut pi = PERFORMANCE_INFORMATION { cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
            if GetPerformanceInfo(&mut pi, pi.cb).is_ok() {
                let s = pi.PageSize as u64;
                sys.mem_total = pi.PhysicalTotal as u64 * s; sys.mem_avail = pi.PhysicalAvailable as u64 * s;
                sys.commit = pi.CommitTotal as u64 * s; sys.commit_max = pi.CommitLimit as u64 * s;
                sys.cached = pi.SystemCache as u64 * s; sys.paged = pi.KernelPaged as u64 * s; sys.nonpaged = pi.KernelNonpaged as u64 * s;
            }
            sys.uptime = GetTickCount64() / 1000;
        }
        self.net(&mut sys, dt);
        let card = sys.nets.iter().map(|n| n.rx + n.tx).sum::<u64>() as f64 * dt;
        let seen = procs.iter().filter_map(|p| p.net).map(|n| n.0).sum::<u64>() as f64;
        self.ratio = (self.ratio.0 * 0.7 + card, self.ratio.1 * 0.7 + seen);
        let k = fix(self.ratio);
        for p in &mut procs { if let Some((d, s)) = &mut p.net { let add = (*d as f64 * k) as u64; *s += add; *d = (add as f64 / dt) as u64; if let Some(q) = self.prev.get_mut(&(p.pid, p.ctime)) { q.sum = *s; } } }
        sys.disks = pdh.disks; sys.gpu_mem = pdh.gpu_mem; sys.gpu_shared = pdh.gpu_shared; sys.perf = pdh.perf;
        sys.gpu = pdh.engines.iter().map(|e| e.1).fold(0.0, f32::max);
        sys.gpu_engines = pdh.engines;
        Some(Snapshot { procs, sys })
    }

    fn cpu(&mut self, sys: &mut Sys) {
        let mut b = [0i64; 6 * 256];
        let mut n = 0u32;
        if unsafe { NtQuerySystemInformation(8, b.as_mut_ptr() as _, std::mem::size_of_val(&b) as u32, &mut n) } != 0 { return; }
        let cnt = n as usize / 48;
        let old = std::mem::take(&mut self.cores);
        let (mut tb, mut tt) = (0i64, 0i64);
        for i in 0..cnt {
            let (idle, total) = (b[i * 6], b[i * 6 + 1] + b[i * 6 + 2]);
            self.cores.push([idle, total]);
            let o = old.get(i).copied().unwrap_or([idle, total]);
            let (di, dt) = (idle - o[0], total - o[1]);
            sys.cores.push(if dt > 0 { ((dt - di) as f32 / dt as f32 * 100.0).clamp(0.0, 100.0) } else { 0.0 });
            tb += dt - di; tt += dt;
        }
        if tt > 0 { sys.cpu = (tb as f32 / tt as f32 * 100.0).clamp(0.0, 100.0); }
    }

    fn net(&mut self, sys: &mut Sys, dt: f64) {
        unsafe {
            let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            if GetIfTable2(&mut t).0 != 0 || t.is_null() { return; }
            let rows = std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize);
            for r in rows {
                let hw = r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
                if !hw || r.OperStatus != IfOperStatusUp || !(r.Type == 6 || r.Type == 71 || r.Type == 243 || r.Type == 244) { continue; }
                let id = r.InterfaceLuid.Value;
                let (rx, tx) = (r.InOctets, r.OutOctets);
                let o = self.nets.insert(id, (rx, tx)).unwrap_or((rx, tx));
                sys.nets.push(Net {
                    id, name: from_wide(&r.Alias), desc: from_wide(&r.Description), speed: r.ReceiveLinkSpeed,
                    rx: (rx.saturating_sub(o.0) as f64 / dt) as u64, tx: (tx.saturating_sub(o.1) as f64 / dt) as u64,
                });
            }
            FreeMibTable(t as _);
        }
    }
}

/// Süreç sayacının kaç katı doğru. Okunamayan sistem süreçleri oranı şişirmesin diye üstten sınırlı.
fn fix((card, seen): (f64, f64)) -> f64 { if seen < 1.0 { 1.0 } else { (card / seen).clamp(1.0, 5.0) } }
#[cfg(test)]
mod oran { #[test] fn sayac_duzeltilir() { use super::fix; assert_eq!(fix((0.0, 0.0)), 1.0); assert_eq!(fix((300.0, 100.0)), 3.0); assert_eq!(fix((50.0, 100.0)), 1.0); assert_eq!(fix((9000.0, 100.0)), 5.0); } }

/// Bir ölçüm döngüsü başlatır; her yeni fotoğrafta `ping` çağrılır.
pub fn spawn(sh: Arc<Shared>, ping: impl Fn() + Send + 'static) {
    let s2 = sh.clone();
    std::thread::spawn(move || pdh_loop(s2));
    std::thread::spawn(move || {
        let mut s = Sampler::new();
        let mut n = 0u32;
        loop {
            if !sh.paused.load(Relaxed) || n == 0 {
                if let Some(x) = s.sample(&sh) { *sh.snap.lock().unwrap() = Some(Arc::new(x)); ping(); }
            }
            n = n.saturating_add(1);
            let ms = if n < 3 { 250 } else { sh.ms.load(Relaxed) as u64 };
            let t = Instant::now();
            // Simge durumundayken beş kat seyrek ölç; geri gelince hemen uyan.
            loop {
                let want = if sh.idle.load(Relaxed) { ms * 5 } else { ms };
                let el = t.elapsed().as_millis() as u64;
                if el >= want { break; }
                std::thread::sleep(Duration::from_millis((want - el).min(250)));
            }
        }
    });
}

fn counter(q: PDH_HQUERY, p: &str) -> Option<PDH_HCOUNTER> {
    let mut c = PDH_HCOUNTER::default();
    (unsafe { PdhAddEnglishCounterW(q, pw(&wide(p)), 0, &mut c) } == 0).then_some(c)
}
fn values(c: Option<PDH_HCOUNTER>, buf: &mut Vec<u64>) -> Vec<(String, f64)> {
    let Some(c) = c else { return vec![] };
    unsafe {
        let (mut n, mut cnt) = (0u32, 0u32);
        PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut n, &mut cnt, None);
        if n == 0 { return vec![]; }
        n += 4096;
        if buf.len() * 8 < n as usize { buf.resize(n as usize / 8 + 1, 0); }
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut n, &mut cnt, Some(items)) != 0 { return vec![]; }
        std::slice::from_raw_parts(items, cnt as usize).iter().filter(|i| i.FmtValue.CStatus <= 1)
            .map(|i| (from_pw(i.szName), i.FmtValue.Anonymous.doubleValue)).collect()
    }
}

fn pdh_loop(sh: Arc<Shared>) {
    // Sayaç kütüphanesi büyük: pencere hiç açılmadıysa yüklenmez.
    while sh.idle.load(Relaxed) { std::thread::sleep(Duration::from_millis(300)); }
    let mut q = PDH_HQUERY::default();
    if unsafe { PdhOpenQueryW(None, 0, &mut q) } != 0 { return; }
    let gpu = counter(q, "\\GPU Engine(*)\\Utilization Percentage");
    let gm1 = counter(q, "\\GPU Adapter Memory(*)\\Dedicated Usage");
    let gm2 = counter(q, "\\GPU Adapter Memory(*)\\Shared Usage");
    let idle = counter(q, "\\PhysicalDisk(*)\\% Idle Time");
    let rd = counter(q, "\\PhysicalDisk(*)\\Disk Read Bytes/sec");
    let wr = counter(q, "\\PhysicalDisk(*)\\Disk Write Bytes/sec");
    let pf = counter(q, "\\Processor Information(_Total)\\% Processor Performance");
    let mut buf = vec![];
    loop {
        if !sh.idle.load(Relaxed) && !sh.paused.load(Relaxed) {
            unsafe { PdhCollectQueryData(q); }
            let mut out = Pdh::default();
            let mut per: HashMap<(u32, String), f32> = HashMap::new();
            let mut eng: HashMap<String, f32> = HashMap::new();
            for (n, v) in values(gpu, &mut buf) {
                let v = v as f32;
                if v <= 0.0 { continue; }
                let pid: u32 = n.strip_prefix("pid_").and_then(|r| r.split('_').next()).and_then(|x| x.parse().ok()).unwrap_or(0);
                let ty = n.split("engtype_").nth(1).unwrap_or("?").to_string();
                *per.entry((pid, ty.clone())).or_default() += v;
                *eng.entry(ty).or_default() += v;
            }
            for ((pid, _), v) in per { let e = out.gpu.entry(pid).or_default(); *e = e.max(v.min(100.0)); }
            out.engines = eng.into_iter().map(|(k, v)| (k, v.min(100.0))).collect();
            out.engines.sort_by(|a, b| b.1.total_cmp(&a.1));
            out.gpu_shared = values(gm2, &mut buf).iter().map(|x| x.1 as u64).sum();
            out.gpu_mem = out.gpu_shared + values(gm1, &mut buf).iter().map(|x| x.1 as u64).sum::<u64>();
            out.perf = values(pf, &mut buf).first().map(|x| x.1 as f32).unwrap_or(0.0);
            let (r, w) = (values(rd, &mut buf), values(wr, &mut buf));
            for (n, v) in values(idle, &mut buf) {
                if n == "_Total" { continue; }
                let g = |a: &Vec<(String, f64)>| a.iter().find(|x| x.0 == n).map(|x| x.1 as u64).unwrap_or(0);
                out.disks.push(Disk { active: (100.0 - v as f32).clamp(0.0, 100.0), read: g(&r), write: g(&w), name: n });
            }
            out.disks.sort_by(|a, b| a.name.cmp(&b.name));
            *sh.pdh.lock().unwrap() = out;
        }
        std::thread::sleep(Duration::from_millis((sh.ms.load(Relaxed) as u64).max(1000)));
    }
}
