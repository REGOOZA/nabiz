//! Direct2D çizim katmanı ve küçük "anlık" arayüz öğeleri.
use crate::nt::{pw, wide};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows_numerics::{Matrix3x2, Vector2};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
pub fn r(x: f32, y: f32, w: f32, h: f32) -> R { R { x, y, w, h } }
impl R {
    pub fn has(&self, p: (f32, f32)) -> bool { p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h }
    pub fn inset(&self, d: f32) -> R { r(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0)) }
    pub fn pad(&self, dx: f32) -> R { r(self.x + dx, self.y, (self.w - 2.0 * dx).max(0.0), self.h) }
    pub fn top(&mut self, h: f32) -> R { let o = r(self.x, self.y, self.w, h); self.y += h; self.h = (self.h - h).max(0.0); o }
    pub fn bottom(&mut self, h: f32) -> R { self.h = (self.h - h).max(0.0); r(self.x, self.y + self.h, self.w, h) }
    pub fn left(&mut self, w: f32) -> R { let o = r(self.x, self.y, w, self.h); self.x += w; self.w = (self.w - w).max(0.0); o }
    pub fn right(&mut self, w: f32) -> R { self.w = (self.w - w).max(0.0); r(self.x + self.w, self.y, w, self.h) }
    pub fn mid(&self, h: f32) -> R { r(self.x, self.y + (self.h - h) / 2.0, self.w, h) }
    fn d(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h } }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Theme { pub bg: u32, pub side: u32, pub panel: u32, pub raise: u32, pub line: u32, pub text: u32, pub dim: u32, pub accent: u32, pub on_accent: u32, pub red: u32, pub amber: u32, pub blue: u32, pub violet: u32 }
pub const DARK: Theme = Theme { bg: 0x14171C, side: 0x0F1216, panel: 0x1B1F26, raise: 0x272D37, line: 0x2A303A, text: 0xE8EBF0, dim: 0x929BAA, accent: 0x45C9A5, on_accent: 0x06231B, red: 0xF26B6B, amber: 0xEDB54A, blue: 0x5EA8F2, violet: 0xAE93F5 };
pub const LIGHT: Theme = Theme { bg: 0xF6F7F9, side: 0xECEEF2, panel: 0xFFFFFF, raise: 0xE4E8EE, line: 0xD9DEE6, text: 0x1A1F27, dim: 0x5D6777, accent: 0x0B8567, on_accent: 0xFFFFFF, red: 0xC93636, amber: 0x9A6500, blue: 0x1F6FC4, violet: 0x6C4FC9 };

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum St { Body, Small, Bold, Title, Big, Icon }
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Al { L, C, R }

pub struct Icon { pub w: u32, pub h: u32, pub px: Vec<u8> }
pub struct Gfx {
    fac: ID2D1Factory, dw: IDWriteFactory, rt: Option<ID2D1DCRenderTarget>, buf: Option<Buf>, hwnd: HWND, br: Option<ID2D1SolidColorBrush>,
    fmts: Vec<IDWriteTextFormat>, cache: HashMap<u64, (IDWriteTextLayout, u32)>, frame: u32, bmps: HashMap<usize, ID2D1Bitmap>, round: ID2D1StrokeStyle,
    an: HashMap<u64, (f32, u32)>, tgt: HashMap<u32, (f32, f32)>, dt: f32, last: Instant, off: (f32, f32), pub moving: bool, pub motion: bool,
}
/// Canlandırma kimliği.
/// Grafikteki tek saniyelik dikenleri yumuşatır. En yeni değer olduğu gibi kalır.
fn soft(v: &[f32]) -> Vec<f32> {
    let mut a = v.to_vec();
    for _ in 0..2 { let b = a.clone(); for i in 0..b.len().saturating_sub(1) { a[i] = (b[i.saturating_sub(1)] + 2.0 * b[i] + b[i + 1]) / 4.0; } }
    a
}
/// Eğrinin her noktadaki eğimi; eğri iki değerin arasından dışarı taşmaz.
fn slopes(y: &[f32]) -> Vec<f32> {
    let n = y.len(); let mut m = vec![0.0; n];
    for i in 1..n.saturating_sub(1) { let (a, b) = (y[i] - y[i - 1], y[i + 1] - y[i]); if a * b > 0.0 { m[i] = 2.0 * a * b / (a + b); } }
    m
}
pub fn aid(x: impl Hash) -> u64 { let mut h = std::collections::hash_map::DefaultHasher::new(); x.hash(&mut h); h.finish() }
pub fn mix(a: u32, b: u32, t: f32) -> u32 { let f = |s: u32| { let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32); ((x + (y - x) * t.clamp(0.0, 1.0)).round() as u32) << s }; f(16) | f(8) | f(0) }
fn col(c: u32, a: f32) -> D2D1_COLOR_F { D2D1_COLOR_F { r: (c >> 16 & 255) as f32 / 255.0, g: (c >> 8 & 255) as f32 / 255.0, b: (c & 255) as f32 / 255.0, a } }

