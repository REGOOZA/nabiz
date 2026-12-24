//! Hızlı arama: kısayolla açılan küçük kutu. Uygulama, dosya ve klasör bulur, "chrome'u kapat" gibi komutları anlar.
//! Dizin tutmaz: diskler yalnız kutu açıkken taranır, kapanınca her şey bırakılır.
use crate::actions;
use crate::app::*;
use crate::gfx::*;
use crate::lang::tl;
use crate::nt::{pw, wide};
use crate::sampler::Key;
use crate::util::fold;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PWSTR;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

/// Kayıtlı kısayol: 0 yok, 1 Alt+Boşluk, 2 Alt+Shift+Boşluk.
pub static HOT: AtomicU8 = AtomicU8::new(0);
pub fn hot_name() -> &'static str { match HOT.load(SeqCst) { 1 => tl("Alt+Boşluk", "Alt+Space"), 2 => tl("Alt+Shift+Boşluk", "Alt+Shift+Space"), _ => "" } }
static GEN: AtomicU32 = AtomicU32::new(0);
pub fn stop() { GEN.fetch_add(1, SeqCst); }

pub struct AppHit { pub name: String, pub low: String, pub path: Arc<str> }
#[derive(Default)]
pub struct Shared { apps: Vec<Arc<AppHit>>, ready: bool, files: Vec<(u32, String, bool)>, gen: u32, busy: bool }
#[derive(Clone)]
pub enum Act { Open(String), Folder(String), Close(Vec<Key>, String), Term(&'static str), Modes, WinSet, Me }
#[derive(Clone)]
pub struct Hit { pub title: String, pub sub: String, pub glyph: &'static str, pub icon: Arc<str>, pub act: Act }
#[derive(Default)]
pub struct Find { pub text: Text, sel: usize, sc: f32, sh: Arc<Mutex<Shared>>, asked: String, typed: Option<Instant> }

/// Eşleşme derecesi: 0 tam başından, 1 kelime başından, 2 içinden. Yazılan her kelime geçmeli.
pub fn rank(low: &str, q: &str) -> Option<u32> {
    if !q.split_whitespace().all(|w| low.contains(w)) { return None; }
    Some(if low.starts_with(q) { 0 } else if low.split([' ', '-', '_', '.', '(']).any(|w| w.starts_with(q)) { 1 } else { 2 })
}
/// "chrome'u kapat", "kapat spotify", "close steam" → kapatılacak ad.
pub fn close_word(q: &str) -> Option<String> {
    let q = q.trim();
    let n = q.strip_suffix(" kapat").or(q.strip_prefix("kapat ")).or(q.strip_prefix("close ")).or(q.strip_prefix("kill "))?;
    let n = n.split(['\'', '’']).next().unwrap_or("").trim();
    (!n.is_empty()).then(|| n.to_string())
}
/// Kesme işareti yazılmadıysa ekini atarak dener: "chromeu" → "chrome".
fn close_match(name: &str, exe: &str, w: &str) -> bool {
    let (n, e) = (fold(name), fold(exe));
    let hit = |w: &str| w.chars().count() >= 2 && (rank(&n, w).is_some_and(|r| r < 2) || e.starts_with(w));
    let mut c = w.to_string();
    for _ in 0..3 { if hit(&c) { return true; } c.pop(); if c.chars().count() < 4 { return false; } }
    false
}
pub fn skip_dir(n: &str) -> bool {
    n.starts_with(['.', '$']) || matches!(n.to_lowercase().as_str(), "windows" | "windows.old" | "program files" | "program files (x86)" | "programdata" | "appdata" | "node_modules" | "library" | "system volume information" | "recovery" | "__pycache__" | "target" | "obj")
}

fn list_apps() -> Vec<Arc<AppHit>> {
    let mut v = vec![];
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let name = |i: &IShellItem, k| i.GetDisplayName(k).ok().map(|p: PWSTR| { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as _)); s });
        if let Ok(f) = SHCreateItemFromParsingName::<_, _, IShellItem>(windows::core::w!("shell:AppsFolder"), None) {
            if let Ok(e) = f.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) {
                loop {
                    let mut a = [None];
                    if e.Next(&mut a, None).is_err() { break; }
                    let Some(i) = a[0].take() else { break };
                    if let (Some(n), Some(id)) = (name(&i, SIGDN_NORMALDISPLAY), name(&i, SIGDN_PARENTRELATIVEPARSING)) {
                        // Yardım sayfası ve internet kısayolları uygulama değildir.
                        if !id.starts_with("http") { v.push(Arc::new(AppHit { low: fold(&n), name: n, path: format!("shell:AppsFolder\\{id}").into() })); }
                    }
                }
            }
        }
        CoUninitialize();
    }
    v.sort_by(|a, b| a.low.cmp(&b.low));
    v
}

