//! Pano geçmişi. Bellekte tutulmaz: her kayıt, yalnız bu Windows hesabının açabileceği şekilde şifrelenip diske yazılır.
use crate::app::*;
use crate::gfx::*;
use crate::lang::tl;
use crate::nt::from_wide;
use crate::util::fold;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::SHCreateMemStream;

/// Ctrl+Alt+V alınabildi mi?
pub static HOT: AtomicBool = AtomicBool::new(false);
const TEXTS: usize = 100;
const IMAGES: usize = 20;
const TEXT_MAX: usize = 200_000;

pub fn dir() -> PathBuf { std::env::current_exe().unwrap_or_default().with_file_name("pano") }

/// Şifre, erişim anahtarı ya da kart numarasına benziyor mu? Emin olunamayan kaydedilmez.
pub fn secret(s: &str) -> bool {
    let s = s.trim(); let n = s.chars().count();
    let d: Vec<u32> = s.chars().filter(|c| !matches!(c, ' ' | '-')).map_while(|c| c.to_digit(10)).collect();
    if (13..=19).contains(&d.len()) && s.chars().all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-')) {
        let sum: u32 = d.iter().rev().enumerate().map(|(i, x)| if i % 2 == 1 { let y = x * 2; if y > 9 { y - 9 } else { y } } else { *x }).sum();
        if sum % 10 == 0 { return true; }
    }
    let low = s.to_lowercase();
    if low.contains("-----begin") && low.contains("private key") { return true; }
    if s.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | ':' | ',' | ';')).any(|w| w.len() >= 20 && ["sk-", "sk_", "ghp_", "gho_", "github_pat_", "xox", "AKIA", "AIza", "eyJ", "glpat-", "npm_"].iter().any(|p| w.starts_with(p))) { return true; }
    if n < 6 || n > 128 || s.contains(char::is_whitespace) { return false; }
    // Adres, dosya yolu ve e-posta şifre değildir.
    if low.starts_with("http") || low.starts_with("www.") || s.contains("\\") || s.contains('/') && s.contains('.') || (s.contains('@') && s.rsplit('@').next().is_some_and(|x| x.contains('.') && x.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')))) { return false; }
    let k = [s.chars().any(|c| c.is_lowercase()), s.chars().any(|c| c.is_uppercase()), s.chars().any(|c| c.is_ascii_digit()), s.chars().any(|c| !c.is_alphanumeric())];
    k[2] && k.iter().filter(|x| **x).count() >= 3 || (n >= 24 && k[2] && s.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn blob(d: &[u8], enc: bool) -> Option<Vec<u8>> {
    unsafe {
        let i = CRYPT_INTEGER_BLOB { cbData: d.len() as u32, pbData: d.as_ptr() as _ };
        let mut o = CRYPT_INTEGER_BLOB::default();
        if enc { CryptProtectData(&i, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o).ok()?; } else { CryptUnprotectData(&i, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o).ok()?; }
        let v = std::slice::from_raw_parts(o.pbData, o.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(o.pbData as _)));
        Some(v)
    }
}
fn files(d: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(d).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "t" || x == "r")).collect()).unwrap_or_default();
    v.sort_by(|a, b| b.file_name().cmp(&a.file_name())); v
}
fn store(d: &Path, ext: &str, data: &[u8]) -> Option<()> {
    std::fs::create_dir_all(d).ok()?;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    std::fs::write(d.join(format!("{ms:014}.{ext}")), blob(data, true)?).ok()?;
    for (e, max) in [("t", TEXTS), ("r", IMAGES)] { for p in files(d).into_iter().filter(|p| p.extension().is_some_and(|x| x == e)).skip(max) { let _ = std::fs::remove_file(p); } }
    Some(())
}

