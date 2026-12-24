//! Uygulama başına internet sınırı: günlük miktar ve yükleme hızı.
//! Uygulama bir Windows iş nesnesine alınır; hız sınırını Windows uygular, sürücü ve yönetici izni gerekmez.
//! Miktar dolunca gönderme saniyede 1 bayta iner: istek gidemeyince indirme de durur.
use crate::history;
use crate::modes::Item;
use crate::nt::*;
use crate::sampler::Key;
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Limit { pub exe: String, pub name: String, /** Günde MB, 0: sınırsız */ pub mb: u32, /** Saniyede KB, 0: sınırsız */ pub up: u32, /** İnterneti elle kesildi */ pub cut: bool }
impl Limit {
    pub fn parse(exe: &str, v: &str) -> Option<Limit> {
        let mut q = v.splitn(3, '|');
        let a = q.next()?.trim(); let cut = a.starts_with('k');
        let (mb, up) = (a.trim_start_matches('k').parse().ok()?, q.next()?.trim().parse().ok()?);
        let name = q.next().unwrap_or(exe).trim().to_string();
        ((mb, up, cut) != (0, 0, false) && !exe.is_empty()).then(|| Limit { exe: exe.to_lowercase(), name, mb, up, cut })
    }
    pub fn text(&self) -> String { format!("internet:{}={}{}|{}|{}\n", self.exe, if self.cut { "k" } else { "" }, self.mb, self.up, self.name.replace(['\n', '\r'], " ")) }
}
/// "1,5" -> 1.5
pub fn number(s: &str) -> f64 { s.trim().replace(',', ".").parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).unwrap_or(0.0) }

const WIDE: u64 = 1_000_000_000;
const MB: u64 = 1 << 20;
struct Job { hs: Vec<H>, rate: u64 }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State { Fine, Cut, Freed, NoRight, Off }
#[derive(Default)]
pub struct NetCap {
    jobs: HashMap<String, Job>,
    /// Süreç -> (en son sayılan toplam, sınırdan önce mi açılmıştı)
    seen: HashMap<Key, (u64, bool)>,
    used: HashMap<String, u64>, day: i64, free: HashSet<String>, told: HashSet<String>, bad: HashSet<String>,
    /// Bugünden önceki 29 gün, Windows'un kaydından.
    old: HashMap<String, u64>,
    saved: Option<Instant>, handed: bool, loaded: bool,
}
fn file() -> std::path::PathBuf { std::env::current_exe().unwrap_or_default().with_file_name("internet.txt") }

