//! Disk temizliği: neyin yer kapladığını, büyük ve kopya dosyaları gösterir.
//! Silme yalnız sorarak ve Geri Dönüşüm Kutusu'na yapılır. Windows, program ve uygulama verisi klasörleri silme listelerine girmez.
use crate::actions;
use crate::app::*;
use crate::gfx::*;
use crate::lang::tl;
use crate::nt::{pw, wide};
use crate::util::{base, bytes};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

const MB: u64 = 1 << 20;
pub struct Node { pub name: Box<str>, pub parent: u32, pub size: u64, pub own: u64, pub files: u32 }
#[derive(Default)]
pub struct Scan { pub root: String, pub nodes: Vec<Node>, pub kids: Vec<(u32, u32)>, pub big: Vec<(u64, String)>, same: Vec<(u64, String)>, pub denied: u32 }
#[derive(Clone)]
pub struct Dup { pub size: u64, pub files: Vec<String> }
#[derive(Default)]
pub struct Prog { stop: AtomicBool, pub files: AtomicU64, pub bytes: AtomicU64, pub all: AtomicU64 }
#[derive(Default)]
pub struct View { pub drives: Vec<(String, u64, u64)>, pub at: usize, pub tab: usize, pub scan: Option<Arc<Scan>>, pub cur: u32, pub prog: Option<Arc<Prog>>, pub dups: Option<Arc<Vec<Dup>>>, pub sel: HashSet<String>, pub busy: bool, pub done: Option<std::time::Instant> }

pub fn drives() -> Vec<(String, u64, u64)> {
    use windows::Win32::Storage::FileSystem::*;
    unsafe {
        let m = GetLogicalDrives();
        (0..26).filter(|i| m >> i & 1 == 1).filter_map(|i| {
            let d = format!("{}:\\", (b'A' + i as u8) as char); let w = wide(&d);
            if !matches!(GetDriveTypeW(pw(&w)), 2 | 3) { return None; }
            let (mut free, mut all) = (0, 0);
            GetDiskFreeSpaceExW(pw(&w), None, Some(&mut all), Some(&mut free)).ok()?;
            Some((d, free, all))
        }).collect()
    }
}
/// Bulutta duran ama bu bilgisayara inmemiş dosyalar: yer kaplamaz, okunursa indirilir.
fn cloud(attr: u32) -> bool { attr & (0x0040_0000 | 0x0004_0000 | 0x1000) != 0 }

