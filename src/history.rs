//! 60 günlük geçmiş: bilgisayar ne kadar açıktı, hangi uygulama ne kadar kullanıldı.
//! Açık/kapalı süreler Windows olay günlüğünden (geriye dönük), uygulama süreleri Nabız'ın kendi kaydından gelir.
//! Yalnızca uygulama adı ve süresi tutulur; pencere başlığı, site veya dosya adı yazılmaz.
use crate::lang::w;
use crate::nt::*;
use crate::sampler::{exe_path, file_desc, window_pid, windows_list};
use crate::util::base;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::EventLog::*;
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub const KEEP: i64 = 60;
const DAY: i64 = 86400;
const IDLE_MS: u32 = 5 * 60 * 1000;

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Use { pub name: String, pub front: u32, pub open: u32 }
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Day { pub on: u32, pub hours_on: [u32; 24], pub hours: [u32; 24], pub first: Option<u32>, pub last: Option<u32>, pub apps: HashMap<String, Use> }
impl Day {
    pub fn used(&self) -> u32 { self.hours.iter().sum() }
    fn to_text(&self) -> String {
        let l = |h: &[u32; 24]| h.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
        let mut o = format!("acik\t{}\nkullanim\t{}\n", l(&self.hours_on), l(&self.hours));
        let mut v: Vec<_> = self.apps.iter().collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.1.front));
        for (p, u) in v { o += &format!("uygulama\t{}\t{}\t{}\t{}\n", u.front, u.open, u.name.replace(['\t', '\n', '\r'], " "), p); }
        o
    }
    fn from_text(s: &str) -> Day {
        let mut d = Day::default();
        for l in s.lines() {
            let f: Vec<&str> = l.split('\t').collect();
            let hrs = |t: &str| { let mut h = [0u32; 24]; for (a, b) in h.iter_mut().zip(t.split(',')) { *a = b.parse::<u32>().unwrap_or(0).min(3600); } h };
            match f[..] {
                ["acik", h] => { d.hours_on = hrs(h); d.on = d.hours_on.iter().sum(); }
                ["kullanim", h] => d.hours = hrs(h),
                ["uygulama", a, b, n, p] => { d.apps.insert(p.into(), Use { name: n.into(), front: a.parse().unwrap_or(0), open: b.parse().unwrap_or(0) }); }
                _ => {}
            }
        }
        d
    }
}

fn local(t: FILETIME) -> i64 { let mut l = FILETIME::default(); unsafe { let _ = FileTimeToLocalFileTime(&t, &mut l); } ft(&l) / 10_000_000 }
/// 1601'den beri yerel saniye.
pub fn now() -> i64 { local(unsafe { GetSystemTimeAsFileTime() }) }
pub fn today() -> i64 { now() / DAY }
pub fn date(d: i64) -> (i64, u32, u32) {
    let z = d - 134774 + 719468; let era = z.div_euclid(146097); let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}
const MON: [&str; 12] = ["Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim", "Kasım", "Aralık"];
const DOW: [&str; 7] = ["Pazartesi", "Salı", "Çarşamba", "Perşembe", "Cuma", "Cumartesi", "Pazar"];
pub fn day_name(d: i64) -> String { let (_, m, g) = date(d); format!("{g} {} {}", w(MON[m as usize - 1]), w(DOW[d.rem_euclid(7) as usize])) }
pub fn day_short(d: i64) -> String { let (_, m, g) = date(d); format!("{g} {}", w(MON[m as usize - 1]).chars().take(3).collect::<String>()) }

