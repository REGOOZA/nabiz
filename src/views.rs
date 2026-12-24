//! Ekranlar.
use crate::lang::{tl, w as word};
use crate::actions::looks_unsaved;
use crate::app::*;
use crate::gfx::*;
use crate::nt;
use crate::sampler::*;
use crate::services;
use crate::util::*;

const PAGES: [(&str, &str); 10] = [("\u{E9F5}", "Süreçler"), ("\u{E950}", "Bellek"), ("\u{E9D9}", "Performans"), ("\u{E7E8}", "Başlangıç"), ("\u{E90F}", "Hizmetler"), ("\u{E774}", "Ağ"), ("", ""), ("\u{E713}", "Ayarlar"), ("\u{E81C}", "Geçmiş"), ("\u{EDA2}", "Disk")];
/// Kenar çubuğundaki sıra.
const ORDER: [u8; 9] = [0, 1, 2, 8, 9, 3, 4, 5, 7];
const ROW: f32 = 32.0;

fn load_color(t: &Theme, v: f32) -> u32 { if v >= 85.0 { t.red } else if v >= 60.0 { t.amber } else { t.accent } }

/// En yüksek değer öne geçer; öndekini ancak 5 puan geçerse yerini alır.
fn leader(now: usize, v: &[f32; 3]) -> usize { let m = (0..3).fold(0, |a, b| if v[b] > v[a] { b } else { a }); if v[m] > v[now.min(2)] + 5.0 { m } else { now.min(2) } }
#[cfg(test)]
mod pasta { #[test] fn en_cok_kullanilan_one_gecer() { use super::leader; assert_eq!(leader(0, &[88.0, 35.0, 30.0]), 0); assert_eq!(leader(0, &[60.0, 63.0, 5.0]), 0); assert_eq!(leader(0, &[60.0, 70.0, 5.0]), 1); assert_eq!(leader(1, &[60.0, 20.0, 99.0]), 2); } }

impl App {
    pub fn frame(&mut self, ui: &mut Ui, area: R) {
        if self.dirty { self.rebuild(); }
        self.toasts.retain(|t| t.t.elapsed().as_secs() < if t.reopen.is_some() { 12 } else { 7 });
        ui.live = self.modal.is_none() && self.menu.is_none();
        self.keys(ui);
        let mut a = area;
        let narrow = area.w < 940.0;
        let side = a.left(if narrow { 56.0 } else { 188.0 });
        self.sidebar(ui, side, narrow);
        let tb = a.top(44.0);
        self.quick(ui, tb);
        let mut c = r(a.x + 20.0, a.y, a.w - 40.0, a.h - 14.0);
        let go = ui.g.ease(aid(("sayfa", self.page)), 1.0, 75.0, Some(0.0), 0.01);
        ui.g.shift(0.0, (1.0 - go) * 16.0);
        let mut head = c.top(58.0).mid(34.0);
        let tw = ui.g.width(word(PAGES[self.page as usize].1), St::Title) + 24.0;
        let h = head.left(tw); let tc = ui.t.text;
        ui.text(h, word(PAGES[self.page as usize].1), St::Title, tc);
        match self.page { 0 => self.procs(ui, head, c), 1 => self.memory(ui, head, c), 2 => self.perf(ui, c), 3 => self.startup_page(ui, head, c), 4 => self.services(ui, head, c), 5 => self.net(ui, head, c), 8 => self.history(ui, head, c), 9 => self.disk_page(ui, head, c), _ => self.settings(ui, c) }
        ui.g.shift(0.0, 0.0);
        if go < 1.0 { ui.g.rect(a, ui.t.bg, 1.0 - go); }
        self.toasts_ui(ui, area);
        ui.live = self.modal.is_none() && self.menu.is_some();
        self.menu_ui(ui, area);
        ui.g.shift(0.0, 0.0);
        ui.live = true;
        if self.modal.is_some() { self.modal_ui(ui, area); ui.g.shift(0.0, 0.0); }
    }

    fn keys(&mut self, ui: &mut Ui) {
        let i = ui.i;
        if self.modal.is_some() {
            if i.key(0x1B) { if !matches!(&self.modal, Some(Modal::End(EndDlg { phase: Phase::Killing, .. }))) { self.modal = None; } }
            return;
        }
        if self.menu.is_some() { if i.key(0x1B) { self.menu = None; } return; }
        if i.ctrl && i.key(0x46) { *ui.focus = 1; self.search.all = !self.search.s.is_empty(); }
        if i.ctrl { for n in 0..9u16 { if i.key(0x31 + n) { self.go(ORDER[n as usize]); } } }
        if i.key(0x74) { self.refresh(); }
        if i.key(0x1B) { if *ui.focus != 0 { *ui.focus = 0; } else if !self.search.s.is_empty() { self.search.set(""); self.dirty = true; } else { self.sel.clear(); self.sel_group = None; self.detail = None; } }
        if self.page != 0 { return; }
        if *ui.focus == 0 {
            // Yazmaya başlayınca arama kutusuna geç.
            if i.chars.iter().any(|c| c.is_alphanumeric()) && !i.ctrl { *ui.focus = 1; self.search.caret = self.search.s.chars().count(); }
            if i.key(0x2E) { self.end_selected(); }
            if let Some(rw) = self.rows.get(self.cursor) { if let Some(g) = rw.group.clone() { if i.key(0x27) || (i.key(0x0D) && !self.open.contains(&g)) { self.open.insert(g); self.dirty = true; } else if i.key(0x25) || i.key(0x0D) { self.open.remove(&g); self.dirty = true; } } }
        }
        let n = self.rows.len();
        if n > 0 && (i.key(0x26) || i.key(0x28)) {
            let cur = self.rows.iter().position(|x| self.row_selected(x));
            let to = match cur { None => 0, Some(k) => if i.key(0x26) { k.saturating_sub(1) } else { (k + 1).min(n - 1) } };
            self.select_row(to, false, false); self.ensure = true;
        }
    }

