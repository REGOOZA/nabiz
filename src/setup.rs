//! Kurulum ve kaldırma ekranı. Aynı exe "Nabiz-Kur.exe" adıyla açılınca kurulum olur.
use crate::gfx::*;
use crate::lang::tl;
use crate::nt::{self, pw, wide};
use crate::{services, util};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Deneme kurulumu: gerçek kısayol, kayıt ve çalışan Nabız'a dokunmaz.
fn trial() -> bool { std::env::var_os("NABIZ_KUR_DENE").is_some() }
pub fn tag() -> &'static str { if trial() { "NabizDeneme" } else { "Nabiz" } }
fn shown() -> String { if trial() { format!("{} Deneme", crate::lang::app()) } else { crate::lang::app().into() } }
fn unkey() -> String { format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}", tag()) }

#[derive(Clone, Copy, PartialEq)]
pub enum Kind2 { Install, Remove }
pub fn wanted(a: &[String]) -> Option<Kind2> {
    if a.iter().any(|x| x == "--kaldir") { return Some(Kind2::Remove); }
    let n = std::env::current_exe().ok()?.file_stem()?.to_string_lossy().to_lowercase();
    (a.iter().any(|x| x == "--kur") || is_setup_name(&n)).then_some(Kind2::Install)
}
/// "Nabiz-Kur", "Nabiz-Kur (1)", "nabiz-setup" kurulumdur; "nabiz" değildir.
fn is_setup_name(n: &str) -> bool { n.split(|c: char| !c.is_alphanumeric()).any(|w| w == "kur" || w == "setup") }

#[derive(Clone)]
struct Opt { auto: bool, desk: bool, menu: bool, guard: bool, find: bool, clip: bool, wipe: bool, dir: PathBuf }
#[derive(Clone)]
enum Step { Ask, Work(&'static str), Done(Vec<String>), Fail(String) }

fn known(id: *const windows::core::GUID) -> PathBuf { unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().map(|p| { let s = nt::from_pw(p); CoTaskMemFree(Some(p.0 as _)); s.into() }).unwrap_or_default() } }
/// Seçilen klasörün içine kendi klasörünü açar; başka dosyaların arasına dağılmaz.
fn own_dir(p: &Path) -> PathBuf { if p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("nabiz")) { p.into() } else { p.join("Nabiz") } }

/// Bu klasördeki Nabız açıksa kapanmasını ister. Gerçek kurulumda başka klasördeki kopya da kapanır, çünkü aynı anda tek Nabız çalışır.
fn close_running(dir: &Path) -> bool {
    let want = dir.join("nabiz.exe").to_string_lossy().to_lowercase();
    for i in 0..60 {
        let mut hs = vec![];
        unsafe {
            let mut h = None;
            while let Ok(x) = FindWindowExW(None, h, crate::CLASS, None) { let mut p = 0; GetWindowThreadProcessId(x, Some(&mut p)); if !trial() || crate::sampler::exe_path(p).is_some_and(|e| e.to_lowercase() == want) { hs.push(x); } h = Some(x); }
        }
        if hs.is_empty() { std::thread::sleep(Duration::from_millis(if i > 0 { 600 } else { 0 })); return true; }
        if i == 0 { for x in hs { unsafe { let _ = PostMessageW(Some(x), crate::WM_EXIT, WPARAM(0), LPARAM(0)); } } }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}
fn shortcut(at: &Path, exe: &Path) -> windows::core::Result<()> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(pw(&wide(&exe.to_string_lossy())))?;
        l.SetWorkingDirectory(pw(&wide(&exe.parent().unwrap().to_string_lossy())))?;
        l.SetDescription(pw(&wide(tl("Görev yöneticisi", "Task manager"))))?;
        l.cast::<IPersistFile>()?.Save(pw(&wide(&at.to_string_lossy())), true)
    }
}
fn links() -> [PathBuf; 2] { links_of(&shown()) }
fn links_of(n: &str) -> [PathBuf; 2] { let n = format!("{n}.lnk"); [known(&FOLDERID_Programs).join(&n), known(&FOLDERID_Desktop).join(&n)] }
fn put(name: PCWSTR, v: &str) -> windows::core::Result<()> { let d = wide(v); unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, pw(&wide(&unkey())), name, REG_SZ.0, Some(d.as_ptr() as _), d.len() as u32 * 2).ok() } }
fn child(exe: &Path, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(exe).args(args).creation_flags(0x0800_0000).status().is_ok_and(|s| s.success())
}

