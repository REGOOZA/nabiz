//! Windows'un kendi veri kullanımı kaydı (Ayarlar > Veri kullanımı ile aynı yer). Yönetici izni gerekmez.
use crate::history;
use crate::sampler::{device_map, file_desc};
use std::collections::HashMap;
use windows::Foundation::DateTime;
use windows::Networking::Connectivity::{NetworkInformation, NetworkUsageStates};

/// Anahtar: küçük harfli dosya yolu, mağaza uygulamasında paket adı, sistemde boş.
#[derive(Default)]
pub struct Usage { pub today: HashMap<String, u64>, /** Bugün hariç son 29 gün */ pub before: HashMap<String, u64>, /** yol -> ad */ pub names: HashMap<String, String> }

pub fn read() -> Option<Usage> {
    let now = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    let now = ((now.dwHighDateTime as i64) << 32) | now.dwLowDateTime as i64;
    let start = now - (history::now() % 86400) * 10_000_000;
    let devs: Vec<(String, String)> = device_map().into_iter().map(|(a, b)| (a.to_lowercase(), b.to_lowercase())).collect();
    let mut u = Usage { today: span(start, now, &devs)?, before: span(start - 29 * 86400 * 10_000_000, start, &devs)?, ..Default::default() };
    let big: Vec<String> = u.today.iter().chain(&u.before).filter(|x| *x.1 >= 1 << 20 && x.0.contains('\\')).map(|x| x.0.clone()).collect();
    for p in big { if !u.names.contains_key(&p) { let n = file_desc(&p).unwrap_or_else(|| { let b = crate::util::base(&p); b.strip_suffix(".exe").unwrap_or(b).to_string() }); u.names.insert(p, n); } }
    Some(u)
}
fn span(a: i64, b: i64, devs: &[(String, String)]) -> Option<HashMap<String, u64>> {
    let mut m = HashMap::new();
    for p in NetworkInformation::GetConnectionProfiles().ok()? {
        // Kaydı olmayan ağ hata verir, ötekiler sayılmaya devam eder.
        let Ok(l) = p.GetAttributedNetworkUsageAsync(DateTime { UniversalTime: a }, DateTime { UniversalTime: b }, NetworkUsageStates::default()).and_then(|x| x.join()) else { continue };
        for x in l {
            let id = x.AttributionId().map(|s| s.to_string()).unwrap_or_default();
            *m.entry(plain(&id, devs)).or_default() += x.BytesReceived().unwrap_or(0) + x.BytesSent().unwrap_or(0);
        }
    }
    Some(m)
}
fn plain(id: &str, devs: &[(String, String)]) -> String {
    let l = id.to_lowercase();
    for (d, c) in devs { if let Some(r) = l.strip_prefix(d.as_str()) { if r.starts_with('\\') { return format!("{c}{r}"); } } }
    l
}
/// Çalışan programın kayıttaki adı.
pub fn id_of(path: &str) -> String {
    let l = path.to_lowercase();
    if let Some((_, r)) = l.split_once("\\windowsapps\\") { let f = r.split('\\').next().unwrap_or(""); if let (Some(a), Some(z)) = (f.split('_').next(), f.rsplit('_').next()) { return format!("{a}_{z}"); } }
    l
}
/// Windows'un kendi parçaları tek satırda toplanır.
pub fn system(id: &str) -> bool { id.is_empty() || id == "system" || id.contains(":\\windows\\") || id.contains("\\windows defender") || id.starts_with("microsoftwindows.") }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn adlar_eslesir() {
        assert_eq!(id_of("C:\\Program Files\\WindowsApps\\Claude_19.5.1.0_x64__pzs8\\app\\Claude.exe"), "claude_pzs8");
        assert_eq!(id_of("D:\\A\\B.exe"), "d:\\a\\b.exe");
        assert_eq!(plain("\\Device\\HarddiskVolume3\\a\\b.exe", &[("\\device\\harddiskvolume3".into(), "c:".into())]), "c:\\a\\b.exe");
        assert!(system("c:\\windows\\system32\\svchost.exe") && !system("c:\\a\\b.exe"));
    }
    #[test] fn windows_kaydi_okunur() { let u = read().expect("okunamadı"); assert!(u.today.len() + u.before.len() > 0); }
}