/// Pencerenin tek çizim arabelleği.
struct Buf { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, size: (u32, u32) }
impl Buf {
    unsafe fn new(size: (u32, u32)) -> Result<Buf> {
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: size.0 as i32, biHeight: -(size.1 as i32), biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let dc = CreateCompatibleDC(None);
        Ok(Buf { dc, bmp, old: SelectObject(dc, bmp.into()), size })
    }
}
impl Drop for Buf { fn drop(&mut self) { unsafe { SelectObject(self.dc, self.old); let _ = DeleteObject(self.bmp.into()); let _ = DeleteDC(self.dc); } } }

impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let fac: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fmts = vec![];
            for (f, sz, wt) in [("Segoe UI", 13.0, 400), ("Segoe UI", 11.5, 400), ("Segoe UI", 13.0, 600), ("Segoe UI", 19.0, 600), ("Segoe UI", 28.0, 600), ("Segoe Fluent Icons", 15.0, 400)] {
                let t = dw.CreateTextFormat(pw(&wide(f)), None, DWRITE_FONT_WEIGHT(wt), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, sz, w!("tr-TR"))?;
                t.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let e = dw.CreateEllipsisTrimmingSign(&t)?;
                t.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &e)?;
                fmts.push(t);
            }
            let round = fac.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, dashStyle: D2D1_DASH_STYLE_SOLID, dashOffset: 0.0 }, None)?;
            Ok(Gfx { fac, dw, rt: None, buf: None, hwnd: HWND::default(), br: None, fmts, cache: HashMap::new(), frame: 0, bmps: HashMap::new(), round, an: HashMap::new(), tgt: HashMap::new(), dt: 0.016, last: Instant::now(), off: (0.0, 0.0), moving: false, motion: true })
        }
    }
    pub fn begin(&mut self, hwnd: HWND, size: (u32, u32), dpi: f32, bg: u32) -> Result<()> {
        unsafe {
            self.hwnd = hwnd;
            if self.rt.is_none() {
                let rt = self.fac.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }, ..Default::default() })?;
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
                self.br = Some(rt.CreateSolidColorBrush(&col(0, 1.0), None)?);
                self.rt = Some(rt);
                self.bmps.clear();
            }
            if self.buf.as_ref().is_none_or(|b| b.size != size) { self.buf = None; self.buf = Some(Buf::new(size)?); }
            let rt = self.rt.as_ref().unwrap();
            rt.BindDC(self.buf.as_ref().unwrap().dc, &RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 })?;
            rt.SetDpi(dpi, dpi);
            rt.BeginDraw();
            rt.Clear(Some(&col(bg, 1.0)));
        }
        self.frame = self.frame.wrapping_add(1);
        let e = self.last.elapsed().as_secs_f32();
        self.last = Instant::now();
        self.dt = if self.moving { e.clamp(0.001, 0.034) } else { 0.016 };
        self.moving = false;
        self.shift(0.0, 0.0);
        Ok(())
    }
    pub fn end(&mut self) {
        // Ekran kartı sürücüsü sıfırlanırsa hedefi bırak, sonraki karede yeniden kurulur.
        if unsafe { self.rt.as_ref().unwrap().EndDraw(None, None) }.is_err() { self.rt = None; self.br = None; self.bmps.clear(); }
        else if let Some(b) = &self.buf { unsafe { let w = GetDC(Some(self.hwnd)); let _ = BitBlt(w, 0, 0, b.size.0 as i32, b.size.1 as i32, Some(b.dc), 0, 0, SRCCOPY); ReleaseDC(Some(self.hwnd), w); } }
        let f = self.frame;
        // Değişen sayıların eski yazıları birikmesin; bellek kullanımının çoğu buradan gelir.
        if f % 4 == 0 { self.cache.retain(|_, v| f.wrapping_sub(v.1) < 4); self.an.retain(|_, v| f.wrapping_sub(v.1) < 4); }
    }
    pub fn trim(&mut self) { self.cache.clear(); self.bmps.clear(); self.rt = None; self.br = None; self.buf = None; self.cache.shrink_to_fit(); self.bmps.shrink_to_fit(); self.an = HashMap::new(); }
    /// Değeri hedefe yumuşakça götürür. fresh: ekrana yeni geldiyse başlayacağı yer.
    pub fn ease(&mut self, id: u64, to: f32, ms: f32, fresh: Option<f32>, eps: f32) -> f32 {
        if !self.motion { return to; }
        let f = self.frame;
        let e = self.an.entry(id).or_insert((fresh.unwrap_or(to), f));
        if f.wrapping_sub(e.1) > 1 { e.0 = fresh.unwrap_or(to); }
        e.1 = f;
        let d = to - e.0;
        if d.abs() <= eps { e.0 = to; } else { e.0 += d * (1.0 - (-self.dt * 1000.0 / ms).exp()); self.moving = true; }
        e.0
    }
    /// Bu öğe önceki karede çizilmediyse doğru: sayfa yeni açılmış demektir.
    pub fn opened(&mut self, id: u64) -> bool { let f = self.frame; self.an.insert(id, (1.0, f)).is_none_or(|e| f.wrapping_sub(e.1) > 1) }
    /// 0..1 arası üzerine gelme miktarı; hareketsiz öğeler yer tutmaz.
    pub fn glow(&mut self, id: u64, on: bool) -> f32 {
        if !on && !self.an.contains_key(&id) { return 0.0; }
        let v = self.ease(id, on as u8 as f32, 55.0, Some(0.0), 0.01);
        if v == 0.0 { self.an.remove(&id); }
        v
    }
    fn place(&self, x: f32, y: f32, s: f32) { unsafe { self.t().SetTransform(&Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: x, M32: y }); } }
    /// Bundan sonra çizilen her şeyi kaydırır (yalnız görüntü; tıklama yeri değişmez).
    pub fn shift(&mut self, x: f32, y: f32) { self.off = (x.round(), y.round()); self.place(self.off.0, self.off.1, 1.0); }
    pub fn zoom(&self, cx: f32, cy: f32, s: f32) { self.place(cx * (1.0 - s) + self.off.0, cy * (1.0 - s) + self.off.1, s); }
    pub fn unzoom(&self) { self.place(self.off.0, self.off.1, 1.0); }
    fn t(&self) -> &ID2D1DCRenderTarget { self.rt.as_ref().unwrap() }
    fn b(&self, c: u32, a: f32) -> &ID2D1SolidColorBrush { let b = self.br.as_ref().unwrap(); unsafe { b.SetColor(&col(c, a)); } b }
    pub fn rect(&self, x: R, c: u32, a: f32) { unsafe { self.t().FillRectangle(&x.d(), self.b(c, a)); } }
    pub fn rrect(&self, x: R, rad: f32, c: u32, a: f32) { unsafe { self.t().FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: x.d(), radiusX: rad, radiusY: rad }, self.b(c, a)); } }
    pub fn border(&self, x: R, rad: f32, c: u32) { let x = x.inset(0.5); unsafe { self.t().DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: x.d(), radiusX: rad, radiusY: rad }, self.b(c, 1.0), 1.0, None); } }
    pub fn clip(&self, x: R) { unsafe { self.t().PushAxisAlignedClip(&x.d(), D2D1_ANTIALIAS_MODE_ALIASED); } }
    pub fn unclip(&self) { unsafe { self.t().PopAxisAlignedClip(); } }
    fn layout(&mut self, s: &str, st: St, al: Al, w: f32, h: f32, wrap: bool) -> Option<IDWriteTextLayout> {
        let mut k = std::collections::hash_map::DefaultHasher::new();
        (s, st, al, w.to_bits(), h.to_bits(), wrap).hash(&mut k);
        let k = k.finish();
        if let Some(e) = self.cache.get_mut(&k) { e.1 = self.frame; return Some(e.0.clone()); }
        unsafe {
            let u: Vec<u16> = s.encode_utf16().take(4000).collect();
            let l = self.dw.CreateTextLayout(&u, &self.fmts[st as usize], w.max(0.0), h.max(0.0)).ok()?;
            let _ = l.SetTextAlignment(match al { Al::L => DWRITE_TEXT_ALIGNMENT_LEADING, Al::C => DWRITE_TEXT_ALIGNMENT_CENTER, Al::R => DWRITE_TEXT_ALIGNMENT_TRAILING });
            if wrap { let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP); let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR); }
            self.cache.insert(k, (l.clone(), self.frame));
            Some(l)
        }
    }
    pub fn text(&mut self, x: R, s: &str, st: St, c: u32, al: Al) {
        if s.is_empty() || x.w < 1.0 { return; }
        if let Some(l) = self.layout(s, st, al, x.w, x.h, false) { unsafe { self.t().DrawTextLayout(Vector2 { X: x.x, Y: x.y }, &l, self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP); } }
    }
    /// Satır kaydırarak yazar, kullanılan yüksekliği döner.
    pub fn para(&mut self, x: R, s: &str, st: St, c: u32) -> f32 {
        let Some(l) = self.layout(s, st, Al::L, x.w, x.h, true) else { return 0.0 };
        unsafe { self.t().DrawTextLayout(Vector2 { X: x.x, Y: x.y }, &l, self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP); }
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { let _ = l.GetMetrics(&mut m); }
        m.height.min(x.h).ceil()
    }
    pub fn width(&mut self, s: &str, st: St) -> f32 {
        let Some(l) = self.layout(s, st, Al::L, 4000.0, 20.0, false) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { let _ = l.GetMetrics(&mut m); }
        m.widthIncludingTrailingWhitespace.ceil()
    }
    fn grad(&self, x: R, a: u32, b: u32) -> Option<ID2D1LinearGradientBrush> {
        unsafe {
            let st = [D2D1_GRADIENT_STOP { position: 0.0, color: col(a, 1.0) }, D2D1_GRADIENT_STOP { position: 1.0, color: col(b, 1.0) }];
            let c = self.t().CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
            self.t().CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2 { X: x.x, Y: x.y }, endPoint: Vector2 { X: x.x + x.w * 0.55, Y: x.y + x.h } }, None, &c).ok()
        }
    }
    /// Kalınlığı olan pasta: koyu tabak, üstünde tepeden saat yönünde v (0..1) kadar renkli dilim. pop dilimi dışarı çeker.
    pub fn pie(&self, cx: f32, cy: f32, rad: f32, v: f32, pop: f32, base: u32, c: u32) {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let deep = (rad * 0.16).round().max(2.0);
        let disc = r(cx - rad, cy - rad, rad * 2.0, rad * 2.0);
        for i in 0..4 { let e = i as f32 * 1.3; self.rrect(r(disc.x - e, disc.y + deep + 1.0 - e * 0.4, disc.w + e * 2.0, disc.h + e * 1.4), rad + e, 0, 0.07); }
        let ell = |x: R, top: u32, bot: u32| if let Some(b) = self.grad(x, top, bot) { unsafe { self.t().FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: x.d(), radiusX: rad, radiusY: rad }, &b); } };
        let side = |x: R, c: u32| for i in 0..=deep as i32 { self.rrect(r(x.x, x.y + deep - i as f32, x.w, x.h), rad, c, 1.0); };
        let (dark, lite) = (mix(c, 0, 0.42), mix(c, 0xFFFFFF, 0.26));
        if v >= 0.985 { side(disc, dark); ell(disc, lite, c); return; }
        side(disc, mix(base, 0, 0.35));
        ell(disc, mix(base, 0xFFFFFF, 0.10), base);
        if v < 0.004 { return; }
        let a = v * std::f32::consts::TAU;
        let out = 1.0 + pop;
        let (dx, dy) = ((a / 2.0).sin() * out, -(a / 2.0).cos() * out - 1.0);
        unsafe {
            let Ok(g) = self.fac.CreatePathGeometry() else { return };
            let Ok(s) = g.Open() else { return };
            s.BeginFigure(Vector2 { X: cx, Y: cy }, D2D1_FIGURE_BEGIN_FILLED);
            s.AddLine(Vector2 { X: cx, Y: cy - rad });
            s.AddArc(&D2D1_ARC_SEGMENT { point: Vector2 { X: cx + rad * a.sin(), Y: cy - rad * a.cos() }, size: D2D_SIZE_F { width: rad, height: rad }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: if v > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL } });
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
            if s.Close().is_err() { return; }
            let at = |y: f32| self.place(self.off.0 + dx, self.off.1 + dy + y, 1.0);
            at(deep + 1.5); self.t().FillGeometry(&g, self.b(0, 0.22), None);
            for i in (0..=deep as i32).rev() { at(i as f32); self.t().FillGeometry(&g, self.b(dark, 1.0), None); }
            at(0.0);
            if let Some(b) = self.grad(disc, lite, c) { self.t().FillGeometry(&g, &b, None); }
            self.t().DrawGeometry(&g, self.b(0xFFFFFF, 0.20), 0.8, &self.round);
            self.unzoom();
        }
    }
    /// 0..max aralığındaki geçmişi yumuşak eğriyle çizer; en yeni değer sağda. Az noktalı çizim (logo) düz kalır.
    pub fn graph(&self, x: R, v: &[f32], cap: usize, max: f32, c: u32, thick: f32) {
        if v.len() < 2 || x.w < 4.0 { return; }
        let flat = cap <= 8;
        let sm; let v = if flat { v } else { sm = soft(v); &sm[..] };
        let step = x.w / (cap - 1) as f32;
        let x0 = x.x + x.w - step * (v.len() - 1) as f32;
        let pt = |i: usize| Vector2 { X: x0 + step * i as f32, Y: x.y + x.h - (v[i] / max).clamp(0.0, 1.0) * (x.h - thick) - thick / 2.0 };
        let pts: Vec<Vector2> = (0..v.len()).map(pt).collect();
        let m = slopes(&pts.iter().map(|p| p.Y).collect::<Vec<_>>());
        let k = step / 3.0;
        let bz: Vec<D2D1_BEZIER_SEGMENT> = if flat { vec![] } else { (1..pts.len()).map(|i| D2D1_BEZIER_SEGMENT { point1: Vector2 { X: pts[i - 1].X + k, Y: pts[i - 1].Y + m[i - 1] / 3.0 }, point2: Vector2 { X: pts[i].X - k, Y: pts[i].Y - m[i] / 3.0 }, point3: pts[i] }).collect() };
        unsafe {
            for fill in [true, false] {
                let Ok(g) = self.fac.CreatePathGeometry() else { return };
                let Ok(s) = g.Open() else { return };
                if fill {
                    s.BeginFigure(Vector2 { X: pts[0].X, Y: x.y + x.h }, D2D1_FIGURE_BEGIN_FILLED);
                    if flat { s.AddLines(&pts); } else { s.AddLine(pts[0]); s.AddBeziers(&bz); }
                    s.AddLine(Vector2 { X: x.x + x.w, Y: x.y + x.h });
                    s.EndFigure(D2D1_FIGURE_END_CLOSED);
                } else {
                    s.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
                    if flat { s.AddLines(&pts[1..]); } else { s.AddBeziers(&bz); }
                    s.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                let _ = s.Close();
                if fill { self.t().FillGeometry(&g, self.b(c, 0.14), None); } else { self.t().DrawGeometry(&g, self.b(c, 1.0), thick, &self.round); }
            }
        }
    }
    pub fn icon(&mut self, x: R, i: &std::sync::Arc<Icon>) {
        let k = std::sync::Arc::as_ptr(i) as usize;
        if !self.bmps.contains_key(&k) {
            let p = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
            if let Ok(b) = unsafe { self.t().CreateBitmap(D2D_SIZE_U { width: i.w, height: i.h }, Some(i.px.as_ptr() as _), i.w * 4, &p) } { self.bmps.insert(k, b); }
        }
        if let Some(b) = self.bmps.get(&k) { unsafe { self.t().DrawBitmap(b, Some(&x.d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None); } }
    }
}

#[derive(Default)]
pub struct Input { pub m: (f32, f32), pub press: (f32, f32), pub down: bool, pub pressed: bool, pub released: bool, pub rclick: bool, pub dbl: bool, pub wheel: f32, pub keys: Vec<u16>, pub chars: Vec<char>, pub ctrl: bool, pub shift: bool }
impl Input {
    pub fn once_done(&mut self) { self.pressed = false; self.released = false; self.rclick = false; self.dbl = false; self.wheel = 0.0; self.keys.clear(); self.chars.clear(); }
    pub fn key(&self, k: u16) -> bool { self.keys.contains(&k) }
}
#[derive(Default)]
pub struct Text { pub s: String, pub caret: usize, pub all: bool }
impl Text {
    pub fn set(&mut self, s: &str) { self.s = s.into(); self.caret = self.s.chars().count(); self.all = false; }
    fn at(&self, n: usize) -> usize { self.s.char_indices().nth(n).map(|x| x.0).unwrap_or(self.s.len()) }
    fn insert(&mut self, t: &str) { if self.all { self.s.clear(); self.caret = 0; self.all = false; } let t: String = t.chars().filter(|c| !c.is_control()).collect(); let i = self.at(self.caret); self.s.insert_str(i, &t); self.caret += t.chars().count(); }
}

pub const I_CLOSE: &str = "\u{E711}"; pub const I_SEARCH: &str = "\u{E721}"; pub const I_DOWN: &str = "\u{E70D}"; pub const I_RIGHT: &str = "\u{E76C}"; pub const I_CHECK: &str = "\u{E73E}"; pub const I_WARN: &str = "\u{E7BA}";
#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Primary, Plain, Danger, Ghost }

/// Yerine göre kimlik.
fn pid(x: R, salt: u32) -> u64 { aid((x.x.round() as i32, x.y.round() as i32, x.w.round() as i32, salt)) << 1 }

pub struct Ui<'a> { pub g: &'a mut Gfx, pub i: &'a Input, pub t: Theme, pub live: bool, pub focus: &'a mut u32, pub hand: bool, pub ibeam: bool, pub tip: Option<(R, String)>, pub drag: &'a mut Option<(u32, f32)>, pub clip: R }
impl Ui<'_> {
    pub fn hover(&self, x: R) -> bool { self.live && x.has(self.i.m) && self.clip.has(self.i.m) }
    /// Üzerine gelince yumuşakça beliren zemin; miktarı döner.
    pub fn glow(&mut self, id: u64, x: R, rad: f32, a: f32) -> f32 {
        let h = self.hover(x);
        let p = self.g.glow(id, h);
        if p > 0.0 { self.g.rrect(x, rad, self.t.raise, a * p); }
        p
    }
    pub fn click(&self, x: R) -> bool { self.i.released && self.hover(x) && x.has(self.i.press) }
    pub fn rclick(&self, x: R) -> bool { self.i.rclick && self.hover(x) }
    pub fn tip(&mut self, x: R, s: &str) { if self.hover(x) { self.tip = Some((x, s.into())); } }
    pub fn text(&mut self, x: R, s: &str, st: St, c: u32) { self.g.text(x, s, st, c, Al::L); }
    pub fn button(&mut self, x: R, icon: &str, label: &str, k: Kind) -> bool {
        let h = self.hover(x);
        let dn = h && self.i.down && x.has(self.i.press);
        let id = pid(x, 1);
        let p = self.g.glow(id, h);
        let d = self.g.glow(id ^ 1, dn);
        let (bg, a, fg) = match k {
            Kind::Primary => (mix(self.t.accent, 0xFFFFFF, p * 0.18), 1.0, self.t.on_accent),
            Kind::Danger => (self.t.red, 0.18 + 0.14 * p, self.t.red),
            Kind::Plain => (mix(self.t.raise, self.t.text, p * 0.10), 0.7 + 0.3 * p, self.t.text),
            Kind::Ghost => (self.t.raise, 0.85 * p, mix(self.t.dim, self.t.text, p)),
        };
        if h { self.hand = true; }
        let live = p > 0.0 || d > 0.0;
        if live { self.g.zoom(x.x + x.w / 2.0, x.y + x.h / 2.0, 1.0 + 0.03 * p - 0.06 * d); }
        if k == Kind::Primary && p > 0.0 { self.g.rrect(r(x.x - 2.0, x.y - 1.0, x.w + 4.0, x.h + 5.0), 8.0, self.t.accent, 0.20 * p); }
        self.g.rrect(x, 6.0, bg, a);
        if label.is_empty() { self.g.text(x, icon, St::Icon, fg, Al::C); }
        else if icon.is_empty() { self.g.text(x.pad(6.0), label, St::Bold, fg, Al::C); }
        else {
            let w = self.g.width(label, St::Bold) + 24.0;
            let mut q = r(x.x + ((x.w - w) / 2.0).max(6.0), x.y, w.min(x.w - 8.0), x.h);
            let ic = q.left(24.0);
            self.g.text(ic, icon, St::Icon, fg, Al::L);
            self.g.text(q, label, St::Bold, fg, Al::L);
        }
        if live { self.g.unzoom(); }
        self.click(x)
    }
    pub fn bw(&mut self, icon: &str, label: &str) -> f32 { self.g.width(label, St::Bold) + if icon.is_empty() { 28.0 } else { 50.0 } }
    /// Sağdan sola dizilen düğme.
    /// Soldan sağa dizilen düğme.
    pub fn lbutton(&mut self, row: &mut R, icon: &str, label: &str, k: Kind) -> bool { let w = self.bw(icon, label); let b = row.left(w); row.left(8.0); self.button(b, icon, label, k) }
    pub fn rbutton(&mut self, row: &mut R, icon: &str, label: &str, k: Kind) -> bool {
        let w = if label.is_empty() { 34.0 } else { self.bw(icon, label) };
        let b = row.right(w); row.w -= 8.0;
        self.button(b, icon, label, k)
    }
    /// Yan yana seçenekler; tıklananın sırasını döner.
    pub fn seg(&mut self, row: &mut R, items: &[&str], sel: usize) -> Option<usize> {
        let ws: Vec<f32> = items.iter().map(|s| self.g.width(s, St::Body) + 24.0).collect();
        let bx = row.left(ws.iter().sum::<f32>() + 6.0); row.left(10.0);
        self.g.rrect(bx, 7.0, self.t.panel, 1.0);
        let mut q = bx.inset(3.0);
        let mut out = None;
        let id = aid(("secenek", items, bx.x as i32));
        let sx = q.x + ws[..sel.min(ws.len())].iter().sum::<f32>();
        let (px, pw) = (self.g.ease(id, sx, 65.0, None, 0.4), self.g.ease(id ^ 1, ws.get(sel).copied().unwrap_or(0.0), 65.0, None, 0.4));
        self.g.rrect(r(px, q.y, pw, q.h), 5.0, self.t.raise, 1.0);
        for (i, s) in items.iter().enumerate() {
            let c = q.left(ws[i]);
            let h = self.hover(c);
            if h { self.hand = true; }
            let p = if i == sel { 1.0 } else { self.g.glow(pid(c, 3), h) };
            self.g.text(c, s, St::Body, mix(self.t.dim, self.t.text, p), Al::C);
            if self.click(c) && i != sel { out = Some(i); }
        }
        out
    }
    pub fn toggle(&mut self, x: R, on: bool) -> bool {
        let q = x.mid(20.0); let q = r(q.x, q.y, 38.0, 20.0);
        if self.hover(q) { self.hand = true; }
        let h = self.hover(q);
        let g = self.g.glow(pid(q, 5), h);
        let p = self.g.ease(pid(q, 4), on as u8 as f32, 60.0, None, 0.01);
        self.g.rrect(q, 10.0, mix(self.t.raise, self.t.accent, p), 1.0);
        let k = 14.0 + 2.0 * g;
        self.g.rrect(r(q.x + 3.0 + 18.0 * p - g, q.y + 3.0 - g, k, k), k / 2.0, mix(self.t.dim, self.t.on_accent, p), 1.0);
        self.click(q)
    }
    pub fn check(&mut self, x: R, on: bool, label: &str) -> bool {
        let b = r(x.x, x.y + (x.h - 18.0) / 2.0, 18.0, 18.0);
        let w = self.g.width(label, St::Body) + 28.0;
        let all = r(x.x, x.y, w.min(x.w), x.h);
        if self.hover(all) { self.hand = true; }
        self.g.rrect(b, 4.0, if on { self.t.accent } else { self.t.raise }, 1.0);
        if on { let c = self.t.on_accent; self.g.text(b, I_CHECK, St::Icon, c, Al::C); }
        self.text(r(x.x + 28.0, x.y, x.w - 28.0, x.h), label, St::Body, self.t.text);
        self.click(all)
    }
    /// id satırın kendisinden gelir, ekrandaki yerinden değil; yoksa kaydırınca çubuk baştan dolar.
    /// grow: yalnız sayfa açılırken sıfırdan dolsun, kaydırmayla gelen satır dolu gelsin.
    pub fn bar(&mut self, id: u64, grow: bool, x: R, v: f32, c: u32) { let v = self.g.ease(id, v, 110.0, grow.then_some(0.0), 0.02); self.g.rrect(x, x.h / 2.0, self.t.raise, 1.0); let w = x.w * v.clamp(0.0, 1.0); if w > 1.0 { self.g.rrect(r(x.x, x.y, w.max(x.h), x.h), x.h / 2.0, c, 1.0); } }
    pub fn scroll(&mut self, id: u32, area: R, content: f32, pos: &mut f32) {
        let max = (content - area.h).max(0.0);
        let (mut tg, last) = self.g.tgt.get(&id).copied().unwrap_or((*pos, *pos));
        if last != *pos { tg = *pos; } // dışarıdan değiştirildi (başa dön gibi)
        if self.hover(area) { tg -= self.i.wheel * 105.0; }
        tg = tg.clamp(0.0, max);
        if self.g.motion && (tg - *pos).abs() > 0.5 { *pos += (tg - *pos) * (1.0 - (-self.g.dt * 1000.0 / 55.0).exp()); self.g.moving = true; } else { *pos = tg; }
        if max > 0.0 {
            let tr = r(area.x + area.w - 11.0, area.y, 11.0, area.h);
            let h = (area.h * area.h / content).max(32.0);
            let y = tr.y + (tr.h - h) * (*pos / max).clamp(0.0, 1.0);
            if self.i.pressed && self.hover(tr) { let gr = self.i.m.1 - y; *self.drag = Some((id, if gr >= 0.0 && gr <= h { gr } else { h / 2.0 })); }
            if let Some((d, gr)) = *self.drag { if d == id { *pos = ((self.i.m.1 - gr - tr.y) / (tr.h - h).max(1.0) * max).clamp(0.0, max); tg = *pos; } }
            let hot = self.hover(tr) || self.drag.is_some_and(|d| d.0 == id);
            let y = tr.y + (tr.h - h) * (*pos / max).clamp(0.0, 1.0);
            let p = self.g.glow(pid(tr, 7), hot);
            self.g.rrect(r(tr.x + 4.0 - 2.0 * p, y, 4.0 + 3.0 * p, h), 3.5, self.t.dim, 0.35 + 0.35 * p);
        }
        *pos = pos.clamp(0.0, max);
        self.g.tgt.insert(id, (tg, *pos));
    }
    pub fn textbox(&mut self, id: u32, x: R, t: &mut Text, hint: &str, icon: &str) -> bool {
        let f = *self.focus == id;
        let h = self.hover(x);
        if h { self.ibeam = true; }
        if self.live && self.i.pressed { if h { *self.focus = id; t.caret = t.s.chars().count(); t.all = false; } else if f { *self.focus = 0; } }
        if self.live && self.i.dbl && h { t.all = !t.s.is_empty(); }
        let mut ch = false;
        if f && self.live {
            let n = t.s.chars().count();
            for &k in &self.i.keys {
                match (k, self.i.ctrl) {
                    (0x25, _) => { t.caret = t.caret.saturating_sub(1); t.all = false; }
                    (0x27, _) => { t.caret = (t.caret + 1).min(n); t.all = false; }
                    (0x24, _) => { t.caret = 0; t.all = false; }
                    (0x23, _) => { t.caret = n; t.all = false; }
                    (0x2E, _) => { if t.all { t.set(""); ch = true; } else if t.caret < n { let i = t.at(t.caret); t.s.remove(i); ch = true; } }
                    (0x41, true) => t.all = n > 0,
                    (0x56, true) => { if let Some(c) = crate::clip_get() { t.insert(&c); ch = true; } }
                    (0x43, true) | (0x58, true) => { crate::clip_set(&t.s); if k == 0x58 { t.set(""); ch = true; } }
                    _ => {}
                }
            }
            for &c in &self.i.chars {
                if c == '\u{8}' { if t.all { t.set(""); ch = true; } else if t.caret > 0 { t.caret -= 1; let i = t.at(t.caret); t.s.remove(i); ch = true; } }
                else if !c.is_control() { t.insert(&c.to_string()); ch = true; }
            }
        }
        self.g.rrect(x, 7.0, self.t.panel, 1.0);
        let p = self.g.ease(pid(x, 8), if f { 1.0 } else if h { 0.35 } else { 0.0 }, 70.0, None, 0.01);
        if p > 0.4 { self.g.rrect(r(x.x - 2.0, x.y - 2.0, x.w + 4.0, x.h + 4.0), 9.0, self.t.accent, 0.14 * p); self.g.rrect(x, 7.0, self.t.panel, 1.0); }
        self.g.border(x, 7.0, mix(self.t.line, self.t.accent, p));
        let mut q = x.pad(10.0);
        if !icon.is_empty() { let i = q.left(24.0); self.text(i, icon, St::Icon, self.t.dim); }
        if !t.s.is_empty() {
            let c = q.right(24.0);
            if self.hover(c) { self.hand = true; self.ibeam = false; }
            let d = self.t.dim; self.g.text(c, "×", St::Bold, d, Al::C);
            if self.click(c) { t.set(""); ch = true; }
        }
        let head: String = t.s.chars().take(t.caret).collect();
        let cw = self.g.width(&head, St::Body);
        let shift = (cw - q.w + 4.0).max(0.0);
        self.g.clip(q);
        if t.all && f { let w = self.g.width(&t.s, St::Body); self.g.rect(r(q.x - shift, q.y + 6.0, w, q.h - 12.0), self.t.accent, 0.3); }
        if t.s.is_empty() { self.text(q, hint, St::Body, self.t.dim); } else { self.text(r(q.x - shift, q.y, 4000.0, q.h), &t.s, St::Body, self.t.text); }
        if f { self.g.rect(r(q.x - shift + cw, q.y + 8.0, 1.4, q.h - 16.0), self.t.text, 1.0); }
        self.g.unclip();
        ch
    }
}

#[cfg(test)]
mod egri {
    use super::*;
    #[test] fn yumusak_grafik() {
        assert!(soft(&[]).is_empty()); assert_eq!(soft(&[7.0]), [7.0]); assert_eq!(soft(&[40.0; 9]), [40.0; 9]);
        let v = [0.0, 0.0, 100.0, 0.0, 0.0, 60.0]; let s = soft(&v);
        assert_eq!(s[5], 60.0); assert!(s[2] < 50.0 && s[2] > s[0]); assert!(s.iter().all(|x| (0.0..=100.0).contains(x)));
        // Taşma yok: her parçanın denetim noktaları iki ucun arasında.
        let y = [0.0, 1.0, 50.0, 51.0, 100.0, 20.0, 20.0, 90.0]; let m = slopes(&y);
        for i in 1..y.len() { let (lo, hi) = (y[i - 1].min(y[i]) - 1e-3, y[i - 1].max(y[i]) + 1e-3); for c in [y[i - 1] + m[i - 1] / 3.0, y[i] - m[i] / 3.0] { assert!(c >= lo && c <= hi, "{i}: {c}"); } }
        assert!(slopes(&[]).is_empty()); assert_eq!(slopes(&[3.0]), [0.0]);
    }
}