/// Kurulu oyun ve programların klasörü mü? İçinden dosya silmek onları bozar.
fn installed(dir: &str, files: &[String]) -> bool {
    let d = dir.to_lowercase();
    if ["steamapps", "steamlibrary", "riot games", "epic games", "xboxgames", "gog games", "ea games", "origin games", "ubisoft", "battle.net"].contains(&d.as_str()) { return true; }
    // İndirilenler gibi karışık klasörlerde rastgele .exe ve .dll durabilir.
    if ["downloads", "desktop", "documents"].contains(&d.as_str()) { return false; }
    let has = |e: &str| files.iter().any(|f| f.to_lowercase().ends_with(e));
    has(".exe") && has(".dll")
}
/// Bu iş parçacığı disk ve bellekte en son sıraya geçer: tarama bilgisayarı yavaşlatmaz.
struct Quiet;
impl Quiet { fn new() -> Self { use windows::Win32::System::Threading::*; unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN); } Quiet } }
impl Drop for Quiet { fn drop(&mut self) { use windows::Win32::System::Threading::*; unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END); } } }
pub fn scan(root: &Path, p: &Prog) -> Scan {
    let mut s = Scan { root: root.to_string_lossy().into_owned(), ..Default::default() };
    s.nodes.push(Node { name: s.root.clone().into(), parent: u32::MAX, size: 0, own: 0, files: 0 });
    let mut todo: Vec<(PathBuf, u32, bool)> = vec![(root.into(), 0, false)];
    while let Some((d, at, guard)) = todo.pop() {
        if p.stop.load(Relaxed) { break; }
        let Ok(rd) = std::fs::read_dir(&d) else { s.denied += 1; continue };
        let all: Vec<_> = rd.flatten().collect();
        let guard = guard || installed(d.file_name().and_then(|n| n.to_str()).unwrap_or(""), &all.iter().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>());
        for e in all {
            let Ok(m) = e.metadata() else { continue };
            let a = m.file_attributes();
            // Bağlantılar başka yeri gösterir; içine girilirse aynı şey iki kez sayılır.
            if a & 0x400 != 0 && m.is_symlink() { continue; }
            let n = e.file_name().to_string_lossy().into_owned();
            if m.is_dir() {
                let g = guard || crate::find::skip_dir(&n);
                s.nodes.push(Node { name: n.into(), parent: at, size: 0, own: 0, files: 0 });
                todo.push((e.path(), s.nodes.len() as u32 - 1, g));
            } else {
                let z = if cloud(a) { 0 } else { m.file_size() };
                let k = &mut s.nodes[at as usize]; k.own += z; k.files += 1;
                p.files.fetch_add(1, Relaxed); p.bytes.fetch_add(z, Relaxed);
                // Sistem dosyaları (sayfa dosyası gibi) listelenmez.
                if z >= MB && !guard && a & 4 == 0 { s.same.push((z, e.path().to_string_lossy().into_owned())); }
            }
        }
    }
    // Alt klasörün numarası hep üsttekinden büyüktür: sondan başa toplamak yeter.
    for i in (0..s.nodes.len()).rev() { let (z, f, q) = { let n = &mut s.nodes[i]; n.size += n.own; (n.size, n.files, n.parent) }; if q != u32::MAX { let k = &mut s.nodes[q as usize]; k.size += z; k.files += f; } }
    // 1 MB altındaki klasörler atılır, bellek boşalır.
    let mut map = vec![u32::MAX; s.nodes.len()]; let mut keep = vec![];
    for (i, mut n) in std::mem::take(&mut s.nodes).into_iter().enumerate() { if i == 0 || n.size >= MB { if i > 0 { n.parent = map[n.parent as usize]; } map[i] = keep.len() as u32; keep.push(n); } }
    s.nodes = keep; s.nodes.shrink_to_fit();
    s.kids = s.nodes.iter().enumerate().skip(1).map(|(i, n)| (n.parent, i as u32)).collect();
    let z = &s.nodes; s.kids.sort_by_key(|k| (k.0, std::cmp::Reverse(z[k.1 as usize].size)));
    s.same.sort_by(|a, b| b.cmp(a));
    s.big = s.same.iter().take(300).cloned().collect();
    // Yalnız boyutu başka biriyle aynı olanlar kopya olabilir.
    let v = std::mem::take(&mut s.same);
    s.same = (0..v.len()).filter(|&i| (i > 0 && v[i - 1].0 == v[i].0) || (i + 1 < v.len() && v[i + 1].0 == v[i].0)).map(|i| v[i].clone()).collect();
    s
}
impl Scan {
    pub fn children(&self, at: u32) -> &[(u32, u32)] { let a = self.kids.partition_point(|k| k.0 < at); let b = self.kids.partition_point(|k| k.0 <= at); &self.kids[a..b] }
    pub fn path(&self, mut at: u32) -> String { let mut v = vec![]; while at != 0 { let n = &self.nodes[at as usize]; v.push(n.name.to_string()); at = n.parent; } v.push(self.root.trim_end_matches('\\').into()); v.reverse(); let p = v.join("\\"); if v.len() == 1 { p + "\\" } else { p } }
}

