//! Uygulama durumu ve ortak akış. Ekranlar `views.rs`, pencereler `dialogs.rs` içinde.
use crate::lang::tl;
use crate::actions::{self, Detail, KillFail, Plan};
use crate::gfx::*;
use crate::busy::{self, Holder, LockNote};
use crate::locks::{self, LockScan, OpenFile};
use crate::netcap::NetCap;
use crate::guard::Guard;
use crate::history::{self, Day, Rec};
use crate::mem::{self, Leaks};
use crate::nt::is_elevated;
use crate::sampler::*;
use crate::services::{self, Conn, Startup, Svc};
use crate::util::{self, *};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_WAKE: u32 = 0x8001;
pub enum Msg { Slept, Disk(Option<Arc<crate::disk::Scan>>), Dups(Option<Arc<Vec<crate::disk::Dup>>>), Erased(Vec<String>, usize, u64, Option<String>), Mode(usize, Vec<String>, Vec<String>, u64),
    Plan(u32, Plan), Closed(u32, Vec<Key>, Vec<Win>), Killed(u32, Vec<KillFail>), Detail(Detail), Icon(Arc<str>, Option<Icon>), Locks(isize, LockScan, Vec<Holder>), Held(isize, String), HeldGone(isize), Usage(Option<crate::usage::Usage>), HeldSt(String, u8),
    Svcs(Vec<Svc>), Starts(Vec<Startup>), Conns(Vec<Conn>), Hist(Vec<(i64, Day)>), Toast(String, bool), SvcAsk(String, String, &'static str, Vec<String>), Files(String, Vec<OpenFile>, bool), Affinity(Vec<Key>, String, usize, usize), Guard(Option<String>),
}
#[derive(Clone)]
pub struct Bus { pub q: Arc<Mutex<Vec<Msg>>>, pub hwnd: isize }
impl Bus {
    pub fn send(&self, m: Msg) { self.q.lock().unwrap().push(m); self.wake(); }
    pub fn wake(&self) { unsafe { let _ = PostMessageW(Some(HWND(self.hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0)); } }
    /// Yavaş olabilecek her iş buradan geçer; arayüz hiçbirini beklemez.
    pub fn run(&self, f: impl FnOnce(&Bus) + Send + 'static) { let b = self.clone(); std::thread::spawn(move || f(&b)); }
    pub fn toast(&self, s: impl Into<String>, ok: bool) { self.send(Msg::Toast(s.into(), ok)); }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Col { Name, Pid, State, Cpu, Mem, Io, Gpu, Net, NetSum, Thr, Hnd }
#[derive(Clone)]
pub struct Row { pub keys: Vec<Key>, pub group: Option<String>, pub idx: usize, pub depth: u32, pub name: Arc<str>, pub sub: String, pub cpu: f32, pub gpu: f32, pub mem: u64, pub commit: u64, pub io: u64, pub net: Option<(u64, u64)>, pub thr: u32, pub hnd: u32, pub hung: bool, pub susp: bool }

#[derive(Default)]
pub struct Hist { pub cpu: Vec<f32>, pub mem: Vec<f32>, pub gpu: Vec<f32>, pub cores: Vec<Vec<f32>>, pub disks: HashMap<String, [Vec<f32>; 2]>, pub nets: HashMap<u64, [Vec<f32>; 2]>, pub sel: [Vec<f32>; 2] }
pub const CAP: usize = 90;
fn push(v: &mut Vec<f32>, x: f32) { if v.len() >= CAP { v.remove(0); } v.push(x); }

pub enum Phase { Ask, Closing, Still(Vec<Key>, Vec<Win>), Killing, Failed(Vec<KillFail>) }
pub struct EndDlg { pub id: u32, pub title: String, pub plan: Option<Plan>, pub kids: bool, pub phase: Phase }
impl EndDlg {
    pub fn ids(&self) -> Vec<Key> { let Some(p) = &self.plan else { return vec![] }; let mut v: Vec<Key> = p.targets.iter().map(|x| x.0).collect(); if self.kids { v.extend(p.children.iter().map(|x| x.0)); } v }
}
/// Ana pencereden bağımsız küçük pencere.
pub enum Note { Lock(LockNote), Net(crate::netcap::Limit, bool) }
/// Ağ sayfasındaki uygulama satırı.
#[derive(Clone)]
pub struct NetRow { pub exe: String, pub name: String, pub path: std::sync::Arc<str>, pub keys: Vec<Key>, pub speed: u64, pub month: u64 }
#[derive(Default)]
pub struct NetTab { pub rows: Vec<NetRow>, pub order: Vec<String>, pub by: Option<(usize, bool)>, pub sel: Option<String>, pub gb: Text, pub up: Text, pub only: bool, pub ports: usize,
    /// exe -> (ad, yol), çalışmayan uygulamalar için
    pub names: HashMap<String, (String, Arc<str>)>, pub asked: Option<Instant>, pub busy: bool, /** Yazılan sınır, el durunca uygulanır */ pub pend: Option<(crate::netcap::Limit, Instant)> }
pub enum Modal { End(EndDlg), Sleep(Vec<crate::modes::Item>, f32), DiskDel(Vec<(String, u64)>), Modes(usize, Vec<crate::modes::Item>, f32), Shell(&'static str, &'static str, bool), Affinity(Vec<Key>, String, usize, usize), Svc(String, String, &'static str, Vec<String>), Files(String, Option<Vec<OpenFile>>, bool, f32) }
#[derive(Clone, PartialEq)]
pub enum Act { End, Suspend(bool), Prio(usize), Eco(bool), Affinity, Trim, Cap(Option<u32>), Exempt(bool), Reveal, Copy, Web, Restart, Files, Sub(&'static str), Show, None }
pub struct Menu { pub at: (f32, f32), pub items: Vec<(&'static str, String, Act)> }
pub struct Toast { pub s: String, pub ok: bool, pub t: Instant, pub reopen: Option<String> }

/// Listenin ekrandaki sırası. Fare üstündeyken satırlar yer değiştirmesin diye saklanır.
#[derive(Default)]
pub struct Order { key: String, ids: Vec<(String, i64)>, at: Option<Instant>, pub over: bool }
const RESORT: Duration = Duration::from_secs(5);
fn row_id(r: &Row, s: &Snapshot, view: u8) -> (String, i64) {
    if view == 0 && r.depth == 0 { (s.procs[r.idx].name.to_lowercase(), 0) } else { (r.keys[0].0.to_string(), r.keys[0].1) }
}
impl Order {
    /// Sayılar yeni, sıra eski: yeni gelenler sona eklenir. hold değilse yeni sıra kabul edilir.
    pub fn settle(&mut self, rows: Vec<Row>, s: &Snapshot, view: u8, key: String, busy: bool) -> Vec<Row> {
        let same = self.key == key;
        let hold = same && (self.over || busy || self.at.is_some_and(|t| t.elapsed() < RESORT));
        let rows = if hold { let pos = self.ids.iter().cloned().enumerate().map(|(i, k)| (k, i)).collect(); keep(rows, &pos, s, view) } else { self.key = key; self.at = Some(Instant::now()); rows };
        self.ids = rows.iter().map(|r| row_id(r, s, view)).collect();
        rows
    }
}
/// Her satır, altındakilerle birlikte tek parça olarak eski yerine konur.
fn keep(rows: Vec<Row>, pos: &HashMap<(String, i64), usize>, s: &Snapshot, view: u8) -> Vec<Row> {
    let Some(d) = rows.first().map(|r| r.depth) else { return rows };
    let mut parts: Vec<(usize, Row, Vec<Row>)> = vec![];
    for r in rows {
        if r.depth <= d || parts.is_empty() { parts.push((pos.get(&row_id(&r, s, view)).copied().unwrap_or(usize::MAX), r, vec![])); } else { parts.last_mut().unwrap().2.push(r); }
    }
    parts.sort_by_key(|p| p.0);
    parts.into_iter().flat_map(|(_, r, k)| std::iter::once(r).chain(keep(k, pos, s, view))).collect()
}

pub struct App {
    pub order: [Order; 2],
    pub set: Settings, pub bus: Bus, pub sh: Arc<Shared>, pub snap: Option<Arc<Snapshot>>, pub hist: Hist, pub page: u8, pub search: Text, pub cat: usize,
    pub sort: (Col, bool), pub sorts: [(usize, bool); 10], pub scroll: [f32; 10], pub rows: Vec<Row>, pub dirty: bool, pub open: HashSet<String>,
    pub sel: HashSet<Key>, pub sel_group: Option<String>, pub cursor: usize, pub detail: Option<Detail>, pub detail_at: Instant, pub icons: HashMap<Arc<str>, Option<Arc<Icon>>>, pub icon_q: mpsc::Sender<Arc<str>>,
    pub nt: NetTab, pub net_at: Option<Instant>, pub modal: Option<Modal>, pub menu: Option<Menu>, pub toasts: Vec<Toast>, pub svcs: Option<Arc<Vec<Svc>>>, pub starts: Option<Arc<Vec<Startup>>>, pub conns: Option<Arc<Vec<Conn>>>, pub conn_view: usize,
    pub note: Option<Note>, pub note_raise: Option<bool>, pub nc: NetCap, pub leaks: Leaks, pub capped: HashSet<Key>, pub alarm_at: Option<Instant>, pub balloon: Option<(&'static str, String)>, pub raise: Option<bool>, pub answered: bool, pub guard: Arc<Guard>, pub pies: [f32; 3], pub lead: usize, pub admin: bool,
    pub perf: String, pub next_id: u32, pub polled: Instant, pub polling: bool, pub top_changed: bool, pub menu_on: bool, pub mode_busy: bool, pub disk: crate::disk::View, pub sleep: Arc<crate::sleep::Sleep>, pub want_find: bool, pub want_clip: bool, pub hot_changed: bool, pub reopen: Option<String>, pub ended: (String, u64), pub ensure: bool,
    pub rec: Arc<Rec>, pub days: Option<Arc<Vec<(i64, Day)>>>, pub day: i64, pub range: usize, pub auto_on: bool,
}

impl App {
    pub fn new(set: Settings, bus: Bus, sh: Arc<Shared>) -> Self {
        let (tx, rx) = mpsc::channel::<Arc<str>>();
        let b = bus.clone();
        std::thread::spawn(move || for p in rx { let i = crate::icons::load(&p); b.send(Msg::Icon(p, i)); });
        let sleep = crate::sleep::Sleep::start(crate::sleep::Opts { on: set.sleep, mins: set.sleep_min, apps: set.sleeps.clone() }, sh.clone(), bus.clone());
        let guard = Guard::start(set.guard, set.exempt.clone(), bus.clone());
        App {
            order: Default::default(), guard, raise: None, answered: false, pies: [0.0; 3], lead: 0, page: set.page, bus, sh, snap: None, hist: Hist::default(), search: Text::default(), cat: 0, sort: (Col::Cpu, true), sorts: { let mut s = [(0, false); 10]; s[8] = (2, true); s[5] = (2, true); s }, scroll: [0.0; 10], rows: vec![], dirty: true,
            open: HashSet::new(), sel: HashSet::new(), sel_group: None, cursor: 0, detail: None, detail_at: Instant::now(), icons: HashMap::new(), icon_q: tx, modal: None, menu: None, toasts: vec![],
            svcs: None, starts: None, conns: None, conn_view: 0, nt: NetTab::default(), net_at: None, note: None, note_raise: None, nc: NetCap::default(), leaks: Leaks::new(), capped: HashSet::new(), alarm_at: None, balloon: None, admin: is_elevated(),
            perf: "cpu".into(), next_id: 1, polled: Instant::now() - Duration::from_secs(60), polling: false, top_changed: false, menu_on: services::menu_installed(), mode_busy: false, disk: Default::default(), sleep, want_find: false, want_clip: false, hot_changed: false, reopen: None, ended: Default::default(), ensure: false, rec: Rec::start(), days: None, day: history::today(), range: 0, auto_on: services::autostart_on(), set,
        }
    }
    pub fn theme(&self) -> Theme { if self.set.light { LIGHT } else { DARK } }
    pub fn toast(&mut self, s: impl Into<String>, ok: bool) { self.toasts.push(Toast { s: s.into(), ok, t: Instant::now(), reopen: None }); if self.toasts.len() > 3 { self.toasts.remove(0); } }
    pub fn go(&mut self, p: u8) { if self.page != p { self.page = p; self.set.page = p; self.search.set(""); self.dirty = true; self.polled = Instant::now() - Duration::from_secs(60); self.set.save(); if p == 5 { self.net_view(0); } } }
    /// Ağ sayfasının sekmesi: 0 uygulamalar ve sınırlar, 1 portlar ve bağlantılar.
    pub fn net_view(&mut self, i: usize) {
        self.conn_view = i; self.scroll[5] = 0.0; self.sorts[5] = if i == 0 { (2, true) } else { (0, false) }; self.nt.sel = None; self.nt.by = None;
        self.net_rows(); self.refresh();
    }

    pub fn on_wake(&mut self) {
        let new = self.sh.snap.lock().unwrap().clone();
        if let Some(n) = new { if self.snap.as_ref().is_none_or(|o| !Arc::ptr_eq(o, &n)) { self.on_snapshot(n); } }
        let msgs = std::mem::take(&mut *self.bus.q.lock().unwrap());
        for m in msgs { self.on_msg(m); }
        self.poll();
    }

    fn on_snapshot(&mut self, n: Arc<Snapshot>) {
        let y = &n.sys;
        let h = &mut self.hist;
        push(&mut h.cpu, y.cpu);
        push(&mut h.mem, y.mem_used() as f32 / y.mem_total.max(1) as f32 * 100.0);
        push(&mut h.gpu, y.gpu);
        h.cores.resize(y.cores.len(), vec![]);
        for (v, c) in h.cores.iter_mut().zip(&y.cores) { push(v, *c); }
        for d in &y.disks { let e = h.disks.entry(d.name.clone()).or_default(); push(&mut e[0], d.active); push(&mut e[1], (d.read + d.write) as f32); }
        for d in &y.nets { let e = h.nets.entry(d.id).or_default(); push(&mut e[0], d.rx as f32); push(&mut e[1], d.tx as f32); }
        // Kapananları seçimden düşür, seçili gruba yeni katılanları ekle.
        if let Some(g) = &self.sel_group { self.sel = n.procs.iter().filter(|p| p.name.to_lowercase() == *g).map(|p| p.key()).collect(); }
        else { let live: HashSet<Key> = n.procs.iter().map(|p| p.key()).collect(); self.sel.retain(|k| live.contains(k)); }
        if self.sel.is_empty() { self.sel_group = None; self.detail = None; }
        else {
            let (mut c, mut m) = (0.0, 0u64);
            for p in n.procs.iter().filter(|p| self.sel.contains(&p.key())) { c += p.cpu; m += p.mem; }
            push(&mut self.hist.sel[0], c); push(&mut self.hist.sel[1], m as f32);
        }
        self.leaks.feed(n.procs.iter().map(|p| (p.key(), p.commit)));
        self.apply_caps(&n);
        if self.nt.pend.as_ref().is_some_and(|p| p.1.elapsed().as_millis() > 900) { self.net_apply(); }
        self.net_tick(&n, false);
        let used = y.mem_used() * 100 / y.mem_total.max(1);
        if self.set.alarm > 0 && used >= self.set.alarm as u64 && self.alarm_at.is_none_or(|t| t.elapsed().as_secs() > 600) {
            self.alarm_at = Some(Instant::now());
            let top = top_mem(&n).into_iter().take(3).map(|(n, m)| format!("{n} {}", bytes(m))).collect::<Vec<_>>().join(", ");
            let s = lf!("RAM %{used} dolu. En çok kullananlar: {top}", "RAM is {used}% full. Top users: {top}");
            self.balloon = Some((tl("RAM dolmak üzere", "RAM is almost full"), s.clone())); self.toast(s, false);
        }
        self.snap = Some(n);
        self.net_rows();
        self.dirty = true;
        self.want_detail(false);
    }
    fn apply_caps(&mut self, n: &Snapshot) {
        if self.set.caps.is_empty() { return; }
        let mut todo = vec![];
        for p in &n.procs {
            if let Some(c) = self.set.caps.iter().find(|c| c.0 == p.name.to_lowercase()) { if self.capped.insert(p.key()) { todo.push((p.key(), c.1)); } }
        }
        if !todo.is_empty() { self.bus.run(move |_| for (k, m) in todo { let _ = mem::cap(k, Some(m)); }); }
    }

    /// Açık sayfanın verisini arka planda tazeler.
    fn poll(&mut self) {
        let every = match self.page { 4 => 3000, 5 if self.conn_view == 1 || self.nt.sel.is_some() => 2000, 3 => 10000, 8 => 30000, _ => return };
        if self.polling || self.polled.elapsed() < Duration::from_millis(every) || self.sh.idle.load(Relaxed) { return; }
        self.polling = true; self.polled = Instant::now();
        let p = self.page; let rec = self.rec.clone();
        self.bus.run(move |b| b.send(match p { 8 => Msg::Hist(rec.all()), 3 => Msg::Starts(services::startup_list()), 4 => Msg::Svcs(services::list(true)), _ => Msg::Conns(services::connections()) }));
    }
    pub fn refresh(&mut self) { self.polled = Instant::now() - Duration::from_secs(60); self.bus.wake(); }

    fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::Plan(id, p) => {
                let mut go = false;
                if let Some(Modal::End(d)) = &mut self.modal { if d.id == id {
                    d.kids = !p.children.is_empty() && !p.windows.iter().any(|w| p.children.iter().any(|c| c.0 .0 == w.pid));
                    go = self.set.skip_clean && p.clean() && !p.path.to_lowercase().contains("\\windows\\");
                    self.ended = (d.title.clone(), p.mem);
                    self.reopen = (!p.path.is_empty() && !p.path.to_lowercase().contains("\\windows\\")).then(|| p.path.clone());
                    d.plan = Some(p);
                } }
                if go { self.kill_now(); }
            }
            Msg::Closed(id, left, wins) => {
                let done = left.is_empty();
                match &mut self.modal { Some(Modal::End(d)) if d.id == id => { if !done { d.phase = Phase::Still(left, wins); } } _ => return }
                if done { self.end_done(); }
            }
            Msg::Killed(id, bad) => {
                match &mut self.modal { Some(Modal::End(d)) if d.id == id => { if !bad.is_empty() { d.phase = Phase::Failed(bad); return; } } _ => return }
                self.end_done();
            }
            Msg::Detail(d) => if self.sel.contains(&d.key) { self.detail = Some(d) },
            Msg::Icon(p, i) => { self.icons.insert(p, i.map(Arc::new)); }
            Msg::Held(w, n) => self.lock_note(w, n, String::new()),
            Msg::Locks(w, l, u) => if let Some(Note::Lock(k)) = &mut self.note { if k.hwnd == w && k.busy {
                k.busy = false; k.path = l.path; k.part = l.partial; k.error = l.error;
                k.closed = k.closed && u.is_empty(); k.users = u;
            } },
            Msg::HeldGone(w) => if matches!(&self.note, Some(Note::Lock(k)) if k.hwnd == w && w != 0) { self.note_close(); },
            Msg::Usage(u) => { self.nt.busy = false; if let Some(u) = u { self.learn(u); } }
            Msg::HeldSt(n, st) => {
                let mut again = None;
                if let Some(Note::Lock(k)) = &mut self.note {
                    if st != 0 { if let Some(u) = k.users.iter_mut().find(|u| u.name == n) { u.st = st; } }
                    else { k.users.retain(|u| u.name != n); if k.users.is_empty() { k.closed = true; k.busy = true; again = Some((k.hwnd, k.path.clone())); } }
                }
                // Kapandıktan sonra gerçekten boşaldı mı diye bir kez daha bakılır.
                if let Some((w, p)) = again { self.bus.run(move |b| { std::thread::sleep(Duration::from_millis(300)); let l = locks::who_uses(&p); let u = busy::holders(&l); b.send(Msg::Locks(w, l, u)); }); }
                self.refresh();
            }
            Msg::Svcs(s) => { self.svcs = Some(Arc::new(s)); self.polling = false; }
            Msg::Starts(s) => { self.starts = Some(Arc::new(s)); self.polling = false; }
            Msg::Conns(s) => { self.conns = Some(Arc::new(s)); self.polling = false; }
            Msg::Hist(d) => { self.days = Some(Arc::new(d)); self.polling = false; }
            Msg::Toast(s, ok) => self.toast(s, ok),
            Msg::SvcAsk(n, d, op, l) => self.modal = Some(Modal::Svc(n, d, op, l)),
            Msg::Files(t, f, part) => if let Some(Modal::Files(t2, v, p2, _)) = &mut self.modal { if *t2 == t { *v = Some(f); *p2 = part; } },
            Msg::Guard(None) => {
                self.raise = Some(true);
                self.answered = false;
            }
            Msg::Guard(Some(s)) => {
                self.raise = Some(false);
                let ex = self.guard.exempt.lock().unwrap().clone();
                if ex != self.set.exempt { self.set.exempt = ex; self.set.save(); }
                if !self.answered { self.balloon = Some((tl("Donma koruması", "Freeze protection"), s.clone())); } self.toast(s, true); self.refresh();
            }
            Msg::Slept => {}
            Msg::Disk(s) => { self.disk.prog = None; self.disk.scan = s; self.disk.done = Some(Instant::now()); }
            Msg::Dups(d) => { self.disk.prog = None; self.disk.dups = d; self.disk.done = Some(Instant::now()); }
            Msg::Erased(g, l, z, e) => self.disk_msg(g, l, z, e),
            Msg::Mode(i, back, left, freed) => {
                self.mode_busy = false;
                if !back.is_empty() { self.set.mode_on = Some((i, back.clone())); self.set.save(); }
                if !left.is_empty() { self.toast(lf!("Hâlâ açık: {}. Kaydetme sorusu bekliyor olabilir.", "Still open: {}. They may be asking to save.", left.join(", ")), false); }
                if !back.is_empty() { self.toast(lf!("{} açık: {} uygulama kapandı, yaklaşık {} RAM boşaldı.", "{} is on: closed {} apps, freed about {} of RAM.", crate::modes::name(i), back.len(), bytes(freed)), true); }
                else if left.is_empty() { self.toast(tl("Seçilen uygulamaların hiçbiri açık değildi.", "None of the chosen apps were running."), true); }
                self.refresh();
            }
            Msg::Affinity(k, n, m, s) => self.modal = Some(Modal::Affinity(k, n, m, s)),
        }
    }
    fn end_done(&mut self) {
        self.modal = None;
        let s = lf!("{} kapatıldı, yaklaşık {} RAM boşaldı.", "{} closed, about {} of RAM freed.", self.ended.0, bytes(self.ended.1));
        self.toast(s, true);
        if let Some(t) = self.toasts.last_mut() { t.reopen = self.reopen.take(); }
        self.refresh();
    }

    // ---- işlemler ----
    /// Yarım kalacak bir iş yok mu? Disk taramasının sonucu da 10 dakika tutulur.
    pub fn calm(&self) -> bool { !self.mode_busy && !self.disk.busy && self.disk.prog.is_none() && (self.disk.scan.is_none() || self.disk.done.is_none_or(|d| d.elapsed().as_secs() > 600)) && self.modal.is_none() && self.note.is_none() && self.sleep.down.lock().unwrap().is_empty() && self.guard.pend.lock().unwrap().is_none() }
    pub fn open_sleep(&mut self) { if let Some(s) = &self.snap { let l = self.set.sleeps.clone(); let v = crate::modes::items(s, &[l]); self.modal = Some(Modal::Sleep(v, 0.0)); } }
    pub fn sleep_set(&mut self) { self.set.save(); *self.sleep.opts.lock().unwrap() = crate::sleep::Opts { on: self.set.sleep, mins: self.set.sleep_min, apps: self.set.sleeps.clone() }; if !self.set.sleep { self.sleep.wake_all(); } }
    pub fn open_modes(&mut self) { if let Some(s) = &self.snap { let i = self.set.mode_on.as_ref().map_or(0, |m| m.0); self.modal = Some(Modal::Modes(i, crate::modes::items(s, &self.set.modes), 0.0)); } }
    pub fn end_mode(&mut self) { if let Some((_, l)) = self.set.mode_on.take() { self.set.save(); crate::modes::finish(&self.bus, l); } }
    pub fn ask_end(&mut self, keys: Vec<Key>, title: String) {
        let Some(s) = self.snap.clone() else { return };
        if keys.is_empty() { return; }
        // Uyuyan uygulama kapanma isteğine cevap veremez.
        self.sleep.wake_keys(&keys);
        let id = self.next_id; self.next_id += 1;
        self.modal = Some(Modal::End(EndDlg { id, title, plan: None, kids: false, phase: Phase::Ask }));
        self.bus.run(move |b| b.send(Msg::Plan(id, actions::plan(&s, &keys))));
    }
    pub fn close_now(&mut self) {
        let Some(Modal::End(d)) = &mut self.modal else { return };
        let (id, ids) = (d.id, d.ids()); d.phase = Phase::Closing;
        self.bus.run(move |b| { let (l, w) = actions::close_nicely(&ids, Duration::from_secs(6)); b.send(Msg::Closed(id, l, w)); });
    }
    pub fn wait_more(&mut self) {
        let Some(Modal::End(d)) = &mut self.modal else { return };
        let (id, ids) = (d.id, d.ids()); d.phase = Phase::Closing;
        self.bus.run(move |b| {
            // Kullanıcı kaydetme penceresini yanıtlayana kadar bekle (en çok 2 dakika).
            let t = Instant::now();
            let (mut l, mut w);
            loop { (l, w) = actions::wait_gone(&ids, Duration::from_secs(5)); if l.is_empty() || w.is_empty() || t.elapsed().as_secs() > 120 { break; } std::thread::sleep(Duration::from_millis(300)); }
            b.send(Msg::Closed(id, l, w));
        });
    }
    pub fn kill_now(&mut self) {
        let Some(Modal::End(d)) = &mut self.modal else { return };
        let ids = match &d.phase { Phase::Still(l, _) => l.clone(), _ => d.ids() };
        let id = d.id; d.phase = Phase::Killing;
        self.bus.run(move |b| b.send(Msg::Killed(id, actions::kill(&ids))));
    }
    pub fn kill_admin(&mut self) {
        let Some(Modal::End(d)) = &mut self.modal else { return };
        let Phase::Failed(bad) = &d.phase else { return };
        let ids: Vec<Key> = bad.iter().map(|f| f.key).collect();
        let id = d.id; d.phase = Phase::Killing;
        self.bus.run(move |b| {
            let a = ids.iter().map(|k| format!("{}:{}", k.0, k.1)).collect::<Vec<_>>().join(",");
            let r = actions::elevated(&["--bitir", &a]);
            let bad = ids.iter().filter(|k| actions::alive(**k)).map(|k| KillFail { key: *k, denied: r.is_none(), why: if r.is_none() { tl("yönetici izni verilmedi", "admin permission was not granted").into() } else { tl("yöneticiyken de kapatılamadı; Windows'un ya da antivirüsün koruduğu bir süreç", "could not be closed even as admin; it is protected by Windows or the antivirus").into() } }).collect();
            b.send(Msg::Killed(id, bad));
        });
    }
    pub fn selected_name(&self) -> String {
        let Some(s) = &self.snap else { return String::new() };
        let mut v = s.procs.iter().filter(|p| self.sel.contains(&p.key()));
        let Some(p) = v.next() else { return String::new() };
        let same = v.clone().all(|q| q.name == p.name);
        let n = self.sel.len();
        if n == 1 { p.desc.to_string() } else if same { lf!("{} ({n} süreç)", "{} ({n} processes)", p.desc) } else { lf!("{n} seçili süreç", "{n} selected processes") }
    }
    pub fn end_selected(&mut self) { let k: Vec<Key> = self.sel.iter().copied().collect(); let n = self.selected_name(); self.ask_end(k, n); }
    pub fn set_cap(&mut self, exe: String, mb: Option<u32>) {
        self.set.caps.retain(|c| c.0 != exe);
        if let Some(m) = mb { self.set.caps.push((exe.clone(), m)); }
        self.set.save();
        let Some(s) = self.snap.clone() else { return };
        let ks: Vec<Key> = s.procs.iter().filter(|p| p.name.to_lowercase() == exe).map(|p| p.key()).collect();
        for k in &ks { if mb.is_some() { self.capped.insert(*k); } else { self.capped.remove(k); } }
        self.bus.run(move |b| {
            let bad = ks.iter().filter_map(|k| mem::cap(*k, mb).err()).collect::<Vec<_>>();
            if let Some(e) = bad.first() { b.toast(lf!("{exe}: {} süreçte olmadı ({e})", "{exe}: failed for {} processes ({e})", bad.len()), false); }
            else { b.toast(match mb { Some(m) => lf!("{exe}: her süreci en çok {m} MB RAM tutacak. Yeni açılanlara da uygulanır.", "{exe}: each process will hold at most {m} MB of RAM. New ones are limited too."), None => lf!("{exe}: RAM sınırı kaldırıldı.", "{exe}: RAM limit removed.") }, true); }
        });
    }
    pub fn trim(&mut self, ids: Vec<Key>, what: String) {
        self.toast(lf!("{what} boşaltılıyor…", "{what}: freeing RAM…"), true);
        self.bus.run(move |b| {
            let (n, f) = mem::trim(&ids);
            if n == 0 { b.toast(lf!("{what}: yetki olmadığı için boşaltılamadı.", "{what}: could not be freed, no permission."), false); }
            else { b.toast(lf!("{what}: {n} süreçten yaklaşık {} RAM boşaldı.", "{what}: {n} processes released about {} of RAM.", bytes(f)), true); }
        });
    }
    pub fn trim_background(&mut self) {
        let Some(s) = self.snap.clone() else { return };
        let cats = group_cats(&s);
        let me = std::process::id();
        let ids = s.procs.iter().filter(|p| p.pid != me && cats.get(&p.name.to_lowercase()) == Some(&Cat::Back) && p.mem > 4 << 20).map(|p| p.key()).collect();
        self.trim(ids, tl("Arka plan uygulamaları", "Background apps").into());
    }
    pub fn purge(&mut self) {
        let adm = self.admin;
        self.bus.run(move |b| {
            let ok = if adm { mem::purge_standby() } else { actions::elevated(&["--onbellek"]) == Some(0) };
            b.toast(if ok { tl("Dosya önbelleği boşaltıldı. Bir süre dosyalar biraz yavaş açılabilir.", "File cache cleared. Files may open a little slower for a while.") } else { tl("Önbellek boşaltılamadı (yönetici izni gerekiyor).", "Could not clear the cache (admin permission needed).") }, ok);
        });
    }
    pub fn svc(&mut self, op: &'static str, name: String, disp: String, asked: bool) {
        let adm = self.admin;
        self.bus.run(move |b| {
            if !asked && op != "baslat" {
                let d = services::dependents(&name);
                b.send(Msg::SvcAsk(name, disp, op, d.into_iter().map(|x| x.1).collect())); return;
            }
            let r = if adm { services::control(op, &name).map_err(|e| crate::nt::err_text(&e)) } else {
                match actions::elevated(&["--hizmet", op, &name]) { Some(0) => Ok(()), Some(c) => Err(crate::nt::err_text(&windows::core::Error::from_hresult(windows::core::HRESULT(c as i32)))), None => Err(tl("yönetici izni verilmedi", "admin permission was not granted").into()) }
            };
            match r { Ok(()) => b.toast(format!("{disp}: {}", match op { "baslat" => tl("başlatıldı", "started"), "durdur" => tl("durduruldu", "stopped"), _ => tl("yeniden başlatıldı", "restarted") }), true), Err(e) => b.toast(lf!("{disp}: olmadı, {e}", "{disp}: failed, {e}"), false) }
            b.send(Msg::Svcs(services::list(true)));
        });
    }
    pub fn startup(&mut self, s: Startup, on: bool) {
        let adm = self.admin;
        self.bus.run(move |b| {
            let ok = if s.machine && !adm { actions::elevated(&["--baslangic", if on { "1" } else { "0" }, &s.kind.to_string(), &s.name]) == Some(0) } else { services::startup_set(s.machine, s.kind, &s.name, on).is_ok() };
            b.toast(if !ok { lf!("{}: değiştirilemedi.", "{}: could not be changed.", s.name) } else if on { lf!("{} artık Windows ile açılacak.", "{} will now start with Windows.", s.name) } else { lf!("{} artık Windows ile açılmayacak.", "{} will no longer start with Windows.", s.name) }, ok);
            b.send(Msg::Starts(services::startup_list()));
        });
    }
    pub fn scan(&mut self, p: &str) {
        let p = p.trim().trim_matches('"');
        let p = p.strip_suffix("\\.").map(|x| if x.ends_with(':') { format!("{x}\\") } else { x.trim_end_matches('\\').to_string() }).unwrap_or(p.to_string());
        if p.is_empty() { return; }
        let n = p.trim_end_matches('\\').rsplit('\\').next().unwrap_or(&p).to_string();
        self.lock_note(0, n, p.clone());
        self.bus.run(move |b| { let l = locks::who_uses(&p); let u = busy::holders(&l); b.send(Msg::Locks(0, l, u)); });
    }
    fn lock_note(&mut self, hwnd: isize, name: String, path: String) {
        self.note = Some(Note::Lock(LockNote { hwnd, name, path, busy: true, part: false, error: None, users: vec![], closed: false }));
        self.note_raise = Some(true); self.bus.wake();
    }
    pub fn note_close(&mut self) { self.note = None; self.note_raise = Some(false); self.bus.wake(); }
    /// Dosyayı tutan programı kapatır; st 0 ise kibarca, 2 ise zorla, 3 ise yönetici olarak.
    pub fn release_file(&mut self, h: Holder) {
        self.sleep.wake_keys(&h.keys);
        if let Some(Note::Lock(k)) = &mut self.note { if let Some(u) = k.users.iter_mut().find(|u| u.name == h.name) { u.st = 1; } }
        self.bus.run(move |b| { let st = busy::close(&h, h.st == 2, h.st == 3); b.send(Msg::HeldSt(h.name, st)); });
    }

    // ---- internet sınırı ----
    pub fn net_rows(&mut self) {
        if self.page != 5 { return; }
        let Some(s) = &self.snap else { return };
        let sp: HashMap<Key, u64> = s.procs.iter().filter_map(|p| Some((p.key(), p.net?.0))).collect();
        let mut v: Vec<NetRow> = crate::modes::all(s).into_iter().map(|i| NetRow { speed: i.keys.iter().filter_map(|k| sp.get(k)).sum(), month: self.nc.month(&i.exe), exe: i.exe, name: i.name, path: i.path.to_string().into(), keys: i.keys }).collect();
        // Kapalı olanlar: sınırı olan ya da son 30 günde internet kullanmış uygulamalar.
        for l in &self.set.nets { if !v.iter().any(|i| i.exe == l.exe) { v.push(NetRow { exe: l.exe.clone(), name: l.name.clone(), path: self.nt.names.get(&l.exe).map_or("".into(), |n| n.1.clone()), keys: vec![], speed: 0, month: self.nc.month(&l.exe) }); } }
        for e in self.nc.known() { if !v.iter().any(|i| i.exe == e) {
            let (n, p) = if e.is_empty() { (tl("Windows ve sistem", "Windows and system").to_string(), "".into()) } else { self.nt.names.get(&e).cloned().unwrap_or((e.clone(), "".into())) };
            v.push(NetRow { month: self.nc.month(&e), exe: e, name: n, path: p, keys: vec![], speed: 0 });
        } }
        self.nt.rows = v;
    }
    /// Windows'un kaydındaki yolları listedeki uygulamalara dağıtır.
    fn learn(&mut self, u: crate::usage::Usage) {
        let Some(s) = &self.snap else { return };
        let paths: HashMap<Key, &Arc<str>> = s.procs.iter().map(|p| (p.key(), &p.path)).collect();
        let mut own: HashMap<String, String> = HashMap::new();
        for i in crate::modes::all(s) { for k in &i.keys { if let Some(p) = paths.get(k) { own.insert(crate::usage::id_of(p), i.exe.clone()); } } }
        let mut names = HashMap::new();
        let mut fold = |m: HashMap<String, u64>| { let mut o: HashMap<String, u64> = HashMap::new(); for (id, b) in m {
            let e = match own.get(&id) { Some(e) => e.clone(), None if crate::usage::system(&id) => String::new(), None => {
                let e = util::base(&id).to_string();
                let n = u.names.get(&id).cloned().unwrap_or_else(|| id.rsplit_once('_').map_or(id.as_str(), |x| x.0).to_string());
                names.entry(e.clone()).or_insert((n, if id.contains('\\') { Arc::from(id.as_str()) } else { Arc::from("") })); e } };
            *o.entry(e).or_default() += b; } o };
        let (a, b) = (fold(u.today), fold(u.before));
        self.nc.learn(a, b); self.nt.names = names; self.net_rows();
    }
    pub fn net_set(&mut self, exe: &str, name: &str, mb: u32, up: u32, cut: bool) {
        let old = self.set.nets.iter().position(|l| l.exe == exe);
        match (old, mb == 0 && up == 0 && !cut) {
            (Some(i), true) => { self.set.nets.remove(i); }
            (Some(i), false) => { let l = &mut self.set.nets[i]; if (l.mb, l.up, l.cut) == (mb, up, cut) { return; } l.mb = mb; l.up = up; l.cut = cut; }
            (None, true) => return,
            (None, false) => self.set.nets.push(crate::netcap::Limit { exe: exe.into(), name: name.into(), mb, up, cut }),
        }
        self.set.save();
        if let Some(s) = self.snap.clone() { self.net_tick(&s, true); }
    }
    pub fn net_apply(&mut self) { if let Some((l, _)) = self.nt.pend.take() { self.net_set(&l.exe, &l.name, l.mb, l.up, l.cut); } }
    pub fn net_tick(&mut self, n: &Snapshot, now: bool) {
        // Sınır yoksa ve sayfa açık değilse kullanımı 10 saniyede bir saymak yeter.
        if !now && self.set.nets.is_empty() && (self.page != 5 || self.sh.idle.load(Relaxed)) && self.net_at.is_some_and(|t| t.elapsed().as_secs() < 10) { return; }
        self.net_at = Some(Instant::now());
        let apps = crate::modes::all(n);
        let count: HashMap<Key, u64> = n.procs.iter().filter_map(|p| Some((p.key(), p.net?.1))).collect();
        if self.page == 5 && !self.sh.idle.load(Relaxed) && !self.nt.busy && self.nt.asked.is_none_or(|t| t.elapsed().as_secs() > 60) {
            self.nt.busy = true; self.nt.asked = Some(Instant::now());
            self.bus.run(|b| b.send(Msg::Usage(crate::usage::read())));
        }
        for l in self.nc.tick(&self.set.nets, &apps, &count) {
            let late = apps.iter().any(|a| a.exe == l.exe && self.nc.late(&a.keys));
            if self.note.is_none() { self.note = Some(Note::Net(l, late)); self.note_raise = Some(true); self.bus.wake(); }
            else { self.balloon = Some((tl("İnternet sınırı doldu", "Internet limit reached"), lf!("{} bugünkü sınırına ulaştı, interneti kesildi.", "{} reached today's limit; its internet is cut.", l.name))); }
        }
    }
    pub fn reopen_path(&self, p: String) { let adm = self.admin; self.bus.run(move |b| { let ok = if adm { actions::shell("open", "explorer.exe", &format!("\"{p}\"")) } else { actions::shell("open", &p, "") }; if !ok { b.toast(tl("Yeniden açılamadı.", "Could not reopen it."), false); } }); }

    pub fn want_detail(&mut self, now: bool) {
        if self.page != 0 || (!now && self.detail_at.elapsed() < Duration::from_secs(3)) { return; }
        let Some(s) = self.snap.clone() else { return };
        let Some(k) = s.procs.iter().filter(|p| self.sel.contains(&p.key())).max_by_key(|p| (!p.title.is_empty(), p.mem)).map(|p| p.key()) else { return };
        self.detail_at = Instant::now();
        self.bus.run(move |b| b.send(Msg::Detail(actions::detail(&s, k))));
    }
    pub fn act(&mut self, a: Act) {
        let ids: Vec<Key> = self.sel.iter().copied().collect();
        let name = self.selected_name();
        let Some(s) = self.snap.clone() else { return };
        let Some(p) = s.procs.iter().find(|p| self.sel.contains(&p.key())).cloned() else { return };
        let exe = p.name.to_lowercase();
        if matches!(a, Act::Suspend(true) | Act::Prio(_) | Act::Eco(true) | Act::Affinity) && s.procs.iter().any(|p| ids.contains(&p.key()) && (actions::is_vital(p.pid, &p.name) || p.pid == std::process::id())) {
            self.toast(tl("Bu süreç Windows için hayati (ya da Nabız'ın kendisi), bu işlem yapılmaz.", "This process is vital to Windows (or is Pulse itself), so this is not allowed."), false); return;
        }
        let done = |b: &Bus, r: Result<(), String>, ok: String| match r { Ok(()) => b.toast(ok, true), Err(e) => b.toast(lf!("Bu işlem yapılamadı: {e}", "That did not work: {e}"), false) };
        match a {
            Act::End => self.end_selected(),
            Act::Suspend(on) => self.bus.run(move |b| done(b, actions::suspend(&ids, on), if on { lf!("{name} donduruldu. Sağ tıkla > Devam ettir ile sürer.", "{name} suspended. Right-click > Resume to continue.") } else { lf!("{name} devam ediyor.", "{name} is running again.") })),
            Act::Prio(i) => self.bus.run(move |b| done(b, actions::priority(&ids, actions::PRIOS[i].1), lf!("{name}: öncelik {}.", "{name}: priority {}.", crate::lang::w(actions::PRIOS[i].0)))),
            Act::Eco(on) => self.bus.run(move |b| done(b, actions::eco(&ids, on), if on { lf!("{name} verimlilik modunda.", "{name} is in efficiency mode.") } else { lf!("{name} normal modda.", "{name} is in normal mode.") })),
            Act::Affinity => self.bus.run(move |b| match actions::affinity(p.key()) { Some((m, s)) => b.send(Msg::Affinity(ids, name, m, s)), None => b.toast(tl("Bu sürecin çekirdek ayarına erişilemiyor.", "This process's core setting cannot be accessed."), false) }),
            Act::Trim => self.trim(ids, name),
            Act::Cap(m) => self.set_cap(exe, m),
            Act::Exempt(on) => {
                let mut v = self.guard.exempt.lock().unwrap(); v.retain(|x| *x != exe); if on { v.push(exe); }
                self.set.exempt = v.clone(); drop(v); self.set.save();
                self.toast(if on { lf!("{name}: donma koruması bunu kapatmayacak.", "{name}: freeze protection will not close it.") } else { lf!("{name}: donma koruması gerekirse kapatabilir.", "{name}: freeze protection may close it if needed.") }, true);
            }
            Act::Reveal => { let p = p.path.to_string(); self.bus.run(move |_| actions::reveal(&p)); }
            Act::Copy => { crate::clip_set(&p.path); self.toast(tl("Dosya yolu kopyalandı.", "File path copied."), true); }
            Act::Web => { let q: String = p.name.chars().filter(|c| c.is_alphanumeric() || "._-".contains(*c)).collect(); self.bus.run(move |_| { actions::shell("open", &lf!("https://www.google.com/search?q={q}+nedir", "https://www.google.com/search?q=what+is+{q}"), ""); }); }
            Act::Restart => {
                if exe != "explorer.exe" { self.toast(tl("Kapatınca çıkan bildirimdeki Yeniden aç düğmesini kullan.", "After closing, use the Reopen button in the notice."), true); self.end_selected(); return; }
                self.bus.run(move |b| {
                    let bad = actions::kill(&ids);
                    std::thread::sleep(Duration::from_millis(1500));
                    if crate::shell_missing() { actions::restart_shell(); }
                    b.toast(if bad.is_empty() { tl("Windows Gezgini yeniden başlatıldı.", "Windows Explorer restarted.") } else { tl("Windows Gezgini yeniden başlatılamadı.", "Windows Explorer could not be restarted.") }, bad.is_empty());
                });
            }
            Act::Files => {
                let t = name.clone(); self.modal = Some(Modal::Files(name, None, false, 0.0));
                let pids = ids.iter().map(|k| k.0).collect();
                self.bus.run(move |b| { let (mut f, part) = locks::open_files(pids, true, Duration::from_secs(4)); f.sort_by_key(|x| x.path.to_lowercase()); b.send(Msg::Files(t, f, part)); });
            }
            Act::Show => if let Some(w) = self.detail.as_ref().and_then(|d| d.windows.first()) { let h = w.hwnd; actions::show_window(h); },
            Act::Sub(_) | Act::None => {}
        }
    }
    pub fn icon_of(&mut self, path: &Arc<str>) -> Option<Arc<Icon>> {
        if path.is_empty() { return None; }
        if let Some(i) = self.icons.get(path) { return i.clone(); }
        self.icons.insert(path.clone(), None);
        let _ = self.icon_q.send(path.clone());
        None
    }

    // ---- satırlar ----
    pub fn rebuild(&mut self) {
        self.dirty = false;
        let Some(s) = self.snap.clone() else { return };
        let v = build_rows(&s, self.set.view, self.cat, &self.search.s, self.sort, &self.open);
        let key = format!("{} {} {:?} {}", self.set.view, self.cat, self.sort, self.search.s);
        let busy = self.modal.is_some() || self.menu.is_some();
        self.rows = self.order[0].settle(v, &s, self.set.view, key, busy);
    }
    pub fn select_row(&mut self, i: usize, ctrl: bool, shift: bool) {
        let Some(r) = self.rows.get(i).cloned() else { return };
        if shift {
            let (a, b) = (self.cursor.min(i), self.cursor.max(i));
            self.sel = self.rows[a.min(self.rows.len() - 1)..=b.min(self.rows.len() - 1)].iter().flat_map(|r| r.keys.clone()).collect();
            self.sel_group = None;
        } else if ctrl {
            if r.keys.iter().all(|k| self.sel.contains(k)) { for k in &r.keys { self.sel.remove(k); } } else { self.sel.extend(r.keys.iter().copied()); }
            self.sel_group = None; self.cursor = i;
        } else {
            self.sel = r.keys.iter().copied().collect(); self.sel_group = r.group.clone(); self.cursor = i;
        }
        self.hist.sel = Default::default(); self.detail = None;
        self.want_detail(true);
    }
    pub fn row_selected(&self, r: &Row) -> bool { match (&self.sel_group, &r.group) { (Some(a), Some(b)) => a == b, (Some(_), None) => false, _ => !self.sel.is_empty() && r.keys.iter().all(|k| self.sel.contains(k)) } }
}

pub fn group_cats(s: &Snapshot) -> HashMap<String, Cat> {
    let mut m = HashMap::new();
    for p in &s.procs { let e = m.entry(p.name.to_lowercase()).or_insert(p.cat); if p.cat == Cat::App || (*e == Cat::Sys && p.cat == Cat::Back) { *e = p.cat; } }
    m
}
pub fn top_mem(s: &Snapshot) -> Vec<(Arc<str>, u64)> {
    let mut m: HashMap<String, (Arc<str>, u64)> = HashMap::new();
    for p in &s.procs { m.entry(p.name.to_lowercase()).or_insert((p.desc.clone(), 0)).1 += p.mem; }
    let mut v: Vec<_> = m.into_values().collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1));
    v
}
fn row(p: &Proc, idx: usize, depth: u32) -> Row {
    let sub = if p.title.is_empty() { String::new() } else { p.title.to_string() };
    Row { keys: vec![p.key()], group: None, idx, depth, name: p.desc.clone(), sub, cpu: p.cpu, gpu: p.gpu, mem: p.mem, commit: p.commit, io: p.io, net: p.net, thr: p.threads, hnd: p.handles, hung: p.hung, susp: p.suspended }
}
pub fn build_rows(s: &Snapshot, view: u8, cat: usize, search: &str, sort: (Col, bool), open: &HashSet<String>) -> Vec<Row> {
    let cats = group_cats(s);
    let q = util::fold(search.trim());
    let want = [None, Some(Cat::App), Some(Cat::Back), Some(Cat::Sys)][cat];
    let hit = |p: &Proc| (want.is_none() || cats.get(&p.name.to_lowercase()) == want.as_ref())
        && (q.is_empty() || [&p.name, &p.desc, &p.title, &p.path].iter().any(|x| util::fold(x).contains(&q)) || p.pid.to_string().starts_with(&q));
    let v: Vec<Row> = s.procs.iter().enumerate().filter(|(_, p)| hit(p)).map(|(i, p)| row(p, i, 0)).collect();
    let cmp = |a: &Row, b: &Row| {
        let o = match sort.0 {
            Col::Name => util::fold(&a.name).cmp(&util::fold(&b.name)), Col::Pid => a.keys[0].0.cmp(&b.keys[0].0),
            Col::State => (a.hung, a.susp).cmp(&(b.hung, b.susp)), Col::Cpu => ((a.cpu * 10.0) as u32).cmp(&((b.cpu * 10.0) as u32)), Col::Mem => a.mem.cmp(&b.mem),
            Col::Io => a.io.cmp(&b.io), Col::Gpu => a.gpu.total_cmp(&b.gpu), Col::Net => a.net.cmp(&b.net), Col::NetSum => a.net.map(|x| x.1).cmp(&b.net.map(|x| x.1)), Col::Thr => a.thr.cmp(&b.thr), Col::Hnd => a.hnd.cmp(&b.hnd),
        };
        (if sort.1 { o.reverse() } else { o }).then(b.mem.cmp(&a.mem)).then(a.keys[0].cmp(&b.keys[0]))
    };
    let mut out = vec![];
    match view {
        0 => {
            let mut g: HashMap<String, Vec<Row>> = HashMap::new();
            for r in v { g.entry(s.procs[r.idx].name.to_lowercase()).or_default().push(r); }
            let mut gs: Vec<(Row, Vec<Row>)> = g.into_iter().map(|(n, mut m)| {
                if m.len() == 1 { return (m.pop().unwrap(), vec![]); }
                m.sort_by(|a, b| (b.sub.is_empty() as u8).cmp(&(a.sub.is_empty() as u8)).reverse().then(b.mem.cmp(&a.mem)));
                let mut h = m[0].clone();
                h.group = Some(n); h.keys = m.iter().map(|r| r.keys[0]).collect();
                h.cpu = m.iter().map(|r| r.cpu).sum(); h.gpu = m.iter().map(|r| r.gpu).sum::<f32>().min(100.0); h.mem = m.iter().map(|r| r.mem).sum(); h.commit = m.iter().map(|r| r.commit).sum();
                h.io = m.iter().map(|r| r.io).sum(); h.net = m.iter().filter_map(|r| r.net).reduce(|a, b| (a.0 + b.0, a.1 + b.1)); h.thr = m.iter().map(|r| r.thr).sum(); h.hnd = m.iter().map(|r| r.hnd).sum();
                h.hung = m.iter().any(|r| r.hung); h.susp = m.iter().all(|r| r.susp);
                (h, m)
            }).collect();
            gs.sort_by(|a, b| cmp(&a.0, &b.0));
            for (h, mut m) in gs {
                let ex = h.group.as_ref().is_some_and(|g| open.contains(g));
                out.push(h);
                if ex { m.sort_by(&cmp); for mut r in m { r.depth = 1; out.push(r); } }
            }
        }
        1 => {
            let have: HashMap<u32, i64> = v.iter().map(|r| r.keys[0]).collect();
            let mut kids: HashMap<u32, Vec<Row>> = HashMap::new();
            let mut roots = vec![];
            for r in v { let p = &s.procs[r.idx]; if have.get(&p.ppid).is_some_and(|c| *c <= p.ctime && p.ppid != p.pid) { kids.entry(p.ppid).or_default().push(r); } else { roots.push(r); } }
            roots.sort_by(|a, b| cmp(b, a));
            for k in kids.values_mut() { k.sort_by(|a, b| cmp(b, a)); }
            let mut st = roots;
            while let Some(r) = st.pop() {
                if let Some(k) = kids.remove(&r.keys[0].0) { for mut c in k { c.depth = r.depth + 1; st.push(c); } }
                out.push(r);
            }
        }
        _ => { out = v; out.sort_by(cmp); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(pid: u32, pp: u32, ct: i64, n: &str, mem: u64) -> Proc { Proc { pid, ppid: pp, ctime: ct, name: n.into(), desc: n.into(), path: "".into(), user: "".into(), title: "".into(), cpu: 1.0, gpu: 0.0, mem, commit: 0, io: 0, net: None, threads: 1, handles: 1, suspended: false, hung: false, cat: Cat::Back } }
    fn snap() -> Snapshot { Snapshot { procs: vec![p(10, 1, 5, "a.exe", 5), p(11, 10, 6, "a.exe", 7), p(12, 11, 7, "b.exe", 100), p(13, 10, 2, "eski.exe", 1)], sys: Sys::default() } }
    #[test] fn gruplar_toplanir() { let r = build_rows(&snap(), 0, 0, "", (Col::Mem, true), &HashSet::new()); assert_eq!(r.len(), 3); assert_eq!(r[1].mem, 12); assert_eq!(r[1].keys.len(), 2); }
    #[test] fn agac_sirasi() { let r = build_rows(&snap(), 1, 0, "", (Col::Pid, false), &HashSet::new()); assert_eq!(r.iter().map(|x| (x.keys[0].0, x.depth)).collect::<Vec<_>>(), [(10, 0), (11, 1), (12, 2), (13, 0)]); }
    #[test] fn sira_fare_ustundeyken_sabit() {
        let ids = |r: &[Row]| r.iter().map(|x| x.keys[0].0).collect::<Vec<_>>();
        let go = |o: &mut Order, s: &Snapshot, sort: (Col, bool)| { let r = build_rows(s, 2, 0, "", sort, &HashSet::new()); o.settle(r, s, 2, format!("{sort:?}"), false) };
        let (mut o, mut s) = (Order::default(), snap());
        assert_eq!(ids(&go(&mut o, &s, (Col::Mem, true))), [12, 11, 10, 13]);
        o.over = true; o.at = Instant::now().checked_sub(Duration::from_secs(60));
        s.procs[3].mem = 900; s.procs.push(p(20, 1, 9, "yeni.exe", 5000)); s.procs.remove(1);
        let r = go(&mut o, &s, (Col::Mem, true));
        assert_eq!(ids(&r), [12, 10, 13, 20]); assert_eq!(r[2].mem, 900);
        // Başlığa tıklanınca hemen sıralanır, fare çekilince de.
        assert_eq!(ids(&go(&mut o, &s, (Col::Pid, false))), [10, 12, 13, 20]);
        go(&mut o, &s, (Col::Mem, true)); o.over = false; o.at = Instant::now().checked_sub(Duration::from_secs(60)); s.procs[0].mem = 9000;
        assert_eq!(ids(&go(&mut o, &s, (Col::Mem, true)))[0], 10);
    }
    #[test] fn sabit_sira_agaci_bozmaz() {
        let (mut o, s) = (Order::default(), snap()); o.over = true;
        for _ in 0..2 { let r = build_rows(&s, 1, 0, "", (Col::Pid, false), &HashSet::new()); let r = o.settle(r, &s, 1, "a".into(), false); assert_eq!(r.iter().map(|x| (x.keys[0].0, x.depth)).collect::<Vec<_>>(), [(10, 0), (11, 1), (12, 2), (13, 0)]); }
    }
    #[test] fn arama() { assert_eq!(build_rows(&snap(), 2, 0, "ESKİ", (Col::Mem, true), &HashSet::new()).len(), 1); }
    #[test] fn alt_surecler() { let mut d = actions::descendants(&snap().procs, &[(10, 5)]); d.sort(); assert_eq!(d, [(11, 6), (12, 7)]); }
}
