//! Uyuyan uygulamalar: seçilen uygulamalara bir süre bakılmazsa dondurulur, RAM'leri boşalır; dönülünce hemen uyanırlar.
//! Dondurma, Windows'un tutamaca bağlı yöntemiyle yapılır: Nabız kapansa da çökse de hepsi kendiliğinden uyanır.
use crate::app::{Bus, Msg};
use crate::lang::tl;
use crate::nt::*;
use crate::sampler::{net_bytes, window_pid, Key, Shared, Snapshot};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{s, w, Interface};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Opts { pub on: bool, pub mins: u32, pub apps: Vec<String> }
/// Uyutulan süreçlerin tutamaçları. Kapandıkları an süreç sürer.
struct Hold(Vec<usize>);
impl Drop for Hold { fn drop(&mut self) { for h in &self.0 { unsafe { let _ = CloseHandle(HANDLE(*h as _)); } } } }
pub struct Down { pub exe: String, pub mem: u64, keys: Vec<Key>, _hold: Hold }
pub struct Sleep { pub opts: Mutex<Opts>, pub down: Mutex<Vec<Down>>, last: Mutex<HashMap<String, Instant>> }

type Make = unsafe extern "system" fn(*mut HANDLE, u32, *const u8, HANDLE, u64) -> i32;
type Change = unsafe extern "system" fn(HANDLE, HANDLE, i32, *const u8, usize, u64) -> i32;
fn calls() -> Option<(Make, Change)> {
    unsafe {
        let m = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        Some((std::mem::transmute::<unsafe extern "system" fn() -> isize, Make>(GetProcAddress(m, s!("NtCreateProcessStateChange"))?), std::mem::transmute::<unsafe extern "system" fn() -> isize, Change>(GetProcAddress(m, s!("NtChangeProcessState"))?)))
    }
}
/// Eski Windows'larda bu yöntem yok; o zaman özellik hiç çalışmaz.
pub fn able() -> bool { calls().is_some() }
/// Hepsi birden ya da hiçbiri: biri dondurulamazsa öncekiler bırakılır.
fn hold(keys: &[Key]) -> Option<Hold> {
    let (make, change) = calls()?;
    let mut v = Hold(vec![]);
    for k in keys {
        let Ok(h) = open(k.0, PROCESS_SUSPEND_RESUME | PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION) else { if crate::actions::alive(*k) { return None; } continue };
        if create_time(h.0) != Some(k.1) { continue; }
        unsafe {
            let mut c = HANDLE::default();
            if make(&mut c, 0x1F0001, std::ptr::null(), h.0, 0) < 0 { return None; }
            v.0.push(c.0 as usize);
            if change(c, h.0, 0, std::ptr::null(), 0, 0) < 0 { return None; }
        }
    }
    (!v.0.is_empty()).then_some(v)
}

fn class(h: HWND) -> String { let mut b = [0u16; 80]; let n = unsafe { GetClassNameW(h, &mut b) }; String::from_utf16_lossy(&b[..n.max(0) as usize]) }
/// Kullanıcı uygulama değiştirmek üzere mi: fare görev çubuğunda, Alt+Tab ya da Başlat açık.
fn switching() -> bool {
    unsafe {
        let down = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) < 0;
        if down(VK_LWIN) || down(VK_RWIN) || (down(VK_MENU) && down(VK_TAB)) { return true; }
        let shell = |c: &str| matches!(c, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" | "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame" | "TaskListThumbnailWnd" | "Windows.UI.Core.CoreWindow");
        if shell(&class(GetForegroundWindow())) { return true; }
        let mut p = POINT::default();
        GetCursorPos(&mut p).is_ok() && shell(&class(GetAncestor(WindowFromPoint(p), GA_ROOT)))
    }
}
/// Bu süreçlerden biri ses çalıyor ya da mikrofonu dinliyor mu? Okunamazsa "evet" sayılır: emin olmadan uyutulmaz.
fn audio(keys: &[Key]) -> bool {
    let look = || -> windows::core::Result<bool> {
        unsafe {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let d = e.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
            for i in 0..d.GetCount()? {
                let m: IAudioSessionManager2 = d.Item(i)?.Activate(CLSCTX_ALL, None)?;
                let l = m.GetSessionEnumerator()?;
                for j in 0..l.GetCount()? {
                    let c = l.GetSession(j)?;
                    if c.GetState()? != AudioSessionStateActive { continue; }
                    let c: IAudioSessionControl2 = c.cast()?;
                    if c.GetProcessId().is_ok_and(|p| keys.iter().any(|k| k.0 == p)) { return Ok(true); }
                }
            }
            Ok(false)
        }
    };
    look().unwrap_or(true)
}

