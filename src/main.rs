#![windows_subsystem = "windows"]
//! Nabız: hafif Windows görev yöneticisi.
#[macro_use] mod lang;
mod actions; mod app; mod busy; mod clip; mod disk; mod find; mod gfx; mod guard; mod history; mod icons; mod locks; mod mem; mod modes; mod netcap; mod usage; mod nt; mod sampler; mod services; mod setup; mod sleep; mod util; mod views;

use crate::lang::tl;
use app::{App, Bus, WM_WAKE};
use gfx::*;
use nt::{pw, wide};
use std::cell::RefCell;
use std::sync::{atomic::{AtomicU32, Ordering::Relaxed}, Arc};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("NabizPencere");
const WM_TRAY: u32 = 0x8002;
/// Arka planda kalmadan gerçekten çık.
pub const WM_EXIT: u32 = 0x8003;
static TASKBAR: AtomicU32 = AtomicU32::new(0);
/// Ctrl+Alt+N alınabildi mi?
pub static SHOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// g: çizim altyapısı, pencere ilk kez görünene kadar yüklenmez.
struct Win { app: App, g: Option<Gfx>, i: Input, focus: u32, drag: Option<(u32, f32)>, hwnd: HWND, dpi: f32, tracking: bool, cur: PCWSTR }
thread_local! { static W: RefCell<Option<Win>> = const { RefCell::new(None) }; }

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if let Some(c) = headless(&a) { std::process::exit(c); }
    let r = match setup::wanted(&a) { Some(k) => setup::run(k, &a), None => run(&a) };
    if let Err(e) = r { let m = wide(&lf!("Nabız açılamadı: {}", "Pulse could not open: {}", nt::err_text(&e))); unsafe { MessageBoxW(None, pw(&m), pw(&wide(lang::app())), MB_ICONERROR); } }
}

/// Yönetici izniyle açılan, tek bir işi yapıp kapanan kısa süreç.
fn headless(a: &[String]) -> Option<i32> {
    let s: Vec<&str> = a.iter().map(|x| x.as_str()).collect();
    match s[..] {
        ["--bitir", l] => { nt::enable_debug_privilege(); let v: Vec<_> = l.split(',').filter_map(|x| { let (p, c) = x.split_once(':')?; Some((p.parse().ok()?, c.parse().ok()?)) }).collect(); Some(actions::kill(&v).len() as i32) }
        ["--onbellek"] => Some(!mem::purge_standby() as i32),
        ["--hizmet", op @ ("baslat" | "durdur" | "yenile"), n] => Some(services::control(op, n).map(|_| 0).unwrap_or_else(|e| e.code().0)),
        ["--baslangic", on, k, n] => Some(services::startup_set(true, k.parse().ok()?, n, on == "1").is_err() as i32),
        ["--ayarla", au, me] => Some(setup::apply(au == "1", me == "1")),
        _ => None,
    }
}

fn run(a: &[String]) -> windows::core::Result<()> {
    let path = (a.len() == 2 && a[0] == "--kilit").then(|| a[1].clone());
    // Sağ tıktan gelince yalnız küçük pencere açılır.
    let hidden = path.is_some() || a.iter().any(|x| x == "--tepsi");
    unsafe {
        // Tek kopya: ikinci açılış var olan pencereyi öne getirir.
        let _m = CreateMutexW(None, false, w!("Local\\NabizTekKopya"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            for _ in 0..40 {
                if let Ok(h) = FindWindowW(CLASS, None) {
                    if !a.iter().any(|x| x == "--yeni") {
                        if let Some(p) = &path { let d = wide(p); let c = COPYDATASTRUCT { dwData: 1, cbData: d.len() as u32 * 2, lpData: d.as_ptr() as _ }; let _ = SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&c as *const _ as isize), SMTO_ABORTIFHUNG, 2000, None); }
                        if !hidden { actions::show_window(h.0 as isize); }
                        return Ok(());
                    }
                } else if a.iter().any(|x| x == "--yeni") { break; }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // İşlemci %100 doluyken bile pencere akıcı kalsın.
        let _ = SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
        if nt::is_elevated() { nt::enable_debug_privilege(); }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hi: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadIconW(Some(hi), PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: CS_DBLCLKS, lpfnWndProc: Some(wndproc), hInstance: hi, hIcon: icon, hIconSm: icon, lpszClassName: CLASS, ..Default::default() };
        RegisterClassExW(&wc);
        let dpi = GetDpiForSystem() as f32 / 96.0;
        let mut wa = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), Default::default());
        let (ww, hh) = ((1180.0 * dpi).min((wa.right - wa.left) as f32 * 0.96) as i32, (740.0 * dpi).min((wa.bottom - wa.top) as f32 * 0.94) as i32);
        let hwnd = CreateWindowExW(Default::default(), CLASS, pw(&wide(lang::app())), WS_OVERLAPPEDWINDOW, (wa.left + wa.right - ww) / 2, (wa.top + wa.bottom - hh) / 2, ww, hh, None, None, Some(hi), None)?;
        let set = util::Settings::load();
        let sh = Arc::new(sampler::Shared::new(set.ms));
        let bus = Bus { q: Default::default(), hwnd: hwnd.0 as isize };
        let mut app = App::new(set, bus.clone(), sh.clone());
        app.nc = netcap::NetCap::new(a);
        if let Some(p) = path { app.scan(&p); }
        let dpi = GetDpiForWindow(hwnd) as f32;
        W.with(|x| *x.borrow_mut() = Some(Win { app, g: None, i: Input::default(), focus: 0, drag: None, hwnd, dpi, tracking: false, cur: IDC_ARROW }));
        // Yönetici penceresine normal yetkili Gezgin'den sürükle bırak.
        for m in [WM_DROPFILES, WM_COPYDATA, 0x0049, WM_TRAY] { let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None); }
        DragAcceptFiles(hwnd, true);
        style(hwnd);
        tray(hwnd, NIM_ADD, None, icon);
        hotkey(hwnd);
        busy::hook(bus.clone());
        let _ = AddClipboardFormatListener(hwnd);
        sampler::spawn(sh, move || bus.wake());
        TASKBAR.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        if hidden { W.with(|x| if let Some(w) = x.borrow().as_ref() { w.app.sh.idle.store(true, Relaxed); }); }
        else { let _ = ShowWindow(hwnd, SW_SHOW); let _ = SetForegroundWindow(hwnd); }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
        tray(hwnd, NIM_DELETE, None, icon);
        W.with(|x| *x.borrow_mut() = None);
    }
    Ok(())
}