impl NetCap {
    pub fn new(args: &[String]) -> Self {
        let mut n = NetCap::default();
        // Nabız küçülmek için kendini yeniden başlatırken sınırlar kesintiye uğramasın.
        if let Some(i) = args.iter().position(|a| a == "--isler") {
            for a in &args[i + 1..] {
                let Some((e, l)) = a.split_once('|') else { break };
                let hs: Vec<H> = l.split(',').filter_map(|x| x.parse::<isize>().ok()).map(|x| H(HANDLE(x as _))).filter(|h| unsafe { SetHandleInformation(h.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }.is_ok()).collect();
                if !hs.is_empty() { n.jobs.insert(e.into(), Job { hs, rate: 0 }); }
            }
        }
        n
    }
    pub fn hand_over(&mut self) -> Vec<String> {
        if self.jobs.is_empty() { return vec![]; }
        let mut v = vec!["--isler".to_string()];
        for (e, j) in &self.jobs {
            for h in &j.hs { unsafe { let _ = SetHandleInformation(h.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT); } }
            v.push(format!("{e}|{}", j.hs.iter().map(|h| (h.0 .0 as isize).to_string()).collect::<Vec<_>>().join(",")));
        }
        v
    }
    /// Sınırlar yeni kopyaya geçti, bu kopya kapanırken onları kaldırmasın.
    pub fn handed(&mut self) { self.handed = true; }
    pub fn used(&self, exe: &str) -> u64 { self.used.get(exe).copied().unwrap_or(0) }
    pub fn month(&self, exe: &str) -> u64 { self.used(exe) + self.old.get(exe).copied().unwrap_or(0) }
    /// Bütün uygulamalar: (bugün, 30 gün)
    pub fn totals(&self) -> (u64, u64) { let t: u64 = self.used.values().sum(); (t, t + self.old.values().sum::<u64>()) }
    /// 30 günde en az 1 MB kullanmış uygulamalar.
    pub fn known(&self) -> Vec<String> { let mut v: Vec<String> = self.used.keys().chain(self.old.keys()).filter(|e| self.month(e) >= MB).cloned().collect(); v.sort(); v.dedup(); v }
    /// Windows'un kaydı biraz geriden gelir ama eksiksizdir; Nabız kapalıyken geçen de onda var.
    pub fn learn(&mut self, today: HashMap<String, u64>, old: HashMap<String, u64>) { for (e, b) in today { let u = self.used.entry(e).or_default(); *u = (*u).max(b); } self.old = old; }
    /// Sınır konmadan önce açılmış, eski bağlantıları kesilemeyebilecek süreç var mı?
    pub fn late(&self, keys: &[Key]) -> bool { keys.iter().any(|k| self.seen.get(k).is_some_and(|s| s.1)) }
    pub fn state(&self, l: &Limit) -> State {
        if self.bad.contains(&l.exe) { State::NoRight } else if l.cut { State::Off } else if !over(l, self.used(&l.exe)) { State::Fine } else if self.free.contains(&l.exe) { State::Freed } else { State::Cut }
    }
    pub fn free_today(&mut self, exe: &str, on: bool) { if on { self.free.insert(exe.into()); } else { self.free.remove(exe); } self.saved = None; }
    /// Bütün uygulamaların kullanımını sayar, sınırlıları sınırlar. Bugünkü sınırı yeni dolanları döndürür.
    pub fn tick(&mut self, ls: &[Limit], apps: &[Item], count: &HashMap<Key, u64>) -> Vec<Limit> {
        if self.handed { return vec![]; }
        if !self.loaded { self.loaded = true; self.load(&std::fs::read_to_string(file()).unwrap_or_default()); }
        let n = history::now();
        let d = n / 86400;
        if self.day != d { self.day = d; self.used.clear(); self.free.clear(); self.told.clear(); }
        // Sınırı kaldırılan uygulama hemen serbest kalır.
        self.jobs.retain(|e, j| { let keep = ls.iter().any(|l| l.exe == *e); if !keep { for h in &j.hs { rate(h, 0); } } keep });
        self.bad.retain(|e| ls.iter().any(|l| l.exe == *e));
        let utc = utc();
        let mut live: HashSet<Key> = HashSet::new();
        let mut hit = vec![];
        for a in apps {
            let lim = ls.iter().any(|l| l.exe == a.exe);
            for k in &a.keys {
                live.insert(*k);
                let now = count.get(k).copied();
                let age = (utc - k.1) / 10_000_000;
                match self.seen.get_mut(k) {
                    // MAX: Nabız yeni açıldı, düzeltilmiş toplam baştan başlıyor.
                    Some(s) => if let Some(b) = now { if s.0 == u64::MAX { s.0 = b; } *self.used.entry(a.exe.clone()).or_default() += b.saturating_sub(s.0); s.0 = s.0.max(b); },
                    None => {
                        // Bugün açılmış sürecin bütün kullanımı bugüne aittir.
                        if age < n % 86400 { *self.used.entry(a.exe.clone()).or_default() += now.unwrap_or(0); }
                        self.seen.insert(*k, (now.unwrap_or(0), false));
                    }
                }
                if lim && self.join(&a.exe, *k) { if let Some(s) = self.seen.get_mut(k) { s.1 = age > 15; } }
            }
        }
        for l in ls {
            let want = match self.state(l) { State::Cut | State::Off => 1, _ if l.up > 0 => l.up as u64 * 1024, _ => WIDE };
            if let Some(j) = self.jobs.get_mut(&l.exe) { if j.rate != want {
                // Kesik işi doğrudan yükseltmek yetmiyor: Windows kesikken biriken beklemeyi yarım dakikadan uzun sürdürüyor. Önce kaldırılır.
                if j.rate == 1 { for h in &j.hs { rate(h, 0); } }
                j.rate = want; for h in &j.hs { rate(h, want); }
            } }
            if self.state(l) == State::Cut { if self.told.insert(l.exe.clone()) { hit.push(l.clone()); self.saved = None; } } else { self.told.remove(&l.exe); }
        }
        // Listeden geçici düşen ama yaşayan süreç unutulmasın, yoksa geri gelince kullanımı ikinci kez sayılır.
        self.seen.retain(|k, _| live.contains(k) || open(k.0, PROCESS_QUERY_LIMITED_INFORMATION).is_ok_and(|h| create_time(h.0) == Some(k.1)));
        if self.saved.is_none_or(|t| t.elapsed().as_secs() > if ls.is_empty() { 300 } else { 60 }) { self.save(); }
        hit
    }
    /// Süreç sınıra yeni alındıysa true.
    fn join(&mut self, exe: &str, k: Key) -> bool {
        let Ok(h) = open(k.0, PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION) else { self.bad.insert(exe.into()); return false };
        if create_time(h.0) != Some(k.1) { return false; }
        let j = self.jobs.entry(exe.into()).or_insert(Job { hs: vec![], rate: 0 });
        let mut b = BOOL::default();
        if j.hs.iter().any(|x| unsafe { IsProcessInJob(h.0, Some(x.0), &mut b).is_ok() && b.as_bool() }) { return false; }
        // Bütün süreçler tek sınırı paylaşır; başka bir işe bağlı olan süreç ayrı iş nesnesi alır.
        for x in &j.hs { if unsafe { AssignProcessToJobObject(x.0, h.0) }.is_ok() { return true; } }
        let Some(x) = make() else { self.bad.insert(exe.into()); return false };
        rate(&x, if j.rate == 0 { WIDE } else { j.rate });
        if unsafe { AssignProcessToJobObject(x.0, h.0) }.is_ok() { j.hs.push(x); self.bad.remove(exe); true } else { self.bad.insert(exe.into()); false }
    }
    pub fn save(&mut self) { self.saved = Some(Instant::now()); if self.loaded { let _ = std::fs::write(file(), self.text()); } }
    fn text(&self) -> String {
        let mut o = format!("gun\t{}\n", self.day);
        for (e, b) in &self.used { o += &format!("kullanim\t{e}\t{b}\n"); }
        for e in &self.free { o += &format!("serbest\t{e}\n"); }
        for e in &self.told { o += &format!("soylendi\t{e}\n"); }
        for (k, (b, l)) in &self.seen { o += &format!("surec\t{}\t{}\t{b}\t{}\n", k.0, k.1, *l as u8); }
        o
    }
    fn load(&mut self, s: &str) {
        for l in s.lines() {
            match l.split('\t').collect::<Vec<_>>()[..] {
                ["gun", d] => self.day = d.parse().unwrap_or(0),
                ["kullanim", e, b] => { self.used.insert(e.into(), b.parse().unwrap_or(0)); }
                ["serbest", e] => { self.free.insert(e.into()); }
                ["soylendi", e] => { self.told.insert(e.into()); }
                ["surec", p, c, _, l] => { if let (Ok(p), Ok(c)) = (p.parse(), c.parse()) { self.seen.insert((p, c), (u64::MAX, l == "1")); } }
                _ => {}
            }
        }
    }
    /// Nabız kapanırken kimse kısıtlı kalmasın.
    pub fn release(&mut self) { if self.handed { self.jobs.clear(); return; } if self.loaded { self.save(); } for h in self.jobs.values().flat_map(|j| &j.hs) { rate(h, 0); } self.jobs.clear(); }
}
fn over(l: &Limit, used: u64) -> bool { l.mb > 0 && used >= (l.mb as u64) << 20 }
fn utc() -> i64 { ft(&unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() }) }
fn make() -> Option<H> {
    unsafe {
        let h = H(CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?);
        // Uygulamanın açtığı başka programlar (Steam'in açtığı oyun gibi) sınıra girmez.
        let mut i = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        SetInformationJobObject(h.0, JobObjectExtendedLimitInformation, &i as *const _ as _, std::mem::size_of_val(&i) as u32).ok()?;
        Some(h)
    }
}
/// Saniyede bayt, 0 sınırı kaldırır.
fn rate(h: &H, b: u64) -> bool {
    let i = JOBOBJECT_NET_RATE_CONTROL_INFORMATION { MaxBandwidth: b, ControlFlags: JOB_OBJECT_NET_RATE_CONTROL_FLAGS(if b == 0 { 0 } else { 3 }), DscpTag: 0 };
    unsafe { SetInformationJobObject(h.0, JobObjectNetRateControlInformation, &i as *const _ as _, std::mem::size_of_val(&i) as u32) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn satir_gidip_gelir() {
        let l = Limit { exe: "steam.exe".into(), name: "Steam".into(), mb: 5120, up: 256, cut: true };
        let t = l.text(); let (k, v) = t.trim().split_once('=').unwrap();
        assert_eq!(Limit::parse(k.strip_prefix("internet:").unwrap(), v), Some(l));
        assert_eq!(Limit::parse("a.exe", "0|0|A"), None); assert_eq!(Limit::parse("a.exe", "x"), None);
    }
    #[test] fn sayi_okunur() { assert_eq!(number("1,5"), 1.5); assert_eq!(number("2.25"), 2.25); assert_eq!(number("-3"), 0.0); assert_eq!(number("abc"), 0.0); }
    #[test] fn kayit_gidip_gelir() {
        let mut a = NetCap { day: 5, ..Default::default() };
        a.used.insert("a.exe".into(), 77); a.free.insert("a.exe".into()); a.told.insert("b.exe".into()); a.seen.insert((4, 9), (12, true));
        let mut b = NetCap::default(); b.load(&a.text());
        assert!(b.day == 5 && b.used("a.exe") == 77 && b.free.contains("a.exe") && b.told.contains("b.exe") && b.seen[&(4, 9)] == (u64::MAX, true));
    }
    #[test] fn windows_kaydi_eksigi_tamamlar() {
        let mut n = NetCap::default(); n.used.insert("a.exe".into(), 5 * MB); n.used.insert("b.exe".into(), 10);
        n.learn([("a.exe".to_string(), 3 * MB), ("c.exe".to_string(), 7 * MB)].into(), [("a.exe".to_string(), 2 * MB)].into());
        assert_eq!((n.used("a.exe"), n.used("c.exe"), n.month("a.exe")), (5 * MB, 7 * MB, 7 * MB));
        assert_eq!(n.totals(), (12 * MB + 10, 14 * MB + 10)); assert_eq!(n.known(), ["a.exe", "c.exe"]);
    }
    #[test] fn sinir_konur_ve_dolunca_kesilir() {
        let mut c = std::process::Command::new("powershell").args(["-NoProfile", "-Command", "Start-Sleep 20"]).spawn().unwrap();
        let ct = create_time(open(c.id(), PROCESS_QUERY_LIMITED_INFORMATION).unwrap().0).unwrap();
        let mut n = NetCap { loaded: true, saved: Some(Instant::now()), ..Default::default() };
        let l = Limit { exe: "x.exe".into(), name: "X".into(), mb: 1, up: 100, cut: false };
        let apps = vec![Item { exe: "x.exe".into(), name: "X".into(), path: "".into(), mem: 0, keys: vec![(c.id(), ct)] }];
        let ls = [l.clone()]; let mut none = HashMap::new(); none.insert((c.id(), ct), 0u64);
        assert!(n.tick(&ls, &apps, &none).is_empty()); assert_eq!(n.state(&l), State::Fine); assert_eq!(n.jobs["x.exe"].rate, 102400);
        n.used.insert("x.exe".into(), 2 << 20);
        // save() gerçek dosyaya yazmasın diye told elle denenir.
        n.saved = Some(Instant::now());
        n.told.insert("x.exe".into());
        n.tick(&ls, &apps, &none); assert_eq!(n.state(&l), State::Cut); assert_eq!(n.jobs["x.exe"].rate, 1);
        n.free.insert("x.exe".into()); n.tick(&ls, &apps, &none); assert_eq!(n.state(&l), State::Freed); assert_eq!(n.jobs["x.exe"].rate, 102400);
        let off = [Limit { cut: true, ..l.clone() }]; n.tick(&off, &apps, &none); assert_eq!(n.state(&off[0]), State::Off); assert_eq!(n.jobs["x.exe"].rate, 1);
        n.tick(&[], &apps, &none); assert!(n.jobs.is_empty());
        // Bir an listeden düşen süreç unutulmaz.
        n.tick(&[], &[], &none); assert_eq!(n.seen.len(), 1);
        c.kill().unwrap(); c.wait().unwrap();
    }
}