/// Panodaki 32 bit piksele çevrilir: genişlik, yükseklik, BGRA.
fn dib(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if b.len() < 40 { return None; }
    unsafe {
        let h = std::ptr::read_unaligned(b.as_ptr() as *const BITMAPINFOHEADER);
        let (w, t) = (h.biWidth, h.biHeight.abs());
        if w <= 0 || t <= 0 || w > 16000 || t > 16000 || (h.biSize as usize) < 40 || !matches!(h.biBitCount, 1 | 4 | 8 | 16 | 24 | 32) { return None; }
        let pal = if h.biBitCount <= 8 { if h.biClrUsed > 0 { (h.biClrUsed as usize).min(256) } else { 1 << h.biBitCount } } else { h.biClrUsed.min(256) as usize };
        let off = h.biSize as usize + if h.biSize == 40 && h.biCompression == 3 { 12 } else { 0 } + pal * 4;
        let row = (w as usize * h.biBitCount as usize).div_ceil(32) * 4;
        // Sıkıştırılmış ya da eksik görüntü okunmaz.
        if !matches!(h.biCompression, 0 | 3) || b.len() < off + row * t as usize { return None; }
        let mut v = b.to_vec(); v.resize(v.len() + 8, 0);
        let o = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -t, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let mut out = None;
        if let Ok(bm) = CreateDIBSection(Some(dc), &o, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, bm.into());
            if StretchDIBits(dc, 0, 0, w, t, 0, 0, w, t, Some(v.as_ptr().add(off) as _), v.as_ptr() as _, DIB_RGB_COLORS, SRCCOPY) > 0 {
                let _ = GdiFlush();
                let mut px = std::slice::from_raw_parts(bits as *const u8, (w * t * 4) as usize).to_vec();
                for p in px.chunks_mut(4) { p[3] = 255; }
                out = Some((w as u32, t as u32, px));
            }
            SelectObject(dc, old); let _ = DeleteObject(bm.into());
        }
        let _ = DeleteDC(dc);
        out
    }
}
fn png(w: u32, h: u32, px: &[u8]) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let b = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGR, w * 4, px)?;
        let s = SHCreateMemStream(None).ok_or(Error::empty())?;
        let e = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        e.Initialize(&s, WICBitmapEncoderNoCache)?;
        let mut fr = None; e.CreateNewFrame(&mut fr, std::ptr::null_mut())?;
        let fr = fr.ok_or(Error::empty())?; fr.Initialize(None)?; fr.WriteSource(&b, std::ptr::null())?; fr.Commit()?; e.Commit()?;
        let mut st = STATSTG::default(); s.Stat(&mut st, STATFLAG_NONAME)?;
        s.Seek(0, STREAM_SEEK_SET, None)?;
        let mut v = vec![0u8; st.cbSize as usize]; let mut n = 0;
        s.Read(v.as_mut_ptr() as _, v.len() as u32, Some(&mut n)).ok()?; v.truncate(n as usize);
        Ok(v)
    }
}
use windows::core::Error;
/// max: uzun kenar sınırı (0: olduğu gibi).
fn unpng(d: &[u8], max: u32) -> windows::core::Result<(u32, u32, u32, u32, Vec<u8>)> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let s = SHCreateMemStream(Some(d)).ok_or(Error::empty())?;
        let fr = f.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let (mut w, mut h) = (0, 0); fr.GetSize(&mut w, &mut h)?;
        let k = if max > 0 { (max as f32 / w.max(h).max(1) as f32).min(1.0) } else { 1.0 };
        let (a, b) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
        let c = f.CreateFormatConverter()?;
        c.Initialize(&fr, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let z = f.CreateBitmapScaler()?; z.Initialize(&c, a, b, WICBitmapInterpolationModeFant)?;
        let mut px = vec![0u8; (a * b * 4) as usize]; z.CopyPixels(std::ptr::null(), a * 4, &mut px)?;
        Ok((w, h, a, b, px))
    }
}

