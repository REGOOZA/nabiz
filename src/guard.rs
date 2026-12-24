//! Donma koruması: bellek bitmek üzereyken hızla şişen uygulamayı duraklatır, sorar, cevap gelmezse kapatır.
//! Arayüzden bağımsız iş parçacığında döner; pencere takılsa da çalışır.
use crate::lang::tl;
use crate::actions;
use crate::app::{Bus, Msg};
use crate::mem::{self, Leaks};
use crate::nt::*;
use crate::sampler::{exe_path, file_desc, window_pid, windows_list, Key};
use crate::util::bytes;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const M: u64 = 1 << 20;
/// Büyümenin ölçüldüğü süre.
const SPAN: Duration = Duration::from_secs(20);
pub const NOW: u8 = 1;
pub const KEEP: u8 = 2;
pub const NEVER: u8 = 3;

#[derive(Clone)]
pub struct Pend { pub key: Key, pub exe: String, pub name: String, pub title: String, pub why: String, pub unsaved: bool, pub until: Instant, pub secs: u64 }
pub struct Guard { pub on: AtomicBool, pub exempt: Mutex<Vec<String>>, pub pend: Mutex<Option<Pend>>, pub answer: AtomicU8, pub log: Mutex<Vec<String>> }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Load { pub avail: u64, pub total: u64, pub commit: u64, pub limit: u64 }
/// 0: rahat, 1: bitmek üzere, 2: donmanın eşiği. Öndeki uygulamaya yalnızca 2'de dokunulur.
pub fn level(l: Load) -> u8 {
    let a = (l.total / 20).clamp(256 * M, 1024 * M);
    let c = (l.limit / 20).clamp(512 * M, 2048 * M);
    let left = l.limit.saturating_sub(l.commit);
    if l.avail < a / 2 || left < c / 2 { 2 } else if l.avail < a || left < c { 1 } else { 0 }
}
fn load() -> Option<Load> {
    let mut p = PERFORMANCE_INFORMATION::default();
    unsafe { GetPerformanceInfo(&mut p, std::mem::size_of_val(&p) as u32).ok()?; }
    let s = p.PageSize as u64;
    Some(Load { avail: p.PhysicalAvailable as u64 * s, total: p.PhysicalTotal as u64 * s, commit: p.CommitTotal as u64 * s, limit: p.CommitLimit as u64 * s })
}

type Track = VecDeque<(Instant, u64)>;
/// Son `SPAN` içindeki büyüme; hâlâ sürüyorsa döner.
pub fn growing(v: &Track, total: u64) -> Option<u64> {
    let (now, cur) = *v.back()?;
    let g = cur.saturating_sub(v.front()?.1);
    let recent = v.iter().rev().find(|x| now.duration_since(x.0) >= Duration::from_secs(4)).or(v.front())?.1;
    (g >= (total / 25).max(300 * M) && cur >= total / 12 && cur.saturating_sub(recent) >= 20 * M).then_some(g)
}

fn dir(n: &str) -> PathBuf { std::env::current_exe().unwrap_or_default().with_file_name(n) }
pub fn log_path() -> PathBuf { dir("koruma.txt") }
fn wait_path() -> PathBuf { dir("koruma-bekleyen.txt") }