unsafe fn tray(hwnd: HWND, op: NOTIFY_ICON_MESSAGE, msg: Option<(&str, &str)>, icon: HICON) {
    let mut n = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_TRAY, hIcon: icon, ..Default::default() };
    let put = |d: &mut [u16], s: &str| { let v: Vec<u16> = s.encode_utf16().take(d.len() - 1).collect(); d[..v.len()].copy_from_slice(&v); };
    put(&mut n.szTip, lang::app());
    if let Some((title, s)) = msg { n.uFlags |= NIF_INFO; put(&mut n.szInfo, s); put(&mut n.szInfoTitle, title); n.dwInfoFlags = NIIF_INFO; }
    let _ = Shell_NotifyIconW(op, &n);
}

fn style(hwnd: HWND) {
    W.with(|x| if let Some(w) = x.borrow().as_ref() { unsafe {
        let d = BOOLW::from(!w.app.set.light);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &d as *const _ as _, 4);
        let c = w.app.theme().side; let c = COLORREF((c & 255) << 16 | (c & 0xFF00) | c >> 16);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &c as *const _ as _, 4);
    } });
}
type BOOLW = windows::core::BOOL;

fn paint(w: &mut Win) -> (bool, Option<bool>) {
    let mut rc = RECT::default();
    unsafe { let _ = GetClientRect(w.hwnd, &mut rc); }
    let size = (rc.right.max(1) as u32, rc.bottom.max(1) as u32);
    let th = w.app.theme();
    if w.g.is_none() { w.g = Gfx::new().ok(); if let Some(g) = &mut w.g { g.motion = w.app.set.motion; } }
    let Some(g) = &mut w.g else { return (false, None) };
    if g.begin(w.hwnd, size, w.dpi, th.bg).is_err() { g.trim(); return (false, None); }
    let k = w.dpi / 96.0;
    let area = r(0.0, 0.0, size.0 as f32 / k, size.1 as f32 / k);
    let once = w.i.pressed || w.i.released || w.i.rclick || w.i.wheel != 0.0 || !w.i.keys.is_empty() || !w.i.chars.is_empty();
    let mut ui = Ui { g, i: &w.i, t: th, live: true, focus: &mut w.focus, hand: false, ibeam: false, tip: None, drag: &mut w.drag, clip: r(0.0, 0.0, 1e6, 1e6) };
    w.app.frame(&mut ui, area);
    if let Some((x, s)) = ui.tip.take() {
        let tw = ui.g.width(&s, St::Small) + 18.0;
        let y = if x.y + x.h + 32.0 < area.h { x.y + x.h + 6.0 } else { x.y - 32.0 };
        let b = r((x.x + x.w / 2.0 - tw / 2.0).clamp(4.0, (area.w - tw - 4.0).max(4.0)), y, tw, 26.0);
        ui.g.rrect(b, 5.0, th.raise, 1.0); ui.g.border(b, 5.0, th.line); ui.g.text(b, &s, St::Small, th.text, Al::C);
    }
    w.cur = if ui.hand { IDC_HAND } else if ui.ibeam { IDC_IBEAM } else { IDC_ARROW };
    g.end();
    w.i.once_done();
    let top = std::mem::take(&mut w.app.top_changed).then_some(w.app.set.top);
    (once, top)
}

extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let def = || DefWindowProcW(h, m, wp, lp);
        let with = |f: &mut dyn FnMut(&mut Win)| W.with(|x| if let Ok(mut b) = x.try_borrow_mut() { if let Some(w) = b.as_mut() { f(w); } });
        let redraw = || { let _ = InvalidateRect(Some(h), None, false); };
        let pos = |w: &Win| { let k = w.dpi / 96.0; ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k) };
        // Tıklama ve tuşlar kaybolmasın diye hemen işlenir; fare hareketi birleştirilerek çizilir.
        let now = || { redraw(); let _ = UpdateWindow(h); };
        match m {
            WM_PAINT => {
                let mut out = (false, None); let mut bal = None;
                with(&mut |w| { out = paint(w); bal = w.app.balloon.take(); });
                let _ = ValidateRect(Some(h), None);
                if let Some(top) = out.1 { style(h); let _ = SetWindowPos(h, Some(if top { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
                if let Some((a, s)) = bal { balloon(h, a, &s); }
                let (mut fd, mut hk) = (false, false);
                let mut cb = false;
                with(&mut |w| { fd = std::mem::take(&mut w.app.want_find); cb = std::mem::take(&mut w.app.want_clip); hk = std::mem::take(&mut w.app.hot_changed); });
                if hk { hotkey(h); }
                if fd || cb { let _ = PostMessageW(Some(h), WM_HOTKEY, WPARAM(if cb { 2 } else { 1 }), LPARAM(0)); }
                if out.0 { redraw(); }
                // Yalnız hareket sürerken kare üret; durunca hiç uyanma.
                let mut mv = false; with(&mut |w| mv = w.g.as_ref().is_some_and(|g| g.moving));
                if mv { SetTimer(Some(h), 7, 10, None); }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == 7 => { let _ = KillTimer(Some(h), 7); redraw(); LRESULT(0) }
            WM_TIMER if wp.0 == 9 => { shed(h); LRESULT(0) }
            WM_ERASEBKGND => LRESULT(1),
            WM_WAKE => { let mut bal = None; let (mut up, mut no) = (None, None); with(&mut |w| { w.app.on_wake(); bal = w.app.balloon.take(); up = w.app.raise.take(); no = w.app.note_raise.take(); }); if let Some(u) = up { raise(0, u); } if let Some(u) = no { raise(1, u); if !u { SetTimer(Some(h), 9, 15000, None); } } if let Some((a, s)) = bal { balloon(h, a, &s); } if !IsIconic(h).as_bool() && IsWindowVisible(h).as_bool() { redraw(); } LRESULT(0) }
            WM_SIZE => {
                let min = wp.0 as u32 == SIZE_MINIMIZED;
                with(&mut |w| { w.app.sh.idle.store(min, Relaxed); if min { if let Some(g) = &mut w.g { g.trim(); } } });
                if !min { redraw(); }
                LRESULT(0)
            }
            WM_GETMINMAXINFO => { let k = GetDpiForWindow(h).max(96) as i32; let i = &mut *(lp.0 as *mut MINMAXINFO); i.ptMinTrackSize = POINT { x: 700 * k / 96, y: 660 * k / 96 }; LRESULT(0) }
            WM_DPICHANGED => { let q = *(lp.0 as *const RECT); with(&mut |w| w.dpi = (wp.0 & 0xFFFF) as f32); let _ = SetWindowPos(h, None, q.left, q.top, q.right - q.left, q.bottom - q.top, SWP_NOZORDER | SWP_NOACTIVATE); redraw(); LRESULT(0) }
            WM_MOUSEMOVE => {
                with(&mut |w| { w.i.m = pos(w); if !w.tracking { w.tracking = true; let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 }; let _ = TrackMouseEvent(&mut t); } });
                redraw(); LRESULT(0)
            }
            WM_MOUSELEAVE => { with(&mut |w| { w.tracking = false; if w.drag.is_none() { w.i.m = (-1.0, -1.0); } }); redraw(); LRESULT(0) }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => { SetCapture(h); with(&mut |w| { w.i.m = pos(w); w.i.press = w.i.m; w.i.down = true; w.i.pressed = true; w.i.dbl = m == WM_LBUTTONDBLCLK; mods(&mut w.i); }); now(); LRESULT(0) }
            WM_LBUTTONUP => { let _ = ReleaseCapture(); with(&mut |w| { w.i.m = pos(w); w.i.down = false; w.i.released = true; w.drag = None; mods(&mut w.i); }); now(); LRESULT(0) }
            WM_CAPTURECHANGED => { with(&mut |w| { w.i.down = false; w.drag = None; }); LRESULT(0) }
            WM_RBUTTONUP => { with(&mut |w| { w.i.m = pos(w); w.i.rclick = true; mods(&mut w.i); }); now(); LRESULT(0) }
            WM_MOUSEWHEEL => { let d = (wp.0 >> 16 & 0xFFFF) as i16 as f32 / 120.0; with(&mut |w| w.i.wheel += d); redraw(); LRESULT(0) }
            WM_KEYDOWN => { with(&mut |w| { w.i.keys.push(wp.0 as u16); mods(&mut w.i); }); now(); LRESULT(0) }
            WM_CHAR => { with(&mut |w| { mods(&mut w.i); if let Some(c) = char::from_u32(wp.0 as u32) { w.i.chars.push(c); } }); now(); LRESULT(0) }
            WM_SETCURSOR if lp.0 & 0xFFFF == HTCLIENT as isize => { let mut c = IDC_ARROW; with(&mut |w| c = w.cur); if let Ok(c) = LoadCursorW(None, c) { SetCursor(Some(c)); } LRESULT(1) }
            WM_DROPFILES => {
                let d = HDROP(wp.0 as _); let mut b = [0u16; 2048];
                let n = DragQueryFileW(d, 0, Some(&mut b)); DragFinish(d);
                if n > 0 { let p = String::from_utf16_lossy(&b[..n as usize]); with(&mut |w| w.app.scan(&p)); redraw(); }
                LRESULT(0)
            }
            WM_COPYDATA => {
                let c = &*(lp.0 as *const COPYDATASTRUCT);
                if c.dwData == 1 && !c.lpData.is_null() && c.cbData < 65536 { let v = std::slice::from_raw_parts(c.lpData as *const u16, c.cbData as usize / 2).to_vec(); let p = nt::from_wide(&v); with(&mut |w| w.app.scan(&p)); redraw(); }
                LRESULT(1)
            }
            WM_TRAY => {
                match lp.0 as u32 { WM_LBUTTONUP | 0x405 => actions::show_window(h.0 as isize), WM_RBUTTONUP => tray_menu(h), _ => {} }
                LRESULT(0)
            }
            WM_CLOSE => {
                let (mut keep, mut tell) = (false, false);
                with(&mut |w| { let s = &mut w.app.set; keep = s.tray; if keep && !s.told { s.told = true; tell = true; s.save(); } });
                if keep { let _ = ShowWindow(h, SW_HIDE); if tell { SetTimer(Some(h), 9, 15000, None); balloon(h, tl("Nabız arka planda sürüyor", "Pulse is still running"), tl("Geçmiş kaydı devam etsin diye saatin yanında duruyor. Tamamen kapatmak için simgeye sağ tıkla > Tamamen çık.", "It stays next to the clock to keep recording history. To quit fully, right-click the icon > Quit.")); } } else { let _ = DestroyWindow(h); }
                LRESULT(0)
            }
            WM_HOTKEY if wp.0 == 3 => { actions::show_window(h.0 as isize); LRESULT(0) }
            WM_HOTKEY => { find_open(wp.0 == 2); LRESULT(0) }
            WM_CLIPBOARDUPDATE => { with(&mut |w| if w.app.set.clip { let sh = w.app.sh.clone(); w.app.bus.run(move |_| if clip::grab() && sh.idle.load(Relaxed) { mem::shrink_self(); }); }); LRESULT(0) }
            WM_EXIT => { find_close(); let _ = DestroyWindow(h); LRESULT(0) }
            WM_SHOWWINDOW => { let on = wp.0 != 0; with(&mut |w| { w.app.sh.idle.store(!on, Relaxed); if !on { SetTimer(Some(h), 9, 3000, None); w.g = None; w.app.rec.flush(); w.app.bus.run(|_| { std::thread::sleep(std::time::Duration::from_millis(500)); mem::shrink_self(); }); } }); if on { redraw(); } def() }
            // Windows kapanırken uyuyan uygulama beklenmesin.
            WM_QUERYENDSESSION => { with(&mut |w| w.app.sleep.wake_all()); LRESULT(1) }
            WM_ENDSESSION => { if wp.0 != 0 { with(&mut |w| { w.app.set.save(); w.app.rec.flush(); w.app.guard.release(); w.app.nc.release(); }); } LRESULT(0) }
            WM_DESTROY => { with(&mut |w| { w.app.sleep.wake_all(); w.app.set.save(); w.app.rec.flush(); w.app.guard.release(); w.app.nc.release(); }); PostQuitMessage(0); LRESULT(0) }
            _ if m != 0 && m == TASKBAR.load(Relaxed) => { let ic = HICON(GetClassLongPtrW(h, GCLP_HICON) as _); tray(h, NIM_ADD, None, ic); LRESULT(0) }
            _ => def(),
        }
    }
}
/// Koruma sorusunun küçük penceresi. Ana pencereye dokunmaz, klavyeyi de elinden almaz.
/// Hızlı arama kutusu: başka yere tıklanınca kapanır ve belleğini bırakır.
struct FindWin { g: Gfx, i: Input, hwnd: HWND, focus: u32, drag: Option<(u32, f32)>, cur: PCWSTR, f: Page }
/// Küçük pencerede ne var: hızlı arama ya da pano geçmişi (ve yapıştırılacak pencere).
enum Page { Find(find::Find), Clip(clip::View, isize) }
enum Did { Run(find::Act, bool), Paste(std::path::PathBuf, isize) }
thread_local! { static FIND: RefCell<Option<FindWin>> = const { RefCell::new(None) }; }
unsafe fn hotkey(h: HWND) {
    let on = W.with(|x| x.borrow().as_ref().is_some_and(|w| w.app.set.find));
    let _ = UnregisterHotKey(Some(h), 1);
    let v = if !on { 0 } else if RegisterHotKey(Some(h), 1, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32).is_ok() { 1 } else if RegisterHotKey(Some(h), 1, MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, VK_SPACE.0 as u32).is_ok() { 2 } else { 0 };
    find::HOT.store(v, Relaxed);
    let on = W.with(|x| x.borrow().as_ref().is_some_and(|w| w.app.set.clip));
    let _ = UnregisterHotKey(Some(h), 2);
    let _ = UnregisterHotKey(Some(h), 3);
    if W.with(|x| x.borrow().as_ref().is_some_and(|w| w.app.set.key)) { SHOW.store(RegisterHotKey(Some(h), 3, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x4E).is_ok(), Relaxed); }
    clip::HOT.store(on && RegisterHotKey(Some(h), 2, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x56).is_ok(), Relaxed);
}
/// Pencere kapanınca yüklenmiş kütüphaneler bellekte kalır. Küçük haliyle yeniden başlayıp hepsini bırakır.
unsafe fn shed(h: HWND) {
    if IsWindowVisible(h).as_bool() { let _ = KillTimer(Some(h), 9); return; }
    let calm = FIND.with(|f| f.borrow().is_none()) && W.with(|x| x.borrow().as_ref().is_some_and(|w| w.app.calm()));
    if !calm { return; }
    let _ = KillTimer(Some(h), 9);
    // Yeni kopya kısayolları alabilsin ve son kayıtları okusun.
    for i in [1, 2, 3] { let _ = UnregisterHotKey(Some(h), i); }
    W.with(|x| if let Some(w) = x.borrow().as_ref() { w.app.set.save(); w.app.rec.flush(); });
    let mut more = vec![];
    W.with(|x| if let Some(w) = x.borrow_mut().as_mut() { w.app.nc.save(); more = w.app.nc.hand_over(); });
    let ok = std::env::current_exe().is_ok_and(|e| std::process::Command::new(e).args(["--tepsi", "--yeni"]).args(more).spawn().is_ok());
    if ok { W.with(|x| if let Some(w) = x.borrow_mut().as_mut() { w.app.nc.handed(); }); let _ = PostMessageW(Some(h), WM_EXIT, WPARAM(0), LPARAM(0)); } else { hotkey(h); }
}
unsafe fn find_close() {
    let old = FIND.with(|p| p.borrow_mut().take());
    let Some(p) = old else { return };
    find::stop();
    let _ = DestroyWindow(p.hwnd);
    drop(p);
    W.with(|x| if let Ok(mut b) = x.try_borrow_mut() { if let Some(w) = b.as_mut() { w.app.icons.retain(|k, _| !k.starts_with("shell:")); if w.app.sh.idle.load(Relaxed) { SetTimer(Some(w.hwnd), 9, 3000, None); w.app.bus.run(|_| { std::thread::sleep(std::time::Duration::from_millis(500)); mem::shrink_self(); }); } } });
}
unsafe fn find_open(clip: bool) {
    let was = FIND.with(|p| p.borrow().as_ref().map(|p| matches!(p.f, Page::Clip(..))));
    if was.is_some() { find_close(); if was == Some(clip) { return; } }
    let main = W.with(|x| x.borrow().as_ref().map_or(0, |w| w.hwnd.0 as isize));
    let to = GetForegroundWindow().0 as isize; let to = if to == main { 0 } else { to };
    let Ok(hi) = GetModuleHandleW(None) else { return };
    let cls = w!("NabizAra");
    RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: CS_DROPSHADOW | CS_DBLCLKS, lpfnWndProc: Some(findproc), hInstance: hi.into(), lpszClassName: cls, ..Default::default() });
    // Hep ana ekranda açılır.
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), Default::default());
    let k = GetDpiForSystem() as f32 / 96.0;
    let (ww, hh) = ((640.0 * k) as i32, (440.0 * k) as i32);
    let Ok(h) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, cls, w!("Nabız Ara"), WS_POPUP, (wa.left + wa.right - ww) / 2, wa.top + (wa.bottom - wa.top - hh) / 3, ww, hh, None, None, Some(hi.into()), None) else { return };
    let c = DWMWCP_ROUND;
    let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &c as *const _ as _, 4);
    let Ok(mut g) = Gfx::new() else { let _ = DestroyWindow(h); return };
    g.motion = W.with(|x| x.borrow().as_ref().is_some_and(|w| w.app.set.motion));
    FIND.with(|x| *x.borrow_mut() = Some(FindWin { g, i: Input { m: (-1.0, -1.0), ..Default::default() }, hwnd: h, focus: 1, drag: None, cur: IDC_ARROW, f: if clip { Page::Clip(clip::View::new(), to) } else { Page::Find(find::Find::new()) } }));
    let _ = ShowWindow(h, SW_SHOW); let _ = SetForegroundWindow(h); let _ = SetFocus(Some(h));
}
fn find_paint(h: HWND) -> (bool, Option<Did>, bool) {
    W.with(|x| FIND.with(|y| {
        let no = (false, None, false);
        let (Ok(mut x), Ok(mut y)) = (x.try_borrow_mut(), y.try_borrow_mut()) else { return no };
        let (Some(w), Some(p)) = (x.as_mut(), y.as_mut()) else { return no };
        let mut rc = RECT::default();
        unsafe { let _ = GetClientRect(h, &mut rc); }
        let dpi = unsafe { GetDpiForWindow(h) } as f32;
        let th = w.app.theme();
        if p.g.begin(h, (rc.right.max(1) as u32, rc.bottom.max(1) as u32), dpi, th.panel).is_err() { p.g.trim(); return no; }
        let k = dpi / 96.0;
        let mut ui = Ui { g: &mut p.g, i: &p.i, t: th, live: true, focus: &mut p.focus, hand: false, ibeam: false, tip: None, drag: &mut p.drag, clip: r(0.0, 0.0, 1e6, 1e6) };
        let area = r(0.0, 0.0, rc.right as f32 / k, rc.bottom as f32 / k);
        let (act, close, live) = match &mut p.f {
            Page::Find(f) => { let (a, c, l) = w.app.find_ui(&mut ui, area, f); (a.map(|(a, r)| Did::Run(a, r)), c, l) }
            Page::Clip(f, to) => { let (a, c, l) = w.app.clip_ui(&mut ui, area, f); (a.map(|p| Did::Paste(p, *to)), c, l) }
        };
        p.cur = if ui.hand { IDC_HAND } else if ui.ibeam { IDC_IBEAM } else { IDC_ARROW };
        p.g.end();
        p.i.once_done();
        (p.g.moving || live, act, close)
    }))
}
extern "system" fn findproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let with = |f: &mut dyn FnMut(&mut FindWin)| FIND.with(|x| if let Ok(mut b) = x.try_borrow_mut() { if let Some(p) = b.as_mut() { f(p); } });
        let redraw = || { let _ = InvalidateRect(Some(h), None, false); };
        let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
        let at = ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k);
        match m {
            WM_PAINT => {
                let (mv, act, close) = find_paint(h); let _ = ValidateRect(Some(h), None);
                if act.is_some() || close {
                    // Yapıştırılacak pencere, bu pencere kapanmadan öne alınır.
                    if let Some(Did::Paste(_, to)) = &act { if *to != 0 { let _ = SetForegroundWindow(HWND(*to as _)); } }
                    find_close();
                    if let Some(Did::Paste(p, to)) = act { W.with(|x| if let Some(w) = x.borrow().as_ref() { clip::paste(&w.app.bus, p, to); }); }
                    else if let Some(Did::Run(a, rev)) = act {
                        let (mut show, mut main) = (false, HWND::default());
                        W.with(|x| if let Some(w) = x.borrow_mut().as_mut() { show = w.app.find_run(a, rev); main = w.hwnd; });
                        if show { actions::show_window(main.0 as isize); let _ = InvalidateRect(Some(main), None, false); }
                    }
                    return LRESULT(0);
                }
                SetTimer(Some(h), 1, if mv { 16 } else { 250 }, None); LRESULT(0)
            }
            WM_TIMER => { redraw(); LRESULT(0) }
            WM_ERASEBKGND => LRESULT(1),
            // Başka pencereye geçilince kapanır.
            WM_ACTIVATE => { if wp.0 & 0xFFFF == 0 { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); } LRESULT(0) }
            WM_CLOSE => { find_close(); LRESULT(0) }
            WM_MOUSEMOVE => { with(&mut |p| p.i.m = at); let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 }; let _ = TrackMouseEvent(&mut t); redraw(); LRESULT(0) }
            WM_MOUSELEAVE => { with(&mut |p| if p.drag.is_none() { p.i.m = (-1.0, -1.0) }); redraw(); LRESULT(0) }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => { SetCapture(h); with(&mut |p| { p.i.m = at; p.i.press = at; p.i.down = true; p.i.pressed = true; p.i.dbl = m == WM_LBUTTONDBLCLK; }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_LBUTTONUP => { let _ = ReleaseCapture(); with(&mut |p| { p.i.m = at; p.i.down = false; p.i.released = true; p.drag = None; mods(&mut p.i); }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_MOUSEWHEEL => { let d = (wp.0 >> 16 & 0xFFFF) as i16 as f32 / 120.0; with(&mut |p| p.i.wheel += d); redraw(); LRESULT(0) }
            WM_KEYDOWN => { with(&mut |p| { p.i.keys.push(wp.0 as u16); mods(&mut p.i); }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_CHAR => { with(&mut |p| { mods(&mut p.i); if let Some(c) = char::from_u32(wp.0 as u32) { p.i.chars.push(c); } }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_SETCURSOR if lp.0 & 0xFFFF == HTCLIENT as isize => { let mut c = IDC_ARROW; with(&mut |p| c = p.cur); if let Ok(c) = LoadCursorW(None, c) { SetCursor(Some(c)); } LRESULT(1) }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

struct Pop { g: Gfx, i: Input, hwnd: HWND, focus: u32, drag: Option<(u32, f32)>, cur: PCWSTR }
thread_local! { static POP: RefCell<[Option<Pop>; 2]> = const { RefCell::new([None, None]) }; }
/// k 0: donma koruması sorusu, 1: dosya kullanımda / internet sınırı.
unsafe fn raise(k: usize, on: bool) {
    let old = POP.with(|p| p.borrow_mut()[k].take());
    if let Some(p) = old { let _ = DestroyWindow(p.hwnd); }
    if !on { return; }
    let Some((h, by)) = W.with(|x| x.borrow().as_ref().and_then(|w| if k == 1 { w.app.note.as_ref().map(|n| (w.app.note_h(), if let app::Note::Lock(l) = n { l.hwnd } else { 0 })) } else {
        w.app.guard.pend.lock().unwrap().as_ref().map(|p| (228.0 + if p.title.is_empty() { 0.0 } else { 24.0 } + if p.unsaved { 22.0 } else { 0.0 }, 0))
    })) else { return };
    let Ok(hi) = GetModuleHandleW(None) else { return };
    let cls = w!("NabizUyari");
    RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: CS_DROPSHADOW, lpfnWndProc: Some(popproc), hInstance: hi.into(), lpszClassName: cls, ..Default::default() });
    let s = GetDpiForSystem() as f32 / 96.0;
    let (ww, hh) = ((500.0 * s) as i32, (h * s) as i32);
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), Default::default());
    let (mut x, mut y) = ((wa.left + wa.right - ww) / 2, (wa.top + wa.bottom - hh) / 2);
    // Windows'un hata penceresini kapatmasın: altına, sığmazsa üstüne açılır.
    let mut q = RECT::default();
    if by != 0 && GetWindowRect(HWND(by as _), &mut q).is_ok() {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(HWND(by as _), MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() { wa = mi.rcWork; }
        let room = (330.0 * s) as i32;
        x = ((q.left + q.right - ww) / 2).clamp(wa.left, (wa.right - ww).max(wa.left));
        y = if q.bottom + 8 + room <= wa.bottom { q.bottom + 8 } else if q.top - 8 - room >= wa.top { q.top - 8 - room } else { wa.bottom - room };
    }
    let Ok(h) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, cls, pw(&wide(lang::app())), WS_POPUP, x, y, ww, hh, None, None, Some(hi.into()), None) else { return };
    let c = DWMWCP_ROUND;
    let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &c as *const _ as _, 4);
    let Ok(mut g) = Gfx::new() else { let _ = DestroyWindow(h); return };
    g.motion = W.with(|x| x.borrow().as_ref().is_some_and(|w| w.app.set.motion));
    POP.with(|x| x.borrow_mut()[k] = Some(Pop { g, i: Input { m: (-1.0, -1.0), ..Default::default() }, hwnd: h, focus: 0, drag: None, cur: IDC_ARROW }));
    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
}
fn pop_paint(h: HWND) -> (bool, Option<f32>) {
    W.with(|x| POP.with(|y| {
        let (Ok(mut x), Ok(mut y)) = (x.try_borrow_mut(), y.try_borrow_mut()) else { return (false, None) };
        let Some(n) = y.iter().position(|p| p.as_ref().is_some_and(|p| p.hwnd == h)) else { return (false, None) };
        let (Some(w), Some(p)) = (x.as_mut(), y[n].as_mut()) else { return (false, None) };
        let q = w.app.guard.pend.lock().unwrap().clone();
        if if n == 0 { q.is_none() } else { w.app.note.is_none() } { return (false, None); }
        let mut rc = RECT::default();
        unsafe { let _ = GetClientRect(h, &mut rc); }
        let dpi = unsafe { GetDpiForWindow(h) } as f32;
        let th = w.app.theme();
        if p.g.begin(h, (rc.right.max(1) as u32, rc.bottom.max(1) as u32), dpi, th.panel).is_err() { p.g.trim(); return (false, None); }
        let k = dpi / 96.0;
        let mut ui = Ui { g: &mut p.g, i: &p.i, t: th, live: true, focus: &mut p.focus, hand: false, ibeam: false, tip: None, drag: &mut p.drag, clip: r(0.0, 0.0, 1e6, 1e6) };
        let b = r(0.0, 0.0, rc.right as f32 / k, rc.bottom as f32 / k);
        if n == 1 { w.app.note_ui(&mut ui, b); } else if let Some(q) = q { w.app.guard_ui(&mut ui, b, q); }
        p.cur = if ui.hand { IDC_HAND } else { IDC_ARROW };
        p.g.end();
        p.i.once_done();
        let want = if n == 1 && w.app.note.is_some() { Some(w.app.note_h()).filter(|v| (v - b.h).abs() > 1.5) } else { None };
        (p.g.moving, want)
    }))
}
extern "system" fn popproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let with = |f: &mut dyn FnMut(&mut Pop)| POP.with(|x| if let Ok(mut b) = x.try_borrow_mut() { if let Some(p) = b.iter_mut().flatten().find(|p| p.hwnd == h) { f(p); } });
        let redraw = || { let _ = InvalidateRect(Some(h), None, false); };
        let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
        let at = ((lp.0 & 0xFFFF) as i16 as f32 / k, (lp.0 >> 16 & 0xFFFF) as i16 as f32 / k);
        match m {
            WM_PAINT => { let (mv, want) = pop_paint(h); let _ = ValidateRect(Some(h), None);
                if let Some(v) = want { let _ = SetWindowPos(h, None, 0, 0, (500.0 * k) as i32, (v * k) as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE); redraw(); }
                SetTimer(Some(h), 1, if mv { 10 } else { 100 }, None); LRESULT(0) }
            WM_TIMER => { redraw(); LRESULT(0) }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            // Üst kısmından tutup taşınabilir.
            WM_NCHITTEST => { let mut q = RECT::default(); let _ = GetWindowRect(h, &mut q); LRESULT(if ((lp.0 >> 16 & 0xFFFF) as i16 as i32 - q.top) as f32 / k < 56.0 { HTCAPTION } else { HTCLIENT } as isize) }
            WM_MOUSEMOVE => { with(&mut |p| p.i.m = at); let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 }; let _ = TrackMouseEvent(&mut t); redraw(); LRESULT(0) }
            WM_MOUSELEAVE => { with(&mut |p| p.i.m = (-1.0, -1.0)); redraw(); LRESULT(0) }
            WM_LBUTTONDOWN => { with(&mut |p| { p.i.m = at; p.i.press = at; p.i.down = true; p.i.pressed = true; }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_LBUTTONUP => { with(&mut |p| { p.i.m = at; p.i.down = false; p.i.released = true; }); redraw(); let _ = UpdateWindow(h); LRESULT(0) }
            WM_SETCURSOR if lp.0 & 0xFFFF == HTCLIENT as isize => { let mut c = IDC_ARROW; with(&mut |p| c = p.cur); if let Ok(c) = LoadCursorW(None, c) { SetCursor(Some(c)); } LRESULT(1) }
            // Alt+F4 soruyu cevapsız kapatmasın.
            WM_CLOSE => LRESULT(0),
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}
fn balloon(h: HWND, title: &str, s: &str) { unsafe { let ic = HICON(GetClassLongPtrW(h, GCLP_HICON) as _); tray(h, NIM_MODIFY, Some((title, s)), ic); } }
fn mods(i: &mut Input) { unsafe { i.ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0; i.shift = GetKeyState(VK_SHIFT.0 as i32) < 0; } }

pub fn clip_get() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let s = GetClipboardData(13).ok().and_then(|h| { let g = HGLOBAL(h.0); let p = GlobalLock(g) as *const u16; if p.is_null() { return None; } let n = GlobalSize(g) / 2; let s = nt::from_wide(std::slice::from_raw_parts(p, n.min(4096))); let _ = GlobalUnlock(g); Some(s) });
        let _ = CloseClipboard();
        s
    }
}
pub fn clip_set(s: &str) {
    unsafe {
        if OpenClipboard(None).is_err() { return; }
        let _ = EmptyClipboard();
        let v = wide(s);
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, v.len() * 2) { let p = GlobalLock(g) as *mut u16; if !p.is_null() { std::ptr::copy_nonoverlapping(v.as_ptr(), p, v.len()); let _ = GlobalUnlock(g); let _ = SetClipboardData(13, Some(HANDLE(g.0))); } }
        let _ = CloseClipboard();
    }
}
pub fn desktop() -> std::path::PathBuf {
    unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok().map(|p| { let s = nt::from_pw(p); CoTaskMemFree(Some(p.0 as _)); s.into() }).unwrap_or_default() }
}
pub fn shell_missing() -> bool { unsafe { FindWindowW(w!("Shell_TrayWnd"), None).is_err() } }
pub fn base_mhz() -> u32 {
    static M: AtomicU32 = AtomicU32::new(0);
    if M.load(Relaxed) == 0 { let (mut v, mut n) = (0u32, 4u32); unsafe { let _ = RegGetValueW(HKEY_LOCAL_MACHINE, w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"), w!("~MHz"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as _), Some(&mut n)); } M.store(v, Relaxed); }
    M.load(Relaxed)
}
pub fn restart_admin(bus: &Bus) {
    bus.run(|b| {
        let exe = std::env::current_exe().unwrap_or_default();
        if actions::shell("runas", &exe.to_string_lossy(), "--yeni") { unsafe { let _ = PostMessageW(Some(HWND(b.hwnd as _)), WM_EXIT, WPARAM(0), LPARAM(0)); } }
        else { b.toast(tl("Yönetici izni verilmedi, normal yetkiyle devam ediliyor.", "Admin permission was not granted; continuing with normal rights."), false); }
    });
}
/// Saatin yanındaki simgenin sağ tık menüsü.
unsafe fn tray_menu(h: HWND) {
    let Ok(m) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(m, MF_STRING, 1, pw(&wide(tl("Nabız'ı aç", "Open Pulse"))));
    let _ = AppendMenuW(m, MF_STRING, 2, pw(&wide(tl("Arka planın RAM'ini boşalt", "Free background RAM"))));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(m, MF_STRING, 3, pw(&wide(tl("Tamamen çık", "Quit"))));
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let _ = SetForegroundWindow(h);
    let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None).0;
    let _ = DestroyMenu(m);
    match c { 1 => actions::show_window(h.0 as isize), 2 => W.with(|x| if let Ok(mut b) = x.try_borrow_mut() { if let Some(w) = b.as_mut() { w.app.trim_background(); } }), 3 => { let _ = PostMessageW(Some(h), WM_EXIT, WPARAM(0), LPARAM(0)); } _ => {} }
}