struct Open;
impl Open { fn new() -> Option<Self> { for _ in 0..12 { if unsafe { OpenClipboard(None) }.is_ok() { return Some(Open); } std::thread::sleep(Duration::from_millis(25)); } None } }
impl Drop for Open { fn drop(&mut self) { unsafe { let _ = CloseClipboard(); } } }
unsafe fn read(fmt: u32, max: usize) -> Option<Vec<u8>> {
    let h = HGLOBAL(GetClipboardData(fmt).ok()?.0); let n = GlobalSize(h); if n == 0 || n > max { return None; }
    let p = GlobalLock(h) as *const u8; if p.is_null() { return None; }
    let v = std::slice::from_raw_parts(p, n).to_vec(); let _ = GlobalUnlock(h); Some(v)
}
enum Got { Text(String), Image(Vec<u8>) }
/// Kaynak uygulama "kaydetme" dediyse hiç okunmaz (şifre yöneticileri böyle işaretler).
fn take() -> Option<Got> {
    let _o = Open::new()?;
    unsafe {
        for n in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] { if IsClipboardFormatAvailable(RegisterClipboardFormatW(n)).is_ok() { return None; } }
        let c = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if IsClipboardFormatAvailable(c).is_ok() && read(c, 64).is_none_or(|v| v.iter().take(4).all(|b| *b == 0)) { return None; }
        if IsClipboardFormatAvailable(13).is_ok() {
            let v = read(13, TEXT_MAX * 2 + 2)?; let v: Vec<u16> = v.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let s = from_wide(&v); return (!s.trim().is_empty()).then_some(Got::Text(s));
        }
        if IsClipboardFormatAvailable(8).is_ok() { return read(8, 64 << 20).map(Got::Image); }
    }
    None
}
/// Pano değişince arka planda çağrılır.
pub fn grab() -> bool {
    static LAST: Mutex<u64> = Mutex::new(0);
    std::thread::sleep(Duration::from_millis(60));
    let Some(g) = take() else { return false };
    let h = match &g { Got::Text(s) => aid(s), Got::Image(b) => aid(b) };
    { let mut l = LAST.lock().unwrap(); if *l == h { return false; } *l = h; }
    match g {
        Got::Text(s) => if !secret(&s) { store(&dir(), "t", s.as_bytes()); },
        Got::Image(b) => unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if let Some((w, h, px)) = dib(&b) { drop(b); if let Ok(p) = png(w, h, &px) { store(&dir(), "r", &p); } }
            CoUninitialize();
        },
    }
    true
}

pub struct Item { file: PathBuf, text: String, low: String, size: (u32, u32), pic: Option<Arc<Icon>> }
fn load(d: &Path) -> Vec<Item> {
    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
    let mut seen = std::collections::HashSet::new(); let mut v = vec![];
    for p in files(d) {
        let Some(b) = std::fs::read(&p).ok().and_then(|b| blob(&b, false)) else { continue };
        if !seen.insert(aid(&b)) { let _ = std::fs::remove_file(&p); continue; } // aynısı daha yeni kayıtta var
        if p.extension().is_some_and(|x| x == "t") { let s = String::from_utf8_lossy(&b).into_owned(); v.push(Item { low: fold(&s), text: s, file: p, size: (0, 0), pic: None }); }
        else if let Ok((w, h, a, c, px)) = unpng(&b, 96) { v.push(Item { low: tl("resim", "image").into(), text: String::new(), file: p, size: (w, h), pic: Some(Arc::new(Icon { w: a, h: c, px })) }); }
    }
    unsafe { CoUninitialize(); }
    v
}
/// Kaydı panoya geri koyar.
fn put(p: &Path) -> bool {
    let Some(b) = std::fs::read(p).ok().and_then(|b| blob(&b, false)) else { return false };
    if p.extension().is_some_and(|x| x == "t") { crate::clip_set(&String::from_utf8_lossy(&b)); return true; }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = unpng(&b, 0); CoUninitialize();
        let Ok((_, _, w, h, px)) = r else { return false };
        let hd = BITMAPINFOHEADER { biSize: 40, biWidth: w as i32, biHeight: h as i32, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let Ok(m) = GlobalAlloc(GMEM_MOVEABLE, 40 + px.len()) else { return false };
        let q = GlobalLock(m) as *mut u8; if q.is_null() { return false; }
        std::ptr::copy_nonoverlapping(&hd as *const _ as *const u8, q, 40);
        let row = w as usize * 4; for y in 0..h as usize { std::ptr::copy_nonoverlapping(px.as_ptr().add((h as usize - 1 - y) * row), q.add(40 + y * row), row); }
        let _ = GlobalUnlock(m);
        let Some(_o) = Open::new() else { let _ = GlobalFree(Some(m)); return false };
        let _ = EmptyClipboard();
        if SetClipboardData(8, Some(HANDLE(m.0))).is_err() { let _ = GlobalFree(Some(m)); return false; }
    }
    true
}
/// Panoya koyar, önceki pencereye dönülünce Ctrl+V gönderir.
pub fn paste(b: &Bus, p: PathBuf, to: isize) {
    b.run(move |b| {
        if !put(&p) { b.toast(tl("Panoya konamadı.", "Could not copy it."), false); return; }
        std::thread::sleep(Duration::from_millis(150));
        unsafe {
            if to == 0 || windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize != to { return; }
            let k = |vk: VIRTUAL_KEY, up: bool| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } } };
            SendInput(&[k(VK_CONTROL, false), k(VK_V, false), k(VK_V, true), k(VK_CONTROL, true)], std::mem::size_of::<INPUT>() as i32);
        }
    });
}

