//! Biçimlendirme ve ayarlar.
use crate::lang::tl;
use std::path::PathBuf;

fn comma(s: String) -> String { if crate::lang::en() { s } else { s.replace('.', ",") } }
pub fn bytes(b: u64) -> String {
    let f = b as f64;
    if b < 1024 { format!("{b} B") }
    else if f < 1024.0 * 1000.0 { format!("{:.0} KB", f / 1024.0) }
    else if f < 1048576.0 * 100.0 { comma(format!("{:.1} MB", f / 1048576.0)) }
    else if f < 1048576.0 * 1000.0 { format!("{:.0} MB", f / 1048576.0) }
    else { comma(format!("{:.1} GB", f / 1073741824.0)) }
}
pub fn rate(b: u64) -> String { if b == 0 { "0".into() } else { lf!("{}/sn", "{}/s", bytes(b)) } }
pub fn bits(b: u64) -> String {
    let f = b as f64 * 8.0;
    if f < 1e6 { lf!("{:.0} Kb/sn", "{:.0} Kb/s", f / 1e3) } else if f < 1e9 { comma(lf!("{:.1} Mb/sn", "{:.1} Mb/s", f / 1e6)) } else { comma(lf!("{:.2} Gb/sn", "{:.2} Gb/s", f / 1e9)) }
}
pub fn pct(p: f32) -> String {
    if p < 0.05 { "0".into() } else if p < 10.0 { comma(lf!("%{p:.1}", "{p:.1}%")) } else { lf!("%{p:.0}", "{p:.0}%") }
}
pub fn pct0() -> String { tl("%0", "0%").into() }
pub fn num(n: f64, d: usize) -> String { comma(format!("{n:.d$}")) }
pub fn dur(s: u64) -> String {
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if d > 0 { lf!("{d} gün {h} sa", "{d} d {h} h") } else if h > 0 { lf!("{h} sa {m} dk", "{h} h {m} min") } else if m > 0 { lf!("{m} dk", "{m} min") } else { lf!("{s} sn", "{s} s") }
}
/// Türkçe büyük/küçük harf farkını yok sayan arama metni.
pub fn fold(s: &str) -> String {
    s.chars().flat_map(|c| match c {
        'İ' | 'I' | 'ı' => 'i'.to_lowercase(), 'Ş' | 'ş' => 's'.to_lowercase(), 'Ğ' | 'ğ' => 'g'.to_lowercase(),
        'Ü' | 'ü' => 'u'.to_lowercase(), 'Ö' | 'ö' => 'o'.to_lowercase(), 'Ç' | 'ç' => 'c'.to_lowercase(),
        c => c.to_lowercase(),
    }).collect()
}
pub fn base(p: &str) -> &str { p.rsplit(['\\', '/']).next().unwrap_or(p) }

#[derive(Clone)]
pub struct Settings {
    /// Çalışma modlarının uygulama listeleri ve açık olan mod ile geri açılacaklar.
    pub modes: [Vec<String>; 3], pub mode_on: Option<(usize, Vec<String>)>, pub find: bool, pub key: bool, pub clip: bool, pub sleep: bool, pub sleep_min: u32, pub sleeps: Vec<String>, pub light: bool, pub top: bool, pub ms: u32, pub skip_clean: bool, pub page: u8, pub view: u8, pub alarm: u32, pub tray: bool, pub told: bool, pub guard: bool, pub motion: bool, pub exempt: Vec<String>, pub caps: Vec<(String, u32)>, pub nets: Vec<crate::netcap::Limit> }