/// Her disk ayrı taranır; yavaş disk ötekini bekletmez.
fn roots() -> Vec<Vec<PathBuf>> {
    let me = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default());
    let mut v = vec![vec![crate::desktop(), me.join("Documents"), me.join("Downloads"), me.clone()]];
    unsafe {
        use windows::Win32::Storage::FileSystem::*;
        let m = GetLogicalDrives();
        for i in 0..26 { if m >> i & 1 == 1 { let d = format!("{}:\\", (b'A' + i as u8) as char); if GetDriveTypeW(pw(&wide(&d))) == 3 { v.push(vec![d.into()]); } } }
    }
    v
}
/// Genişlemesine tarar: yakındaki dosyalar önce gelir. Yeni harf yazılınca ya da kutu kapanınca durur.
fn walk(roots: Vec<PathBuf>, q: &str, gen: u32, sh: &Mutex<Shared>) {
    let t = Instant::now();
    let mut seen = std::collections::HashSet::new();
    {
        let mut todo = VecDeque::from(roots);
        while let Some(d) = todo.pop_front() {
            if GEN.load(SeqCst) != gen || t.elapsed() > Duration::from_secs(40) { return; }
            if !seen.insert(d.clone()) { continue; }
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                let Ok(ty) = e.file_type() else { continue };
                if ty.is_symlink() { continue; }
                let dir = ty.is_dir();
                if dir && skip_dir(&n) { continue; }
                if let Some(k) = rank(&fold(&n), q) {
                    let mut s = sh.lock().unwrap();
                    if s.gen != gen { return; }
                    let k = k * 1000 + n.chars().count().min(200) as u32 * 2 + d.components().count() as u32 * 8;
                    let p = e.path().to_string_lossy().into_owned();
                    let at = s.files.partition_point(|x| x.0 <= k);
                    if at < 40 && !s.files.iter().any(|x| x.1 == p) { s.files.insert(at, (k, p, dir)); s.files.truncate(40); }
                }
                if dir { todo.push_back(e.path()); }
            }
        }
    }
}

impl Find {
    pub fn new() -> Self {
        let f = Find::default(); let sh = f.sh.clone();
        std::thread::spawn(move || { let v = list_apps(); let mut s = sh.lock().unwrap(); s.apps = v; s.ready = true; });
        f
    }
    /// Yazmaya ara verilince dosya taramasını başlatır. Dönen: yeniden çizmeye değer bir şey sürüyor.
    fn drive(&mut self, q: &str) -> bool {
        if self.asked != q { self.asked = q.into(); self.typed = Some(Instant::now()); self.sel = 0; self.sc = 0.0; stop(); let mut s = self.sh.lock().unwrap(); s.files.clear(); s.busy = false; }
        if self.typed.is_some_and(|t| t.elapsed() > Duration::from_millis(220)) {
            self.typed = None;
            if q.chars().count() >= 2 && close_word(q).is_none() {
                let gen = GEN.fetch_add(1, SeqCst) + 1;
                { let mut s = self.sh.lock().unwrap(); s.gen = gen; s.busy = true; }
                let (sh, q) = (self.sh.clone(), q.to_string());
                std::thread::spawn(move || {
                    std::thread::scope(|k| for r in roots() { let (q, sh) = (&q, &sh); k.spawn(move || walk(r, q, gen, sh)); });
                    let mut s = sh.lock().unwrap(); if s.gen == gen { s.busy = false; }
                });
            }
        }
        self.typed.is_some() || self.sh.lock().unwrap().busy
    }
}