fn digest(p: &str, limit: u64, pr: &Prog) -> Option<(u64, u64)> {
    let mut f = std::fs::File::open(p).ok()?.take(limit);
    let (mut a, mut b) = (std::hash::DefaultHasher::new(), std::hash::DefaultHasher::new()); 0x5Au8.hash(&mut b);
    let mut buf = vec![0u8; (limit.min(MB)) as usize];
    loop {
        if pr.stop.load(Relaxed) { return None; }
        let n = f.read(&mut buf).ok()?; if n == 0 { break; }
        a.write(&buf[..n]); b.write(&buf[..n]); pr.bytes.fetch_add(n as u64, Relaxed);
    }
    Some((a.finish(), b.finish()))
}
/// Boyutu aynı olanların önce başına, sonra tamamına bakar.
pub fn dups(s: &Scan, p: &Prog) -> Vec<Dup> {
    let mut out = vec![];
    p.all.store(s.same.iter().map(|x| x.0).sum(), Relaxed);
    for g in s.same.chunk_by(|a, b| a.0 == b.0) {
        let mut m: HashMap<_, Vec<&String>> = HashMap::new();
        for x in g { if let Some(h) = digest(&x.1, 65536, p) { m.entry(h).or_default().push(&x.1); } }
        for v in m.into_values() {
            if v.len() < 2 { p.all.fetch_sub(g[0].0.min(p.all.load(Relaxed)), Relaxed); continue; }
            let mut k: HashMap<_, Vec<String>> = HashMap::new();
            for x in v { if let Some(h) = digest(x, u64::MAX, p) { k.entry(h).or_default().push(x.clone()); } }
            // En kısa yol en üstte: tutulacak olan odur.
            for mut f in k.into_values().filter(|f| f.len() > 1) { f.sort_by_key(|x| (x.matches('\\').count(), x.len(), x.clone())); out.push(Dup { size: g[0].0, files: f }); }
        }
        if p.stop.load(Relaxed) { break; }
    }
    out.sort_by_key(|d| std::cmp::Reverse(d.size * (d.files.len() as u64 - 1)));
    out
}
fn same_bytes(a: &str, b: &str) -> bool {
    let (Ok(mut x), Ok(mut y)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let (mut p, mut q) = (vec![0u8; MB as usize], vec![0u8; MB as usize]);
    let full = |f: &mut std::fs::File, b: &mut [u8]| -> Option<usize> { let mut n = 0; while n < b.len() { match f.read(&mut b[n..]).ok()? { 0 => break, k => n += k } } Some(n) };
    loop { match (full(&mut x, &mut p), full(&mut y, &mut q)) { (Some(n), Some(m)) if n == m && p[..n] == q[..m] => if n == 0 { return true; }, _ => return false } }
}
/// Geri Dönüşüm Kutusu'na taşır. Kutuya sığmayacaksa Windows kalıcı silmeden önce ayrıca sorar.
fn recycle(v: &[String]) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(FILEOPERATION_FLAGS(FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_WANTNUKEWARNING.0) | FOFX_RECYCLEONDELETE)?;
        for p in v { let i: IShellItem = SHCreateItemFromParsingName(pw(&wide(p)), None)?; op.DeleteItem(&i, None)?; }
        op.PerformOperations()
    }
}
/// Dönen: silinenler, dokunulmayanlar. keep: kopyalarda her dosyanın yerinde kalacak eşi.
fn erase(v: Vec<(String, u64)>, keep: HashMap<String, String>) -> (Vec<String>, Vec<String>, u64, Option<String>) {
    let (mut go, mut left) = (vec![], vec![]);
    for (p, z) in v {
        // Taramadan sonra değişmiş ya da eşi kaybolmuş dosyaya dokunulmaz.
        let ok = std::fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() == z) && keep.get(&p).is_none_or(|k| k != &p && same_bytes(&p, k));
        if ok { go.push((p, z)); } else { left.push(p); }
    }
    let names: Vec<String> = go.iter().map(|x| x.0.clone()).collect();
    let err = if names.is_empty() { None } else { recycle(&names).err().map(|e| crate::nt::err_text(&e)) };
    let (mut gone, mut sum) = (vec![], 0);
    for (p, z) in go { if Path::new(&p).exists() { left.push(p); } else { sum += z; gone.push(p); } }
    (gone, left, sum, err)
}