    /// En üstteki kısa yol çubuğu.
    fn quick(&mut self, ui: &mut Ui, x: R) {
        let t = ui.t;
        ui.g.rect(x, t.side, 1.0);
        ui.g.rect(r(x.x, x.y + x.h - 1.0, x.w, 1.0), t.line, 0.7);
        let mut b = r(x.x + 14.0, x.y, x.w - 28.0, x.h - 1.0).mid(30.0);
        for (n, exe) in [("CMD", "cmd.exe"), ("PowerShell", "WindowsPowerShell\\v1.0\\powershell.exe")] {
            let w = ui.bw("\u{E756}", n); let q = b.left(w); b.left(6.0);
            if ui.button(q, "\u{E756}", n, Kind::Plain) { self.modal = Some(Modal::Shell(n, exe, false)); }
            ui.tip(q, &lf!("{n} aç (normal veya yönetici olarak)", "Open {n} (normal or as administrator)"));
        }
        let w = ui.bw(I_SEARCH, tl("Ara", "Find")); let q = b.left(w); b.left(6.0);
        if ui.button(q, I_SEARCH, tl("Ara", "Find"), Kind::Plain) { self.want_find = true; }
        let hk = crate::find::hot_name();
        ui.tip(q, &format!("{}{}", tl("Hızlı arama: uygulama, dosya, klasör", "Quick search: apps, files, folders"), if hk.is_empty() { String::new() } else { format!(" ({hk})") }));
        let w = ui.bw("\u{E77F}", tl("Pano", "Clipboard")); let q = b.left(w); b.left(6.0);
        if ui.button(q, "\u{E77F}", tl("Pano", "Clipboard"), Kind::Plain) { self.want_clip = true; }
        ui.tip(q, &format!("{}{}", tl("Kopyaladıkların", "What you copied"), if crate::clip::HOT.load(std::sync::atomic::Ordering::Relaxed) { " (Ctrl+Alt+V)" } else { "" }));
        let on = self.set.mode_on.as_ref().map(|m| m.0);
        let lab = if self.mode_busy { tl("Kapatılıyor…", "Closing…").to_string() } else { on.map_or(tl("Modlar", "Modes").into(), |i| lf!("{} açık", "{} on", crate::modes::name(i))) };
        let w = ui.bw("\u{E945}", &lab); let q = b.left(w); b.left(10.0);
        if ui.button(q, "\u{E945}", &lab, if on.is_some() { Kind::Primary } else { Kind::Plain }) && !self.mode_busy { self.open_modes(); }
        ui.tip(q, tl("Seçtiğin uygulamaları kapatıp RAM açar, iş bitince geri açar", "Closes the apps you pick to free RAM, then reopens them when you are done"));
        ui.g.rect(r(b.x, b.y + 5.0, 1.0, 20.0), t.line, 1.0); b.left(9.0);
        let all = [("\u{EC50}", tl("Dosyalar", "Files"), tl("Dosya Gezgini", "File Explorer")), ("\u{E7AC}", tl("Çalıştır", "Run"), tl("Çalıştır penceresi (Win+R)", "Run dialog (Win+R)")), ("\u{E713}", "Windows", tl("Windows Ayarları", "Windows Settings")),
            ("\u{E772}", tl("Aygıtlar", "Devices"), tl("Aygıt Yöneticisi", "Device Manager")), ("\u{E74C}", tl("Kayıt", "Registry"), tl("Kayıt Defteri Düzenleyicisi", "Registry Editor"))];
        let full = all.iter().map(|q| ui.bw(q.0, q.1) + 4.0).sum::<f32>() <= b.w;
        for (i, (ic, n, tip)) in all.into_iter().enumerate() {
            let q = if full { let w = ui.bw(ic, n); b.left(w) } else { b.left(34.0) }; b.left(4.0);
            if q.x + q.w > x.x + x.w { break; }
            if ui.button(q, ic, if full { n } else { "" }, Kind::Ghost) { self.bus.run(move |bus| if !crate::actions::tool(i) { bus.toast(lf!("{tip} açılmadı.", "{tip} was not opened."), false); }); }
            ui.tip(q, tip);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, x: R, narrow: bool) {
        let t = ui.t;
        ui.g.rect(x, t.side, 1.0);
        let mut c = x.inset(8.0);
        let l = c.top(50.0);
        let d = r(l.x + 11.0, l.y + 14.0, 20.0, 18.0);
        ui.g.graph(d, &[30.0, 30.0, 95.0, 5.0, 55.0, 30.0, 30.0], 7, 100.0, t.accent, 2.0);
        if !narrow { ui.text(r(l.x + 42.0, l.y, l.w - 42.0, 46.0), crate::lang::app(), St::Title, t.text); }
        let at = ORDER.iter().position(|n| *n == self.page).unwrap_or(0) as f32;
        let py = ui.g.ease(aid("secili"), c.y + at * 36.0, 65.0, None, 0.4);
        let pill = r(c.x, py, c.w, 34.0);
        ui.g.rrect(pill, 6.0, t.raise, 1.0);
        ui.g.rrect(r(pill.x, py + 8.0, 3.0, 18.0), 1.5, t.accent, 1.0);
        for n in ORDER {
            let (ic, name) = PAGES[n as usize]; let name = word(name);
            let b = c.top(34.0); c.top(2.0);
            let on = self.page == n;
            let h = ui.hover(b);
            if h { ui.hand = true; }
            let p = if on { ui.g.glow(aid(("kenar", n)), h) } else { ui.glow(aid(("kenar", n)), b, 6.0, 0.55) };
            let fg = if on { t.text } else { mix(t.dim, t.text, p) };
            if p > 0.0 { ui.g.zoom(b.x + 20.0, b.y + 17.0, 1.0 + 0.18 * p); }
            ui.g.text(r(b.x, b.y, 40.0, b.h), ic, St::Icon, if on { t.accent } else { mix(t.dim, t.accent, p) }, Al::C);
            if p > 0.0 { ui.g.unzoom(); }
            if narrow { ui.tip(b, name); } else { ui.text(r(b.x + 42.0 + 3.0 * p, b.y, b.w - 47.0, b.h), name, if on { St::Bold } else { St::Body }, fg); }
            if ui.click(b) { self.go(n); *ui.focus = 0; }
        }
        let Some(s) = self.snap.clone() else { return };
        let y = &s.sys;
        let mp = y.mem_used() as f32 / y.mem_total.max(1) as f32 * 100.0;
        let ab = c.bottom(34.0);
        if self.admin { if !narrow { ui.g.text(ab, tl("Yönetici olarak çalışıyor", "Running as administrator"), St::Small, t.dim, Al::C); } }
        else {
            if ui.button(ab, "\u{E7EF}", if narrow { "" } else { tl("Yönetici ol", "Run as admin") }, Kind::Ghost) { crate::restart_admin(&self.bus); }
            ui.tip(ab, tl("Sistem süreçlerini de yönetebilmek için yönetici olarak yeniden açar", "Reopens as administrator so system processes can be managed too"));
        }
        c.bottom(6.0);
        // RAM, işlemci ve ekran kartı: her biri kendi pastası, dolu dilim kullanılan kısım.
        let pies = [("RAM", mp, t.blue, 1u8, "mem", format!("RAM: {} / {}", bytes(y.mem_used()), bytes(y.mem_total))),
            ("CPU", y.cpu, t.accent, 2, "cpu", lf!("CPU: {}", "CPU: {}", pct(y.cpu))),
            ("GPU", y.gpu, t.violet, 2, "gpu", lf!("GPU: {}, {} bellek", "GPU: {}, {} memory", pct(y.gpu), bytes(y.gpu_mem)))];
        // En çok kullanılan yukarı çıkıp büyür, öteki ikisi altında durur. Az farkta yer değiştirip durmasınlar.
        let vals = [mp, y.cpu, y.gpu];
        self.lead = leader(self.lead, &vals);
        let roomy = c.h >= 222.0;
        let names = !narrow || c.h >= 192.0;
        let need = if narrow { if names { 192.0 } else { 150.0 } } else if roomy { 222.0 } else { 174.0 };
        if c.h < need { return; }
        let b = c.bottom(need);
        let (md, sd, mh) = if roomy { (78.0, 44.0, 132.0) } else { (62.0, 36.0, 94.0) };
        let mut small = 0;
        for (i, (n, v, col, page, perf, tip)) in pies.into_iter().enumerate() {
            let main = !narrow && i == self.lead;
            let (hit, d, gap) = if narrow { (r(b.x, b.y + i as f32 * need / 3.0, b.w, need / 3.0), 27.0, 3.0) }
                else if main { (r(b.x, b.y, b.w, mh), md, if roomy { 10.0 } else { 4.0 }) }
                else { small += 1; (r(b.x + (small - 1) as f32 * b.w / 2.0, b.y + mh, b.w / 2.0, need - mh), sd, 5.0) };
            if ui.hover(hit) { ui.hand = true; }
            let p = ui.glow(aid(("pasta", i)), hit, 8.0, 0.55);
            // Küçük oynamalarda boşuna yeniden çizme.
            if (v - self.pies[i]).abs() > 1.0 { self.pies[i] = v; }
            let e = ui.g.ease(aid(("dilim", i)), self.pies[i], 160.0, Some(0.0), 0.3);
            let col = if v >= 85.0 { t.red } else if v >= 70.0 { t.amber } else { col };
            // Yer değiştirirken kayarak büyür ya da küçülür.
            let dd = ui.g.ease(aid(("cap", i)), d, 160.0, None, 0.3);
            let cx = ui.g.ease(aid(("px", i)), hit.x + hit.w / 2.0, 160.0, None, 0.3);
            let cy = ui.g.ease(aid(("py", i)), hit.y - b.y + gap + d / 2.0, 160.0, None, 0.3) + b.y;
            ui.g.pie(cx, cy, dd / 2.0 * (1.0 + 0.05 * p), e / 100.0, p * if main { 6.0 } else { 3.5 }, t.raise, col);
            let tx = if v < 0.05 { pct0() } else { pct(v) };
            let mut q = r(cx - hit.w / 2.0, cy + dd / 2.0 + if narrow { 2.0 } else { 9.0 }, hit.w, 60.0);
            if main {
                ui.g.text(q.top(18.0), &format!("{n} {tx}"), St::Bold, t.text, Al::C);
                if roomy && i == 0 { ui.g.text(q.top(15.0), &format!("{} / {}", bytes(y.mem_used()), bytes(y.mem_total)), St::Small, t.dim, Al::C); }
            } else {
                ui.g.text(q.top(if narrow { 15.0 } else { 16.0 }), &tx, if narrow { St::Small } else { St::Bold }, t.text, Al::C);
                if names { ui.g.text(q.top(15.0), n, St::Small, t.dim, Al::C); }
            }
            if ui.hover(hit) { ui.tip = Some((r(hit.x, hit.y - 34.0, hit.w, 0.0), tip)); }
            if ui.click(hit) { if page == 2 { self.perf = perf.into(); } self.go(page); }
        }
    }

    // ---- Süreçler ----
    fn procs(&mut self, ui: &mut Ui, mut head: R, mut c: R) {
        let t = ui.t;
        let any = !self.sel.is_empty();
        let kb = any && ui.rbutton(&mut head, I_CLOSE, tl("Kapat", "Close"), Kind::Danger);
        if kb { self.end_selected(); }
        let paused = self.sh.paused.load(std::sync::atomic::Ordering::Relaxed);
        let pb = r(head.x + head.w - 34.0, head.y, 34.0, head.h);
        if ui.rbutton(&mut head, if paused { "\u{E768}" } else { "\u{E769}" }, "", if paused { Kind::Primary } else { Kind::Ghost }) { self.sh.paused.store(!paused, std::sync::atomic::Ordering::Relaxed); }
        ui.tip(pb, if paused { tl("Listeyi akıtmaya devam et", "Resume live updates") } else { tl("Listeyi dondur (satırlar yer değiştirmesin)", "Freeze the list so rows stop moving") });
        let sb = r(head.x, head.y, head.w.min(420.0), head.h);
        if ui.textbox(1, sb, &mut self.search, tl("Ad, pencere başlığı, yol veya PID ara", "Search name, window title, path or PID"), I_SEARCH) { self.dirty = true; self.scroll[0] = 0.0; }

        let mut bar = c.top(34.0); c.top(8.0);
        if let Some(v) = ui.seg(&mut bar, &[tl("Gruplu", "Grouped"), tl("Ağaç", "Tree"), tl("Liste", "List")], self.set.view as usize) { self.set.view = v as u8; self.set.save(); self.dirty = true; self.scroll[0] = 0.0; }
        if let Some(v) = ui.seg(&mut bar, &[tl("Tümü", "All"), tl("Uygulamalar", "Apps"), tl("Arka plan", "Background"), "Windows"], self.cat) { self.cat = v; self.dirty = true; self.scroll[0] = 0.0; }
        let Some(s) = self.snap.clone() else { ui.g.text(c, tl("Süreçler okunuyor…", "Reading processes…"), St::Body, t.dim, Al::C); return };
        if self.dirty { self.rebuild(); }
        ui.g.text(bar, &lf!("{} süreç", "{} processes", s.sys.procs), St::Small, t.dim, Al::R);

        if any && c.w > 780.0 { let d = c.right(286.0); c.w -= 14.0; self.detail_ui(ui, d, &s); }

        let all = [(Col::Name, tl("Ad", "Name"), 0.0), (Col::Pid, "PID", 58.0), (Col::State, tl("Durum", "Status"), 104.0), (Col::Cpu, tl("İşlemci", "CPU"), 96.0), (Col::Mem, "RAM", 82.0), (Col::Io, "Disk", 88.0), (Col::Gpu, tl("Ekran k.", "GPU"), 74.0), (Col::Net, tl("Ağ hızı", "Net speed"), 88.0), (Col::NetSum, tl("İnternet", "Net total"), 82.0), (Col::Thr, tl("İş p.", "Threads"), 58.0), (Col::Hnd, tl("Tutamaç", "Handles"), 76.0)];
        let mut cols: Vec<_> = all.to_vec();
        for drop in [Col::Hnd, Col::Thr, Col::Pid, Col::Gpu, Col::State, Col::Io, Col::Net] { if c.w - cols.iter().map(|x| x.2).sum::<f32>() < 250.0 { cols.retain(|x| x.0 != drop); } }
        let flex = c.w - 14.0 - cols.iter().map(|x| x.2).sum::<f32>();
        cols[0].2 = flex;
        let mut hd = c.top(30.0);
        for (col, name, w) in &cols {
            let b = hd.left(*w);
            let on = self.sort.0 == *col;
            let h = ui.hover(b);
            if h { ui.hand = true; }
            let fg = if on || h { t.text } else { t.dim };
            let val = match col { Col::Cpu => pct(s.sys.cpu) + " ", Col::Mem => lf!("%{} ", "{}% ", s.sys.mem_used() * 100 / s.sys.mem_total.max(1)), _ => String::new() };
            let lab = format!("{}{name}{}", if val.is_empty() { "" } else { &val }, if on { if self.sort.1 { " ↓" } else { " ↑" } } else { "" });
            let left = matches!(col, Col::Name | Col::State);
            ui.g.text(b.pad(8.0), &lab, St::Small, fg, if left { Al::L } else { Al::R });
            match col { Col::Net => ui.tip(b, tl("Şu an saniyede indirilen + gönderilen", "Downloaded + uploaded per second right now")), Col::NetSum => ui.tip(b, tl("Açıldığından beri indirilen + gönderilen. —: okumak için yönetici izni gerekir", "Downloaded + uploaded since it started. —: needs admin permission to read")), _ => {} }
            if ui.click(b) { self.sort = if on { (*col, !self.sort.1) } else { (*col, !matches!(col, Col::Name | Col::Pid)) }; self.dirty = true; self.scroll[0] = 0.0; }
        }
        ui.g.rect(r(c.x, c.y, c.w, 1.0), t.line, 1.0); c.top(1.0);
        let n = self.rows.len();
        if n == 0 { ui.g.text(c, tl("Aramana uyan süreç yok.", "No process matches your search."), St::Body, t.dim, Al::C); }
        let mut sc = self.scroll[0];
        if self.ensure { self.ensure = false; let y = self.cursor as f32 * ROW; if y < sc { sc = y; } else if y + ROW > sc + c.h { sc = y + ROW - c.h; } }
        self.order[0].over = c.has(ui.i.m);
        ui.scroll(100, c, n as f32 * ROW, &mut sc);
        self.scroll[0] = sc;
        ui.g.clip(c); ui.clip = c;
        let body = r(c.x, c.y, c.w - 13.0, c.h);
        let first = (sc / ROW) as usize;
        let mut pick = None; let mut fold = None; let mut menu = false;
        for i in first..(first + (c.h / ROW) as usize + 2).min(n) {
            let rw = self.rows[i].clone();
            let b = r(body.x, c.y + i as f32 * ROW - sc, body.w, ROW);
            let on = self.row_selected(&rw);
            let h = ui.hover(b);
            let id = aid(("satir", rw.keys.first(), &rw.group));
            if on { ui.g.rrect(b, 5.0, t.accent, 0.16); }
            let p = if on { ui.g.glow(id, h) } else { ui.glow(id, b, 5.0, 0.6) };
            if p > 0.0 || on { let k = if on { 1.0 } else { p }; let hh = (ROW - 12.0) * k; ui.g.rrect(r(b.x, b.y + (ROW - hh) / 2.0, 3.0, hh), 1.5, t.accent, k); }
            let p2 = p;
            let p = &s.procs.get(rw.idx);
            let mut q = b;
            for (col, _, w) in &cols {
                let cell = q.left(*w);
                match col {
                    Col::Name => {
                        let mut x = cell.pad(4.0); x.left(rw.depth.min(10) as f32 * 18.0);
                        let ch = x.left(18.0);
                        if let Some(g) = &rw.group {
                            ui.g.text(ch, if self.open.contains(g) { I_DOWN } else { I_RIGHT }, St::Icon, t.dim, Al::C);
                            if ui.hover(ch) { ui.hand = true; }
                            if ui.click(ch) || (ui.i.dbl && h) { fold = Some(g.clone()); }
                        }
                        let ic = x.left(26.0);
                        if let Some(p) = p { if let Some(im) = self.icon_of(&p.path) { let e = p2 * 1.5; ui.g.icon(r(ic.x + 2.0 - e, ic.y + 7.0 - e, 18.0 + 2.0 * e, 18.0 + 2.0 * e), &im); } else { ui.g.text(ic, "\u{E737}", St::Icon, t.dim, Al::C); } }
                        let nm = if rw.group.is_some() { format!("{} ({})", rw.name, rw.keys.len()) } else { rw.name.to_string() };
                        let nw = ui.g.width(&nm, St::Body);
                        ui.text(x, &nm, St::Body, t.text);
                        if rw.group.is_none() && !rw.sub.is_empty() && x.w - nw > 60.0 { ui.text(r(x.x + nw + 10.0, x.y, x.w - nw - 10.0, x.h), &rw.sub, St::Small, t.dim); }
                    }
                    Col::Pid => if rw.group.is_none() { ui.g.text(cell.pad(8.0), &rw.keys[0].0.to_string(), St::Small, t.dim, Al::R); },
                    Col::State => { let (s, c) = if rw.hung { (tl("Yanıt vermiyor", "Not responding"), t.red) } else if rw.susp { (tl("Donduruldu", "Suspended"), t.dim) } else { ("", t.dim) }; ui.text(cell.pad(8.0), s, St::Small, c); }
                    _ => {
                        let (txt, heat) = match col {
                            Col::Cpu => (pct(rw.cpu), rw.cpu / 40.0), Col::Mem => (bytes(rw.mem), rw.mem as f32 / s.sys.mem_total.max(1) as f32 / 0.2), Col::Io => (rate(rw.io), rw.io as f32 / 5e7),
                            Col::Gpu => (pct(rw.gpu), rw.gpu / 60.0), Col::Net => (rw.net.map_or("—".into(), |x| rate(x.0)), rw.net.map_or(0.0, |x| x.0 as f32 / 5e6)), Col::NetSum => (rw.net.map_or("—".into(), |x| bytes(x.1)), 0.0), Col::Thr => (rw.thr.to_string(), 0.0), _ => (rw.hnd.to_string(), 0.0),
                        };
                        if heat > 0.03 { ui.g.rrect(r(cell.x + 3.0, cell.y + 3.0, cell.w - 3.0, cell.h - 6.0), 4.0, if heat > 1.0 { t.red } else { t.amber }, (heat * 0.3).clamp(0.05, 0.32)); }
                        ui.g.text(cell.pad(8.0), &txt, St::Body, if txt == "0" || txt == "—" { t.dim } else { t.text }, Al::R);
                    }
                }
            }
            if ui.click(b) { pick = Some(i); }
            if ui.rclick(b) { if !on { pick = Some(i); } menu = true; }
        }
        ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
        if let Some(i) = pick { *ui.focus = 0; self.select_row(i, ui.i.ctrl, ui.i.shift); }
        if let Some(g) = fold { if !self.open.remove(&g) { self.open.insert(g); } self.dirty = true; }
        if menu { self.menu = Some(Menu { at: ui.i.m, items: self.main_menu(&s) }); }
    }

    fn main_menu(&self, s: &Snapshot) -> Vec<(&'static str, String, Act)> {
        let v: Vec<&Proc> = s.procs.iter().filter(|p| self.sel.contains(&p.key())).collect();
        let susp = !v.is_empty() && v.iter().all(|p| p.suspended);
        let shell = v.iter().any(|p| p.name.eq_ignore_ascii_case("explorer.exe"));
        let mut m = vec![(I_CLOSE, tl("Kapat…", "Close…").to_string(), Act::End)];
        if shell { m.push(("\u{E72C}", tl("Gezgini yeniden başlat", "Restart Explorer").into(), Act::Restart)); }
        m.push(if susp { ("\u{E768}", tl("Devam ettir", "Resume").into(), Act::Suspend(false)) } else { ("\u{E769}", tl("Dondur", "Suspend").into(), Act::Suspend(true)) });
        m.push(("", String::new(), Act::None));
        m.push(("\u{E950}", tl("Kullanmadığı RAM'i boşalt", "Free unused RAM").into(), Act::Trim));
        m.push(("\u{E9E9}", tl("RAM sınırı", "RAM limit").into(), Act::Sub("ram")));
        m.push(("\u{EC4A}", tl("Öncelik", "Priority").into(), Act::Sub("prio")));
        m.push(("\u{E9F5}", tl("Çekirdek seç…", "Choose cores…").into(), Act::Affinity));
        if let Some(p) = v.first() { let ex = self.guard.exempt.lock().unwrap().contains(&p.name.to_lowercase()); m.push(("\u{E83D}", if ex { tl("Koruma yine kapatabilsin", "Let protection close it again").into() } else { tl("Koruma bunu kapatmasın", "Never let protection close it").into() }, Act::Exempt(!ex))); }
        m.push(("", String::new(), Act::None));
        m.push(("\u{E8A5}", tl("Açık tuttuğu dosyalar…", "Files it has open…").into(), Act::Files));
        m.push(("\u{E838}", tl("Dosya konumunu aç", "Open file location").into(), Act::Reveal));
        m.push(("\u{E8C8}", tl("Yolu kopyala", "Copy path").into(), Act::Copy));
        m.push((I_SEARCH, tl("İnternette ara: bu ne?", "Search the web: what is this?").into(), Act::Web));
        m
    }
    pub fn menu_ui(&mut self, ui: &mut Ui, area: R) {
        let Some(m) = &self.menu else { return };
        let t = ui.t;
        let h: f32 = m.items.iter().map(|i| if i.2 == Act::None { 9.0 } else { 31.0 }).sum::<f32>() + 12.0;
        let ap = ui.g.ease(aid(("menuac", m.at.0.to_bits(), m.at.1.to_bits(), m.items.len())), 1.0, 45.0, Some(0.0), 0.02);
        ui.g.shift(0.0, (ap - 1.0) * 10.0);
        let b = r(m.at.0.min(area.w - 250.0).max(4.0), m.at.1.min(area.h - h - 4.0).max(4.0), 244.0, h);
        ui.g.rrect(r(b.x - 1.0, b.y + 2.0, b.w + 2.0, b.h + 3.0), 10.0, 0, 0.25);
        ui.g.rrect(b, 9.0, t.panel, 1.0); ui.g.border(b, 9.0, t.line);
        let mut c = b.inset(6.0);
        let mut got = None;
        for (ic, s, a) in &m.items {
            if *a == Act::None { let l = c.top(9.0); ui.g.rect(r(l.x + 4.0, l.y + 4.0, l.w - 8.0, 1.0), t.line, 1.0); continue; }
            let q = c.top(31.0);
            let h = ui.hover(q);
            if h { ui.hand = true; }
            let p = ui.glow(aid(("menu", s)), q, 5.0, 1.0);
            let q = r(q.x + 3.0 * p, q.y, q.w - 3.0 * p, q.h);
            let fg = if *a == Act::End { t.red } else { t.text };
            ui.g.text(r(q.x, q.y, 32.0, q.h), ic, St::Icon, if *a == Act::End { t.red } else { t.dim }, Al::C);
            ui.text(r(q.x + 34.0, q.y, q.w - 60.0, q.h), s, St::Body, fg);
            if matches!(a, Act::Sub(_)) { ui.g.text(r(q.x + q.w - 28.0, q.y, 24.0, q.h), I_RIGHT, St::Icon, t.dim, Al::C); }
            if ui.click(q) { got = Some(a.clone()); }
        }
        if let Some(a) = got {
            let at = m.at;
            self.menu = None;
            match a {
                Act::Sub(k) => {
                    let items = if k == "prio" {
                        let mut v: Vec<_> = crate::actions::PRIOS.iter().enumerate().map(|(i, p)| ("", word(p.0).to_string(), Act::Prio(i))).collect();
                        v.push(("", String::new(), Act::None));
                        v.push(("\u{E945}", tl("Verimlilik modunu aç", "Turn on efficiency mode").into(), Act::Eco(true))); v.push(("", tl("Verimlilik modunu kapat", "Turn off efficiency mode").into(), Act::Eco(false))); v
                    } else {
                        let mut v: Vec<_> = [128u32, 256, 512, 1024, 2048].iter().map(|m| ("", lf!("Süreç başına en çok {}", "At most {} per process", bytes((*m as u64) << 20)), Act::Cap(Some(*m)))).collect();
                        v.push(("", String::new(), Act::None)); v.push((I_CLOSE, tl("Sınırı kaldır", "Remove limit").into(), Act::Cap(None))); v
                    };
                    self.menu = Some(Menu { at, items });
                }
                a => self.act(a),
            }
        } else if (ui.i.pressed || ui.i.rclick) && !b.has(ui.i.m) { self.menu = None; }
    }

    fn detail_ui(&mut self, ui: &mut Ui, x: R, s: &Snapshot) {
        let t = ui.t;
        ui.g.rrect(x, 9.0, t.panel, 1.0);
        let mut c = x.inset(14.0);
        let v: Vec<&Proc> = s.procs.iter().filter(|p| self.sel.contains(&p.key())).collect();
        let Some(p) = v.iter().max_by_key(|p| p.mem).copied() else { return };
        let mut h = c.top(38.0);
        let ic = h.left(40.0);
        if let Some(i) = self.icon_of(&p.path) { ui.g.icon(r(ic.x, ic.y + 4.0, 30.0, 30.0), &i); }
        let nm = self.selected_name();
        ui.text(r(h.x, h.y, h.w, 20.0), &nm, St::Bold, t.text);
        ui.text(r(h.x, h.y + 19.0, h.w, 18.0), &p.name, St::Small, t.dim);
        c.top(8.0);
        let (cpu, mem): (f32, u64) = (v.iter().map(|p| p.cpu).sum(), v.iter().map(|p| p.mem).sum());
        for (n, val, k, col) in [(tl("İşlemci", "CPU"), pct(cpu), 0, t.accent), ("RAM", bytes(mem), 1, t.blue)] {
            let l = c.top(20.0);
            ui.text(l, n, St::Small, t.dim); ui.g.text(l, &val, St::Bold, t.text, Al::R);
            let g = c.top(34.0); c.top(8.0);
            ui.g.rrect(g, 4.0, t.bg, 1.0);
            let h = &self.hist.sel[k];
            let mx = h.iter().cloned().fold(0.0, f32::max).max(if k == 0 { 5.0 } else { 1.0 }) * 1.15;
            ui.g.graph(g, h, CAP, mx, col, 1.5);
        }
        if let Some((g, sec)) = v.iter().filter_map(|p| self.leaks.growth(&p.key())).max() {
            let b = c.top(40.0); c.top(8.0);
            ui.g.rrect(b, 6.0, t.amber, 0.14);
            ui.g.para(r(b.x + 10.0, b.y + 4.0, b.w - 16.0, 34.0), &lf!("Belleği sürekli büyüyor: {} içinde +{}", "Memory keeps growing: in {}, +{}", dur(sec), bytes(g)), St::Small, t.amber);
        }
        let mut foot = c.bottom(74.0);
        let mut a = foot.top(34.0); foot.top(6.0);
        let w = (a.w - 8.0) / 2.0;
        let b1 = a.left(w); a.left(8.0);
        if ui.button(b1, I_CLOSE, tl("Kapat", "Close"), Kind::Danger) { self.end_selected(); }
        if ui.button(a, "\u{E950}", tl("RAM boşalt", "Free RAM"), Kind::Plain) { self.act(Act::Trim); }
        let has_w = self.detail.as_ref().is_some_and(|d| !d.windows.is_empty());
        let mut a = foot;
        let b1 = a.left(w); a.left(8.0);
        if ui.button(b1, "\u{E838}", tl("Konumu", "Location"), Kind::Plain) { self.act(Act::Reveal); }
        if has_w { if ui.button(a, "\u{E8A7}", tl("Pencere", "Window"), Kind::Plain) { self.act(Act::Show); } } else if ui.button(a, "\u{E8A5}", tl("Dosyalar", "Files"), Kind::Plain) { self.act(Act::Files); }
        c.bottom(8.0);
        ui.g.clip(c);
        let Some(d) = self.detail.clone() else { ui.text(c.top(20.0), tl("Ayrıntılar okunuyor…", "Reading details…"), St::Small, t.dim); ui.g.unclip(); return };
        let mut line = |ui: &mut Ui, k: &str, v: &str| { if v.is_empty() || c.h < 18.0 { return; } let l = c.top(20.0); ui.text(r(l.x, l.y, 76.0, 20.0), k, St::Small, t.dim); ui.text(r(l.x + 78.0, l.y, l.w - 78.0, 20.0), v, St::Small, t.text); };
        line(ui, "PID", &if v.len() == 1 { d.key.0.to_string() } else { lf!("{} (en büyüğü)", "{} (largest)", d.key.0) });
        line(ui, tl("Açık kaldığı", "Running for"), &dur(d.age));
        line(ui, tl("Kullanıcı", "User"), &p.user);
        line(ui, tl("Açan", "Started by"), &d.parent);
        line(ui, tl("Öncelik", "Priority"), d.prio);
        if let Some(cp) = self.set.caps.iter().find(|c| c.0 == p.name.to_lowercase()) { line(ui, tl("RAM sınırı", "RAM limit"), &lf!("süreç başına {}", "{} per process", bytes((cp.1 as u64) << 20))); }
        for (i, w) in d.windows.iter().take(3).enumerate() { line(ui, if i == 0 { tl("Pencere", "Window") } else { "" }, &w.title); }
        for (i, w) in d.services.iter().take(4).enumerate() { line(ui, if i == 0 { tl("Hizmet", "Service") } else { "" }, w); }
        for (i, w) in d.ports.iter().take(4).enumerate() { line(ui, if i == 0 { word("Ağ") } else { "" }, w); }
        if c.h > 40.0 && !d.cmd.is_empty() { ui.text(c.top(20.0), tl("Komut satırı", "Command line"), St::Small, t.dim); ui.g.para(c, &d.cmd, St::Small, t.text); }
        ui.g.unclip();
    }

    // ---- Bellek ----
    fn memory(&mut self, ui: &mut Ui, mut head: R, mut c: R) {
        let t = ui.t;
        let Some(s) = self.snap.clone() else { return };
        let y = &s.sys;
        let pb = r(head.x + head.w - ui.bw("\u{E74D}", tl("Önbelleği boşalt", "Clear cache")), head.y, 1.0, head.h);
        if ui.rbutton(&mut head, "\u{E74D}", tl("Önbelleği boşalt", "Clear cache"), Kind::Plain) { self.purge(); }
        ui.tip(r(pb.x, pb.y, c.x + c.w - pb.x, pb.h), tl("Windows'un hızlandırma için tuttuğu dosya önbelleğini siler (yönetici izni ister)", "Clears the file cache Windows keeps for speed (needs admin permission)"));
        let e = head.x + head.w;
        if ui.rbutton(&mut head, "\u{E950}", tl("Arka planı boşalt", "Free background RAM"), Kind::Primary) { self.trim_background(); }
        ui.tip(r(head.x + head.w + 8.0, head.y, e - head.x - head.w - 8.0, head.h), tl("Hiçbir şeyi kapatmaz; arka plandaki uygulamaların kullanmadığı belleği geri alır", "Closes nothing; takes back memory that background apps are not using"));
        let n = self.sleep.down.lock().unwrap().len(); let lab = if n > 0 { lf!("{} uyuyor", "{} asleep", n) } else { tl("Uyuyanlar", "Sleeping apps").into() };
        if ui.rbutton(&mut head, "\u{E708}", &lab, Kind::Plain) { self.open_sleep(); }

        let cats = group_cats(&s);
        let mut sums = [0u64; 3];
        let mut comp = 0;
        for p in &s.procs { if matches!(&*p.name, "Memory Compression" | "MemCompression") { comp = p.mem; continue; } sums[match cats.get(&p.name.to_lowercase()) { Some(Cat::App) => 0, Some(Cat::Back) => 1, _ => 2 }] += p.mem; }
        let used = y.mem_used();
        let mut other = used.saturating_sub(sums.iter().sum::<u64>() + comp);
        let pool = (y.nonpaged + y.paged).min(other); other -= pool;
        let gpu = y.gpu_shared.min(other); other -= gpu;
        let cache = y.cached.min(y.mem_avail);
        let parts = [(tl("Uygulamalar", "Apps"), sums[0], t.accent), (tl("Arka plan", "Background"), sums[1], t.blue), ("Windows", sums[2], t.violet), (tl("Sıkıştırılmış", "Compressed"), comp, t.amber), (tl("Çekirdek ve sürücüler", "Kernel and drivers"), pool, t.red), (tl("Ekran kartının payı", "GPU share"), gpu, 0xD97BB6), (tl("Ortak dosyalar", "Shared files"), other, t.dim), (tl("Önbellek (gerekince boşalır)", "Cache (freed when needed)"), cache, 0x5B6B82), (tl("Boş", "Free"), y.mem_avail - cache, t.panel)];
        let mut top = c.top(84.0);
        let up = used as f32 / y.mem_total.max(1) as f32 * 100.0;
        let mut l = top.left((top.w * 0.45).min(360.0));
        ui.text(l.top(42.0), &format!("{} / {}", bytes(used), bytes(y.mem_total)), St::Big, load_color(&t, up.max(0.0)));
        ui.text(l.top(20.0), &lf!("{} dolu, {} kullanılabilir", "{} used, {} available", pct(up), bytes(y.mem_avail)), St::Body, t.text);
        ui.text(l.top(18.0), &lf!("Ayrılan {} / {} (disk dosyası dahil)", "Committed {} / {} (including page file)", bytes(y.commit), bytes(y.commit_max)), St::Small, t.dim);
        top.left(16.0); top.h -= 8.0;
        ui.g.rrect(top, 6.0, t.panel, 1.0); ui.g.graph(top, &self.hist.mem, CAP, 100.0, t.blue, 1.8);
        let b = c.top(16.0);
        ui.g.rrect(b, 5.0, t.panel, 1.0); 
        let mut q = b;
        for (_, v, col) in &parts[..parts.len() - 1] { let w = b.w * *v as f32 / y.mem_total.max(1) as f32; let z = q.left(w); if w > 2.0 { ui.g.rrect(r(z.x, z.y, z.w - 1.5, z.h), 3.0, *col, 1.0); } }
        c.top(6.0);
        let mut lg = c.top(22.0); let x0 = lg.x; let end = lg.x + lg.w;
        for (n, v, col) in &parts {
            if *v == 0 { continue; }
            let tx = format!("{n} {}", bytes(*v));
            let w = ui.g.width(&tx, St::Small) + 30.0;
            if lg.x + w > end { lg = c.top(22.0); lg.x = x0; lg.w = end - x0; }
            let z = lg.left(w);
            ui.g.rrect(r(z.x, z.y + 7.0, 9.0, 9.0), 2.5, *col, 1.0); ui.g.border(r(z.x, z.y + 7.0, 9.0, 9.0), 2.5, t.line);
            ui.text(r(z.x + 15.0, z.y, z.w, z.h), &tx, St::Small, t.dim);
        }
        c.top(6.0);
        let mut al = c.top(34.0); c.top(8.0);
        let z = al.left(ui.g.width(tl("RAM şu kadar dolunca haber ver", "Alert me when RAM reaches"), St::Body) + 12.0);
        ui.text(z, tl("RAM şu kadar dolunca haber ver", "Alert me when RAM reaches"), St::Body, t.dim);
        let opts = [0u32, 80, 85, 90, 95];
        if let Some(i) = ui.seg(&mut al, &[tl("Kapalı", "Off"), tl("%80", "80%"), tl("%85", "85%"), tl("%90", "90%"), tl("%95", "95%")], opts.iter().position(|o| *o == self.set.alarm).unwrap_or(0)) { self.set.alarm = opts[i]; self.alarm_at = None; self.set.save(); }
        // Donma koruması
        let mut gl = c.top(34.0); c.top(8.0);
        let on = self.set.guard;
        let z = gl.left(48.0); if ui.toggle(z, on) { self.set.guard = !on; self.guard.on.store(!on, std::sync::atomic::Ordering::Relaxed); self.set.save(); }
        let n = self.guard.log.lock().unwrap().len();
        if n > 0 && ui.rbutton(&mut gl, "", tl("Koruma kaydı", "Protection log"), Kind::Ghost) { self.bus.run(|_| { crate::actions::shell("open", "notepad.exe", &format!("\"{}\"", crate::guard::log_path().display())); }); }
        let z = gl.left(ui.g.width(tl("Donma koruması", "Freeze protection"), St::Bold) + 12.0); ui.text(z, tl("Donma koruması", "Freeze protection"), St::Bold, t.text);
        ui.text(gl, if on { tl("Bellek biterken hızla şişen uygulamayı duraklatır, sorar, cevap gelmezse kapatır", "Pauses a fast-growing app when memory runs out, asks you, closes it if no answer") } else { tl("Kapalı", "Off") }, St::Small, t.dim);
        // Sızıntı şüphesi
        if let Some((p, (g, sec))) = s.procs.iter().filter_map(|p| self.leaks.growth(&p.key()).map(|g| (p, g))).max_by_key(|x| x.1 .0) {
            let mut w = c.top(38.0); c.top(8.0);
            ui.g.rrect(w, 7.0, t.amber, 0.13);
            w = w.pad(12.0); w = w.mid(28.0);
            let (k, n) = (p.key(), p.desc.to_string());
            if ui.rbutton(&mut w, "", tl("Kapat…", "Close…"), Kind::Plain) { self.ask_end(vec![k], n.clone()); }
            let ic = w.left(26.0); ui.text(ic, I_WARN, St::Icon, t.amber);
            ui.text(w, &lf!("{n} belleği {} boyunca hiç bırakmadan {} büyüttü. Sızıntı olabilir.", "{n} kept growing for {} without release, by {}. It may be leaking.", dur(sec), bytes(g)), St::Body, t.text);
        }

        let mut rows = build_rows(&s, 0, 0, "", (Col::Mem, true), &Default::default());
        rows.retain(|r| r.mem > 1 << 20);
        let mx = rows.first().map(|r| r.mem).unwrap_or(1).max(1) as f32;
        let rows = self.order[1].settle(rows, &s, 0, String::new(), false);
        let (cw, small) = ([92.0, 92.0, 150.0, 128.0], c.w < 760.0);
        let mut hd = c.top(28.0); hd.w -= 13.0;
        let act = hd.right(cw[3]); let lim = hd.right(cw[2]); let com = if small { r(0.0, 0.0, 0.0, 0.0) } else { hd.right(cw[1]) }; let ram = hd.right(cw[0]);
        let barw = (hd.w * 0.35).min(240.0); let br = hd.right(barw); let nm = hd;
        for (x, n, a) in [(nm, tl("Uygulama", "App"), Al::L), (br, tl("RAM'deki payı", "Share of RAM"), Al::L), (ram, "RAM", Al::R), (com, tl("Ayrılan", "Committed"), Al::R), (lim, tl("RAM sınırı", "RAM limit"), Al::C)] { ui.g.text(x.pad(8.0), n, St::Small, t.dim, a); }
        let _ = act;
        ui.g.rect(r(c.x, c.y, c.w, 1.0), t.line, 1.0); c.top(1.0);
        let mut sc = self.scroll[1];
        self.order[1].over = c.has(ui.i.m);
        ui.scroll(101, c, rows.len() as f32 * 36.0, &mut sc); self.scroll[1] = sc;
        ui.g.clip(c); ui.clip = c;
        let mine: std::sync::Arc<str> = s.procs.iter().find(|p| p.pid == std::process::id()).map(|p| p.user.clone()).unwrap_or_else(|| "?".into());
        let grow = ui.g.opened(aid("rbar0"));
        for (i, rw) in rows.iter().enumerate().skip((sc / 36.0) as usize).take((c.h / 36.0) as usize + 2) {
            let yy = c.y + i as f32 * 36.0 - sc;
            let at = |x: R| r(x.x, yy, x.w, 36.0);
            let b = r(c.x, yy, c.w - 13.0, 36.0);
            ui.glow(aid(("ram", rw.keys.first(), &rw.group)), b, 5.0, 0.5);
            let Some(p) = s.procs.get(rw.idx) else { continue };
            let mut n = at(nm).pad(6.0);
            let ic = n.left(28.0);
            if let Some(im) = self.icon_of(&p.path) { ui.g.icon(r(ic.x, ic.y + 9.0, 18.0, 18.0), &im); } else { ui.g.text(ic, "\u{E737}", St::Icon, t.dim, Al::L); }
            let title = if rw.keys.len() > 1 { format!("{} ({})", rw.name, rw.keys.len()) } else { rw.name.to_string() };
            ui.text(n, &title, St::Body, t.text);
            ui.bar(aid(("rbar", rw.keys.first(), &rw.group)), grow, at(br).pad(8.0).mid(7.0), rw.mem as f32 / mx, t.blue);
            ui.g.text(at(ram).pad(8.0), &bytes(rw.mem), St::Bold, t.text, Al::R);
            if !small { ui.g.text(at(com).pad(8.0), &bytes(rw.commit), St::Body, t.dim, Al::R); }
            let exe = p.name.to_lowercase();
            let cap = self.set.caps.iter().find(|x| x.0 == exe).map(|x| x.1);
            let sys = p.path.is_empty() || (cats.get(&exe) == Some(&Cat::Sys) && p.user != mine);
            if !sys {
                let lb = at(lim).pad(12.0).mid(26.0);
                if ui.button(lb, "", &cap.map(|m| lf!("en çok {}", "max {}", bytes((m as u64) << 20))).unwrap_or(tl("Sınır koy", "Set limit").into()), if cap.is_some() { Kind::Plain } else { Kind::Ghost }) {
                    self.sel = rw.keys.iter().copied().collect(); self.sel_group = rw.group.clone();
                    let mut v: Vec<_> = [128u32, 256, 512, 1024, 2048].iter().map(|m| ("", lf!("Süreç başına en çok {}", "At most {} per process", bytes((*m as u64) << 20)), Act::Cap(Some(*m)))).collect();
                    v.push(("", String::new(), Act::None)); v.push((I_CLOSE, tl("Sınırı kaldır", "Remove limit").into(), Act::Cap(None)));
                    self.menu = Some(Menu { at: ui.i.m, items: v });
                }
            }
            let mut a = at(act).mid(28.0); a.w -= 4.0;
            if p.pid > 4 && !sys {
                let x = a.right(34.0); if ui.button(x, I_CLOSE, "", Kind::Ghost) { self.ask_end(rw.keys.clone(), title.clone()); } ui.tip(x, tl("Kapat", "Close"));
                a.w -= 4.0;
                let x = a.right(76.0); if ui.button(x, "", tl("Boşalt", "Free"), Kind::Ghost) { self.trim(rw.keys.clone(), title.clone()); } ui.tip(x, tl("Kapatmadan, kullanmadığı RAM'i geri al", "Take back unused RAM without closing it"));
            }
        }
        ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
    }

    // ---- Performans ----
    fn perf(&mut self, ui: &mut Ui, mut c: R) {
        let t = ui.t;
        let Some(s) = self.snap.clone() else { return };
        let y = &s.sys;
        let mp = y.mem_used() as f32 / y.mem_total.max(1) as f32 * 100.0;
        let e: Vec<f32> = vec![];
        let mx = |v: &[f32]| v.iter().cloned().fold(0.0, f32::max).max(12500.0) * 1.1;
        let mut cards: Vec<(String, String, String, Vec<f32>, f32, u32)> = vec![
            ("cpu".into(), tl("İşlemci", "CPU").into(), pct(y.cpu), self.hist.cpu.clone(), 100.0, t.accent),
            ("mem".into(), "Bellek".into(), format!("{} ({})", bytes(y.mem_used()), pct(mp)), self.hist.mem.clone(), 100.0, t.blue),
        ];
        for d in &y.disks { cards.push((format!("d{}", d.name), lf!("Disk {}", "Disk {}", d.name.split_once(' ').map(|x| x.1).unwrap_or(&d.name)), if d.active < 0.05 { tl("Boşta", "Idle").into() } else { lf!("{} meşgul", "{} busy", pct(d.active)) }, self.hist.disks.get(&d.name).map(|v| v[0].clone()).unwrap_or_default(), 100.0, t.amber)); }
        for n in &y.nets { let h = self.hist.nets.get(&n.id).map(|v| v[0].clone()).unwrap_or_default(); let m = mx(&h); cards.push((format!("n{}", n.id), n.name.clone(), format!("↓ {}  ↑ {}", bits(n.rx), bits(n.tx)), h, m, t.violet)); }
        cards.push(("gpu".into(), tl("Ekran kartı", "GPU").into(), pct(y.gpu), self.hist.gpu.clone(), 100.0, t.red));
        if !cards.iter().any(|x| x.0 == self.perf) { self.perf = "cpu".into(); }
        let mut l = c.left(224.0); c.left(18.0);
        for (id, n, v, h, m, col) in &cards {
            let b = l.top(62.0); l.top(6.0);
            let on = self.perf == *id; let ho = ui.hover(b);
            if ho { ui.hand = true; }
            let p = ui.g.glow(aid(("kart", id)), ho);
            let s1 = ui.g.ease(aid(("kartsec", id)), on as u8 as f32, 70.0, None, 0.01);
            ui.g.rrect(b, 8.0, mix(t.panel, t.raise, s1.max(p * 0.55)), 0.7 + 0.3 * p.max(s1));
            if s1 > 0.0 { let hh = 34.0 * s1; ui.g.rrect(r(b.x, b.y + (b.h - hh) / 2.0, 3.0, hh), 1.5, *col, s1); }
            let mut q = b.inset(8.0); let g = q.left(64.0); q.left(10.0);
            ui.g.rrect(g, 4.0, t.bg, 1.0); ui.g.graph(g, h, CAP, *m, *col, 1.4);
            ui.text(q.top(23.0), n, St::Bold, t.text); ui.text(q, v, St::Small, t.dim);
            if ui.click(b) { self.perf = id.clone(); }
        }
        let cur = cards.iter().find(|x| x.0 == self.perf).unwrap().clone();
        let h = c.top(38.0);
        ui.text(h, &cur.2, St::Big, t.text);
        ui.g.text(h, &cur.1, St::Body, t.dim, Al::R);
        c.top(6.0);
        let mut facts: Vec<(&str, String)> = vec![];
        let mut second: Option<(&str, Vec<f32>, f32, u32)> = None;
        match self.perf.as_str() {
            "cpu" => facts = vec![(tl("Hız", "Speed"), if y.perf > 0.0 && crate::base_mhz() > 0 { format!("{} GHz", num(y.perf as f64 / 100.0 * crate::base_mhz() as f64 / 1000.0, 2)) } else { "—".into() }), (tl("Mantıksal çekirdek", "Logical cores"), y.cores.len().to_string()), (tl("Süreç", "Processes"), y.procs.to_string()), (tl("İş parçacığı", "Threads"), y.threads.to_string()), (tl("Tutamaç", "Handles"), y.handles.to_string()), (tl("Bilgisayar açık", "PC uptime"), dur(y.uptime))],
            "mem" => facts = vec![(tl("Kullanılabilir", "Available"), bytes(y.mem_avail)), (tl("Önbellek", "Cached"), bytes(y.cached)), (tl("Ayrılan", "Committed"), format!("{} / {}", bytes(y.commit), bytes(y.commit_max))), (tl("Disk belleğine alınan havuz", "Paged pool"), bytes(y.paged)), (tl("Alınmayan havuz", "Non-paged pool"), bytes(y.nonpaged))],
            "gpu" => { facts = y.gpu_engines.iter().take(5).map(|e| (match e.0.as_str() { "3D" => "3B", "Copy" => tl("Kopyalama", "Copy"), "VideoDecode" => tl("Video çözme", "Video decode"), "VideoEncode" => tl("Video kodlama", "Video encode"), "VideoProcessing" => tl("Video işleme", "Video processing"), _ => tl("Diğer motor", "Other engine") }, pct(e.1))).collect(); facts.push((tl("Kullandığı bellek", "Memory used"), bytes(y.gpu_mem))); }
            k if k.starts_with('d') => if let Some(d) = y.disks.iter().find(|d| d.name == k[1..]) { let v = self.hist.disks.get(&d.name).map(|v| v[1].clone()).unwrap_or(e.clone()); let m = v.iter().cloned().fold(0.0, f32::max).max(1e6) * 1.1; second = Some((tl("Aktarım", "Transfer"), v, m, t.blue)); facts = vec![(tl("Okuma", "Read"), rate(d.read)), (tl("Yazma", "Write"), rate(d.write)), (tl("Meşgul", "Busy"), pct(d.active))]; },
            k => if let Some(n) = y.nets.iter().find(|n| format!("n{}", n.id) == k) { let v = self.hist.nets.get(&n.id).map(|v| v[1].clone()).unwrap_or(e.clone()); let m = mx(&v); second = Some((tl("Gönderme", "Send"), v, m, t.blue)); facts = vec![(tl("Alma", "Receive"), bits(n.rx)), (tl("Gönderme", "Send"), bits(n.tx)), (tl("Bağlantı hızı", "Link speed"), bits(n.speed / 8)), (tl("Aygıt", "Device"), n.desc.clone())]; },
        }
        let cols = ((c.w / 170.0) as usize).clamp(1, 3);
        let fh = facts.len().div_ceil(cols) as f32 * 46.0;
        let f = c.bottom(fh); c.bottom(10.0);
        for (i, (k, v)) in facts.iter().enumerate() {
            let w = f.w / cols as f32;
            let b = r(f.x + (i % cols) as f32 * w, f.y + (i / cols) as f32 * 46.0, w - 8.0, 44.0);
            ui.text(r(b.x, b.y, b.w, 18.0), k, St::Small, t.dim); ui.text(r(b.x, b.y + 18.0, b.w, 22.0), v, St::Bold, t.text);
        }
        let grid = |ui: &mut Ui, x: R| { ui.g.rrect(x, 8.0, t.panel, 1.0); for i in 1..4 { ui.g.rect(r(x.x, x.y + x.h * i as f32 / 4.0, x.w, 1.0), t.line, 0.8); } };
        if self.perf == "cpu" && c.h > 240.0 {
            let mut g = c.bottom((c.h * 0.42).min(260.0)); 
            ui.text(g.top(24.0), tl("Çekirdekler", "Cores"), St::Small, t.dim);
            let n = y.cores.len().max(1); let pc = if n > 16 { 8 } else { 6.min(n) }; let rows = n.div_ceil(pc);
            let (w, h) = (g.w / pc as f32, g.h / rows as f32);
            for (i, v) in self.hist.cores.iter().enumerate() {
                let b = r(g.x + (i % pc) as f32 * w, g.y + (i / pc) as f32 * h, w - 6.0, h - 6.0);
                ui.g.rrect(b, 5.0, t.panel, 1.0); ui.g.graph(b, v, CAP, 100.0, t.accent, 1.2);
                ui.text(r(b.x + 6.0, b.y + 3.0, b.w, 16.0), &pct(y.cores.get(i).copied().unwrap_or(0.0)), St::Small, t.dim);
            }
            c.bottom(8.0);
        } else if let Some((n, v, m, col)) = second {
            let mut g = c.bottom(c.h * 0.42);
            ui.text(g.top(24.0), &lf!("{n} (en üst {})", "{n} (peak {})", if self.perf.starts_with('n') { bits(m as u64) } else { rate(m as u64) }), St::Small, t.dim);
            grid(ui, g); ui.g.graph(g, &v, CAP, m, col, 1.8);
            c.bottom(8.0);
        }
        grid(ui, c); ui.g.graph(c, &cur.3, CAP, cur.4, cur.5, 2.0);
    }

    // ---- Liste sayfaları için ortak başlık ----
    fn header(&mut self, ui: &mut Ui, c: &mut R, cols: &[(&str, f32, Al)]) -> Vec<R> {
        let t = ui.t; let pg = self.page as usize;
        let mut hd = c.top(28.0); hd.w -= 13.0;
        let fixed: f32 = cols.iter().filter(|x| x.1 > 1.0).map(|x| x.1).sum();
        let flex = (hd.w - fixed).max(0.0);
        let mut out = vec![];
        for (i, (n, w, a)) in cols.iter().enumerate() {
            let b = hd.left(if *w > 1.0 { *w } else { flex * w });
            if !n.is_empty() {
                let on = self.sorts[pg].0 == i; let h = ui.hover(b);
                if h { ui.hand = true; }
                ui.g.text(b.pad(8.0), &format!("{n}{}", if on { if self.sorts[pg].1 { " ↓" } else { " ↑" } } else { "" }), St::Small, if on || h { t.text } else { t.dim }, *a);
                if ui.click(b) { self.sorts[pg] = (i, on && !self.sorts[pg].1); }
            }
            out.push(b);
        }
        ui.g.rect(r(c.x, c.y, c.w, 1.0), t.line, 1.0); c.top(1.0);
        out
    }
    fn sorted<T>(&self, v: &mut [T], key: impl Fn(&T, usize) -> (u64, String)) {
        let (i, d) = self.sorts[self.page as usize];
        v.sort_by_cached_key(|x| key(x, i));
        if d { v.reverse(); }
    }

    fn startup_page(&mut self, ui: &mut Ui, head: R, mut c: R) {
        let t = ui.t;
        ui.textbox(1, r(head.x, head.y, head.w.min(360.0), head.h), &mut self.search, tl("Başlangıç programı ara", "Search startup programs"), I_SEARCH);
        let i = c.top(26.0);
        let Some(all) = self.starts.clone() else { ui.g.text(c, tl("Okunuyor…", "Reading…"), St::Body, t.dim, Al::C); return };
        ui.text(i, &lf!("Windows ile birlikte açılanlar: {} açık, {} kapalı. Kapatmak programı silmez, istediğinde geri açarsın.", "Programs that start with Windows: {} on, {} off. Turning one off does not remove it; you can turn it back on anytime.", all.iter().filter(|s| s.enabled).count(), all.iter().filter(|s| !s.enabled).count()), St::Body, t.dim);
        let q = fold(&self.search.s);
        let mut v: Vec<_> = all.iter().filter(|s| q.is_empty() || fold(&s.name).contains(&q) || fold(&s.cmd).contains(&q)).collect();
        let cs = self.header(ui, &mut c, &[(tl("Ad", "Name"), 0.36, Al::L), (tl("Kaynak", "Source"), 140.0, Al::L), (tl("Komut", "Command"), 0.64, Al::L), (tl("Açık", "On"), 70.0, Al::C)]);
        self.sorted(&mut v, |s, i| match i { 1 => (0, s.source().into()), 2 => (0, fold(&s.cmd)), 3 => (s.enabled as u64, fold(&s.name)), _ => (0, fold(&s.name)) });
        self.list(ui, c, 103, v.len(), |me, ui, k, y| {
            let s = &v[k]; let at = |i: usize| r(cs[i].x, y, cs[i].w, 36.0).pad(8.0);
            ui.text(at(0), &s.name, St::Body, if s.enabled { t.text } else { t.dim });
            ui.text(at(1), s.source(), St::Small, t.dim); ui.text(at(2), &s.cmd, St::Small, t.dim);
            let z = at(3); if ui.toggle(r(z.x + 8.0, z.y, 40.0, z.h), s.enabled) { me.startup((*s).clone(), !s.enabled); }
        });
    }
    pub fn list(&mut self, ui: &mut Ui, c: R, id: u32, n: usize, mut f: impl FnMut(&mut App, &mut Ui, usize, f32)) {
        let pg = self.page as usize;
        let mut sc = self.scroll[pg];
        ui.scroll(id, c, n as f32 * 36.0, &mut sc); self.scroll[pg] = sc;
        ui.g.clip(c); ui.clip = c;
        for k in ((sc / 36.0) as usize..n).take((c.h / 36.0) as usize + 2) {
            let y = c.y + k as f32 * 36.0 - sc;
            let b = r(c.x, y, c.w - 13.0, 36.0);
            ui.glow(aid((id, k)), b, 5.0, 0.5);
            f(self, ui, k, y);
        }
        ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
        if n == 0 { let d = ui.t.dim; ui.g.text(c, tl("Gösterilecek bir şey yok.", "Nothing to show."), St::Body, d, Al::C); }
    }

    fn services(&mut self, ui: &mut Ui, head: R, mut c: R) {
        let t = ui.t;
        ui.textbox(1, r(head.x, head.y, head.w.min(360.0), head.h), &mut self.search, tl("Hizmet ara", "Search services"), I_SEARCH);
        let Some(all) = self.svcs.clone() else { ui.g.text(c, tl("Hizmetler okunuyor…", "Reading services…"), St::Body, t.dim, Al::C); return };
        let q = fold(&self.search.s);
        let mut v: Vec<_> = all.iter().filter(|s| q.is_empty() || fold(&s.name).contains(&q) || fold(&s.disp).contains(&q)).collect();
        let cs = self.header(ui, &mut c, &[(tl("Hizmet", "Service"), 0.62, Al::L), (tl("Kısa ad", "Short name"), 0.38, Al::L), (tl("Durum", "Status"), 90.0, Al::L), (tl("Açılış", "Startup"), 90.0, Al::L), ("PID", 64.0, Al::R), ("", 122.0, Al::L)]);
        self.sorted(&mut v, |s, i| match i { 1 => (0, fold(&s.name)), 2 => (10 - s.state as u64, fold(&s.disp)), 3 => (s.start as u64, fold(&s.disp)), 4 => (s.pid as u64, String::new()), _ => (0, fold(&s.disp)) });
        self.list(ui, c, 104, v.len(), |me, ui, k, y| {
            let s = &v[k]; let at = |i: usize| r(cs[i].x, y, cs[i].w, 36.0).pad(8.0);
            ui.text(at(0), &s.disp, St::Body, t.text); ui.text(at(1), &s.name, St::Small, t.dim);
            ui.text(at(2), s.state_text(), St::Small, if s.state == 4 { t.accent } else { t.dim }); ui.text(at(3), s.start_text(), St::Small, t.dim);
            if s.pid != 0 { ui.g.text(at(4), &s.pid.to_string(), St::Small, t.dim, Al::R); }
            let mut a = at(5).mid(28.0);
            if s.state == 1 && s.start != 4 { let b = a.left(34.0); if ui.button(b, "\u{E768}", "", Kind::Ghost) { me.svc("baslat", s.name.clone(), s.disp.clone(), false); } ui.tip(b, tl("Başlat", "Start")); }
            if s.state == 4 && s.can_stop {
                let b = a.left(34.0); if ui.button(b, "\u{E71A}", "", Kind::Ghost) { me.svc("durdur", s.name.clone(), s.disp.clone(), false); } ui.tip(b, tl("Durdur", "Stop"));
                let b = a.left(34.0); if ui.button(b, "\u{E72C}", "", Kind::Ghost) { me.svc("yenile", s.name.clone(), s.disp.clone(), false); } ui.tip(b, tl("Yeniden başlat", "Restart"));
            }
        });
    }

    fn net(&mut self, ui: &mut Ui, head: R, mut c: R) {
        let t = ui.t;
        let hint = if self.conn_view == 0 { tl("Uygulama ara", "Search apps") } else { tl("Port, program veya adres ara (ör. 8080)", "Search port, program or address (e.g. 8080)") };
        ui.textbox(1, r(head.x, head.y, head.w.min(360.0), head.h), &mut self.search, hint, I_SEARCH);
        let mut b = c.top(34.0); c.top(8.0);
        if let Some(i) = ui.seg(&mut b, &[tl("Uygulamalar", "Apps"), tl("Portlar ve bağlantılar", "Ports and connections")], self.conn_view) { *ui.focus = 0; self.search.set(""); self.net_view(i); }
        if self.conn_view == 0 {
            if let Some(i) = ui.seg(&mut b, &[tl("Tümü", "All"), tl("Sınırı olanlar", "Limited")], self.nt.only as usize) { self.nt.only = i == 1; self.scroll[5] = 0.0; }
            return self.net_apps(ui, c);
        }
        if let Some(i) = ui.seg(&mut b, &[tl("Tümü", "All"), tl("Dinleyenler", "Listening"), tl("İnternete bağlı", "Connected")], self.nt.ports) { self.nt.ports = i; self.scroll[5] = 0.0; }
        let (Some(all), Some(s)) = (self.conns.clone(), self.snap.clone()) else { ui.g.text(c, tl("Bağlantılar okunuyor…", "Reading connections…"), St::Body, t.dim, Al::C); return };
        let q = fold(&self.search.s);
        let find = |pid: u32| s.procs.iter().find(|p| p.pid == pid);
        let mut v: Vec<_> = all.iter().filter(|x| match self.nt.ports { 1 => x.state == tl("Dinliyor", "Listening"), 2 => x.state == tl("Bağlı", "Connected") && !x.remote.starts_with("127.") && !x.remote.starts_with("[::1]"), _ => true })
            .map(|x| { let p = find(x.pid); (x, p.map(|p| p.desc.to_string()).unwrap_or("—".into()), p) })
            .filter(|(x, n, p)| q.is_empty() || x.lport.to_string() == q || fold(n).contains(&q) || x.remote.contains(&q) || x.pid.to_string() == q || p.is_some_and(|p| fold(&p.name).contains(&q))).collect();
        let cs = self.header(ui, &mut c, &[("Program", 0.4, Al::L), ("PID", 64.0, Al::R), (tl("Tür", "Type"), 60.0, Al::L), ("Port", 66.0, Al::R), (tl("Yerel adres", "Local address"), 0.28, Al::L), (tl("Karşı adres", "Remote address"), 0.32, Al::L), (tl("Durum", "Status"), 90.0, Al::L), ("", 44.0, Al::L)]);
        self.sorted(&mut v, |(x, n, _), i| match i { 1 => (x.pid as u64, String::new()), 2 => (0, x.proto.into()), 3 => (x.lport as u64, String::new()), 4 => (0, x.local.clone()), 5 => (0, x.remote.clone()), 6 => (0, x.state.into()), _ => (0, fold(n)) });
        self.list(ui, c, 105, v.len(), |me, ui, k, y| {
            let (x, n, p) = &v[k]; let at = |i: usize| r(cs[i].x, y, cs[i].w, 36.0).pad(8.0);
            let mut a = at(0); let ic = a.left(26.0);
            if let Some(im) = p.and_then(|p| me.icon_of(&p.path)) { ui.g.icon(r(ic.x, ic.y + 9.0, 18.0, 18.0), &im); } else { ui.g.text(ic, "\u{E737}", St::Icon, t.dim, Al::L); }
            ui.text(a, n, St::Body, t.text);
            ui.g.text(at(1), &x.pid.to_string(), St::Small, t.dim, Al::R); ui.text(at(2), x.proto, St::Small, t.dim);
            ui.g.text(at(3), &x.lport.to_string(), St::Bold, t.text, Al::R);
            ui.text(at(4), &x.local, St::Small, t.dim); ui.text(at(5), &x.remote, St::Small, t.text); ui.text(at(6), x.state, St::Small, if x.state == tl("Dinliyor", "Listening") { t.accent } else { t.dim });
            if let Some(p) = p { let b = r(cs[7].x + 4.0, y + 4.0, 34.0, 28.0); if ui.button(b, I_CLOSE, "", Kind::Ghost) { me.ask_end(vec![p.key()], n.clone()); } ui.tip(b, tl("Bu programı kapat", "Close this program")); }
        });
    }

    /// Uygulama başına internet: hız, bugün, 30 gün ve sınırlar.
    fn net_apps(&mut self, ui: &mut Ui, mut c: R) {
        use crate::netcap::{number, State};
        let t = ui.t;
        let Some(s) = self.snap.clone() else { ui.g.text(c, tl("Uygulamalar okunuyor…", "Reading apps…"), St::Body, t.dim, Al::C); return };
        if c.h > 380.0 {
            let (rx, tx) = s.sys.nets.iter().fold((0, 0), |a, n| (a.0 + n.rx, a.1 + n.tx));
            let (day, month) = self.nc.totals();
            let cut = self.set.nets.iter().filter(|l| matches!(self.nc.state(l), State::Cut | State::Off)).count();
            let n = self.set.nets.len();
            let cs = [
                (tl("Şu an", "Right now"), format!("↓ {}   ↑ {}", rate(rx), rate(tx)), t.text),
                (tl("Bugün", "Today"), bytes(day), t.text), (tl("Son 30 gün", "Last 30 days"), bytes(month), t.text),
                (tl("Sınırı olan", "Limited apps"), if cut > 0 { lf!("{n}, {cut} kesik", "{n}, {cut} cut off") } else { n.to_string() }, if cut > 0 { t.red } else { t.text }),
            ];
            let mut row = c.top(58.0); c.top(10.0);
            let w = (row.w - 30.0) / 4.4;
            for (i, (a, v, col)) in cs.iter().enumerate() {
                let q = row.left(if i == 0 { w * 1.4 } else { w }); row.left(10.0);
                ui.g.rrect(q, 8.0, t.panel, 1.0);
                let mut q = q.pad(14.0); q.top(8.0);
                ui.text(q.top(18.0), a, St::Small, t.dim); ui.text(q.top(24.0), v, St::Bold, *col);
            }
        }
        let foot = c.bottom(24.0);
        ui.text(foot, tl("Sınırlar Nabız açıkken geçerlidir. Windows indirme hızını sınırlatmıyor, yalnız yükleme hızı ve miktar sınırlanır.", "Limits work while Pulse is running. Windows does not allow limiting download speed, only upload speed and amount."), St::Small, t.dim);
        let wide = c.w > 700.0;
        let cs = self.header(ui, &mut c, &[(tl("Uygulama", "App"), 1.0, Al::L), if wide { (tl("Hız", "Speed"), 88.0, Al::R) } else { ("", 0.0, Al::R) }, (tl("Bugün", "Today"), 84.0, Al::R), if wide { (tl("30 gün", "30 days"), 84.0, Al::R) } else { ("", 0.0, Al::R) }, (tl("Sınır", "Limit"), 160.0, Al::L), (tl("Durum", "Status"), 118.0, Al::L)]);
        let q = fold(&self.search.s);
        let mut v: Vec<_> = self.nt.rows.iter().filter(|i| (q.is_empty() || fold(&i.name).contains(&q) || i.exe.contains(&q)) && (!self.nt.only || self.set.nets.iter().any(|l| l.exe == i.exe))).cloned().collect();
        let lim = |me: &App, e: &str| me.set.nets.iter().find(|l| l.exe == e).cloned();
        // Fare listedeyken ya da bir satır açıkken satırlar yer değiştirmez.
        let by = self.sorts[5];
        if self.nt.by == Some(by) && (self.nt.sel.is_some() || ui.hover(c)) { let o = &self.nt.order; v.sort_by_cached_key(|i| o.iter().position(|e| *e == i.exe).unwrap_or(o.len())); }
        else {
            self.sorted(&mut v, |i, k| match k { 1 => (i.speed, String::new()), 2 => (self.nc.used(&i.exe), String::new()), 3 => (i.month, String::new()),
                4 => (lim(self, &i.exe).map_or(0, |l| 1 + l.mb as u64 * 1024 + l.up as u64), String::new()), 5 => (lim(self, &i.exe).map_or(0, |l| 1 + matches!(self.nc.state(&l), State::Cut | State::Off) as u64), String::new()), _ => (0, fold(&i.name)) });
            self.nt.by = Some(by);
            if q.is_empty() && !self.nt.only { self.nt.order = v.iter().map(|i| i.exe.clone()).collect(); }
        }
        if v.is_empty() { ui.g.text(c, if self.nt.only { tl("Sınırı olan uygulama yok. Tümü'nden bir uygulamaya tıkla.", "No limited apps. Pick one from All.") } else { tl("Gösterilecek bir şey yok.", "Nothing to show.") }, St::Body, t.dim, Al::C); return; }
        let sel = self.nt.sel.clone();
        let hs: Vec<f32> = v.iter().map(|i| if sel.as_deref() == Some(&i.exe) { 180.0 } else { 38.0 }).collect();
        let mut sc = self.scroll[5];
        ui.scroll(111, c, hs.iter().sum(), &mut sc); self.scroll[5] = sc;
        ui.g.clip(c); ui.clip = c;
        let mut y = c.y - sc;
        let (mut set, mut pick, mut free, mut show) = (None, None, None, None);
        for (it, h) in v.iter().zip(hs) {
            let row = r(c.x, y, c.w - 13.0, h); y += h;
            if row.y + h < c.y || row.y > c.y + c.h { continue; }
            let l = lim(self, &it.exe); let st = l.as_ref().map(|l| self.nc.state(l));
            let open = h > 40.0;
            if open { ui.g.rrect(r(row.x, row.y + 1.0, row.w, h - 5.0), 8.0, t.raise, 0.6); }
            let hit = r(row.x, row.y, row.w, 38.0);
            let sys = it.exe.is_empty();
            if ui.hover(hit) && !sys { ui.hand = true; } if !open { ui.glow(aid(("sinir", &it.exe)), hit, 6.0, 0.5); }
            let at = |i: usize| r(cs[i].x, row.y, cs[i].w, 38.0).pad(8.0);
            let used = self.nc.used(&it.exe);
            let mut a = at(0); let ic = a.left(26.0);
            if let Some(im) = self.icon_of(&it.path) { ui.g.icon(r(ic.x, ic.y + 10.0, 18.0, 18.0), &im); } else { ui.g.text(ic, "\u{E737}", St::Icon, t.dim, Al::L); }
            ui.text(a, &it.name, if l.is_some() { St::Bold } else { St::Body }, if it.keys.is_empty() { t.dim } else { t.text });
            let num = |ui: &mut Ui, i: usize, b: u64, s: String, bold: bool| ui.g.text(at(i), &if b == 0 { "—".into() } else { s }, if bold { St::Bold } else { St::Small }, if b == 0 { t.dim } else { t.text }, Al::R);
            if wide { num(ui, 1, it.speed, rate(it.speed), false); num(ui, 3, it.month, bytes(it.month), false); }
            num(ui, 2, used, bytes(used), true);
            let mut a = at(4);
            match &l {
                Some(l) if l.mb > 0 => {
                    let max = (l.mb as u64) << 20; let p = used as f32 / max as f32;
                    a.top(5.0); let mut tx = lf!("günde {}", "{} a day", bytes(max)); if l.up > 0 { tx += &format!("  ↑ {}", rate(l.up as u64 * 1024)); }
                    ui.text(a.top(18.0), &tx, St::Small, t.text); a.top(3.0);
                    ui.bar(aid(("netbar", &it.exe)), false, a.top(4.0), p, if p >= 1.0 { t.red } else if p >= 0.8 { t.amber } else { t.accent });
                }
                Some(l) if l.up > 0 => ui.text(a, &format!("↑ {}", rate(l.up as u64 * 1024)), St::Small, t.text),
                _ => ui.text(a, "—", St::Small, t.dim),
            }
            let (tx, col) = match st { Some(State::Off) => (tl("İnternet kapalı", "Internet off"), t.red), Some(State::Cut) => (tl("Doldu, kesik", "Used up, cut"), t.red), Some(State::Freed) => (tl("Bugün serbest", "Allowed today"), t.amber), Some(State::NoRight) => (tl("Yetki yok", "No access"), t.amber), _ if sys => (tl("Sınırlanamaz", "Can't be limited"), t.dim), _ if it.keys.is_empty() => (tl("Çalışmıyor", "Not running"), t.dim), Some(State::Fine) => (tl("Sınırlı", "Limited"), t.accent), None => (tl("Serbest", "Free"), t.dim) };
            ui.text(at(5), tx, St::Small, col);
            if ui.click(hit) && !sys { pick = Some(if open { None } else { Some((it.exe.clone(), l.clone())) }); }
            if !open { continue; }
            let mut e = r(row.x + 34.0, row.y + 38.0, row.w - 46.0, h - 46.0);
            // Sağda uygulamanın portları; hepsi yandaki sekmede.
            if e.w > 660.0 {
                let mut p = e.right(e.w - 450.0); p.h = 108.0; ui.g.rrect(p, 8.0, t.panel, 1.0); let mut p = p.pad(14.0); p.top(8.0);
                ui.text(p.top(20.0), tl("Portlar", "Ports"), St::Bold, t.text);
                if let Some(cs) = &self.conns {
                    let mine: Vec<_> = cs.iter().filter(|x| it.keys.iter().any(|k| k.0 == x.pid)).collect();
                    let mut ls: Vec<u16> = mine.iter().filter(|x| x.state == tl("Dinliyor", "Listening")).map(|x| x.lport).collect(); ls.sort_unstable(); ls.dedup();
                    let mut far: Vec<&str> = mine.iter().filter(|x| x.state == tl("Bağlı", "Connected") && !x.remote.starts_with("127.") && !x.remote.starts_with("[::1]")).map(|x| x.remote.as_str()).collect(); far.sort_unstable(); far.dedup();
                    let li = if ls.is_empty() { tl("yok", "none").to_string() } else { ls.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ") };
                    ui.text(p.top(20.0), &lf!("Dinlediği: {li}", "Listening: {li}"), St::Small, t.dim);
                    let k = far.len(); ui.text(p.top(20.0), &if k == 0 { tl("Bağlı olduğu adres yok", "Not connected anywhere").to_string() } else { lf!("Bağlı: {}{}", "Connected: {}{}", far[0], if k > 1 { lf!(" ve {} adres daha", " and {} more", k - 1) } else { String::new() }) }, St::Small, t.dim);
                    p.top(2.0); let mut q = p.top(26.0);
                    if !mine.is_empty() && ui.lbutton(&mut q, "", tl("Hepsini göster", "Show all"), Kind::Ghost) { show = Some(it.name.clone()); }
                } else { ui.text(p.top(20.0), tl("Okunuyor…", "Reading…"), St::Small, t.dim); }
            }
            let mut ch = false; let off = l.as_ref().is_some_and(|l| l.cut);
            let mut typed = false;
            for (k, id, name, unit, ps, ls) in [
                (0, 3, tl("Günde en çok", "Per day"), "GB", [0.0, 1.0, 5.0, 20.0], [tl("Sınırsız", "None"), "1", "5", "20"]),
                (1, 4, tl("Yükleme hızı", "Upload speed"), tl("MB/sn", "MB/s"), [0.0, 0.25, 1.0, 5.0], [tl("Sınırsız", "None"), tl("0,25", "0.25"), "1", "5"])] {
                let mut a = e.top(34.0); e.top(4.0);
                let x = if k == 0 { &mut self.nt.gb } else { &mut self.nt.up };
                ui.text(a.left(104.0), name, St::Body, t.text);
                typed |= ui.textbox(id, a.left(84.0).mid(30.0), x, "∞", ""); ui.text(a.left(54.0).pad(6.0), unit, St::Small, t.dim);
                let now = number(&x.s); let mut z = a.mid(30.0);
                if let Some(i) = ui.seg(&mut z, &ls, ps.iter().position(|p| *p == now).unwrap_or(9)) { x.set(if i == 0 { "" } else { ls[i] }); ch = true; }
            }
            let (mb, up) = ((number(&self.nt.gb.s) * 1024.0).ceil().min(4e9) as u32, (number(&self.nt.up.s) * 1024.0).ceil().min(9e5) as u32);
            // Yazarken ara değerler (100 yazarken 1) uygulanmasın.
            if typed { self.nt.pend = Some((crate::netcap::Limit { exe: it.exe.clone(), name: it.name.clone(), mb, up, cut: off }, std::time::Instant::now())); }
            if ch { set = Some((it.exe.clone(), it.name.clone(), mb, up, off)); }
            let mut a = e.top(30.0); e.top(4.0);
            if ui.lbutton(&mut a, "", if off { tl("İnterneti aç", "Turn internet on") } else { tl("İnterneti kes", "Cut internet") }, if off { Kind::Primary } else { Kind::Danger }) { set = Some((it.exe.clone(), it.name.clone(), mb, up, !off)); }
            if matches!(st, Some(State::Cut | State::Freed)) { let cut = st == Some(State::Cut); if ui.lbutton(&mut a, "", if cut { tl("Bugün serbest bırak", "Allow for today") } else { tl("Yine kes", "Cut again") }, Kind::Plain) { free = Some((it.exe.clone(), cut)); } }
            if l.is_some() && ui.lbutton(&mut a, "", tl("Sınırı kaldır", "Remove limit"), Kind::Plain) { self.nt.gb.set(""); self.nt.up.set(""); set = Some((it.exe.clone(), it.name.clone(), 0, 0, false)); }
            let msg = match st {
                Some(State::NoRight) => tl("Bu uygulama daha yüksek yetkiyle çalışıyor. Sınır için Nabız'ı yönetici olarak aç.", "This app has higher rights. Run Pulse as administrator to limit it."),
                Some(_) if self.nc.late(&it.keys) => tl("Şu an açık. Sınırın tam çalışması için uygulamayı bir kez kapatıp aç.", "It is running now. Restart it once for the limit to work fully."), _ => "",
            };
            ui.text(e, msg, St::Small, t.amber);
        }
        ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
        if let Some(p) = pick {
            *ui.focus = 0; self.net_apply(); self.refresh();
            let n = |v: f64| if v == 0.0 { String::new() } else { let x = crate::util::num(v, 2); if x.contains([',', '.']) { x.trim_end_matches('0').trim_end_matches([',', '.']).to_string() } else { x } };
            self.nt.gb.set(""); self.nt.up.set("");
            self.nt.sel = p.map(|(e, l)| { if let Some(l) = l { self.nt.gb.set(&n(l.mb as f64 / 1024.0)); self.nt.up.set(&n(l.up as f64 / 1024.0)); } e });
        }
        if let Some((e, n, m, u, k)) = set { self.nt.pend = None; self.net_set(&e, &n, m, u, k); }
        if let Some(n) = show { *ui.focus = 0; self.net_view(1); self.search.set(&n); }
        if let Some((e, on)) = free { self.nc.free_today(&e, on); if let Some(s) = self.snap.clone() { self.net_tick(&s, true); } }
    }

    pub fn note_h(&self) -> f32 {
        match &self.note {
            Some(Note::Lock(k)) => 148.0 + if k.busy || k.closed { 24.0 } else if k.users.is_empty() { 44.0 } else { k.users.len().min(4) as f32 * 54.0 },
            Some(Note::Net(_, late)) => if *late { 200.0 } else { 164.0 },
            None => 100.0,
        }
    }
    /// "Dosya kullanımda" ve "internet sınırı doldu" küçük penceresi.
    pub fn note_ui(&mut self, ui: &mut Ui, b: R) {
        let t = ui.t;
        ui.g.rect(b, t.panel, 1.0); ui.g.rect(r(b.x, b.y, b.w, 3.0), t.accent, 1.0);
        let mut c = b.inset(20.0);
        let mut f = c.bottom(34.0);
        let (mut shut, mut free, mut rel) = (false, None, None);
        match &self.note {
            Some(Note::Lock(k)) => {
                let one = k.users.len() == 1;
                let head = if k.busy { tl("Kim kullanıyor, bakılıyor…", "Finding who is using it…").to_string() } else if k.closed { tl("Artık serbest", "It is free now").to_string() } else if k.users.is_empty() { tl("Kimin kullandığı bulunamadı", "Could not find who is using it").to_string() } else if one { lf!("{} kullanıyor", "{} is using it", k.users[0].name) } else { lf!("{} program kullanıyor", "{} programs are using it", k.users.len()) };
                ui.text(c.top(28.0), &head, St::Title, t.text);
                ui.text(c.top(22.0), &k.name, St::Body, t.dim); c.top(10.0);
                if k.busy { ui.text(c.top(24.0), tl("Büyük klasörlerde birkaç saniye sürebilir.", "Large folders can take a few seconds."), St::Body, t.dim); }
                else if k.closed { ui.text(c.top(24.0), if k.hwnd != 0 { tl("Şimdi Windows penceresinde Yeniden Dene'ye bas.", "Now press Try Again in the Windows box.") } else { tl("Dosyayı şimdi silebilir veya taşıyabilirsin.", "You can delete or move it now.") }, St::Body, t.accent); }
                else if k.users.is_empty() { ui.g.para(c, k.error.as_deref().unwrap_or(if self.admin { tl("Program az önce bırakmış olabilir, yeniden dene.", "It may have just been released; try again.") } else { tl("Az önce bırakılmış olabilir, yeniden dene. Sistem programlarını görmek için Nabız'ı yönetici olarak aç.", "It may have just been released; try again. To see system programs, run Pulse as administrator.") }), St::Body, t.dim); }
                for u in k.users.iter().take(if k.busy || k.closed { 0 } else { 4 }) {
                    let q = c.top(48.0); c.top(6.0);
                    ui.g.rrect(q, 8.0, t.raise, 0.6);
                    let mut q = q.pad(12.0);
                    let mut a = q.right(170.0).mid(30.0);
                    match u.st {
                        0 => if ui.rbutton(&mut a, "", tl("Kapat", "Close"), Kind::Danger) { rel = Some(u.clone()); },
                        1 => ui.g.text(a, tl("Kapanıyor…", "Closing…"), St::Small, t.dim, Al::R),
                        2 => if ui.rbutton(&mut a, "", tl("Zorla kapat", "Force close"), Kind::Danger) { rel = Some(u.clone()); },
                        3 => if ui.rbutton(&mut a, "", tl("Yönetici olarak kapat", "Close as admin"), Kind::Danger) { rel = Some(u.clone()); },
                        _ => {}
                    }
                    let mut q = q.mid(40.0);
                    ui.text(q.top(21.0), &u.name, St::Bold, t.text);
                    let s = match u.st { 2 => tl("Kapanmadı. Zorlarsan kaydedilmeyen işin gider.", "Did not close. Forcing loses unsaved work."), 3 => tl("Kapatmak için yönetici izni gerekiyor.", "Closing it needs admin permission."), 4 => tl("Windows'un parçası, buradan kapatılmaz.", "Part of Windows; not closed from here."), _ if !u.title.is_empty() => &u.title, _ => &u.file };
                    ui.text(q, s, St::Small, if u.st == 2 || u.st == 3 { t.amber } else { t.dim });
                }
                if ui.rbutton(&mut f, "", if k.closed { tl("Tamam", "OK") } else { tl("Vazgeç", "Cancel") }, if k.closed { Kind::Primary } else { Kind::Plain }) { shut = true; }
                if k.part && !k.busy { ui.text(f, tl("Klasör çok büyük, tarama yarım kaldı.", "Very large folder; the scan was cut short."), St::Small, t.dim); }
            }
            Some(Note::Net(l, late)) => {
                ui.text(c.top(28.0), &lf!("{} internet sınırına ulaştı", "{} reached its internet limit", l.name), St::Title, t.text);
                ui.text(c.top(24.0), &lf!("Bugünkü {} doldu. İnterneti gece yarısına kadar kesik.", "Today's {} is used up. Its internet is cut until midnight.", bytes((l.mb as u64) << 20)), St::Body, t.dim); c.top(6.0);
                if *late { ui.g.para(c, tl("Uygulama sınırdan önce açılmıştı, süren indirmesi devam edebilir. Tamamen kesmek için kapatıp aç.", "The app was open before the limit was set, so a running download may go on. Restart it to cut it fully."), St::Small, t.amber); }
                if ui.rbutton(&mut f, "", tl("Tamam", "OK"), Kind::Primary) { shut = true; }
                if ui.rbutton(&mut f, "", tl("Bugün serbest bırak", "Allow for today"), Kind::Ghost) { free = Some(l.exe.clone()); shut = true; }
            }
            None => {}
        }
        if let Some(u) = rel { self.release_file(u); }
        if let Some(e) = free { self.nc.free_today(&e, true); if let Some(s) = self.snap.clone() { self.net_tick(&s, true); } }
        if shut { self.note_close(); }
    }

    fn settings(&mut self, ui: &mut Ui, mut c: R) {
        let t = ui.t;
        c.w = c.w.min(680.0);
        let lh = ((c.h - 62.0) / 12.0).floor().clamp(41.0, 50.0);
        let mut line = |ui: &mut Ui, a: &str, b: &str| -> R { let mut x = c.top(lh); ui.g.rect(r(x.x, x.y + lh - 1.0, x.w, 1.0), t.line, 0.7); let ctl = x.right(230.0); ui.text(r(x.x, x.y + lh / 2.0 - 19.0, x.w, 20.0), a, St::Body, t.text); ui.text(r(x.x, x.y + lh / 2.0 + 1.0, x.w, 18.0), b, St::Small, t.dim); ctl };
        let tg = |x: R| r(x.x + x.w - 42.0, x.y, 42.0, x.h);
        let mut ch = false;
        let x = line(ui, tl("Açık tema", "Light theme"), tl("Koyu yerine açık renkler", "Light colors instead of dark")); if ui.toggle(tg(x), self.set.light) { self.set.light = !self.set.light; ch = true; self.top_changed = true; }
        let x = line(ui, tl("Her zaman üstte", "Always on top"), tl("Oyun veya tam pencere uygulamaların üstünde kalsın", "Stay above games and full-window apps")); if ui.toggle(tg(x), self.set.top) { self.set.top = !self.set.top; ch = true; self.top_changed = true; }
        let x = line(ui, tl("Kapatınca arka planda kal", "Keep running when closed"), tl("X'e basınca saatin yanına iner, geçmiş kaydı ve RAM alarmı sürer", "X hides it next to the clock; history, alerts and protection keep working")); if ui.toggle(tg(x), self.set.tray) { self.set.tray = !self.set.tray; ch = true; }
        let x = line(ui, tl("Windows ile başlat", "Start with Windows"), tl("Pencere açmadan, saatin yanındaki simgede başlar", "Starts next to the clock without opening a window")); if ui.toggle(tg(x), self.auto_on) { self.autostart(!self.auto_on); }
        let x = line(ui, tl("Nabız'ı açan kısayol", "Shortcut that opens Pulse"), if self.set.key && !crate::SHOW.load(std::sync::atomic::Ordering::Relaxed) { tl("Ctrl+Alt+N'yi başka bir program kullanıyor", "Another program uses Ctrl+Alt+N") } else { tl("Ctrl+Alt+N ile her yerde açılır", "Ctrl+Alt+N opens it anywhere") }); if ui.toggle(tg(x), self.set.key) { self.set.key = !self.set.key; self.hot_changed = true; ch = true; }
        let hk = crate::find::hot_name();
        let x = line(ui, tl("Hızlı arama kısayolu", "Quick search shortcut"), &if self.set.find && hk.is_empty() { tl("Kısayolu başka bir program kullanıyor, üstteki Ara düğmesi çalışır", "Another program uses the shortcut; the Find button above still works").to_string() } else { lf!("{} ile her yerde açılır", "{} opens it anywhere", if hk.is_empty() { tl("Alt+Boşluk", "Alt+Space") } else { hk }) }); if ui.toggle(tg(x), self.set.find) { self.set.find = !self.set.find; self.hot_changed = true; ch = true; }
        let x = line(ui, tl("Pano geçmişi", "Clipboard history"), &if self.set.clip && !crate::clip::HOT.load(std::sync::atomic::Ordering::Relaxed) { tl("Ctrl+Alt+V başka bir programda, üstteki Pano düğmesi çalışır", "Ctrl+Alt+V is taken; the Clipboard button above still works") } else { tl("Ctrl+Alt+V açar. Şifreye benzeyenler kaydedilmez", "Ctrl+Alt+V opens it. Text that looks like a password is not saved") }); if ui.toggle(tg(x), self.set.clip) { self.set.clip = !self.set.clip; self.hot_changed = true; ch = true; }
        let x = line(ui, tl("Animasyonlar", "Animations"), tl("Kapatırsan geçişler anında olur", "Turn off for instant transitions")); if ui.toggle(tg(x), self.set.motion) { self.set.motion = !self.set.motion; ui.g.motion = self.set.motion; ch = true; }
        let x = line(ui, tl("Yenileme hızı", "Refresh rate"), tl("Simge durumundayken kendiliğinden yavaşlar", "Slows down by itself when minimized"));
        let ms = [500u32, 1000, 2000, 5000]; let mut z = x.mid(34.0);
        if let Some(i) = ui.seg(&mut z, &[tl("0,5 sn", "0.5 s"), tl("1 sn", "1 s"), tl("2 sn", "2 s"), tl("5 sn", "5 s")], ms.iter().position(|m| *m == self.set.ms).unwrap_or(1)) { self.set.ms = ms[i]; self.sh.ms.store(ms[i], std::sync::atomic::Ordering::Relaxed); ch = true; }
        let x = line(ui, tl("Açık bir şeyi yoksa sormadan kapat", "Close without asking if nothing is open"), tl("Pencere, dosya, port veya alt süreç varsa yine sorar", "Still asks if there is a window, file, port or child process")); if ui.toggle(tg(x), self.set.skip_clean) { self.set.skip_clean = !self.set.skip_clean; ch = true; }
        let x = line(ui, tl("Sağ tık menüsüne ekle", "Add to right-click menu"), tl("Dosya Gezgini'nde \"Nabız: Bunu kim kullanıyor?\"", "\"Pulse: Who is using this?\" in File Explorer"));
        if ui.toggle(tg(x), self.menu_on) { match services::menu_set(!self.menu_on) { Ok(()) => self.menu_on = !self.menu_on, Err(e) => { let e = nt::err_text(&e); self.toast(lf!("Menü değiştirilemedi: {e}", "Could not change the menu: {e}"), false); } } }
        let x = line(ui, tl("Süreç listesini dışa aktar", "Export process list"), tl("Masaüstüne Excel'in açabildiği bir CSV dosyası yazar", "Writes a CSV file for Excel to the desktop")); let mut z = x.mid(32.0);
        if ui.rbutton(&mut z, "\u{E8A5}", tl("Kaydet", "Save"), Kind::Plain) { if let Some(s) = self.snap.clone() { self.bus.run(move |b| {
            let p = crate::desktop().join(tl("nabiz-surecler.csv", "nabiz-processes.csv"));
            match std::fs::write(&p, crate::actions::report(&s)) { Ok(()) => b.toast(lf!("Kaydedildi: {}", "Saved: {}", p.display()), true), Err(e) => b.toast(lf!("Kaydedilemedi: {e}", "Could not save: {e}"), false) }
        }); } }
        if ch { self.set.save(); }
        if c.h < 56.0 { return; }
        c.top(12.0);
        ui.text(c.top(20.0), tl("Kısayollar", "Shortcuts"), St::Bold, t.text);
        ui.g.para(c, tl("Yazmaya başla: ara    Delete: kapat    ↑ ↓: gez    → ←: grubu aç/kapat    Ctrl+1…9: sayfalar    F5: yenile    Esc: vazgeç", "Start typing: search    Delete: close    ↑ ↓: move    → ←: expand/collapse    Ctrl+1…9: pages    F5: refresh    Esc: cancel"), St::Body, t.dim);
    }

    fn toasts_ui(&mut self, ui: &mut Ui, area: R) {
        let t = ui.t;
        let mut y = area.h - 16.0;
        let (mut re, mut rm) = (None, None);
        for (i, x) in self.toasts.iter().enumerate().rev() {
            let ex = if x.reopen.is_some() { 116.0 } else { 0.0 };
            let w = (ui.g.width(&x.s, St::Body) + 76.0 + ex).min(area.w - 40.0);
            let ap = ui.g.ease(aid(x.t), 1.0, 80.0, Some(0.0), 0.01);
            ui.g.shift((1.0 - ap) * (w + 30.0), 0.0);
            y -= 44.0;
            let b = r(area.w - w - 18.0, y, w, 38.0);
            ui.g.rrect(r(b.x, b.y + 2.0, b.w, b.h + 1.0), 9.0, 0, 0.22);
            ui.g.rrect(b, 8.0, t.raise, 1.0);
            let mut q = b.pad(10.0);
            let ic = q.left(28.0); ui.text(ic, if x.ok { I_CHECK } else { I_WARN }, St::Icon, if x.ok { t.accent } else { t.amber });
            let cl = q.right(26.0); if ui.button(cl.mid(24.0), "", "×", Kind::Ghost) { rm = Some(i); }
            if let Some(p) = &x.reopen { let z = q.right(108.0).mid(26.0); if ui.button(z, "", tl("Yeniden aç", "Reopen"), Kind::Plain) { re = Some(p.clone()); rm = Some(i); } }
            ui.text(q, &x.s, St::Body, t.text);
        }
        ui.g.shift(0.0, 0.0);
        if let Some(i) = rm { self.toasts.remove(i); }
        if let Some(p) = re { self.reopen_path(p); }
    }

    // ---- Donma koruması ----
    /// Koruma sorusunun kendi küçük penceresi.
    pub fn guard_ui(&mut self, ui: &mut Ui, b: R, p: crate::guard::Pend) {
        use crate::guard::*;
        let t = ui.t;
        ui.g.rect(b, t.panel, 1.0); ui.g.rect(r(b.x, b.y, b.w, 3.0), t.amber, 1.0);
        let mut c = b.inset(22.0);
        let left = p.until.saturating_duration_since(std::time::Instant::now()).as_secs_f32();
        let mut hd = c.top(58.0);
        let z = hd.right(62.0);
        ui.g.pie(z.x + 34.0, z.y + 25.0, 22.0, left / p.secs as f32, 0.0, t.raise, t.amber);
        ui.text(hd.top(28.0), tl("Bilgisayar donmak üzereydi", "Your PC was about to freeze"), St::Title, t.text);
        ui.text(hd.top(22.0), &lf!("{} şimdilik duraklatıldı.", "{} is paused for now.", p.name), St::Body, t.dim);
        c.top(6.0);
        if !p.title.is_empty() { ui.text(c.top(24.0), &p.title, St::Bold, t.text); }
        let used = ui.g.para(c, &p.why, St::Body, t.text); c.top(used + 8.0);
        if p.unsaved { ui.text(c.top(22.0), tl("Kaydedilmemiş değişikliğin olabilir, kapanırsa kaybolur.", "You may have unsaved changes; they are lost if it closes."), St::Body, t.red); }
        ui.text(c.top(24.0), &lf!("Cevap vermezsen {} saniye sonra kapatılacak.", "It will be closed in {} seconds unless you answer.", left.ceil() as u32), St::Bold, t.amber);
        let mut f = c.bottom(34.0);
        let mut a = 0;
        if ui.rbutton(&mut f, "", tl("Şimdi kapat", "Close now"), Kind::Danger) { a = NOW; }
        if ui.rbutton(&mut f, "", tl("Açık kalsın", "Keep it open"), Kind::Primary) { a = KEEP; }
        if ui.rbutton(&mut f, "", tl("Bunu hiç kapatma", "Never close this"), Kind::Ghost) { a = NEVER; }
        if a != 0 { self.answered = true; self.guard.answer.store(a, std::sync::atomic::Ordering::Relaxed); }
    }

    // ---- Pencereler ----
    fn modal_ui(&mut self, ui: &mut Ui, area: R) {
        let t = ui.t;
        let ap = ui.g.ease(aid("pencere"), 1.0, 60.0, Some(0.0), 0.01);
        ui.g.rect(area, 0, 0.45 * ap);
        ui.g.shift(0.0, (1.0 - ap) * 22.0);
        let bx = |h: f32, w: f32| { let h = h.min(area.h - 24.0); let w = w.min(area.w - 24.0); r((area.w - w) / 2.0, (area.h - h) / 2.0, w, h) };
        let panel = |ui: &mut Ui, b: R| { ui.g.rrect(r(b.x - 1.0, b.y + 3.0, b.w + 2.0, b.h + 4.0), 13.0, 0, 0.3); ui.g.rrect(b, 12.0, t.panel, 1.0); ui.g.border(b, 12.0, t.line); };
        let mut close = false;
        match self.modal.take() {
            Some(Modal::Modes(mut i, its, mut sc)) => {
                let b = bx(if self.set.mode_on.is_some() { 170.0 } else { area.h - 110.0 }, 560.0); panel(ui, b);
                let mut c = b.inset(20.0);
                ui.text(c.top(28.0), tl("Çalışma modları", "Work modes"), St::Title, t.text); c.top(6.0);
                let run = self.set.mode_on.clone();
                let mut f = c.bottom(34.0); c.bottom(10.0);
                if let Some((k, l)) = &run {
                    ui.g.para(c, &lf!("{} açık. Kapatılan {} uygulama geri açılmayı bekliyor.", "{} is on. {} closed apps are waiting to be reopened.", crate::modes::name(*k), l.len()), St::Body, t.text);
                    if ui.rbutton(&mut f, "", tl("Bitir ve geri aç", "Finish and reopen"), Kind::Primary) { self.end_mode(); close = true; }
                    if ui.rbutton(&mut f, "", tl("Açmadan bitir", "Finish without reopening"), Kind::Ghost) { self.set.mode_on = None; self.set.save(); close = true; }
                } else {
                    let mut sg = c.top(34.0); c.top(6.0);
                    if let Some(k) = ui.seg(&mut sg, &[crate::modes::name(0), crate::modes::name(1), crate::modes::name(2)], i) { i = k; sc = 0.0; }
                    ui.text(c.top(22.0), tl("Bu mod açılınca kapanacakları işaretle. Seçimin hatırlanır.", "Tick what this mode should close. Your choice is remembered."), St::Small, t.dim); c.top(4.0);
                    ui.scroll(107, c, its.len() as f32 * 34.0, &mut sc);
                    ui.g.clip(c); ui.clip = c;
                    for (k, it) in its.iter().enumerate() {
                        let y = c.y + k as f32 * 34.0 - sc; if y + 34.0 < c.y || y > c.y + c.h { continue; }
                        let mut q = r(c.x, y, c.w - 13.0, 34.0);
                        ui.g.text(q.right(90.0), &if it.keys.is_empty() { tl("kapalı", "not running").to_string() } else { bytes(it.mem) }, St::Body, t.dim, Al::R);
                        let sel = self.set.modes[i].contains(&it.exe);
                        let ck = q.left(28.0);
                        let hit = r(ck.x, y, c.w - 13.0, 34.0);
                        let ic = q.left(28.0); if let Some(im) = self.icon_of(&it.path) { ui.g.icon(r(ic.x, ic.y + 8.0, 18.0, 18.0), &im); }
                        ui.check(ck, sel, ""); ui.text(q, &it.name, St::Body, t.text);
                        if ui.hover(hit) { ui.hand = true; }
                        if ui.click(hit) { if sel { self.set.modes[i].retain(|x| *x != it.exe); } else { self.set.modes[i].push(it.exe.clone()); } self.set.save(); }
                    }
                    ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
                    let pick: Vec<_> = its.iter().filter(|x| !x.keys.is_empty() && self.set.modes[i].contains(&x.exe)).collect();
                    let mem: u64 = pick.iter().map(|x| x.mem).sum();
                    if ui.rbutton(&mut f, "", &if pick.is_empty() { tl("Uygulama seç", "Pick apps").to_string() } else { lf!("{} uygulamayı kapat", "Close {} apps", pick.len()) }, if pick.is_empty() { Kind::Ghost } else { Kind::Primary }) && !pick.is_empty() {
                        if let Some(s) = self.snap.clone() { let now = crate::modes::items(&s, &self.set.modes); let m = &self.set.modes[i]; let l = now.into_iter().filter(|x| m.contains(&x.exe)).collect(); self.mode_busy = true; self.sleep.wake_all(); crate::modes::start(&self.bus, i, s, l); }
                        close = true;
                    }
                    if !pick.is_empty() { ui.text(r(f.x, f.y, (f.w - 90.0).max(0.0), f.h), &lf!("Yaklaşık {} RAM boşalır", "Frees about {} of RAM", bytes(mem)), St::Small, t.dim); }
                }
                if ui.rbutton(&mut f, "", tl("Vazgeç", "Cancel"), Kind::Plain) { close = true; }
                if !close { self.modal = Some(Modal::Modes(i, its, sc)); }
            }
            Some(Modal::Sleep(its, mut sc)) => {
                let b = bx(area.h - 90.0, 560.0); panel(ui, b);
                let mut c = b.inset(20.0);
                let mut h = c.top(28.0); let mut ch = false;
                if ui.toggle(h.right(42.0), self.set.sleep) { self.set.sleep = !self.set.sleep; ch = true; }
                ui.text(h, tl("Uyuyan uygulamalar", "Sleeping apps"), St::Title, t.text); c.top(4.0);
                ui.g.para(c.top(54.0), crate::sleep::about(), St::Small, t.dim); c.top(4.0);
                let mut f = c.bottom(34.0); c.bottom(10.0);
                if !crate::sleep::able() { ui.g.para(c, tl("Bu Windows sürümü güvenli uyutmayı desteklemiyor.", "This version of Windows does not support safe sleeping."), St::Body, t.text); }
                else {
                    let mut sg = c.top(34.0); c.top(6.0); let ms = [5u32, 15, 30, 60];
                    let w = ui.g.width(tl("Bakılmayınca:", "Unused for:"), St::Body) + 12.0; ui.text(sg.left(w), tl("Bakılmayınca:", "Unused for:"), St::Body, t.text);
                    if let Some(k) = ui.seg(&mut sg, &[tl("5 dk", "5 min"), tl("15 dk", "15 min"), tl("30 dk", "30 min"), tl("1 saat", "1 hour")], ms.iter().position(|m| *m == self.set.sleep_min).unwrap_or(9)) { self.set.sleep_min = ms[k]; ch = true; }
                    let down: Vec<(String, u64)> = self.sleep.down.lock().unwrap().iter().map(|d| (d.exe.clone(), d.mem)).collect();
                    ui.scroll(110, c, its.len() as f32 * 34.0, &mut sc);
                    ui.g.clip(c); ui.clip = c;
                    for (k, it) in its.iter().enumerate() {
                        let y = c.y + k as f32 * 34.0 - sc; if y + 34.0 < c.y || y > c.y + c.h { continue; }
                        let mut q = r(c.x, y, c.w - 13.0, 34.0); let hit = q;
                        let z = down.iter().any(|d| d.0 == it.exe);
                        ui.g.text(q.right(90.0), &if z { tl("uyuyor", "asleep").to_string() } else if it.keys.is_empty() { tl("kapalı", "not running").to_string() } else { bytes(it.mem) }, St::Body, if z { t.accent } else { t.dim }, Al::R);
                        let sel = self.set.sleeps.contains(&it.exe);
                        ui.check(q.left(28.0), sel, "");
                        let ic = q.left(28.0); if let Some(im) = self.icon_of(&it.path) { ui.g.icon(r(ic.x, ic.y + 8.0, 18.0, 18.0), &im); }
                        ui.text(q, &it.name, St::Body, t.text);
                        if ui.hover(hit) { ui.hand = true; }
                        if ui.click(hit) { if sel { self.set.sleeps.retain(|x| *x != it.exe); self.sleep.wake_exe(&it.exe); } else { self.set.sleeps.push(it.exe.clone()); } ch = true; }
                    }
                    ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
                    if !down.is_empty() {
                        ui.text(r(f.x, f.y, f.w * 0.45, f.h), &lf!("Uyumadan önce {} tutuyorlardı", "They held {} before sleeping", bytes(down.iter().map(|d| d.1).sum())), St::Small, t.dim);
                    }
                }
                if ui.rbutton(&mut f, "", tl("Tamam", "Done"), Kind::Primary) { close = true; }
                if !self.sleep.down.lock().unwrap().is_empty() && ui.rbutton(&mut f, "", tl("Hepsini uyandır", "Wake all"), Kind::Plain) { self.sleep.wake_all(); }
                if ch { self.sleep_set(); }
                if !close { self.modal = Some(Modal::Sleep(its, sc)); }
            }
            Some(Modal::DiskDel(v)) => {
                let k = v.len().min(8);
                let b = bx(172.0 + k as f32 * 22.0 + if v.len() > k { 22.0 } else { 0.0 }, 560.0); panel(ui, b);
                let mut c = b.inset(20.0);
                ui.text(c.top(28.0), &lf!("{} dosya silinsin mi? ({})", "Delete {} files? ({})", v.len(), bytes(v.iter().map(|x| x.1).sum())), St::Bold, t.text);
                ui.text(c.top(24.0), tl("Geri Dönüşüm Kutusu'na gider, oradan geri alabilirsin.", "They go to the Recycle Bin; you can restore them from there."), St::Small, t.dim); c.top(4.0);
                for (p, z) in v.iter().take(k) { let mut q = c.top(22.0); ui.g.text(q.right(80.0), &bytes(*z), St::Small, t.dim, Al::R); ui.text(q, p, St::Small, t.text); }
                if v.len() > k { ui.text(c.top(22.0), &lf!("ve {} dosya daha", "and {} more", v.len() - k), St::Small, t.dim); }
                let mut f = c.bottom(34.0); let mut go = false;
                if ui.rbutton(&mut f, "", tl("Kutuya taşı", "Move to bin"), Kind::Danger) { go = true; }
                if ui.rbutton(&mut f, "", tl("Vazgeç", "Cancel"), Kind::Plain) { close = true; }
                if go { self.disk_erase(v); } else if !close { self.modal = Some(Modal::DiskDel(v)); }
            }
            Some(Modal::Shell(n, exe, mut adm)) => {
                let b = bx(184.0, 420.0); panel(ui, b);
                let mut c = b.inset(20.0);
                let mut hd = c.top(28.0); ui.text(hd.left(30.0), "\u{E756}", St::Icon, t.accent); ui.text(hd, &lf!("{n} açılsın mı?", "Open {n}?"), St::Bold, t.text);
                c.top(10.0);
                if ui.check(c.top(30.0), adm, tl("Yönetici olarak çalıştır", "Run as administrator")) || ui.i.key(0x20) { adm = !adm; }
                ui.text(c.top(20.0), if adm { tl("Tüm sistemi değiştirebilir. Windows onay isteyebilir.", "Can change the whole system. Windows may ask to confirm.") } else { tl("Normal kullanıcı yetkisiyle açılır.", "Opens with normal user rights.") }, St::Small, t.dim);
                let mut f = c.bottom(34.0);
                if ui.rbutton(&mut f, if adm { "\u{E7EF}" } else { "" }, tl("Aç", "Open"), Kind::Primary) || ui.i.key(0x0D) {
                    let me = self.admin; close = true;
                    self.bus.run(move |bus| if !crate::actions::terminal(exe, adm, me) { bus.toast(if adm { tl("Yönetici izni verilmedi, açılmadı.", "Admin permission was not granted; not opened.").to_string() } else { lf!("{n} açılamadı.", "{n} could not be opened.") }, false); });
                }
                if ui.rbutton(&mut f, "", tl("Vazgeç", "Cancel"), Kind::Plain) { close = true; }
                if !close { self.modal = Some(Modal::Shell(n, exe, adm)); }
            }
            Some(Modal::Affinity(ks, n, mut m, sys)) => {
                let cnt = (0..64).filter(|i| sys >> i & 1 == 1).count();
                let b = bx(170.0 + cnt.div_ceil(4) as f32 * 32.0, 460.0); panel(ui, b);
                let mut c = b.inset(20.0);
                ui.text(c.top(26.0), &lf!("{n}: hangi çekirdekler?", "{n}: which cores?"), St::Bold, t.text);
                ui.text(c.top(24.0), tl("Bir oyunu veya ağır işi belli çekirdeklere ayırmak için.", "Keeps a game or heavy job on certain cores."), St::Small, t.dim); c.top(6.0);
                let mut k = 0;
                for i in 0..64 { if sys >> i & 1 == 0 { continue; } let z = r(c.x + (k % 4) as f32 * 104.0, c.y + (k / 4) as f32 * 32.0, 100.0, 30.0); if ui.check(z, m >> i & 1 == 1, &format!("CPU {i}")) { m ^= 1 << i; } k += 1; }
                let mut f = c.bottom(34.0);
                if ui.rbutton(&mut f, "", tl("Uygula", "Apply"), if m == 0 { Kind::Ghost } else { Kind::Primary }) && m != 0 { let (ks, n) = (ks.clone(), n.clone()); self.bus.run(move |b| match crate::actions::set_affinity(&ks, m) { Ok(()) => b.toast(lf!("{n}: çekirdek ayarı uygulandı.", "{n}: core setting applied."), true), Err(e) => b.toast(lf!("{n}: olmadı, {e}", "{n}: failed, {e}"), false) }); close = true; }
                if ui.rbutton(&mut f, "", tl("Vazgeç", "Cancel"), Kind::Plain) { close = true; }
                if !close { self.modal = Some(Modal::Affinity(ks, n, m, sys)); }
            }
            Some(Modal::Svc(name, disp, op, deps)) => {
                let k = deps.len().min(8);
                let b = bx(150.0 + k as f32 * 22.0, 480.0); panel(ui, b);
                let mut c = b.inset(20.0);
                let v = if op == "durdur" { tl("durdurulsun mu?", "— stop it?") } else { tl("yeniden başlatılsın mı?", "— restart it?") };
                ui.text(c.top(26.0), &format!("{disp} {v}"), St::Bold, t.text); c.top(4.0);
                ui.text(c.top(22.0), if deps.is_empty() { tl("Buna bağlı çalışan başka hizmet yok.", "No other running service depends on it.") } else { tl("Bunu kullanan şu hizmetler de birlikte duracak:", "These services depend on it and will stop too:") }, St::Body, t.dim);
                for d in deps.iter().take(k) { ui.text(c.top(22.0), &format!("•  {d}"), St::Body, t.text); }
                let mut f = c.bottom(34.0);
                if ui.rbutton(&mut f, "", if op == "durdur" { tl("Durdur", "Stop") } else { tl("Yeniden başlat", "Restart") }, Kind::Danger) { self.svc(op, name.clone(), disp.clone(), true); close = true; }
                if ui.rbutton(&mut f, "", tl("Vazgeç", "Cancel"), Kind::Plain) { close = true; }
                if !close { self.modal = Some(Modal::Svc(name, disp, op, deps)); }
            }
            Some(Modal::Files(n, f, part, mut sc)) => {
                let b = bx(area.h - 100.0, 720.0); panel(ui, b);
                let mut c = b.inset(20.0);
                ui.text(c.top(26.0), &lf!("{n}: açık tuttuğu dosyalar", "{n}: files it has open"), St::Bold, t.text);
                let mut ft = c.bottom(34.0); c.bottom(10.0);
                if ui.rbutton(&mut ft, "", tl("Kapat", "Close"), Kind::Plain) { close = true; }
                match &f {
                    None => ui.g.text(c, tl("Okunuyor…", "Reading…"), St::Body, t.dim, Al::C),
                    Some(v) => {
                        ui.text(ft, &lf!("{} dosya{}", "{} files{}", v.len(), if part { tl(" (bir kısmı okunamadı)", " (some could not be read)") } else { "" }), St::Small, t.dim);
                        if v.is_empty() { ui.g.text(c, if self.admin { tl("Açık dosya yok.", "No open files.") } else { tl("Açık dosya bulunamadı. Sistem süreçleri için yönetici olarak açmak gerekebilir.", "No open files found. System processes may need administrator rights.") }, St::Body, t.dim, Al::C); }
                        ui.scroll(110, c, v.len() as f32 * 24.0, &mut sc);
                        ui.g.clip(c); ui.clip = c;
                        for (i, x) in v.iter().enumerate().skip((sc / 24.0) as usize).take((c.h / 24.0) as usize + 2) {
                            let l = r(c.x, c.y + i as f32 * 24.0 - sc, c.w - 14.0, 24.0);
                            if ui.hover(l) { ui.hand = true; } ui.glow(aid(("dosya", i)), l, 4.0, 0.6);
                            ui.text(r(l.x + 4.0, l.y, 60.0, 24.0), if x.write { tl("yazıyor", "writing") } else { tl("okuyor", "reading") }, St::Small, if x.write { t.amber } else { t.dim });
                            ui.text(r(l.x + 64.0, l.y, l.w - 64.0, 24.0), &x.path, St::Small, t.text);
                            if ui.click(l) { let p = x.path.clone(); self.bus.run(move |_| crate::actions::reveal(&p)); }
                        }
                        ui.g.unclip(); ui.clip = r(0.0, 0.0, 1e6, 1e6);
                    }
                }
                if !close { self.modal = Some(Modal::Files(n, f, part, sc)); }
            }
            Some(Modal::End(d)) => self.end_ui(ui, d, bx, panel),
            None => {}
        }
    }

    fn end_ui(&mut self, ui: &mut Ui, mut d: EndDlg, bx: impl Fn(f32, f32) -> R, panel: impl Fn(&mut Ui, R)) {
        #[derive(PartialEq)] enum Go { No, Cancel, Close, Kill, Wait, Admin }
        let t = ui.t;
        let mut go = Go::No;
        // Önce satırları topla, pencere boyu ona göre belirlensin.
        enum L { Head(&'static str, String, u32), Item(String, u32, Option<isize>), Note(String, u32) }
        let mut ls: Vec<L> = vec![];
        let mut title = lf!("{} kapatılsın mı?", "Close {}?", d.title);
        let ids = d.ids();
        match (&d.phase, &d.plan) {
            (Phase::Ask, None) => ls.push(L::Note(tl("Açık ne var diye bakılıyor…", "Checking what is open…").into(), t.dim)),
            (Phase::Ask, Some(p)) => {
                if let Some(v) = &p.vital { title = lf!("{} kapatılamaz", "{} cannot be closed", d.title); ls.push(L::Note(lf!("{v} Windows'un çalışması için şart. Kapatılırsa bilgisayar o an mavi ekran verir, bu yüzden Nabız izin vermiyor.", "{v} is essential to Windows. Closing it would cause a blue screen at once, so Pulse does not allow it."), t.amber)); }
                else {
                    if p.targets.is_empty() { ls.push(L::Note(tl("Bu süreç zaten kapanmış.", "This process has already closed.").into(), t.dim)); }
                    if p.is_self { ls.push(L::Note(tl("Bu, Nabız'ın kendisi. Kapatırsan bu pencere de gider.", "This is Pulse itself. Closing it closes this window too.").into(), t.amber)); }
                    if p.shell { ls.push(L::Note(tl("Bu, masaüstü ve görev çubuğu. Kapatırsan ekran boşalır; sağ tıkla > Gezgini yeniden başlat daha doğru.", "This is the desktop and taskbar. Closing it empties the screen; right-click > Restart Explorer is the better choice.").into(), t.amber)); }
                    let ws: Vec<&Win> = p.windows.iter().filter(|w| ids.iter().any(|k| k.0 == w.pid)).collect();
                    if !ws.is_empty() {
                        ls.push(L::Head("\u{E737}", lf!("{} açık pencere", "{} open window(s)", ws.len()), t.text));
                        for w in ws.iter().take(5) { let u = looks_unsaved(&w.title); ls.push(L::Item(format!("{}{}", w.title, if u { tl("   (kaydedilmemiş olabilir)", "   (may be unsaved)") } else if w.hung { tl("   (yanıt vermiyor)", "   (not responding)") } else { "" }), if u || w.hung { t.amber } else { t.dim }, Some(w.hwnd))); }
                        if ws.len() > 5 { ls.push(L::Item(lf!("ve {} pencere daha", "and {} more windows", ws.len() - 5), t.dim, None)); }
                    }
                    let fs: Vec<_> = p.files.iter().filter(|f| ids.iter().any(|k| k.0 == f.pid)).collect();
                    if !fs.is_empty() {
                        ls.push(L::Head("\u{E8A5}", lf!("{} açık dosya", "{} open file(s)", fs.len()), t.text));
                        for f in fs.iter().take(5) { ls.push(L::Item(format!("{}{}", f.path, if f.write { tl("   (yazmaya açık)", "   (open for writing)") } else { "" }), if f.write { t.amber } else { t.dim }, None)); }
                        if fs.len() > 5 { ls.push(L::Item(lf!("ve {} dosya daha", "and {} more files", fs.len() - 5), t.dim, None)); }
                    }
                    if !p.ports.is_empty() { ls.push(L::Head("\u{E774}", lf!("Dinlediği port: {}", "Listening on: {}", p.ports.iter().take(6).cloned().collect::<Vec<_>>().join(", ")), t.text)); }
                    if !p.services.is_empty() { ls.push(L::Head("\u{E90F}", lf!("Windows hizmeti: {}", "Windows service: {}", p.services.iter().take(4).cloned().collect::<Vec<_>>().join(", ")), t.amber)); }
                    if !p.children.is_empty() {
                        let mut names: Vec<(String, usize)> = vec![];
                        for c in &p.children { match names.iter_mut().find(|n| n.0 == c.1) { Some(n) => n.1 += 1, None => names.push((c.1.clone(), 1)) } }
                        let s = names.iter().take(4).map(|n| if n.1 > 1 { format!("{} ({})", n.0, n.1) } else { n.0.clone() }).collect::<Vec<_>>().join(", ");
                        ls.push(L::Head("\u{E8B7}", lf!("Açtığı {} süreç: {s}{}", "Started {} process(es): {s}{}", p.children.len(), if names.len() > 4 { "…" } else { "" }), t.text));
                    }
                    if p.files_partial { ls.push(L::Note(tl("Dosyaların bir kısmı okunamadı, liste eksik olabilir.", "Some files could not be read; the list may be incomplete.").into(), t.dim)); }
                    if p.clean() && !p.targets.is_empty() { ls.push(L::Note(tl("Açık penceresi, dosyası, portu veya alt süreci bulunmadı. Kapatmak güvenli görünüyor.", "No open window, file, port or child process found. It looks safe to close.").into(), t.dim)); }
                }
            }
            (Phase::Closing, _) => { title = lf!("{} kapanıyor…", "Closing {}…", d.title); ls.push(L::Note(tl("Pencerelerine kapan denildi. Kaydetmek isteyip istemediğini sorarsa yanıtla.", "Its windows were asked to close. Answer if it asks whether to save.").into(), t.dim)); }
            (Phase::Killing, _) => { title = lf!("{} kapatılıyor…", "Closing {}…", d.title); ls.push(L::Note(tl("Süreçler sonlandırılıyor.", "Ending the processes.").into(), t.dim)); }
            (Phase::Still(l, w), _) => {
                if w.is_empty() { title = lf!("{}: pencereleri kapandı, arka planı sürüyor", "{}: windows closed, still running in the background", d.title); ls.push(L::Note(lf!("{} süreç arka planda çalışmaya devam ediyor. Onları da kapatayım mı?", "{} processes are still running in the background. Close them too?", l.len()), t.dim)); }
                else { title = lf!("{} hâlâ açık", "{} is still open", d.title); ls.push(L::Note(tl("Kapanmayı şu pencereler bekletiyor. Göster'e basıp yanıtla ya da zorla kapat (kaydedilmemiş iş kaybolur):", "These windows are holding it open. Press Show and answer, or force close (unsaved work is lost):").into(), t.dim)); for x in w.iter().take(6) { ls.push(L::Item(format!("{}{}", x.title, if x.hung { tl("   (yanıt vermiyor)", "   (not responding)") } else { "" }), t.amber, Some(x.hwnd))); } }
            }
            (Phase::Failed(b), p) => {
                title = lf!("{} kapatılamadı", "{} could not be closed", d.title);
                for f in b.iter().take(6) { let n = p.iter().flat_map(|p| p.targets.iter().chain(&p.children)).find(|x| x.0 == f.key).map(|x| x.1.clone()).unwrap_or_default(); ls.push(L::Item(format!("{n} ({}): {}", f.key.0, f.why), t.amber, None)); }
                if b.iter().any(|f| f.denied) && !self.admin { ls.push(L::Note(tl("Yönetici izni verirsen yalnızca bu kapatma işlemi yönetici olarak denenir.", "If you grant admin permission, only this one action is retried as administrator.").into(), t.dim)); }
            }
        }
        let h: f32 = ls.iter().map(|l| match l { L::Head(..) => 32.0, L::Item(..) => 26.0, L::Note(..) => 42.0 }).sum();
        let kids = matches!(d.phase, Phase::Ask) && d.plan.as_ref().is_some_and(|p| !p.children.is_empty() && p.vital.is_none());
        let b = bx(h + 118.0 + if kids { 38.0 } else { 0.0 }, 600.0);
        panel(ui, b);
        let mut c = b.inset(22.0);
        let hh = c.top(28.0); ui.text(hh, &title, St::Title, t.text); c.top(6.0);
        let mut f = c.bottom(34.0); c.bottom(8.0);
        ui.g.clip(c);
        for l in ls {
            match l {
                L::Head(i, s, col) => { let mut x = c.top(32.0); let q = x.left(28.0); ui.text(q, i, St::Icon, t.accent); ui.text(x, &s, St::Bold, col); }
                L::Item(s, col, w) => {
                    let mut x = c.top(26.0); x.left(28.0);
                    if let Some(w) = w { let z = x.right(64.0).mid(24.0); if ui.button(z, "", tl("Göster", "Show"), Kind::Ghost) { crate::actions::show_window(w); } x.w -= 6.0; }
                    ui.text(x, &s, St::Body, col);
                }
                L::Note(s, col) => { let x = c.top(42.0); ui.g.para(r(x.x, x.y + 3.0, x.w, 38.0), &s, St::Body, col); }
            }
        }
        if kids { c.top(6.0); let z = c.top(30.0); if ui.check(z, d.kids, tl("Açtığı süreçleri de kapat", "Also close the processes it started")) { d.kids = !d.kids; } }
        ui.g.unclip();
        match (&d.phase, &d.plan) {
            (Phase::Ask, Some(p)) if p.vital.is_none() && !p.targets.is_empty() => {
                let win = p.windows.iter().any(|w| ids.iter().any(|k| k.0 == w.pid)) && !p.shell;
                if win { if ui.rbutton(&mut f, "", tl("Kaydetmeye izin ver ve kapat", "Let it save, then close"), Kind::Primary) || ui.i.key(0x0D) { go = Go::Close; } }
                if ui.rbutton(&mut f, "", if win { tl("Zorla kapat", "Force close") } else { tl("Evet, kapat", "Yes, close") }, Kind::Danger) || (!win && ui.i.key(0x0D)) { go = Go::Kill; }
            }
            (Phase::Still(_, w), _) => {
                if !w.is_empty() && ui.rbutton(&mut f, "", tl("Yanıtladım, bekle", "I answered, wait"), Kind::Primary) { go = Go::Wait; }
                if ui.rbutton(&mut f, "", if w.is_empty() { tl("Onları da kapat", "Close them too") } else { tl("Zorla kapat", "Force close") }, Kind::Danger) { go = Go::Kill; }
            }
            (Phase::Failed(b), _) => if b.iter().any(|f| f.denied) && !self.admin && ui.rbutton(&mut f, "\u{E7EF}", tl("Yönetici olarak kapat", "Close as admin"), Kind::Primary) { go = Go::Admin; },
            _ => {}
        }
        if !matches!(d.phase, Phase::Killing) && ui.rbutton(&mut f, "", if matches!(d.phase, Phase::Closing) { tl("Beklemeyi bırak", "Stop waiting") } else { tl("Vazgeç", "Cancel") }, Kind::Plain) { go = Go::Cancel; }
        if go == Go::Cancel { return; }
        self.modal = Some(Modal::End(d));
        match go { Go::Close => self.close_now(), Go::Kill => self.kill_now(), Go::Wait => self.wait_more(), Go::Admin => self.kill_admin(), _ => {} }
    }
}

// ---- Geçmiş ----
fn hm(s: u32) -> String { let (h, m) = (s / 3600, s / 60 % 60); if h > 0 { lf!("{h} sa {m} dk", "{h} h {m} min") } else if s >= 60 { lf!("{m} dk", "{m} min") } else if s > 0 { tl("1 dk'dan az", "under 1 min").into() } else { "—".into() } }
fn clock(s: u32) -> String { if s >= 86400 { "24:00".into() } else { format!("{:02}:{:02}", s / 3600, s / 60 % 60) } }

impl App {
    fn autostart(&mut self, on: bool) {
        match services::autostart_set(on) { Ok(()) => { self.auto_on = on; self.toast(if on { tl("Nabız artık Windows ile arka planda açılacak.", "Pulse will now start in the background with Windows.") } else { tl("Nabız artık Windows ile açılmayacak.", "Pulse will no longer start with Windows.") }, true); } Err(e) => { let e = nt::err_text(&e); self.toast(lf!("Değiştirilemedi: {e}", "Could not change: {e}"), false); } }
    }
    fn history(&mut self, ui: &mut Ui, mut head: R, mut c: R) {
        let t = ui.t;
        if let Some(i) = ui.seg(&mut head, &[tl("Seçili gün", "Selected day"), tl("Son 7 gün", "Last 7 days"), tl("Son 30 gün", "Last 30 days"), tl("60 gün", "60 days")], self.range) { self.range = i; self.scroll[8] = 0.0; }
        let Some(days) = self.days.clone() else { ui.g.text(c, tl("Geçmiş okunuyor…", "Reading history…"), St::Body, t.dim, Al::C); return };
        if !self.auto_on {
            let mut w = c.top(38.0); c.top(8.0);
            ui.g.rrect(w, 7.0, t.blue, 0.13); w = w.pad(12.0).mid(28.0);
            if ui.rbutton(&mut w, "", tl("Windows ile başlat", "Start with Windows"), Kind::Primary) { self.autostart(true); }
            ui.text(w, tl("Uygulama süreleri yalnız Nabız çalışırken yazılır. Hiç gün kaçmasın diye arka planda kendiliğinden açılsın mı?", "App times are recorded only while Pulse runs. Start it in the background with Windows so no day is missed?"), St::Body, t.text);
        }
        // 60 günlük çubuklar
        let mut g = c.top(128.0); c.top(10.0);
        let lb = g.bottom(18.0);
        let mx = days.iter().map(|d| d.1.on).max().unwrap_or(0).max(4 * 3600) as f32;
        let w = g.w / days.len().max(1) as f32;
        let from = match self.range { 0 => self.day, 1 => days.last().map_or(0, |d| d.0) - 6, 2 => days.last().map_or(0, |d| d.0) - 29, _ => 0 };
        let (rg, sd) = (self.range, self.day);
        let inside = move |d: i64| if rg == 0 { d == sd } else { d >= from };
        let mut pick = None;
        ui.g.rrect(g, 7.0, t.panel, 1.0);
        for (i, (d, x)) in days.iter().enumerate() {
            let b = r(g.x + i as f32 * w, g.y, w, g.h);
            let h = ui.hover(b); let on = inside(*d);
            if h { ui.hand = true; }
            if h || (on && self.range == 0) { ui.g.rrect(r(b.x + 0.5, b.y, b.w - 1.0, b.h), 3.0, t.raise, if on { 1.0 } else { 0.6 }); }
            let gr = ui.g.ease(aid(("gun", d)), 1.0, 90.0 + i as f32 * 3.0, Some(0.0), 0.01);
            let up = ui.g.glow(aid(("gunust", d)), h);
            let z = |v: u32| { let hh = v as f32 / mx * (g.h - 12.0) * gr + 3.0 * up; r(b.x + 2.5, b.y + b.h - hh, (b.w - 5.0).max(2.0), hh) };
            let a = if on { 1.0 } else { 0.55 };
            if x.on > 0 { ui.g.rrect(z(x.on), 2.0, t.blue, a * 0.55); }
            if x.used() > 0 { ui.g.rrect(z(x.used().min(x.on.max(1))), 2.0, t.accent, a); }
            if i % 7 == (days.len() - 1) % 7 { ui.g.text(r(b.x - 30.0, lb.y, b.w + 60.0, lb.h), &crate::history::day_short(*d), St::Small, t.dim, Al::C); }
            ui.tip(b, &lf!("{}: {} açık", "{}: on for {}", crate::history::day_name(*d), hm(x.on)));
            if ui.click(b) { pick = Some(*d); }
        }
        if let Some(d) = pick { self.day = d; self.range = 0; self.scroll[8] = 0.0; }

        // Seçili dönem özeti
        let sel: Vec<&(i64, crate::history::Day)> = days.iter().filter(|d| inside(d.0)).collect();
        let on: u32 = sel.iter().map(|d| d.1.on).sum(); let used: u32 = sel.iter().map(|d| d.1.used()).sum();
        let title = match self.range { 0 => crate::history::day_name(self.day), 1 => tl("Son 7 gün", "Last 7 days").into(), 2 => tl("Son 30 gün", "Last 30 days").into(), _ => tl("Son 60 gün", "Last 60 days").into() };
        let mut l = c.top(24.0);
        let tw = ui.g.width(&title, St::Bold) + 18.0; ui.text(l.left(tw), &title, St::Bold, t.text);
        let n = sel.iter().filter(|d| d.1.on > 0).count().max(1) as u32;
        let mut s = lf!("Bilgisayar {} açık kaldı", "PC was on for {}", if on == 0 { tl("hiç", "never").into() } else { hm(on) });
        if on == 0 { s = tl("Bilgisayar açılmamış", "PC was not turned on").into(); }
        if self.range == 0 { if let Some((a, b)) = sel.first().and_then(|d| Some((d.1.first?, d.1.last?))) { s += &lf!(" ({} – {} arası)", " ({} – {})", clock(a), clock(b)); } } else { s += &lf!(", açıldığı günlerde ortalama {}", ", averaging {} on days it was used", hm(on / n)); }
        ui.text(l, &s, St::Body, t.text);
        c.top(4.0);
        if self.range == 0 { if let Some((_, x)) = sel.first() {
            let mut b = c.top(34.0); let lb = b.bottom(16.0);
            let w = b.w / 24.0;
            for i in 0..24 {
                let z = r(b.x + i as f32 * w, b.y, w - 2.0, b.h);
                ui.g.rrect(z, 3.0, t.panel, 1.0);
                if x.hours_on[i] > 0 { ui.g.rrect(r(z.x, z.y, z.w * x.hours_on[i] as f32 / 3600.0, z.h), 3.0, t.blue, 0.55); }
                if x.hours[i] > 0 { ui.g.rrect(r(z.x, z.y, z.w * x.hours[i] as f32 / 3600.0, z.h), 3.0, t.accent, 1.0); }
                if i % 3 == 0 { ui.text(r(z.x, lb.y, w * 3.0, lb.h), &format!("{i:02}"), St::Small, t.dim); }
                ui.tip(z, &lf!("{i:02}:00 – {i:02}:59   açık {}, kullanılan {}", "{i:02}:00 – {i:02}:59   on {}, used {}", hm(x.hours_on[i]), hm(x.hours[i])));
            }
        } }
        let mut lg = c.top(24.0);
        for (n, col, a) in [(lf!("Kullanıldı {}", "Used {}", hm(used)), t.accent, 1.0), (tl("Açık ama kullanılmadı ya da kaydı yok", "On but not used, or no record").to_string(), t.blue, 0.55)] { let q = lg.left(ui.g.width(&n, St::Small) + 32.0); ui.g.rrect(r(q.x, q.y + 8.0, 9.0, 9.0), 2.5, col, a); ui.text(r(q.x + 15.0, q.y, q.w, q.h), &n, St::Small, t.dim); }
        c.top(4.0);

        // Uygulamalar
        let mut m: std::collections::BTreeMap<&str, crate::history::Use> = Default::default();
        for (_, x) in sel { for (p, u) in &x.apps { let e = m.entry(p).or_default(); e.name = u.name.clone(); e.front += u.front; e.open += u.open; } }
        let mut v: Vec<(&str, crate::history::Use)> = m.into_iter().collect();
        if v.is_empty() { ui.g.text(c, if on == 0 { "" } else { tl("Bu dönemde Nabız çalışmadığı için uygulama kaydı yok. Bundan sonrası burada birikecek.", "Pulse was not running in this period, so there is no app record. From now on it builds up here.") }, St::Body, t.dim, Al::C); return; }
        let cs = self.header(ui, &mut c, &[(tl("Uygulama", "App"), 0.5, Al::L), (tl("Kullanımdaki payı", "Share of use"), 0.5, Al::L), (tl("Kullanıldı", "Used"), 120.0, Al::R), (tl("Penceresi açıktı", "Window open"), 140.0, Al::R)]);
        self.sorted(&mut v, |(_, u), i| match i { 0 => (0, fold(&u.name)), 3 => (u.open as u64, String::new()), _ => ((u.front as u64) << 24 | u.open as u64, String::new()) });
        let top = v.iter().map(|x| x.1.front).max().unwrap_or(1).max(1) as f32;
        let grow = ui.g.opened(aid(("hbar0", self.range)));
        self.list(ui, c, 108, v.len(), |me, ui, k, y| {
            let (p, u) = &v[k]; let at = |i: usize| r(cs[i].x, y, cs[i].w, 36.0).pad(8.0);
            let mut a = at(0); let ic = a.left(28.0);
            let key: std::sync::Arc<str> = (*p).into();
            if let Some(im) = me.icon_of(&key) { ui.g.icon(r(ic.x, ic.y + 9.0, 18.0, 18.0), &im); } else { ui.g.text(ic, "\u{E737}", St::Icon, t.dim, Al::L); }
            ui.text(a, &u.name, St::Body, t.text);
            ui.bar(aid(("hbar", *p)), grow, at(1).mid(7.0), u.front as f32 / top, t.accent);
            ui.g.text(at(2), &hm(u.front), St::Bold, t.text, Al::R); ui.g.text(at(3), &hm(u.open), St::Body, t.dim, Al::R);
        });
    }
}