impl Guard {
    pub fn start(on: bool, exempt: Vec<String>, bus: Bus) -> Arc<Guard> {
        // Nabız duraklattığı uygulamayı bırakamadan kapandıysa uygulama donuk kalmasın.
        if let Ok(s) = std::fs::read_to_string(wait_path()) {
            if let Some((p, c)) = s.trim().split_once(':') { if let (Ok(p), Ok(c)) = (p.parse(), c.parse()) { let _ = actions::suspend(&[(p, c)], false); } }
            let _ = std::fs::remove_file(wait_path());
        }
        let log = std::fs::read_to_string(log_path()).unwrap_or_default().lines().map(String::from).collect();
        let g = Arc::new(Guard { on: AtomicBool::new(on), exempt: Mutex::new(exempt), pend: Mutex::new(None), answer: AtomicU8::new(0), log: Mutex::new(log) });
        let g2 = g.clone();
        std::thread::spawn(move || {
            unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST); }
            // Yalnız ekranı görmek için örnek uyarı; hiçbir sürece dokunmaz.
            if std::env::var_os("NABIZ_KORUMA_ORNEK").is_some() {
                std::thread::sleep(Duration::from_secs(2));
                *g2.pend.lock().unwrap() = Some(Pend { key: (0, 0), exe: "ornek.exe".into(), name: tl("Örnek uygulama", "Sample app").into(), title: "* rapor.docx".into(), why: lf!("{} {} büyüdü, şu an {} tutuyor. Bilgisayarda {} kaldı.", "{} it grew by {} and now holds {}. The PC has {} left.", tl("Son 20 saniyede", "In the last 20 seconds"), bytes(900 * M), bytes(2100 * M), lf!("{} boş RAM", "{} of free RAM", bytes(310 * M))), unsaved: true, until: Instant::now() + Duration::from_secs(60), secs: 60 });
                bus.send(Msg::Guard(None));
                for _ in 0..600 { if g2.answer.swap(0, Relaxed) != 0 { break; } std::thread::sleep(Duration::from_millis(100)); }
                *g2.pend.lock().unwrap() = None;
                bus.send(Msg::Guard(Some(tl("Örnek bitti.", "Sample finished.").into())));
                return;
            }
            Watch::new().run(&g2, &bus);
        });
        g
    }
    pub fn note(&self, s: &str) {
        let t = unsafe { GetLocalTime() };
        let l = format!("{:04}-{:02}-{:02} {:02}:{:02}  {s}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute);
        let mut v = self.log.lock().unwrap();
        v.push(l);
        if v.len() > 200 { v.remove(0); }
        let _ = std::fs::write(log_path(), v.join("\r\n") + "\r\n");
    }
    /// Nabız kapanırken duraklatılmış uygulamayı serbest bırakır.
    pub fn release(&self) {
        self.on.store(false, Relaxed);
        if let Some(p) = self.pend.lock().unwrap().take() { let _ = actions::suspend(&[p.key], false); let _ = std::fs::remove_file(wait_path()); }
    }
}