impl App {
    fn disk_stop(&mut self) { if let Some(p) = &self.disk.prog { p.stop.store(true, Relaxed); } }
    fn disk_scan(&mut self) {
        let Some((d, ..)) = self.disk.drives.get(self.disk.at).cloned() else { return };
        let p = Arc::new(Prog::default());
        self.disk.scan = None; self.disk.dups = None; self.disk.sel.clear(); self.disk.cur = 0; self.disk.prog = Some(p.clone()); self.scroll[9] = 0.0;
        self.bus.run(move |b| { let _q = Quiet::new(); let s = scan(Path::new(&d), &p); b.send(Msg::Disk((!p.stop.load(Relaxed)).then(|| Arc::new(s)))); });
    }
    fn disk_dups(&mut self) {
        let Some(s) = self.disk.scan.clone() else { return };
        let p = Arc::new(Prog::default()); self.disk.prog = Some(p.clone());
        self.bus.run(move |b| { let _q = Quiet::new(); let v = dups(&s, &p); b.send(Msg::Dups((!p.stop.load(Relaxed)).then(|| Arc::new(v)))); });
    }
    /// Kutuya taşır; kopyalarda her gruptan en az biri yerinde kalır.
    pub fn disk_erase(&mut self, v: Vec<(String, u64)>) {
        let mut keep = HashMap::new();
        if self.disk.tab == 2 { for d in self.disk.dups.iter().flat_map(|d| d.iter()) { if let Some(k) = d.files.iter().find(|f| !self.disk.sel.contains(*f)) { for f in &d.files { if f != k { keep.insert(f.clone(), k.clone()); } } } } }
        // Tutulacak eşi bulunamayan kopya hiç silinmez.
        let v: Vec<_> = if self.disk.tab == 2 { v.into_iter().filter(|x| keep.contains_key(&x.0)).collect() } else { v };
        self.disk.busy = true;
        self.bus.run(move |b| { let (g, l, z, e) = erase(v, keep); b.send(Msg::Erased(g, l.len(), z, e)); });
    }
    pub fn disk_msg(&mut self, gone: Vec<String>, left: usize, sum: u64, err: Option<String>) {
        self.disk.busy = false;
        let g: HashSet<&String> = gone.iter().collect();
        self.disk.sel.retain(|x| !g.contains(x));
        if let Some(s) = self.disk.scan.take() { let mut s = Arc::try_unwrap(s).unwrap_or_else(|s| Scan { root: s.root.clone(), nodes: s.nodes.iter().map(|n| Node { name: n.name.clone(), ..*n }).collect(), kids: s.kids.clone(), big: s.big.clone(), same: s.same.clone(), denied: s.denied }); s.big.retain(|x| !g.contains(&x.1)); s.same.retain(|x| !g.contains(&x.1)); self.disk.scan = Some(Arc::new(s)); }
        if let Some(d) = self.disk.dups.take() { self.disk.dups = Some(Arc::new(d.iter().map(|d| Dup { size: d.size, files: d.files.iter().filter(|f| !g.contains(f)).cloned().collect() }).filter(|d| d.files.len() > 1).collect())); }
        if !gone.is_empty() { self.toast(lf!("{} dosya Geri Dönüşüm Kutusu'na taşındı ({}). Yer, kutuyu boşaltınca açılır.", "{} files moved to the Recycle Bin ({}). Empty the bin to free the space.", gone.len(), bytes(sum)), true); }
        if left > 0 { self.toast(lf!("{left} dosyaya dokunulmadı: kullanımda, değişmiş ya da vazgeçildi.{}", "{left} files were left alone: in use, changed or cancelled.{}", err.map(|e| format!(" ({e})")).unwrap_or_default()), false); }
    }
    pub fn disk_page(&mut self, ui: &mut Ui, head: R, mut c: R) {
        let t = ui.t;
        if self.disk.drives.is_empty() { self.disk.drives = drives(); }
        let mut b = head;
        let names: Vec<String> = self.disk.drives.iter().map(|d| d.0.trim_end_matches('\\').to_string()).collect();
        let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let running = self.disk.prog.clone();
        if let Some(i) = ui.seg(&mut b, &refs, self.disk.at) { if running.is_none() && i != self.disk.at { self.disk.at = i; self.disk.scan = None; self.disk.dups = None; self.disk.sel.clear(); } }
        if running.is_some() { if ui.rbutton(&mut b, "", tl("Durdur", "Stop"), Kind::Plain) { self.disk_stop(); } }
        else if ui.rbutton(&mut b, "\u{E72C}", if self.disk.scan.is_some() { tl("Yeniden tara", "Scan again") } else { tl("Tara", "Scan") }, if self.disk.scan.is_some() { Kind::Plain } else { Kind::Primary }) { self.disk.drives = drives(); self.disk_scan(); }
        if ui.rbutton(&mut b, "\u{E74D}", tl("Kutuyu aç", "Open bin"), Kind::Ghost) { self.bus.run(|_| { actions::shell("open", &actions::explorer(), "shell:RecycleBinFolder"); }); }
        if let Some((_, free, all)) = self.disk.drives.get(self.disk.at) {
            let used = all - free; let v = used as f32 / (*all).max(1) as f32;
            ui.text(c.top(22.0), &lf!("{} dolu, {} boş, toplam {}", "{} used, {} free, {} total", bytes(used), bytes(*free), bytes(*all)), St::Body, t.text);
            let bar = c.top(10.0); let id = aid(("drv", bar.x as i32)); ui.bar(id, true, bar.mid(8.0), v, if v > 0.9 { t.red } else if v > 0.75 { t.amber } else { t.accent }); c.top(10.0);
        }
        if let Some(p) = running {
            let (n, z, all) = (p.files.load(Relaxed), p.bytes.load(Relaxed), p.all.load(Relaxed));
            let s = if self.disk.scan.is_some() { lf!("Aynı boyuttaki dosyaların içi karşılaştırılıyor… {} / {}", "Comparing the contents of same-size files… {} / {}", bytes(z), bytes(all.max(z))) } else { lf!("Taranıyor… {n} dosya, {}", "Scanning… {n} files, {}", bytes(z)) };
            ui.g.text(c, &s, St::Body, t.dim, Al::C); return;
        }
        let Some(s) = self.disk.scan.clone() else { ui.g.text(c, tl("Diskte neyin yer kapladığını görmek için Tara'ya bas. Tarama hiçbir şeyi silmez.", "Press Scan to see what takes up space. Scanning deletes nothing."), St::Body, t.dim, Al::C); return };
        let mut bar = c.top(34.0); c.top(6.0);
        if let Some(i) = ui.seg(&mut bar, &[tl("Klasörler", "Folders"), tl("Büyük dosyalar", "Big files"), tl("Kopyalar", "Duplicates")], self.disk.tab) { self.disk.tab = i; self.disk.sel.clear(); self.scroll[9] = 0.0; }
        let open = |bus: &Bus, p: String| bus.run(move |_| actions::reveal(&p));
        if self.disk.tab == 0 {
            let cur = self.disk.cur.min(s.nodes.len() as u32 - 1); let me = &s.nodes[cur as usize];
            let mut q = c.top(32.0); c.top(4.0);
            if cur != 0 { let w = ui.bw("\u{E72B}", tl("Üst klasör", "Up")); if ui.button(q.left(w), "\u{E72B}", tl("Üst klasör", "Up"), Kind::Plain) { self.disk.cur = me.parent; self.scroll[9] = 0.0; } q.left(10.0); }
            ui.g.text(q.right(110.0), &bytes(me.size), St::Bold, t.text, Al::R); ui.text(q, &s.path(cur), St::Body, t.text);
            if s.denied > 0 && cur == 0 { ui.text(c.top(20.0), &lf!("{} klasör izin olmadığı için okunamadı, toplama girmedi.", "{} folders could not be read (no permission) and are not counted.", s.denied), St::Small, t.dim); }
            let k = s.children(cur); let own = (me.own >= MB) as usize;
            let s2 = s.clone();
            let grow = ui.g.opened(aid(("dbar0", cur)));
            self.list(ui, c, 109, k.len() + own, |me2, ui, i, y| {
                let mut x = r(c.x, y, c.w - 13.0, 36.0); let whole = x;
                let (n, z, id) = if i < k.len() { let n = &s2.nodes[k[i].1 as usize]; (n.name.to_string(), n.size, Some(k[i].1)) } else { (tl("Bu klasördeki dosyalar", "Files in this folder").into(), s2.nodes[cur as usize].own, None) };
                let go = x.right(40.0);
                if ui.button(go.mid(28.0), "\u{E838}", "", Kind::Ghost) { let p = id.map_or(s2.path(cur), |i| s2.path(i)); me2.bus.run(move |_| { actions::shell("open", &actions::explorer(), &format!("\"{p}\"")); }); }
                ui.tip(go, tl("Klasörü aç", "Open folder"));
                let ic = x.left(32.0).pad(6.0); ui.text(ic, if id.is_some() { "\u{E8B7}" } else { "\u{E7C3}" }, St::Icon, t.dim);
                ui.g.text(x.right(92.0), &bytes(z), St::Bold, t.text, Al::R);
                let bw = (x.w * 0.35).min(240.0); ui.bar(aid(("dbar", cur, id)), grow, x.right(bw).pad(12.0).mid(7.0), z as f32 / s2.nodes[cur as usize].size.max(1) as f32, t.blue);
                ui.text(x, &n, St::Body, t.text);
                if let Some(id) = id { let hit = r(whole.x, whole.y, whole.w - 40.0, whole.h); if ui.hover(hit) { ui.hand = true; } if ui.click(hit) { me2.disk.cur = id; me2.scroll[9] = 0.0; } }
            });
            return;
        }
        // Büyük dosyalar ve kopyalar: (yol, boyut, grup başı mı, grup)
        let mut rows: Vec<(String, u64, bool, usize)> = vec![];
        if self.disk.tab == 1 { rows.extend(s.big.iter().map(|(z, p)| (p.clone(), *z, false, 0))); }
        else if let Some(d) = &self.disk.dups { for (g, d) in d.iter().enumerate() { for (i, f) in d.files.iter().enumerate() { rows.push((f.clone(), d.size, i == 0, g)); } } }
        else {
            ui.g.text(c.top(60.0), tl("İçi birebir aynı olan dosyaları bulur. Aynı boyuttaki dosyaları okuduğu için sürebilir.", "Finds files with identical contents. It reads same-size files, so it can take a while."), St::Body, t.dim, Al::C);
            let w = ui.bw(I_SEARCH, tl("Kopyaları ara", "Find duplicates")); let z = c.top(36.0);
            if ui.button(r(z.x + (z.w - w) / 2.0, z.y, w, 34.0), I_SEARCH, tl("Kopyaları ara", "Find duplicates"), Kind::Primary) { self.disk_dups(); }
            return;
        }
        let pick: Vec<(String, u64)> = rows.iter().filter(|x| self.disk.sel.contains(&x.0)).map(|x| (x.0.clone(), x.1)).collect();
        if self.disk.busy { ui.g.text(bar, tl("Taşınıyor…", "Moving…"), St::Body, t.dim, Al::R); }
        else {
            if !pick.is_empty() && ui.rbutton(&mut bar, "\u{E74D}", &lf!("Sil ({}, {})", "Delete ({}, {})", pick.len(), bytes(pick.iter().map(|x| x.1).sum())), Kind::Danger) { self.modal = Some(Modal::DiskDel(pick)); }
            if self.disk.tab == 2 && !rows.is_empty() && ui.rbutton(&mut bar, "", tl("Fazlaları seç", "Select extras"), Kind::Plain) { self.disk.sel = rows.iter().filter(|x| !x.2).map(|x| x.0.clone()).collect(); }
            if !self.disk.sel.is_empty() && ui.rbutton(&mut bar, "", tl("Seçimi bırak", "Clear"), Kind::Ghost) { self.disk.sel.clear(); }
        }
        ui.text(c.top(20.0), if self.disk.tab == 1 { tl("Windows, program, oyun ve uygulama verisi klasörleri burada listelenmez. Silinen dosya Geri Dönüşüm Kutusu'na gider.", "Windows, program, game and app data folders are not listed here. Deleted files go to the Recycle Bin.") } else { tl("Her gruptan en az bir dosya hep yerinde kalır.", "At least one file of each group always stays.") }, St::Small, t.dim);
        self.list(ui, c, 109, rows.len(), |me, ui, i, y| {
            let (p, z, first, g) = &rows[i];
            let mut x = r(c.x, y, c.w - 13.0, 36.0); let whole = x;
            if *first { ui.g.rect(r(x.x, x.y, x.w, 1.0), t.line, 1.0); }
            let go = x.right(40.0);
            if ui.button(go.mid(28.0), "\u{E838}", "", Kind::Ghost) { open(&me.bus, p.clone()); }
            ui.tip(go, tl("Klasöründe göster", "Show in folder"));
            let on = me.disk.sel.contains(p);
            ui.check(x.left(30.0).pad(4.0), on, "");
            ui.g.text(x.right(92.0), &bytes(*z), St::Bold, t.text, Al::R); x.right(8.0);
            let n = base(p); let w = (ui.g.width(n, St::Body) + 14.0).min(x.w * 0.6);
            ui.text(x.left(w), n, St::Body, t.text); ui.text(x, p.rsplit_once('\\').map_or("", |q| q.0), St::Small, t.dim);
            let hit = r(whole.x, whole.y, whole.w - 40.0, whole.h);
            if ui.hover(hit) { ui.hand = true; }
            if ui.click(hit) && !me.disk.busy {
                if on { me.disk.sel.remove(p); }
                else if me.disk.tab == 2 && rows.iter().filter(|x| x.3 == *g && x.0 != *p).all(|x| me.disk.sel.contains(&x.0)) { me.toast(tl("Bu, gruptan kalan son kopya. En az biri yerinde kalmalı.", "This is the last copy in the group. At least one must stay."), false); }
                else { me.disk.sel.insert(p.clone()); }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("nabiz-disk-{n}-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap(); d }
    #[test] fn boyut_buyuk_ve_kopya() {
        let d = tmp("a"); for k in ["x/alt", "AppData", "kucuk"] { std::fs::create_dir_all(d.join(k)).unwrap(); }
        let a = vec![7u8; 3 * MB as usize]; let mut b = a.clone(); *b.last_mut().unwrap() = 8;
        std::fs::write(d.join("a.bin"), &a).unwrap(); std::fs::write(d.join("x/alt/kopya.bin"), &a).unwrap(); std::fs::write(d.join("x/farkli.bin"), &b).unwrap(); std::fs::write(d.join("AppData/a.bin"), &a).unwrap(); std::fs::write(d.join("kucuk/k"), "x").unwrap();
        let p = Prog::default(); let s = scan(&d, &p);
        assert_eq!((s.nodes[0].size, s.nodes[0].files, p.files.load(Relaxed)), (12 * MB + 1, 5, 5));
        let k: Vec<&str> = s.children(0).iter().map(|k| &*s.nodes[k.1 as usize].name).collect(); assert_eq!(k, ["x", "AppData"]);
        let x = s.children(0)[0].1; assert_eq!(s.children(x).len(), 1); assert!(s.path(s.children(x)[0].1).ends_with("\\x\\alt"));
        assert_eq!(s.big.len(), 3); assert!(s.big.iter().all(|b| !b.1.ends_with("AppData\\a.bin")));
        let v = dups(&s, &Prog::default()); assert_eq!(v.len(), 1); assert!(v[0].files.len() == 2 && v[0].files[0].ends_with("\\a.bin") && v[0].files[1].ends_with("kopya.bin"));
        assert!(same_bytes(&v[0].files[0], &v[0].files[1]) && !same_bytes(&v[0].files[0], &d.join("x/farkli.bin").to_string_lossy()));
        // İçi değişmiş ya da eşi olmayan kopya silinmez.
        let f = d.join("x/farkli.bin").to_string_lossy().into_owned();
        let (g, l, ..) = erase(vec![(f.clone(), 3 * MB)], HashMap::from([(f.clone(), v[0].files[0].clone())])); assert!(g.is_empty() && l.len() == 1 && Path::new(&f).exists());
        let (g, l, ..) = erase(vec![(f.clone(), 5)], HashMap::new()); assert!(g.is_empty() && l.len() == 1 && Path::new(&f).exists());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn kurulu_program_korunur() {
        let f = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(installed("SteamApps", &[]) && installed("Riot Games", &[]) && installed("Oyun", &f(&["Oyun.EXE", "UnityPlayer.dll"])));
        assert!(!installed("Downloads", &f(&["kur.exe", "a.dll"])) && !installed("Filmler", &f(&["a.mkv"])) && !installed("Araç", &f(&["tek.exe"])));
    }
    #[test] fn kutuya_tasir() {
        let d = tmp("b"); let p = d.join("nabiz-deneme-silinen.txt"); std::fs::write(&p, "deneme").unwrap(); let p = p.to_string_lossy().into_owned();
        let (g, l, z, e) = erase(vec![(p.clone(), 6)], HashMap::new());
        assert_eq!((g.len(), l.len(), z, e), (1, 0, 6, None)); assert!(!Path::new(&p).exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