fn install(o: &Opt, say: &dyn Fn(&'static str)) -> Result<Vec<String>, String> {
    let mut note = vec![];
    let exe = o.dir.join("nabiz.exe");
    say(tl("Açık Nabız kapatılıyor…", "Closing the running Pulse…"));
    if !close_running(&o.dir) { return Err(tl("Açık olan Nabız kapanmadı. Saatin yanındaki simgesine sağ tıklayıp \"Tamamen çık\" de, sonra tekrar dene.", "The running Pulse did not close. Right-click its icon next to the clock, choose \"Quit\", then try again.").into()); }
    say(tl("Dosyalar kopyalanıyor…", "Copying files…"));
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let io = |e: std::io::Error| lf!("{} klasörüne yazılamadı: {e}", "Could not write to {}: {e}", o.dir.display());
    std::fs::create_dir_all(&o.dir).map_err(io)?;
    if me != exe {
        let tmp = o.dir.join("nabiz.yeni");
        std::fs::write(&tmp, std::fs::read(&me).map_err(io)?).map_err(io)?;
        std::fs::rename(&tmp, &exe).map_err(|e| { let _ = std::fs::remove_file(&tmp); io(e) })?;
    }
    // Eski ayarlar korunur, yalnız burada sorulanlar değişir.
    let ini = o.dir.join("nabiz.ini");
    let mut s = util::Settings::load_from(&ini); s.guard = o.guard; s.find = o.find; s.clip = o.clip; s.save_to(&ini);
    say(tl("Kısayollar ekleniyor…", "Adding shortcuts…"));
    let [start, desk] = links();
    if let Err(e) = shortcut(&start, &exe) { note.push(lf!("Başlat menüsüne eklenemedi: {}", "Not added to the Start menu: {}", nt::err_text(&e))); }
    if o.desk { if let Err(e) = shortcut(&desk, &exe) { note.push(lf!("Masaüstüne eklenemedi: {}", "Not added to the desktop: {}", nt::err_text(&e))); } }
    let kb = std::fs::metadata(&exe).map(|m| m.len() / 1024).unwrap_or(0) as u32;
    let q = exe.display().to_string();
    let r = put(w!("DisplayName"), &shown()).and_then(|_| put(w!("DisplayIcon"), &q)).and_then(|_| put(w!("DisplayVersion"), env!("CARGO_PKG_VERSION"))).and_then(|_| put(w!("InstallLocation"), &o.dir.to_string_lossy())).and_then(|_| put(w!("UninstallString"), &format!("\"{q}\" --kaldir")));
    if let Err(e) = r { note.push(lf!("Windows'un uygulama listesine eklenemedi: {}", "Not added to the Windows app list: {}", nt::err_text(&e))); }
    unsafe { for (n, v) in [(w!("EstimatedSize"), kb), (w!("NoModify"), 1), (w!("NoRepair"), 1)] { let _ = RegSetKeyValueW(HKEY_CURRENT_USER, pw(&wide(&unkey())), n, REG_DWORD.0, Some(&v as *const u32 as _), 4); } }
    if !child(&exe, &["--ayarla", if o.auto { "1" } else { "0" }, if o.menu { "1" } else { "0" }]) { note.push(tl("Windows ile başlatma ayarlanamadı. Nabız'ın Ayarlar sayfasından açabilirsin.", "Could not set start with Windows. You can turn it on in Settings.").into()); }
    Ok(note)
}
/// Yalnız Nabız'ın kendi dosyalarını siler; klasörde başka bir şey varsa klasör kalır.
fn wipe(dir: &Path, data: bool) -> std::io::Result<()> {
    let gone = |r: std::io::Result<()>| match r { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) };
    gone(std::fs::remove_file(dir.join("nabiz.exe")))?;
    if data { for f in ["nabiz.ini", "koruma.txt", "internet.txt"] { gone(std::fs::remove_file(dir.join(f)))?; } for f in ["gecmis", "pano"] { gone(std::fs::remove_dir_all(dir.join(f)))?; } }
    let _ = std::fs::remove_dir(dir);
    Ok(())
}
fn remove(o: &Opt, say: &dyn Fn(&'static str)) -> Result<Vec<String>, String> {
    let exe = o.dir.join("nabiz.exe");
    // Yanlış klasör verilirse hiçbir şeye dokunma.
    if !exe.is_file() { return Err(tl("Bu klasörde Nabız bulunamadı.", "Pulse was not found in this folder.").into()); }
    let mut note = vec![];
    say(tl("Nabız kapatılıyor…", "Closing Pulse…"));
    if !close_running(&o.dir) { return Err(tl("Açık olan Nabız kapanmadı. Saatin yanındaki simgesinden \"Tamamen çık\" de, sonra tekrar dene.", "The running Pulse did not close. Quit it from its icon next to the clock, then try again.").into()); }
    say(tl("Kaldırılıyor…", "Removing…"));
    child(&exe, &["--ayarla", "0", "0"]);
    // Kurulumdan sonra Windows'un dili değişmiş olabilir, iki ad da silinir.
    for n in ["Nabız", "Pulse"] { for l in links_of(&if trial() { format!("{n} Deneme") } else { n.into() }) { let _ = std::fs::remove_file(l); } }
    let mut last = Ok(());
    for _ in 0..20 { last = wipe(&o.dir, o.wipe); if last.is_ok() { break; } std::thread::sleep(Duration::from_millis(150)); }
    last.map_err(|e| lf!("Dosyalar silinemedi: {e}", "Could not delete the files: {e}"))?;
    unsafe { let _ = RegDeleteTreeW(HKEY_CURRENT_USER, pw(&wide(&unkey()))); }
    if !o.wipe && o.dir.exists() { note.push(lf!("Geçmiş kayıtların ve ayarların duruyor: {}", "Your history and settings are still in: {}", o.dir.display())); }
    Ok(note)
}

fn pick(h: HWND, cur: &Path) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        if let Some(p) = cur.parent().filter(|p| p.is_dir()) { if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(pw(&wide(&p.to_string_lossy())), None) { let _ = d.SetFolder(&i); } }
        d.Show(Some(h)).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok(); CoTaskMemFree(Some(p.0 as _));
        s.map(|s| own_dir(Path::new(&s)))
    }
}