struct Cand { key: Key, exe: String, commit: u64, grew: u64, slow: bool }
struct Watch { buf: Vec<u64>, hist: HashMap<Key, Track>, leaks: Leaks, names: HashMap<Key, String>, skip: HashSet<Key>, hits: [u32; 2], trimmed: Option<Instant>, first: bool, win: String }
impl Watch {
    fn new() -> Self {
        Watch { buf: vec![], hist: HashMap::new(), leaks: Leaks::new(), names: HashMap::new(), skip: HashSet::new(), hits: [0; 2], trimmed: None, first: true, win: std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()).to_lowercase() + "\\" }
    }
    fn run(&mut self, g: &Guard, bus: &Bus) {
        loop {
            let calm = self.tick(g, bus);
            std::thread::sleep(Duration::from_millis(if calm { 2000 } else { 1000 }));
        }
    }
    fn tick(&mut self, g: &Guard, bus: &Bus) -> bool {
        if g.pend.lock().unwrap().is_some() { self.resolve(g, bus); return false; }
        if !g.on.load(Relaxed) { self.hist.clear(); self.first = true; self.hits = [0; 2]; return true; }
        let Some(l) = load() else { return true };
        self.sample();
        let lv = level(l);
        for (i, h) in self.hits.iter_mut().enumerate() { *h = if lv as usize > i { *h + 1 } else { 0 }; }
        if lv == 0 { return l.avail > l.total / 7 && l.commit < l.limit / 100 * 85; }
        let front = unsafe { window_pid(GetForegroundWindow()) };
        // Önce kimseye zarar vermeyen yol: arkadakilerin boş duran RAM'ini bırak.
        if self.hits[0] == 2 && self.trimmed.is_none_or(|t| t.elapsed().as_secs() > 60) {
            self.trimmed = Some(Instant::now());
            let me = std::process::id();
            let ids: Vec<Key> = self.hist.iter().filter(|(k, v)| k.0 != front && k.0 != me && v.back().is_some_and(|x| x.1 > 50 * M)).map(|x| *x.0).filter(|k| exe_path(k.0).is_some_and(|p| !p.to_lowercase().starts_with(&self.win))).collect();
            mem::trim(&ids);
        }
        if self.hits[0] < 4 { return false; }
        let cands = self.cands(l.total, front, g);
        for c in cands { if self.pause(c, l, g, bus) { break; } }
        false
    }
    fn sample(&mut self) {
        if !query_system(5, &mut self.buf) { return; }
        let now = Instant::now();
        let mut old = std::mem::take(&mut self.hist);
        let mut off = 0;
        let mut names = std::mem::take(&mut self.names);
        loop {
            let p = unsafe { &*((self.buf.as_ptr() as *const u8).add(off) as *const Spi) };
            if p.pid > 4 {
                let k = (p.pid as u32, p.create);
                // Biz bakarken açılan süreç sıfırdan büyümüş sayılır.
                let mut v = old.remove(&k).unwrap_or_else(|| { let mut v = Track::new(); if !self.first { v.push_back((now, 0)); } v });
                while v.len() > 1 && now.duration_since(v[1].0) >= SPAN { v.pop_front(); }
                v.push_back((now, p.private as u64));
                let n = names.remove(&k).unwrap_or_else(|| unsafe { p.name.get() }.to_lowercase());
                self.names.insert(k, n);
                self.hist.insert(k, v);
            }
            if p.next == 0 { break; }
            off += p.next as usize;
        }
        self.buf = Vec::new();
        self.first = false;
        self.skip.retain(|k| self.hist.contains_key(k));
        self.leaks.feed(self.hist.iter().map(|(k, v)| (*k, v.back().map_or(0, |x| x.1))));
    }
    /// Belleği tüketenler, en suçlusu başta. Windows'un parçaları, Nabız ve muaf olanlar listeye girmez.
    fn cands(&self, total: u64, front: u32, g: &Guard) -> Vec<Cand> {
        let ex = g.exempt.lock().unwrap().clone();
        let me = std::process::id();
        let mut v: Vec<Cand> = self.hist.iter().filter_map(|(k, t)| {
            let exe = self.names.get(k)?;
            if k.0 == me || self.skip.contains(k) || ex.contains(exe) { return None; }
            if k.0 == front && self.hits[1] < 4 { return None; }
            let commit = t.back()?.1;
            let (grew, slow) = match growing(t, total) { Some(g) => (g, false), None => { let (g, _) = self.leaks.growth(k)?; if g < 500 * M || commit < total / 4 { return None; } (g, true) } };
            Some(Cand { key: *k, exe: exe.clone(), commit, grew, slow })
        }).collect();
        v.retain(|c| exe_path(c.key.0).is_some_and(|p| !p.to_lowercase().starts_with(&self.win)) && !actions::is_vital(c.key.0, &c.exe));
        v.sort_by_key(|c| (c.slow, std::cmp::Reverse(c.grew)));
        v
    }
    fn pause(&mut self, c: Cand, l: Load, g: &Guard, bus: &Bus) -> bool {
        // Kapatmaya yetkimiz yoksa boşuna duraklatma.
        if open(c.key.0, PROCESS_TERMINATE | PROCESS_SUSPEND_RESUME).is_err() { self.skip.insert(c.key); return false; }
        let ws: Vec<_> = windows_list().into_iter().filter(|w| w.pid == c.key.0).collect();
        let _ = std::fs::write(wait_path(), format!("{}:{}", c.key.0, c.key.1));
        if actions::suspend(&[c.key], true).is_err() { let _ = std::fs::remove_file(wait_path()); self.skip.insert(c.key); return false; }
        let unsaved = ws.iter().any(|w| actions::looks_unsaved(&w.title));
        let secs = if unsaved { 60 } else { 20 };
        let name = exe_path(c.key.0).and_then(|p| file_desc(&p)).filter(|s| !s.is_empty()).unwrap_or(c.exe.clone());
        let left = if l.avail < l.total / 20 { lf!("{} boş RAM", "{} of free RAM", bytes(l.avail)) } else { lf!("ayrılabilecek {} bellek", "{} of memory that can be reserved", bytes(l.limit.saturating_sub(l.commit))) };
        let why = lf!("{} {} büyüdü, şu an {} tutuyor. Bilgisayarda {left} kaldı.", "{} it grew by {} and now holds {}. The PC has {left} left.", if c.slow { tl("Son dakikalarda durmadan", "Over the last minutes") } else { tl("Son 20 saniyede", "In the last 20 seconds") }, bytes(c.grew), bytes(c.commit));
        g.note(&lf!("{name} ({}, PID {}) duraklatıldı. {why}", "{name} ({}, PID {}) was paused. {why}", c.exe, c.key.0));
        g.answer.store(0, Relaxed);
        *g.pend.lock().unwrap() = Some(Pend { key: c.key, exe: c.exe, name, title: ws.first().map(|w| w.title.clone()).unwrap_or_default(), why, unsaved, until: Instant::now() + Duration::from_secs(secs), secs });
        bus.send(Msg::Guard(None));
        mem::trim(&[c.key]);
        true
    }
    fn resolve(&mut self, g: &Guard, bus: &Bus) {
        let Some(p) = g.pend.lock().unwrap().clone() else { return };
        let a = if !g.on.load(Relaxed) { KEEP } else { g.answer.load(Relaxed) };
        let gone = !actions::alive(p.key);
        if !gone && a == 0 && Instant::now() < p.until { bus.wake(); return; }
        // Pencere kapanırken `release` ile yarışmasın diye kararı kilit altında ver.
        let mut slot = g.pend.lock().unwrap();
        if slot.is_none() { return; }
        let s = if gone { lf!("{} zaten kapandı.", "{} had already closed.", p.name) }
        else if a == KEEP || a == NEVER {
            let _ = actions::suspend(&[p.key], false);
            self.skip.insert(p.key);
            if a == NEVER { g.exempt.lock().unwrap().push(p.exe.clone()); }
            lf!("{} kapatılmadı, devam ediyor.", "{} was kept and is running again.", p.name)
        } else {
            let bad = actions::kill(&[p.key]);
            match bad.first() {
                None => format!("{} {}", p.name, if a == NOW { tl("senin onayınla kapatıldı.", "was closed on your request.") } else { tl("cevap gelmediği için kapatıldı.", "was closed because there was no answer.") }),
                Some(f) => { let _ = actions::suspend(&[p.key], false); self.skip.insert(p.key); lf!("{} kapatılamadı: {}", "{} could not be closed: {}", p.name, f.why) }
            }
        };
        *slot = None;
        drop(slot);
        let _ = std::fs::remove_file(wait_path());
        self.hits = [0; 2];
        g.note(&s);
        bus.send(Msg::Guard(Some(s)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const G: u64 = 1 << 30;
    fn tr(v: &[u64]) -> Track { let t = Instant::now(); v.iter().enumerate().map(|(i, m)| (t + Duration::from_secs(i as u64), m * M)).collect() }
    #[test] fn seviyeler() {
        let l = |a, c| level(Load { avail: a, total: 8 * G, commit: c, limit: 28 * G });
        assert_eq!((l(1600 * M, 13 * G), l(400 * M, 13 * G), l(150 * M, 13 * G), l(2 * G, 27 * G), l(2 * G, 28 * G)), (0, 1, 2, 1, 2));
    }
    #[test] fn sisen_yakalanir() { assert_eq!(growing(&tr(&[200, 300, 400, 500, 600, 700, 800, 900, 1000]), 8 * G), Some(800 * M)); }
    #[test] fn agir_ama_sabit_yakalanmaz() { assert_eq!(growing(&tr(&[4000; 12]), 8 * G), None); }
    #[test] fn yuklenip_duran_yakalanmaz() { assert_eq!(growing(&tr(&[100, 900, 1800, 1800, 1800, 1800, 1800, 1800]), 8 * G), None); }
}