impl Default for Settings {
    fn default() -> Self { Settings { light: false, top: false, ms: 1000, skip_clean: false, page: 0, view: 0, alarm: 90, tray: true, told: false, guard: true, motion: true, exempt: vec![], caps: vec![], nets: vec![], modes: Default::default(), mode_on: None, find: true, key: true, clip: true, sleep: false, sleep_min: 15, sleeps: vec![] } }
}
fn file() -> PathBuf { std::env::current_exe().unwrap_or_default().with_file_name("nabiz.ini") }
impl Settings {
    pub fn load() -> Self { Self::load_from(&file()) }
    pub fn load_from(f: &std::path::Path) -> Self {
        let mut s = Settings::default();
        for l in std::fs::read_to_string(f).unwrap_or_default().lines() {
            let Some((k, v)) = l.split_once('=') else { continue };
            if let Some(e) = k.strip_prefix("sinir:") { if let Ok(m) = v.trim().parse::<u32>() { s.caps.push((e.to_string(), m.max(32))); } continue; }
            if let Some(e) = k.strip_prefix("internet:") { if let Some(l) = crate::netcap::Limit::parse(e, v) { s.nets.push(l); } continue; }
            if let Some(i) = k.strip_prefix("mod:").and_then(|i| i.parse::<usize>().ok()).filter(|i| *i < 3) { s.modes[i] = v.split('|').map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect(); continue; }
            if k == "mod_acik" { let mut q = v.split('|'); if let Some(i) = q.next().and_then(|i| i.trim().parse::<usize>().ok()).filter(|i| *i < 3) { s.mode_on = Some((i, q.map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())); } continue; }
            if k == "uyuyan" { s.sleeps.push(v.trim().to_lowercase()); continue; }
            if k == "muaf" { s.exempt.push(v.trim().to_lowercase()); continue; }
            let n: u32 = v.trim().parse().unwrap_or(0);
            match k.trim() {
                "acik_tema" => s.light = n == 1, "ustte" => s.top = n == 1,
                "yenileme_ms" => s.ms = n.clamp(500, 5000), "bos_sorma" => s.skip_clean = n == 1,
                "sayfa" => s.page = if n == 6 { 0 } else { n.min(9) as u8 }, "gorunum" => s.view = n.min(2) as u8, "ram_alarmi" => s.alarm = n.min(99), "arka_planda_kal" => s.tray = n == 1, "tepsi_soylendi" => s.told = n == 1, "donma_korumasi" => s.guard = n == 1, "animasyon" => s.motion = n == 1, "hizli_arama" => s.find = n == 1, "uyut" => s.sleep = n == 1, "uyut_dakika" => s.sleep_min = n.clamp(1, 240), "pano_gecmisi" => s.clip = n == 1, "acma_kisayolu" => s.key = n == 1, _ => {}
            }
        }
        s
    }
    pub fn save(&self) { self.save_to(&file()); }
    pub fn save_to(&self, f: &std::path::Path) {
        let mut o = format!(
            "acik_tema={}\nustte={}\nyenileme_ms={}\nbos_sorma={}\nsayfa={}\ngorunum={}\nram_alarmi={}\narka_planda_kal={}\ntepsi_soylendi={}\ndonma_korumasi={}\nanimasyon={}\n",
            self.light as u8, self.top as u8, self.ms, self.skip_clean as u8, self.page, self.view, self.alarm, self.tray as u8, self.told as u8, self.guard as u8, self.motion as u8);
        o += &format!("acma_kisayolu={}\n", self.key as u8);
        o += &format!("hizli_arama={}\npano_gecmisi={}\nuyut={}\nuyut_dakika={}\n", self.find as u8, self.clip as u8, self.sleep as u8, self.sleep_min);
        for e in &self.sleeps { o += &format!("uyuyan={e}\n"); }
        for e in &self.exempt { o += &format!("muaf={e}\n"); }
        for (e, m) in &self.caps { o += &format!("sinir:{e}={m}\n"); }
        for l in &self.nets { o += &l.text(); }
        for (i, m) in self.modes.iter().enumerate() { if !m.is_empty() { o += &format!("mod:{i}={}\n", m.join("|")); } }
        if let Some((i, l)) = &self.mode_on { o += &format!("mod_acik={i}|{}\n", l.join("|")); }
        let _ = std::fs::write(f, o);
    }
}