struct Set { g: Gfx, i: Input, focus: u32, drag: Option<(u32, f32)>, cur: PCWSTR, kind: Kind2, o: Opt, st: Arc<Mutex<Step>>, close: bool, choose: bool }
thread_local! { static S: RefCell<Option<Set>> = const { RefCell::new(None) }; }

impl Set {
    fn go(&self) {
        let (o, st, k) = (self.o.clone(), self.st.clone(), self.kind);
        *st.lock().unwrap() = Step::Work("");
        std::thread::spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
            let say = |s: &'static str| *st.lock().unwrap() = Step::Work(s);
            let r = if k == Kind2::Install { install(&o, &say) } else { remove(&o, &say) };
            *st.lock().unwrap() = match r { Ok(n) => Step::Done(n), Err(e) => Step::Fail(e) };
        });
    }
}
fn draw(ui: &mut Ui, a: R, kind: Kind2, o: &mut Opt, st: Step) -> (bool, bool, bool, bool) {
    let t = ui.t;
    let (mut go, mut close, mut choose, mut open) = (false, false, false, false);
    let ins = kind == Kind2::Install;
    let mut c = a.inset(26.0);
    let hd = c.top(50.0);
    ui.g.graph(r(hd.x, hd.y + 6.0, 34.0, 30.0), &[30.0, 30.0, 95.0, 5.0, 55.0, 30.0, 30.0], 7, 100.0, t.accent, 2.6);
    ui.text(r(hd.x + 48.0, hd.y, hd.w - 48.0, 26.0), if ins { tl("Nabız kurulumu", "Pulse setup") } else { tl("Nabız kaldırılıyor", "Remove Pulse") }, St::Title, t.text);
    ui.text(r(hd.x + 48.0, hd.y + 25.0, hd.w - 48.0, 20.0), tl("Hafif ve hızlı görev yöneticisi", "Light and fast task manager"), St::Small, t.dim);
    let mut f = c.bottom(36.0); c.bottom(12.0); c.top(8.0);
    match st {
        Step::Ask => {
            let mut row = |ui: &mut Ui, on: &mut bool, n: &str, d: &str| {
                let x = c.top(46.0); let mut q = x;
                let ck = q.left(34.0);
                if ui.hover(x) { ui.hand = true; ui.g.rrect(r(x.x - 8.0, x.y, x.w + 16.0, x.h - 2.0), 6.0, t.raise, 0.45); }
                ui.check(r(ck.x, x.y - 1.0, ck.w, x.h), *on, "");
                ui.text(r(q.x, q.y + 3.0, q.w, 21.0), n, St::Body, t.text); ui.text(r(q.x, q.y + 22.0, q.w, 18.0), d, St::Small, t.dim);
                if ui.click(x) { *on = !*on; }
            };
            if ins {
                row(ui, &mut o.auto, tl("Windows açılınca kendiliğinden başlasın", "Start with Windows"), tl("Pencere açmadan, saatin yanında bekler", "Waits next to the clock without opening a window"));
                row(ui, &mut o.desk, tl("Masaüstüne kısayol koy", "Add a desktop shortcut"), tl("Başlat menüsüne her durumda eklenir", "It is always added to the Start menu"));
                row(ui, &mut o.guard, tl("Donma koruması", "Freeze protection"), tl("Bilgisayarı donduracak uygulamayı duraklatıp sana sorar", "Pauses an app that is about to freeze the PC and asks you"));
                row(ui, &mut o.find, tl("Hızlı arama", "Quick search"), tl("Alt+Boşluk ile uygulama, dosya ve klasör bulur", "Finds apps, files and folders with Alt+Space"));
                row(ui, &mut o.clip, tl("Pano geçmişi", "Clipboard history"), tl("Kopyaladıkların şifreli saklanır, Ctrl+Alt+V ile açılır", "Keeps what you copy, encrypted. Ctrl+Alt+V opens it"));
                row(ui, &mut o.menu, tl("Sağ tık menüsüne \"Bunu kim kullanıyor?\" ekle", "Add \"Who is using this?\" to the right-click menu"), tl("Silinemeyen dosyayı hangi uygulamanın tuttuğunu gösterir", "Shows which app is holding a file you cannot delete"));
                c.top(8.0);
                let mut q = c.top(34.0);
                if ui.rbutton(&mut q, "", tl("Değiştir", "Change"), Kind::Plain) { choose = true; }
                ui.text(q, &lf!("Klasör: {}", "Folder: {}", o.dir.display()), St::Small, t.dim);
                if ui.rbutton(&mut f, "", tl("Kur", "Install"), Kind::Primary) || ui.i.key(0x0D) { go = true; }
            } else {
                ui.g.para(c.top(44.0), tl("Nabız bilgisayarından kaldırılacak. Kısayolları ve Windows ile başlaması da silinir.", "Pulse will be removed from this PC, along with its shortcuts and startup entry."), St::Body, t.text);
                let mut row = |ui: &mut Ui, on: &mut bool, n: &str, d: &str| { let x = c.top(46.0); if ui.hover(x) { ui.hand = true; } ui.check(r(x.x, x.y - 1.0, 34.0, x.h), *on, ""); ui.text(r(x.x + 34.0, x.y + 3.0, x.w - 34.0, 21.0), n, St::Body, t.text); ui.text(r(x.x + 34.0, x.y + 22.0, x.w - 34.0, 18.0), d, St::Small, t.dim); if ui.click(x) { *on = !*on; } };
                row(ui, &mut o.wipe, tl("Geçmiş kayıtlarımı ve ayarlarımı da sil", "Also delete my history and settings"), tl("Geri getirilemez", "This cannot be undone"));
                if ui.rbutton(&mut f, "", tl("Kaldır", "Remove"), Kind::Danger) { go = true; }
            }
            if ui.rbutton(&mut f, "", tl("Vazgeç", "Cancel"), Kind::Plain) || ui.i.key(0x1B) { close = true; }
        }
        Step::Work(s) => { ui.g.text(c, s, St::Body, t.dim, Al::C); }
        Step::Done(n) => {
            ui.text(c.top(30.0), if ins { tl("Kurulum tamam.", "Setup is complete.") } else { tl("Nabız kaldırıldı.", "Pulse was removed.") }, St::Bold, t.accent);
            if ins { ui.g.para(c.top(44.0), tl("Pencereyi kapatsan da Nabız saatin yanında çalışır. Tamamen kapatmak için simgesine sağ tıkla.", "Pulse keeps running next to the clock when you close its window. Right-click its icon to quit."), St::Body, t.text); }
            for s in n { ui.g.para(c.top(44.0), &s, St::Body, t.amber); }
            if ins { if ui.rbutton(&mut f, "", tl("Nabız'ı aç", "Open Pulse"), Kind::Primary) || ui.i.key(0x0D) { open = true; close = true; } }
            if ui.rbutton(&mut f, "", tl("Kapat", "Close"), Kind::Plain) || ui.i.key(0x1B) { close = true; }
        }
        Step::Fail(e) => {
            ui.text(c.top(30.0), tl("Tamamlanamadı", "Could not finish"), St::Bold, t.red);
            ui.g.para(c.top(110.0), &e, St::Body, t.text);
            if ui.rbutton(&mut f, "", tl("Tekrar dene", "Try again"), Kind::Primary) { go = true; }
            if ui.rbutton(&mut f, "", tl("Kapat", "Close"), Kind::Plain) || ui.i.key(0x1B) { close = true; }
        }
    }
    (go, close, choose, open)
}
fn paint(h: HWND) -> bool {
    S.with(|x| {
        let Ok(mut x) = x.try_borrow_mut() else { return false };
        let Some(s) = x.as_mut() else { return false };
        let mut rc = RECT::default(); unsafe { let _ = GetClientRect(h, &mut rc); }
        let dpi = unsafe { GetDpiForWindow(h) } as f32; let k = dpi / 96.0;
        if s.g.begin(h, (rc.right.max(1) as u32, rc.bottom.max(1) as u32), dpi, DARK.panel).is_err() { s.g.trim(); return false; }
        let st = s.st.lock().unwrap().clone(); let live = matches!(st, Step::Work(_));
        let mut ui = Ui { g: &mut s.g, i: &s.i, t: DARK, live: true, focus: &mut s.focus, hand: false, ibeam: false, tip: None, drag: &mut s.drag, clip: r(0.0, 0.0, 1e6, 1e6) };
        let (go, close, choose, open) = draw(&mut ui, r(0.0, 0.0, rc.right as f32 / k, rc.bottom as f32 / k), s.kind, &mut s.o, st);
        s.cur = if ui.hand { IDC_HAND } else { IDC_ARROW };
        s.g.end(); s.i.once_done();
        if go { s.go(); }
        if open { let _ = std::process::Command::new(s.o.dir.join("nabiz.exe")).current_dir(&s.o.dir).spawn(); }
        s.close |= close; s.choose |= choose;
        s.g.moving || live || go
    })
}
extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let with = |f: &mut dyn FnMut(&mut Set)| S.with(|x| if let Ok(mut b) = x.try_borrow_mut() { if let Some(p) = b.as_mut() { f(p); } });
        let redraw = || { let _ = InvalidateRect(Some(h), None, false); };
        let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
        let at = ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k);
        match m {
            WM_PAINT => {
                let mv = paint(h); let _ = ValidateRect(Some(h), None);
                let (mut close, mut choose, mut dir) = (false, false, PathBuf::new());
                with(&mut |s| { close = s.close; choose = std::mem::take(&mut s.choose); dir = s.o.dir.clone(); });
                if close { let _ = DestroyWindow(h); return LRESULT(0); }
                if choose { if let Some(d) = pick(h, &dir) { with(&mut |s| s.o.dir = d.clone()); } redraw(); }
                if mv { SetTimer(Some(h), 1, 15, None); } else { let _ = KillTimer(Some(h), 1); }
                LRESULT(0)
            }
            WM_TIMER => { redraw(); LRESULT(0) }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEMOVE => { with(&mut |s| s.i.m = at); redraw(); LRESULT(0) }
            WM_LBUTTONDOWN => { with(&mut |s| { s.i.m = at; s.i.press = at; s.i.down = true; s.i.pressed = true; }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_LBUTTONUP => { with(&mut |s| { s.i.m = at; s.i.down = false; s.i.released = true; }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_KEYDOWN => { with(&mut |s| s.i.keys.push(wp.0 as u16)); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_SETCURSOR if lp.0 & 0xFFFF == HTCLIENT as isize => { let mut c = IDC_ARROW; with(&mut |s| c = s.cur); if let Ok(c) = LoadCursorW(None, c) { SetCursor(Some(c)); } LRESULT(1) }
            // İş sürerken yarıda bırakılmaz.
            WM_CLOSE => { let mut busy = false; with(&mut |s| busy = matches!(*s.st.lock().unwrap(), Step::Work(_))); if !busy { let _ = DestroyWindow(h); } LRESULT(0) }
            WM_DESTROY => { PostQuitMessage(0); LRESULT(0) }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}
/// Kaldırırken kendi dosyasını silebilsin diye geçici klasördeki kopyadan çalışır.
fn from_temp(a: &[String]) -> Option<PathBuf> {
    if let Some(i) = a.iter().position(|x| x == "--yer") { return a.get(i + 1).map(PathBuf::from); }
    let me = std::env::current_exe().ok()?;
    let to = std::env::temp_dir().join("Nabiz-Kaldir.exe");
    std::fs::copy(&me, &to).ok()?;
    let _ = std::process::Command::new(&to).arg("--kaldir").arg("--yer").arg(me.parent()?).current_dir(std::env::temp_dir()).spawn();
    None
}
pub fn run(kind: Kind2, a: &[String]) -> windows::core::Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dir = if kind == Kind2::Remove { match from_temp(a) { Some(d) => d, None => return Ok(()) } } else {
            // Daha önce kurulduysa aynı yere güncellenir.
            let mut b = [0u16; 1024]; let mut n = 2048u32;
            let old = RegGetValueW(HKEY_CURRENT_USER, pw(&wide(&unkey())), w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)).is_ok().then(|| PathBuf::from(nt::from_wide(&b))).filter(|p| p.is_dir());
            if trial() { std::env::var_os("NABIZ_KUR_DENE").map(PathBuf::from).unwrap_or_default() } else { old.unwrap_or_else(|| own_dir(&known(&FOLDERID_UserProgramFiles))) }
        };
        let hi: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadIconW(Some(hi), PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        let cls = w!("NabizKur");
        RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: hi, hIcon: icon, hIconSm: icon, lpszClassName: cls, ..Default::default() });
        let k = GetDpiForSystem() as f32 / 96.0;
        let st = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut q = RECT { left: 0, top: 0, right: (560.0 * k) as i32, bottom: (if kind == Kind2::Install { 494.0 } else { 270.0 } * k) as i32 };
        let _ = AdjustWindowRectExForDpi(&mut q, st, false, Default::default(), GetDpiForSystem());
        let mut wa = RECT::default(); let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), Default::default());
        let (ww, hh) = (q.right - q.left, q.bottom - q.top);
        let h = CreateWindowExW(Default::default(), cls, pw(&wide(if kind == Kind2::Install { tl("Nabız kurulumu", "Pulse setup") } else { tl("Nabız'ı kaldır", "Remove Pulse") })), st, (wa.left + wa.right - ww) / 2, (wa.top + wa.bottom - hh) / 2, ww, hh, None, None, Some(hi), None)?;
        let d = windows::core::BOOL::from(true); let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &d as *const _ as _, 4);
        let c = DARK.panel; let c = COLORREF((c & 255) << 16 | (c & 0xFF00) | c >> 16); let _ = DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR, &c as *const _ as _, 4);
        S.with(|x| *x.borrow_mut() = Some(Set { g: Gfx::new().unwrap(), i: Input { m: (-1.0, -1.0), ..Default::default() }, focus: 0, drag: None, cur: IDC_ARROW, kind, o: Opt { auto: true, desk: true, menu: false, guard: true, find: true, clip: false, wipe: false, dir }, st: Arc::new(Mutex::new(Step::Ask)), close: false, choose: false }));
        let _ = ShowWindow(h, SW_SHOW); let _ = SetForegroundWindow(h);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
        S.with(|x| *x.borrow_mut() = None);
    }
    Ok(())
}
/// Kurulan kopya kendi yoluyla çağrılır: --ayarla <windows ile başla> <sağ tık menüsü>
pub fn apply(auto: bool, menu: bool) -> i32 {
    let a = services::autostart_set(auto).is_ok() || !auto;
    let m = trial() || services::menu_set(menu).is_ok();
    !(a && m) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn ad_ve_klasor() {
        assert!(is_setup_name("nabiz-kur") && is_setup_name("nabiz-kur (1)") && is_setup_name("nabiz_setup") && !is_setup_name("nabiz") && !is_setup_name("nabizkurt"));
        assert_eq!(own_dir(Path::new("D:\\")), PathBuf::from("D:\\Nabiz")); assert_eq!(own_dir(Path::new("D:\\Nabiz")), PathBuf::from("D:\\Nabiz")); assert_eq!(own_dir(Path::new("D:\\Oyunlar")), PathBuf::from("D:\\Oyunlar\\Nabiz"));
    }
    #[test] fn yalniz_kendi_dosyalarini_siler() {
        let d = std::env::temp_dir().join(format!("nabiz-kaldir-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join("gecmis")).unwrap();
        for f in ["nabiz.exe", "nabiz.ini", "koruma.txt", "gecmis/a", "benim-dosyam.txt"] { std::fs::write(d.join(f), "x").unwrap(); }
        wipe(&d, false).unwrap(); assert!(!d.join("nabiz.exe").exists() && d.join("nabiz.ini").exists() && d.join("gecmis/a").exists());
        wipe(&d, true).unwrap(); assert!(!d.join("nabiz.ini").exists() && !d.join("gecmis").exists() && d.join("benim-dosyam.txt").exists());
        std::fs::remove_file(d.join("benim-dosyam.txt")).unwrap(); wipe(&d, true).unwrap(); assert!(!d.exists());
    }
}