#[derive(Default)]
pub struct View { text: Text, items: Arc<Mutex<Option<Vec<Item>>>>, sel: usize, sc: f32, q: String, sure: bool }
impl View { pub fn new() -> Self { let v = View::default(); let i = v.items.clone(); std::thread::spawn(move || { let x = load(&dir()); *i.lock().unwrap() = Some(x); }); v } }
impl App {
    /// Dönen: yapıştırılacak kayıt, kapansın mı, sürüyor mu.
    pub fn clip_ui(&mut self, ui: &mut Ui, area: R, f: &mut View) -> (Option<PathBuf>, bool, bool) {
        let t = ui.t; let text = &mut f.text;
        ui.g.rect(area, t.panel, 1.0);
        let mut c = area.inset(14.0);
        *ui.focus = 1;
        ui.textbox(1, c.top(44.0), text, tl("Kopyaladıklarında ara", "Search what you copied"), I_SEARCH); c.top(8.0);
        let q = fold(text.s.trim()); if q != f.q { f.q = q.clone(); f.sel = 0; f.sc = 0.0; }
        let mut foot = c.bottom(30.0); c.bottom(4.0);
        let mut g = f.items.lock().unwrap();
        let Some(all) = g.as_mut() else { ui.g.text(c, tl("Okunuyor…", "Reading…"), St::Body, t.dim, Al::C); return (None, ui.i.key(0x1B), true) };
        if !all.is_empty() {
            if f.sure {
                if ui.rbutton(&mut foot, "", tl("Evet, hepsini sil", "Yes, delete all"), Kind::Danger) { for x in all.iter() { let _ = std::fs::remove_file(&x.file); } all.clear(); f.sure = false; }
                if ui.rbutton(&mut foot, "", tl("Vazgeç", "Cancel"), Kind::Plain) { f.sure = false; }
            } else if ui.rbutton(&mut foot, "", tl("Hepsini sil…", "Delete all…"), Kind::Ghost) { f.sure = true; }
        }
        ui.text(foot, tl("Enter: yapıştır    Delete: sil    Esc: kapat", "Enter: paste    Delete: remove    Esc: close"), St::Small, t.dim);
        let v: Vec<usize> = (0..all.len()).filter(|i| q.split_whitespace().all(|w| all[*i].low.contains(w))).collect();
        if v.is_empty() { ui.g.text(c, if !self.set.clip { tl("Pano geçmişi kapalı. Ayarlar'dan açabilirsin.", "Clipboard history is off. Turn it on in Settings.") } else if all.is_empty() { tl("Henüz bir şey yok. Kopyaladıkların burada birikecek.", "Nothing yet. What you copy will show up here.") } else { tl("Bir şey bulunamadı.", "Nothing found.") }, St::Body, t.dim, Al::C); }
        const H: f32 = 50.0; let n = v.len(); f.sel = f.sel.min(n.saturating_sub(1));
        let mut mv = false;
        if ui.i.key(0x28) && f.sel + 1 < n { f.sel += 1; mv = true; }
        if ui.i.key(0x26) && f.sel > 0 { f.sel -= 1; mv = true; }
        if mv { let y = f.sel as f32 * H; if y < f.sc { f.sc = y; } else if y + H > f.sc + c.h { f.sc = y + H - c.h; } }
        let (mut out, mut del) = (None, None);
        ui.scroll(1, c, n as f32 * H, &mut f.sc); ui.g.clip(c); ui.clip = c;
        for (i, k) in v.iter().enumerate() {
            let y = c.y + i as f32 * H - f.sc; if y + H < c.y || y > c.y + c.h { continue; }
            let x = &all[*k]; let b = r(c.x, y, c.w - 13.0, H - 2.0);
            if i == f.sel { ui.g.rrect(b, 6.0, t.accent, 0.18); }
            ui.glow(aid(("pano", i)), b, 6.0, 0.6);
            let mut q = b.pad(10.0);
            let cl = q.right(30.0); if ui.button(cl.mid(26.0), "\u{E711}", "", Kind::Ghost) { del = Some(*k); }
            if let Some(p) = &x.pic {
                let z = q.left(70.0); let s = (60.0 / p.w as f32).min(38.0 / p.h as f32); ui.g.icon(r(z.x, y + (H - 2.0 - p.h as f32 * s) / 2.0, p.w as f32 * s, p.h as f32 * s), p);
                ui.text(q, &lf!("Resim, {} × {}", "Image, {} × {}", x.size.0, x.size.1), St::Body, t.text);
            } else {
                let mut l = x.text.lines().map(str::trim).filter(|l| !l.is_empty()); let one = |s: &str| s.chars().take(160).collect::<String>();
                let a = one(l.next().unwrap_or("")); let more = l.next().map(one);
                if let Some(m) = more { ui.text(r(q.x, q.y + 4.0, q.w, 21.0), &a, St::Body, t.text); ui.text(r(q.x, q.y + 24.0, q.w, 18.0), &m, St::Small, t.dim); } else { ui.text(q, &a, St::Body, t.text); }
            }
            let hit = r(b.x, b.y, b.w - 42.0, b.h); if ui.hover(hit) { ui.hand = true; } if ui.click(hit) { out = Some(x.file.clone()); }
        }
        ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6); ui.g.border(area, 0.0, t.line);
        if ui.i.key(0x0D) { if let Some(k) = v.get(f.sel) { out = Some(all[*k].file.clone()); } }
        // Yazı kutusunda silinecek harf varken Delete harfi siler.
        if ui.i.key(0x2E) && text.caret >= text.s.chars().count() { del = v.get(f.sel).copied(); }
        if let Some(k) = del { let x = all.remove(k); let _ = std::fs::remove_file(&x.file); }
        (out, ui.i.key(0x1B), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn sifre_benzeri_atlanir() {
        for s in ["Ankara2024!", "xK9#mP2$vL", "sk-ant-api03-abcdefghijklmnop", "anahtar = ghp_abcdefghijklmnopqrstuv", "4111 1111 1111 1111", "-----BEGIN RSA PRIVATE KEY-----\nabc", "a1b2c3d4e5f6a7b8c9d0e1f2a3b4"] { assert!(secret(s), "{s}"); }
        for s in ["Merhaba dünya", "https://ornek.com/Sayfa1?x=2", "D:\\Nabiz\\nabiz.exe", "Ad.Soyad1@ornek.com", "123456", "MaceraciHareket", "0532 123 45 67", "Toplantı 14:30'da, Kat 3!"] { assert!(!secret(s), "{s}"); }
    }
    #[test] fn sifreli_saklanir_ve_sinirli() {
        let d = std::env::temp_dir().join(format!("nabiz-pano-{}", std::process::id()));
        store(&d, "t", "gizli olmayan yazı".as_bytes()).unwrap();
        let raw = std::fs::read(&files(&d)[0]).unwrap(); assert!(!raw.windows(5).any(|w| w == b"gizli"));
        std::thread::sleep(Duration::from_millis(3)); store(&d, "t", "gizli olmayan yazı".as_bytes()).unwrap();
        let v = load(&d); assert_eq!(v.len(), 1); assert_eq!(v[0].text, "gizli olmayan yazı"); assert_eq!(files(&d).len(), 1);
        for i in 0..TEXTS + 5 { std::fs::write(d.join(format!("{i:014}.t")), "x").unwrap(); } store(&d, "t", b"son"); assert_eq!(files(&d).len(), TEXTS);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn resim_gidip_gelir() {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        // 2×2, 24 bit, alttan üste: alt satır mavi-yeşil, üst satır kırmızı-beyaz.
        let mut b = vec![0u8; 40]; b[0] = 40; b[4] = 2; b[8] = 2; b[12] = 1; b[14] = 24;
        b.extend([255, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0]);
        let (w, h, px) = dib(&b).unwrap(); assert_eq!((w, h, &px[..8]), (2, 2, &[0, 0, 255, 255, 255, 255, 255, 255][..]));
        let p = png(w, h, &px).unwrap(); let q = unpng(&p, 0).unwrap(); assert_eq!((q.0, q.1, q.4), (2, 2, px));
        assert!(dib(&b[..50]).is_none() && dib(&[0; 10]).is_none());
    }
}