impl App {
    fn hits(&self, q: &str, sh: &Shared) -> Vec<Hit> {
        let mut v = vec![];
        if q.is_empty() { return v; }
        if let (Some(w), Some(s)) = (close_word(q), &self.snap) {
            for i in crate::modes::all(s).into_iter().filter(|i| close_match(&i.name, &i.exe, &w)).take(6) {
                v.push(Hit { title: lf!("{} uygulamasını kapat", "Close {}", i.name), sub: lf!("{} RAM kullanıyor. Kapatmadan önce sorar", "Using {} of RAM. Asks before closing", crate::util::bytes(i.mem)), glyph: "\u{E711}", icon: i.path.clone(), act: Act::Close(i.keys, i.name) });
            }
            return v;
        }
        let mut a: Vec<_> = sh.apps.iter().filter_map(|a| rank(&a.low, q).map(|k| (k, a.low.len(), a))).collect();
        a.sort_by_key(|x| (x.0, x.1));
        v.extend(a.into_iter().take(6).map(|(_, _, a)| Hit { title: a.name.clone(), sub: tl("Uygulama", "App").into(), glyph: "\u{E737}", icon: a.path.clone(), act: Act::Open(a.path.to_string()) }));
        for (n, sub, g, act) in [
            ("CMD", tl("Komut penceresi", "Command window"), "\u{E756}", Act::Term("cmd.exe")), ("PowerShell", tl("Komut penceresi", "Command window"), "\u{E756}", Act::Term("WindowsPowerShell\\v1.0\\powershell.exe")),
            (tl("Çalışma modları", "Work modes"), crate::lang::app(), "\u{E945}", Act::Modes), (tl("Windows Ayarları", "Windows Settings"), "Windows", "\u{E713}", Act::WinSet), (crate::lang::app(), tl("Görev yöneticisi", "Task manager"), "\u{E9D9}", Act::Me)] {
            if rank(&fold(n), q).is_some_and(|k| k < 2) && !v.iter().any(|h| h.title == n) { v.push(Hit { title: n.into(), sub: sub.into(), glyph: g, icon: "".into(), act }); }
        }
        v.extend(sh.files.iter().map(|(_, p, dir)| { let (d, n) = p.rsplit_once('\\').unwrap_or(("", p)); Hit { title: n.into(), sub: d.into(), glyph: if *dir { "\u{E8B7}" } else { "\u{E7C3}" }, icon: "".into(), act: if *dir { Act::Folder(p.clone()) } else { Act::Open(p.clone()) } } }));
        v
    }
    /// Dönen: seçilen iş ve dosyanın yerini gösterme isteği (Ctrl), kapansın mı, sürüyor mu.
    pub fn find_ui(&mut self, ui: &mut Ui, area: R, f: &mut Find) -> (Option<(Act, bool)>, bool, bool) {
        let t = ui.t;
        ui.g.rect(area, t.panel, 1.0);
        let mut c = area.inset(14.0);
        *ui.focus = 1;
        ui.textbox(1, c.top(44.0), &mut f.text, tl("Uygulama, dosya veya klasör ara. Örnek: chrome'u kapat", "Search apps, files or folders. Example: close chrome"), I_SEARCH);
        c.top(8.0);
        let q = fold(f.text.s.trim());
        let live = f.drive(&q);
        let (v, ready, busy) = { let s = f.sh.lock().unwrap(); (self.hits(&q, &s), s.ready, s.busy) };
        let foot = c.bottom(22.0);
        let msg = if !ready { tl("Uygulamalar okunuyor…", "Reading apps…") } else if busy { tl("Dosyalar aranıyor…", "Searching files…") } else if q.is_empty() { "" } else if v.is_empty() && !live { tl("Bir şey bulunamadı.", "Nothing found.") } else { "" };
        ui.text(foot, msg, St::Small, t.dim);
        ui.g.text(foot, tl("Enter: aç    Ctrl+Enter: klasöründe göster    Esc: kapat", "Enter: open    Ctrl+Enter: show in folder    Esc: close"), St::Small, t.dim, Al::R);
        let n = v.len();
        f.sel = f.sel.min(n.saturating_sub(1));
        const H: f32 = 46.0;
        let mut mv = false;
        if ui.i.key(0x28) && f.sel + 1 < n { f.sel += 1; mv = true; }
        if ui.i.key(0x26) && f.sel > 0 { f.sel -= 1; mv = true; }
        if mv { let y = f.sel as f32 * H; if y < f.sc { f.sc = y; } else if y + H > f.sc + c.h { f.sc = y + H - c.h; } }
        let mut out = None;
        ui.scroll(1, c, n as f32 * H, &mut f.sc);
        ui.g.clip(c); ui.clip = c;
        for (i, h) in v.iter().enumerate() {
            let y = c.y + i as f32 * H - f.sc; if y + H < c.y || y > c.y + c.h { continue; }
            let b = r(c.x, y, c.w - 13.0, H - 2.0);
            if i == f.sel { ui.g.rrect(b, 6.0, t.accent, 0.18); }
            ui.glow(aid(("bul", i)), b, 6.0, 0.6);
            let mut q = b.pad(10.0);
            let ic = q.left(34.0);
            if let Some(im) = self.icon_of(&h.icon) { ui.g.icon(r(ic.x, ic.y + 11.0, 22.0, 22.0), &im); } else { ui.text(ic, h.glyph, St::Icon, t.dim); }
            ui.text(r(q.x, q.y + 3.0, q.w, 21.0), &h.title, St::Body, t.text);
            ui.text(r(q.x, q.y + 22.0, q.w, 18.0), &h.sub, St::Small, t.dim);
            if ui.hover(b) { ui.hand = true; }
            if ui.click(b) { out = Some((h.act.clone(), ui.i.ctrl)); }
        }
        ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
        ui.g.border(area, 0.0, t.line);
        if ui.i.key(0x0D) { if let Some(h) = v.get(f.sel) { out = Some((h.act.clone(), ui.i.ctrl)); } }
        (out, ui.i.key(0x1B), live || !ready)
    }
    /// Dönen: ana pencere öne gelsin mi.
    pub fn find_run(&mut self, a: Act, reveal: bool) -> bool {
        match a {
            Act::Close(k, n) => { self.ask_end(k, n); return true; }
            Act::Modes => { self.open_modes(); return true; }
            Act::Me => return true,
            Act::Term(e) => { let adm = self.admin; self.bus.run(move |b| if !actions::terminal(e, false, adm) { b.toast(tl("Komut penceresi açılmadı.", "The command window did not open."), false); }); }
            Act::WinSet => { self.bus.run(|_| { actions::tool(2); }); }
            Act::Open(p) | Act::Folder(p) => {
                let adm = self.admin;
                self.bus.run(move |b| {
                    let app = p.starts_with("shell:");
                    let ok = if reveal && !app { actions::reveal(&p); true } else if app || adm { actions::shell("open", &actions::explorer(), &format!("\"{p}\"")) } else { actions::shell("open", &p, "") };
                    if !ok { b.toast(lf!("Açılamadı: {p}", "Could not open: {p}"), false); }
                });
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn kapat_komutu() {
        for q in ["chrome'u kapat", "kapat chrome", "close chrome", "chrome’u kapat"] { assert_eq!(close_word(&fold(q)).as_deref(), Some("chrome")); }
        assert_eq!(close_word("kapat"), None); assert_eq!(close_word("kapatici"), None);
        assert!(close_match("Google Chrome", "chrome.exe", "chromeu") && close_match("Spotify", "spotify.exe", "spotifyi") && close_match("Steam", "steam.exe", "steam"));
        assert!(!close_match("Steam", "steam.exe", "st'") && !close_match("Google Chrome", "chrome.exe", "spotify"));
    }
    #[test] fn siralama() { assert_eq!((rank("google chrome", "chr"), rank("chrome", "chr"), rank("xchr", "chr"), rank("a", "chr")), (Some(1), Some(0), Some(2), None)); assert!(rank("rapor 2026 son.docx", "rapor son").is_some()); }
    #[test] fn uygulamalar_okunur() { let v = list_apps(); assert!(v.len() > 5, "{}", v.len()); assert!(v.iter().all(|a| a.path.starts_with("shell:AppsFolder\\") && !a.name.is_empty())); }
    #[test] fn dosya_bulur_ve_durur() {
        let d = std::env::temp_dir().join(format!("nabiz-bul-{}", std::process::id()));
        std::fs::create_dir_all(d.join("alt")).unwrap(); std::fs::create_dir_all(d.join("node_modules")).unwrap();
        for p in ["alt/Özel Rapor.txt", "rapor.txt", "node_modules/rapor.txt"] { std::fs::write(d.join(p), "x").unwrap(); }
        let sh = Mutex::new(Shared::default()); let g = GEN.load(SeqCst); sh.lock().unwrap().gen = g;
        walk(vec![d.clone()], "rapor", g, &sh);
        let n: Vec<String> = sh.lock().unwrap().files.iter().map(|f| f.1.rsplit('\\').next().unwrap().to_string()).collect();
        assert_eq!(n, ["rapor.txt", "Özel Rapor.txt"]);
        sh.lock().unwrap().files.clear(); walk(vec![d.clone()], "rapor", g.wrapping_sub(1), &sh); assert!(sh.lock().unwrap().files.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
