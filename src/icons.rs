//! Program simgelerini arka planda çıkarır.
use crate::gfx::Icon;
use crate::nt::{pw, wide};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Mağaza ve Başlat menüsü uygulamalarının simgesi.
fn load_app(path: &str) -> Option<Icon> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    const N: i32 = 32;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(pw(&wide(path)), None).ok()?;
        let b = f.GetImage(windows::Win32::Foundation::SIZE { cx: N, cy: N }, SIIGBF_ICONONLY).ok()?;
        let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: N, biHeight: -N, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut px = vec![0u8; (N * N * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let n = GetDIBits(dc, b, 0, N as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        let _ = DeleteDC(dc); let _ = DeleteObject(b.into());
        if n == 0 { return None; }
        if px.chunks(4).all(|p| p[3] == 0) { for p in px.chunks_mut(4) { p[3] = 255; } }
        Some(Icon { w: N as u32, h: N as u32, px })
    }
}

pub fn load(path: &str) -> Option<Icon> {
    if path.starts_with("shell:") { return load_app(path); }
    const N: i32 = 32;
    unsafe {
        let mut ic = HICON::default();
        if SHDefExtractIconW(pw(&wide(path)), 0, 0, Some(&mut ic), None, N as u32).0 != 0 || ic.is_invalid() { return None; }
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: N, biHeight: -N, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let mut out = None;
        if let Ok(b) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, b.into());
            if DrawIconEx(dc, 0, 0, ic, N, N, 0, None, DI_NORMAL).is_ok() {
                let _ = GdiFlush();
                let mut px = std::slice::from_raw_parts(bits as *const u8, (N * N * 4) as usize).to_vec();
                // Eski simgelerde saydamlık kanalı boştur.
                if px.chunks(4).all(|p| p[3] == 0) { for p in px.chunks_mut(4) { if p[0] | p[1] | p[2] != 0 { p[3] = 255; } } }
                out = Some(Icon { w: N as u32, h: N as u32, px });
            }
            SelectObject(dc, old);
            let _ = DeleteObject(b.into());
        }
        let _ = DeleteDC(dc);
        let _ = DestroyIcon(ic);
        out
    }
}
