//! Çalışma modları: seçilen uygulamaları kapatır, mod bitince geri açar.
use crate::actions;
use crate::app::{group_cats, Bus, Msg};
use crate::lang::tl;
use crate::nt::*;
use crate::sampler::{Cat, Key, Snapshot};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;

pub fn name(i: usize) -> &'static str { match i { 0 => tl("Performans modu", "Performance mode"), 1 => tl("Oyun modu", "Gaming mode"), _ => tl("Özel mod", "Custom mode") } }

#[derive(Clone)]
pub struct Item { pub exe: String, pub name: String, pub path: Arc<str>, pub mem: u64, pub keys: Vec<Key> }

fn root<'a>(ok: &std::collections::HashMap<u32, &'a crate::sampler::Proc>, mut p: &'a crate::sampler::Proc) -> &'a crate::sampler::Proc {
    for _ in 0..8 {
        let Some(&q) = ok.get(&p.ppid) else { break };
        let (low, dir) = (p.path.to_lowercase(), q.path.to_lowercase());
        let dir = &dir[..dir.rfind('\\').map_or(0, |i| i + 1)];
        if q.ctime > p.ctime || q.pid == p.pid || dir.len() < 4 || !low.starts_with(dir) || low.contains("\\steamapps\\") { break; }
        p = q;
    }
    p
}

/// Moda alınabilecek uygulamalar: Windows'un kendisi, hayati süreçler ve Nabız listeye girmez.
pub fn items(s: &Snapshot, chosen: &[Vec<String>]) -> Vec<Item> {
    let mut v = all(s);
    v.retain(|x| x.mem > 15 << 20 || chosen.iter().flatten().any(|c| *c == x.exe));
    // Seçili ama şu an kapalı olanlar da görünsün ki işareti kaldırılabilsin.
    for c in chosen.iter().flatten() { if !v.iter().any(|x| x.exe == *c) { v.push(Item { exe: c.clone(), name: c.clone(), path: "".into(), mem: 0, keys: vec![] }); } }
    v
}
/// Kullanıcının çalışan bütün uygulamaları, çok RAM kullanan önce.
pub fn all(s: &Snapshot) -> Vec<Item> {
    let cats = group_cats(s);
    let me = std::process::id();
    let mine = s.procs.iter().find(|p| p.pid == me).map(|p| p.user.clone());
    // Yalnız bu kullanıcının uygulamaları: Defender gibi sistem hesabıyla çalışanlar hiç listelenmez.
    let ok: std::collections::HashMap<u32, &crate::sampler::Proc> = s.procs.iter().filter(|p| {
        let exe = p.name.to_lowercase();
        !(p.path.is_empty() || p.user.is_empty() || mine.as_ref().is_some_and(|m| *m != p.user) || p.pid == me || exe == "nabiz.exe" || exe == "explorer.exe"
            || p.path.to_lowercase().contains("\\windows defender") || cats.get(&exe) == Some(&Cat::Sys) || actions::is_vital_name(&exe))
    }).map(|p| (p.pid, p)).collect();
    // Yan parça (aynı klasörün altındaki alt süreç) ana uygulamasına sayılır; Steam'in açtığı oyun sayılmaz.
    let mut v: Vec<Item> = vec![];
    for p in s.procs.iter().filter(|p| ok.contains_key(&p.pid)) {
        let m = root(&ok, p); let exe = m.name.to_lowercase();
        // WebView2 başka uygulamaların (Windows araması dahil) parçasıdır; tek başına kapatılmaz.
        if exe == "msedgewebview2.exe" || m.path.to_lowercase().contains("\\systemapps\\") { continue; }
        match v.iter_mut().find(|x| x.exe == exe) {
            Some(x) => { x.mem += p.mem; x.keys.push(p.key()); }
            None => v.push(Item { exe, name: m.desc.to_string(), path: m.path.clone(), mem: p.mem, keys: vec![p.key()] }),
        }
    }
    v.sort_by_key(|x| std::cmp::Reverse(x.mem));
    v
}

#[link(name = "kernel32")]
extern "system" { fn GetApplicationUserModelId(h: windows::Win32::Foundation::HANDLE, n: *mut u32, b: *mut u16) -> i32; }
/// Geri açarken ne çalıştırılacak: mağaza uygulamasıysa kimliği, değilse yolu.
fn launcher(it: &Item, s: &Snapshot) -> Option<String> {
    for k in &it.keys {
        if let Ok(h) = open(k.0, PROCESS_QUERY_LIMITED_INFORMATION) {
            let (mut b, mut n) = ([0u16; 512], 512u32);
            if unsafe { GetApplicationUserModelId(h.0, &mut n, b.as_mut_ptr()) } == 0 { return Some(format!("shell:AppsFolder\\{}", from_wide(&b))); }
        }
    }
    // Ana süreç: ebeveyni aynı uygulama olmayan.
    let own = |pid: u32| it.keys.iter().any(|k| k.0 == pid);
    s.procs.iter().filter(|p| it.keys.contains(&p.key())).min_by_key(|p| (own(p.ppid), p.ctime)).map(|p| p.path.to_string()).filter(|p| !p.is_empty())
}