impl Sleep {
    pub fn start(opts: Opts, sh: Arc<Shared>, bus: Bus) -> Arc<Sleep> {
        let s = Arc::new(Sleep { opts: Mutex::new(opts), down: Default::default(), last: Default::default() });
        let q = s.clone();
        std::thread::spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            let mut net: HashMap<Key, u64> = HashMap::new(); let mut at = Instant::now();
            loop {
                let busy = !q.down.lock().unwrap().is_empty();
                std::thread::sleep(Duration::from_millis(if busy { 60 } else { 1000 }));
                if busy { q.watch(&bus); }
                let gap = at.elapsed();
                if gap.as_secs() >= 5 {
                    at = Instant::now();
                    if q.opts.lock().unwrap().on { let s = sh.snap.lock().unwrap().clone(); if let Some(s) = s { q.check(&s, &mut net, gap.as_secs_f64(), &bus); } } else { q.wake(|_| true, &bus); net.clear(); q.last.lock().unwrap().clear(); }
                }
            }
        });
        s
    }
    /// Uyananların bir daha uyuması için süre baştan başlar.
    fn wake(&self, f: impl Fn(&Down) -> bool, bus: &Bus) {
        let gone: Vec<Down> = self.down.lock().unwrap().extract_if(.., |d| f(d)).collect();
        if gone.is_empty() { return; }
        let mut l = self.last.lock().unwrap(); for d in &gone { l.insert(d.exe.clone(), Instant::now()); } drop(l);
        drop(gone); bus.send(Msg::Slept);
    }
    pub fn wake_all(&self) { let v = std::mem::take(&mut *self.down.lock().unwrap()); let mut l = self.last.lock().unwrap(); for d in &v { l.insert(d.exe.clone(), Instant::now()); } }
    pub fn wake_exe(&self, exe: &str) { self.down.lock().unwrap().retain(|d| d.exe != exe); self.last.lock().unwrap().insert(exe.into(), Instant::now()); }
    pub fn wake_keys(&self, keys: &[Key]) { self.down.lock().unwrap().retain(|d| !d.keys.iter().any(|k| keys.contains(k))); }
    fn watch(&self, bus: &Bus) {
        if switching() {
            // Yalnız görev çubuğuna uğrandıysa 2 dakika sonra yeniden uyuyabilir.
            let lim = Duration::from_secs(self.opts.lock().unwrap().mins as u64 * 60);
            let v: Vec<String> = self.down.lock().unwrap().iter().map(|d| d.exe.clone()).collect();
            self.wake(|_| true, bus);
            if let Some(t) = Instant::now().checked_sub(lim.saturating_sub(Duration::from_secs(120))) { let mut l = self.last.lock().unwrap(); for e in v { l.insert(e, t); } }
            return;
        }
        let f = unsafe { window_pid(GetForegroundWindow()) };
        if self.down.lock().unwrap().iter().any(|d| d.keys.iter().any(|k| k.0 == f)) { self.wake(|d| d.keys.iter().any(|k| k.0 == f), bus); }
    }
    fn check(&self, s: &Snapshot, net: &mut HashMap<Key, u64>, gap: f64, bus: &Bus) {
        let (mins, apps) = { let o = self.opts.lock().unwrap(); (o.mins, o.apps.clone()) };
        let all = crate::modes::all(s);
        // Kapanan, listeden çıkarılan ya da ikinci kez açılan uygulama bekletilmez.
        self.wake(|d| !apps.contains(&d.exe) || !d.keys.iter().any(|k| crate::actions::alive(*k)) || all.iter().any(|a| a.exe == d.exe && a.keys.iter().any(|k| !d.keys.contains(k) && crate::actions::alive(*k))), bus);
        let front = unsafe { window_pid(GetForegroundWindow()) };
        let mut seen = HashMap::new();
        for a in all.iter().filter(|a| apps.contains(&a.exe)) {
            if self.down.lock().unwrap().iter().any(|d| d.exe == a.exe) { continue; }
            let mut sum = 0;
            for k in &a.keys { if let Some(n) = net_bytes(k.0) { sum += n.saturating_sub(*net.get(k).unwrap_or(&n)); seen.insert(*k, n); } }
            let ps: Vec<_> = s.procs.iter().filter(|p| a.keys.contains(&p.key())).collect();
            let work = used(a.keys.iter().any(|k| k.0 == front), sum as f64 / gap, ps.iter().map(|p| p.cpu).sum(), ps.iter().map(|p| p.io).sum());
            let mut l = self.last.lock().unwrap(); let t = l.entry(a.exe.clone()).or_insert_with(Instant::now);
            if work { *t = Instant::now(); continue; }
            if t.elapsed().as_secs() < mins as u64 * 60 { continue; }
            *t = Instant::now(); drop(l);
            if audio(&a.keys) { continue; }
            let Some(h) = hold(&a.keys) else { continue };
            self.down.lock().unwrap().push(Down { exe: a.exe.clone(), mem: a.mem, keys: a.keys.clone(), _hold: h });
            crate::mem::trim(&a.keys); bus.send(Msg::Slept);
        }
        *net = seen;
    }
}
/// Önde, indiriyor (50 KB/sn üstü), hesap yapıyor ya da diske yazıyorsa kullanılıyor demektir.
fn used(front: bool, net: f64, cpu: f32, io: u64) -> bool { front || net > 50_000.0 || cpu > 4.0 || io > 1 << 20 }