fn dir() -> PathBuf { std::env::current_exe().unwrap_or_default().with_file_name("gecmis") }
fn file(d: i64) -> PathBuf { let (y, m, g) = date(d); dir().join(format!("{y:04}-{m:02}-{g:02}.txt")) }
fn load(d: i64) -> Day { std::fs::read_to_string(file(d)).map(|s| Day::from_text(&s)).unwrap_or_default() }
fn save(d: i64, x: &Day) {
    if x.apps.is_empty() && x.on == 0 { return; }
    let _ = std::fs::create_dir_all(dir());
    // Yarım yazılmış dosya kalmasın: önce yana yaz, sonra yerine geçir.
    let (f, t) = (file(d), file(d).with_extension("yeni"));
    if std::fs::write(&t, x.to_text()).is_ok() { let _ = std::fs::rename(&t, &f); }
}
/// 60 günden eski kendi kayıtlarını siler (yalnız YYYY-AA-GG.txt adlılar).
fn prune(t: i64) {
    let (y, m, g) = date(t - KEEP + 1);
    let oldest = format!("{y:04}-{m:02}-{g:02}.txt");
    for e in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let ours = n.len() == 14 && n.ends_with(".txt") && n[..10].bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
        if ours && n < oldest { let _ = std::fs::remove_file(e.path()); }
    }
}

pub struct Rec { cur: Mutex<(i64, Day)> }
impl Rec {
    pub fn start() -> Arc<Rec> {
        let t = today();
        let r = Arc::new(Rec { cur: Mutex::new((t, load(t))) });
        let r2 = r.clone();
        std::thread::spawn(move || {
            prune(t);
            let mut names: HashMap<String, String> = HashMap::new();
            let (mut last, mut saved) = (Instant::now(), Instant::now());
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let dt = last.elapsed().as_secs_f32().round() as u32;
                last = Instant::now();
                // Uyku sırasında geçen süre sayılmaz.
                if dt == 0 || dt > 20 { continue; }
                r2.tick(dt, &mut names, active_app());
                if saved.elapsed().as_secs() >= 300 { saved = Instant::now(); r2.flush(); }
               
            }
        });
        r
    }
    pub fn flush(&self) { let c = self.cur.lock().unwrap(); save(c.0, &c.1); }
    fn tick(&self, dt: u32, names: &mut HashMap<String, String>, front: Option<String>) {
        let mut name = |p: &str| -> String { names.entry(p.to_string()).or_insert_with(|| file_desc(p).unwrap_or_else(|| base(p).trim_end_matches(".exe").to_string())).clone() };
        let open: HashSet<String> = windows_list().iter().filter(|w| !w.owned).map(|w| w.pid).collect::<HashSet<_>>().into_iter().filter_map(exe_path).collect();
        let front = front.map(|p| (name(&p), p));
        let open: Vec<(String, String)> = open.into_iter().map(|p| (name(&p), p)).collect();
        let n = now();
        let (d, h) = (n / DAY, (n % DAY / 3600) as usize);
        let mut c = self.cur.lock().unwrap();
        if c.0 != d { save(c.0, &c.1); *c = (d, load(d)); prune(d); }
        let x = &mut c.1;
        x.hours_on[h] = (x.hours_on[h] + dt).min(3600); x.on = x.hours_on.iter().sum();
        if let Some((n, p)) = front { x.hours[h] = (x.hours[h] + dt).min(3600); let u = x.apps.entry(p).or_default(); u.name = n; u.front += dt; }
        for (n, p) in open { let u = x.apps.entry(p).or_default(); u.name = n; u.open += dt; }
    }
    /// Son 60 gün, eskiden yeniye. Boş günler de vardır.
    pub fn all(&self) -> Vec<(i64, Day)> {
        let t = today();
        let mut m: BTreeMap<i64, Day> = (t - KEEP + 1..=t).map(|d| (d, load(d))).collect();
        { let c = self.cur.lock().unwrap(); if let Some(x) = m.get_mut(&c.0) { *x = c.1.clone(); } }
        spread(&mut m, &power_log());
        m.into_iter().collect()
    }
}
/// Şu an gerçekten kullanılan uygulama. 5 dakikadır dokunulmadıysa sayılmaz; tam ekran (film, oyun) hariç.
fn active_app() -> Option<String> {
    unsafe {
        let mut l = LASTINPUTINFO { cbSize: 8, dwTime: 0 };
        let idle = GetLastInputInfo(&mut l).as_bool() && GetTickCount().wrapping_sub(l.dwTime) > IDLE_MS;
        if idle && !SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE) { return None; }
        front_app()
    }
}
fn front_app() -> Option<String> {
    unsafe {
        let h = GetForegroundWindow();
        if h.is_invalid() { return None; }
        let p = exe_path(window_pid(h))?;
        let b = base(&p).to_lowercase();
        (b != "lockapp.exe" && b != "logonui.exe").then_some(p)
    }
}