/// Seçilenleri kapatır. Kaydetme sorusu açan uygulamaya zorlama yapılmaz.
pub fn start(b: &Bus, i: usize, s: Arc<Snapshot>, its: Vec<Item>) {
    b.run(move |b| {
        let (mut back, mut left, mut freed) = (vec![], vec![], 0);
        let jobs: Vec<_> = its.into_iter().filter(|x| !x.keys.is_empty()).map(|it| { let run = launcher(&it, &s); std::thread::spawn(move || {
            let had = crate::sampler::windows_list().iter().any(|w| it.keys.iter().any(|k| k.0 == w.pid));
            let (mut l, w) = if had { actions::close_nicely(&it.keys, Duration::from_secs(8)) } else { (it.keys.clone(), vec![]) };
            // Penceresi kalmadıysa arka planda süren kısmı da kapat.
            if !l.is_empty() && w.is_empty() { actions::kill(&l); l.retain(|k| actions::alive(*k)); }
            (it, run, l.is_empty())
        }) }).collect();
        for j in jobs { if let Ok((it, run, ok)) = j.join() { if ok { freed += it.mem; back.extend(run); } else { left.push(it.name); } } }
        b.send(Msg::Mode(i, back, left, freed));
    });
}
/// Kapatılanları geri açar. Gezgin üzerinden gider ki Nabız'ın yönetici yetkisi geçmesin.
pub fn finish(b: &Bus, list: Vec<String>) {
    let list: Vec<String> = list.into_iter().filter(|x| !x.starts_with("shell:AppsFolder\\MicrosoftWindows.")).collect();
    b.run(move |b| {
        let bad = list.iter().filter(|x| { let ok = (x.starts_with("shell:") || std::path::Path::new(x).is_file()) && actions::shell("open", &actions::explorer(), &format!("\"{x}\"")); std::thread::sleep(Duration::from_millis(400)); !ok }).count();
        if bad == 0 { b.toast(lf!("{} uygulama geri açılıyor.", "Reopening {} apps.", list.len()), true); } else { b.toast(lf!("{bad} uygulama geri açılamadı.", "{bad} apps could not be reopened."), false); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler::{Proc, Sys};
    fn p(pid: u32, n: &str, path: &str, mem: u64) -> Proc { Proc { pid, ppid: 1, ctime: pid as i64, name: n.into(), desc: n.into(), path: path.into(), user: "ben".into(), title: "".into(), cpu: 0.0, gpu: 0.0, mem: mem << 20, commit: 0, io: 0, net: None, threads: 1, handles: 1, suspended: false, hung: false, cat: if path.contains("Windows") { Cat::Sys } else { Cat::Back } } }
    #[test] fn yan_parcalar_ve_guvenlik() {
        let mut q = vec![p(20, "steam.exe", "C:\\Steam\\steam.exe", 10), p(21, "web.exe", "C:\\Steam\\bin\\web.exe", 40), p(22, "oyun.exe", "C:\\Steam\\steamapps\\common\\o\\oyun.exe", 300), p(23, "msmpeng.exe", "C:\\ProgramData\\Microsoft\\Windows Defender\\msmpeng.exe", 200), p(24, "servis.exe", "C:\\s\\servis.exe", 99), p(std::process::id(), "nabiz.exe", "D:\\nabiz.exe", 9)];
        q[1].ppid = 20; q[2].ppid = 20; q[4].user = "SYSTEM".into();
        let s = Snapshot { procs: q, sys: Sys::default() };
        let v = items(&s, &[]);
        assert_eq!(v.iter().map(|x| (x.exe.as_str(), x.keys.len())).collect::<Vec<_>>(), [("oyun.exe", 1), ("steam.exe", 2)]);
    }
    #[test] fn liste_guvenli() {
        let s = Snapshot { procs: vec![p(10, "a.exe", "C:\\a.exe", 100), p(11, "a.exe", "C:\\a.exe", 50), p(12, "svchost.exe", "C:\\Windows\\svchost.exe", 500), p(13, "explorer.exe", "C:\\x\\explorer.exe", 90), p(14, "nabiz.exe", "D:\\nabiz.exe", 90), p(15, "kucuk.exe", "C:\\k.exe", 2), p(16, "lsass.exe", "C:\\l.exe", 90)], sys: Sys::default() };
        let v = items(&s, &[vec!["yok.exe".into()], vec!["kucuk.exe".into()]]);
        assert_eq!(v.iter().map(|x| x.exe.as_str()).collect::<Vec<_>>(), ["a.exe", "kucuk.exe", "yok.exe"]);
        assert_eq!((v[0].mem >> 20, v[0].keys.len()), (150, 2));
        assert_eq!(launcher(&v[0], &s).as_deref(), Some("C:\\a.exe"));
    }
}