/// Seçim penceresinin başlığı altındaki açıklama.
pub fn about() -> &'static str { tl("İşaretlediklerin, bakmadığın sürece donar ve RAM'i boşalır. Dönünce hemen uyanır. Müzik çalan ya da indiren uyutulmaz. Uyurken bildirim gelmez.", "Ticked apps freeze while you are not using them and free their RAM. They wake as soon as you return. Apps playing sound or downloading stay awake. No notifications while asleep.") }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn calisan_uyutulmaz() { assert!(used(true, 0.0, 0.0, 0) && used(false, 9e4, 0.0, 0) && used(false, 0.0, 9.0, 0) && used(false, 0.0, 0.0, 9 << 20) && !used(false, 2000.0, 0.3, 5000)); }
    #[test] fn donar_ve_kendiliginden_uyanir() {
        // Kendi açtığımız küçük süreç: işlemciyi kullandıkça süresi artar.
        let mut c = std::process::Command::new("powershell").args(["-NoProfile", "-Command", "while($true){$x=1}"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let h = open(c.id(), PROCESS_QUERY_LIMITED_INFORMATION).unwrap(); let k = (c.id(), create_time(h.0).unwrap());
        let cpu = || { let mut t = [FILETIME::default(); 4]; let [a, b, x, y] = &mut t; unsafe { GetProcessTimes(h.0, a, b, x, y).unwrap(); } (y.dwHighDateTime as u64) << 32 | y.dwLowDateTime as u64 };
        let grow = |ms| { let a = cpu(); std::thread::sleep(Duration::from_millis(ms)); cpu() > a };
        std::thread::sleep(Duration::from_millis(1500)); let run = grow(600);
        let q = hold(&[k]); std::thread::sleep(Duration::from_millis(200)); let froze = !grow(600);
        let ok = q.is_some(); drop(q); let back = grow(800);
        let _ = c.kill(); let _ = c.wait();
        assert!(run && ok && froze && back, "{run} {ok} {froze} {back}");
        assert!(hold(&[(k.0, k.1 + 1)]).is_none());
    }
    #[test] fn ses_okunur() { unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); } let _ = audio(&[(0, 0)]); }
}