/// Açık aralıkları günlere ve saatlere böler.
fn spread(m: &mut BTreeMap<i64, Day>, iv: &[(i64, i64)]) {
    let mut h: BTreeMap<i64, [u32; 24]> = BTreeMap::new();
    for &(a, b) in iv {
        let mut t = a;
        while t < b {
            let e = (t / 3600 + 1) * 3600; let e = e.min(b);
            let d = t / DAY;
            if let Some(x) = m.get_mut(&d) {
                let c = &mut h.entry(d).or_default()[(t % DAY / 3600) as usize]; *c = (*c + (e - t) as u32).min(3600);
                let (s, l) = ((t % DAY) as u32, ((e - 1) % DAY) as u32 + 1);
                x.first = Some(x.first.map_or(s, |f| f.min(s))); x.last = Some(x.last.map_or(l, |f| f.max(l)));
            }
            t = e;
        }
    }
    for (d, x) in m.iter_mut() {
        if let Some(l) = h.get(d) { for i in 0..24 { x.hours_on[i] = x.hours_on[i].max(l[i]); } }
        x.on = x.hours_on.iter().sum();
    }
}

/// Windows günlüğünden (başlangıç, bitiş) açık kalma aralıkları.
pub fn power_log() -> Vec<(i64, i64)> {
    let q = format!("*[System[TimeCreated[timediff(@SystemTime) <= {}] and ((Provider[@Name='Microsoft-Windows-Kernel-General'] and (EventID=12 or EventID=13)) or (Provider[@Name='Microsoft-Windows-Kernel-Power'] and (EventID=42 or EventID=506 or EventID=507)) or (Provider[@Name='Microsoft-Windows-Power-Troubleshooter'] and EventID=1))]]", (KEEP + 1) * DAY * 1000);
    let ev = events(&q, false, usize::MAX);
    if ev.is_empty() { return vec![]; }
    intervals(&ev.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(), now(), |i| {
        // Ani kapanma: kapanış kaydı yok, ondan önceki son kaydın zamanını al.
        events(&format!("*[System[TimeCreated[@SystemTime<'{}']]]", ev[i].2), true, 1).first().map(|e| e.0)
    })
}
fn intervals(ev: &[(i64, u32)], now: i64, before: impl Fn(usize) -> Option<i64>) -> Vec<(i64, i64)> {
    let mut out = vec![];
    let mut on: Option<i64> = None;
    for (i, &(t, id)) in ev.iter().enumerate() {
        match id {
            13 | 42 | 506 => if let Some(s) = on.take() { if t > s { out.push((s, t)); } },
            12 => { if let Some(s) = on { if let Some(e) = before(i) { if e > s && e <= t { out.push((s, e)); } } } on = Some(t); }
            _ => if on.is_none() { on = Some(t) },
        }
    }
    if let Some(s) = on { if now > s { out.push((s, now)); } }
    out
}
/// (yerel saniye, olay no, ham UTC metni)
fn events(q: &str, newest: bool, max: usize) -> Vec<(i64, u32, String)> {
    let mut out = vec![];
    unsafe {
        let Ok(h) = EvtQuery(None, windows::core::w!("System"), pw(&wide(q)), EvtQueryChannelPath.0 | if newest { EvtQueryReverseDirection.0 } else { EvtQueryForwardDirection.0 }) else { return out };
        let mut buf = vec![0u16; 16384];
        'o: loop {
            let mut a = [0isize; 64]; let mut n = 0;
            if EvtNext(h, &mut a[..max.min(64)], 2000, 0, &mut n).is_err() || n == 0 { break; }
            for &e in &a[..n as usize] {
                let e = EVT_HANDLE(e);
                let (mut u, mut c) = (0, 0);
                if EvtRender(None, e, EvtRenderEventXml.0, buf.len() as u32 * 2, Some(buf.as_mut_ptr() as _), &mut u, &mut c).is_ok() { if let Some(x) = parse(&from_wide(&buf)) { out.push(x); } }
                let _ = EvtClose(e);
            }
            if out.len() >= max { break 'o; }
        }
        let _ = EvtClose(h);
    }
    out
}
fn parse(x: &str) -> Option<(i64, u32, String)> {
    let id = x.split("<EventID").nth(1)?.split('>').nth(1)?.split('<').next()?.parse().ok()?;
    let s = x.split("SystemTime=").nth(1)?.get(1..)?.split(['\'', '"']).next()?.to_string();
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<u16>().ok();
    let st = SYSTEMTIME { wYear: n(0, 4)?, wMonth: n(5, 7)?, wDay: n(8, 10)?, wHour: n(11, 13)?, wMinute: n(14, 16)?, wSecond: n(17, 19)?, ..Default::default() };
    let mut f = FILETIME::default();
    unsafe { windows::Win32::System::Time::SystemTimeToFileTime(&st, &mut f).ok()?; }
    Some((local(f), id, s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn takvim() { assert_eq!(date(134774), (1970, 1, 1)); assert_eq!(date(134774 + 20811), (2026, 12, 24)); assert_eq!(day_name(134774 + 20811), "24 Aralık Perşembe"); }
    #[test] fn kayit_gidip_gelir() { let mut d = Day::default(); d.hours[3] = 50; d.hours_on[3] = 60; d.on = 60; d.apps.insert("C:\\a b.exe".into(), Use { name: "A B".into(), front: 5, open: 9 }); assert_eq!(Day::from_text(&d.to_text()), d); }
    #[test] fn uyku_ve_cokme() {
        // açılış 100, uyku 200, uyanış 300 (506/507 çifti etkisiz), çökme (son kayıt 450), açılış 500, şimdi 600
        let ev = [(100, 12), (200, 42), (299, 506), (300, 507), (300, 1), (500, 12)];
        assert_eq!(intervals(&ev, 600, |_| Some(450)), [(100, 200), (300, 450), (500, 600)]);
    }
    #[test] fn gece_yarisi_bolunur() { let mut m: BTreeMap<i64, Day> = [(10, Day::default()), (11, Day::default())].into(); spread(&mut m, &[(11 * DAY - 600, 11 * DAY + 1200)]); assert_eq!((m[&10].on, m[&11].on), (600, 1200)); assert_eq!(m[&10].last, Some(86400)); assert_eq!(m[&11].first, Some(0)); }
    #[test] fn sure_sayimi() {
        let r = Rec { cur: Mutex::new((today(), Day::default())) }; let mut n = HashMap::new();
        for _ in 0..3 { r.tick(5, &mut n, Some("C:\\x\\oyun.exe".into())); } r.tick(5, &mut n, None);
        let c = r.cur.lock().unwrap(); assert_eq!((c.1.used(), c.1.on), (15, 20)); assert_eq!(c.1.apps["C:\\x\\oyun.exe"], Use { name: "oyun".into(), front: 15, open: 0 });
        println!("öndeki uygulama: {:?}", front_app().map(|p| base(&p).to_string()));
    }
    #[test] fn windows_gunlugu_okunur() { let v = power_log(); assert!(!v.is_empty()); assert!(v.iter().all(|x| x.0 < x.1)); assert!(v.windows(2).all(|w| w[0].1 <= w[1].0), "aralıklar çakışmamalı"); }
}
