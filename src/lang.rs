//! Dil: Windows'un görüntü dili Türkçeyse Türkçe, değilse İngilizce.
use std::sync::OnceLock;

#[link(name = "kernel32")]
extern "system" { fn GetUserDefaultUILanguage() -> u16; }

pub fn en() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    // NABIZ_DIL=en ya da tr, denemek için Windows'un dilinin önüne geçer.
    *E.get_or_init(|| match std::env::var("NABIZ_DIL").as_deref() { Ok("en") => true, Ok("tr") => false, _ => { let k = unsafe { GetUserDefaultUILanguage() }; k & 0x3FF != 0x1F } })
}
pub fn tl(tr: &'static str, eng: &'static str) -> &'static str { if en() { eng } else { tr } }
/// Uygulamanın adı.
pub fn app() -> &'static str { tl("Nabız", "Pulse") }
/// Biçimli yazının iki dildeki hali.
macro_rules! lf { ($t:literal, $e:literal $(, $a:expr)* $(,)?) => { if crate::lang::en() { format!($e $(, $a)*) } else { format!($t $(, $a)*) } } }

const WORDS: [(&str, &str); 31] = [
    ("Süreçler", "Processes"), ("Bellek", "Memory"), ("Performans", "Performance"), ("Başlangıç", "Startup"), ("Hizmetler", "Services"), ("Ağ", "Network"), ("Ayarlar", "Settings"), ("Geçmiş", "History"),
    ("Ocak", "January"), ("Şubat", "February"), ("Mart", "March"), ("Nisan", "April"), ("Mayıs", "May"), ("Haziran", "June"), ("Temmuz", "July"), ("Ağustos", "August"), ("Eylül", "September"), ("Ekim", "October"), ("Kasım", "November"), ("Aralık", "December"),
    ("Pazartesi", "Monday"), ("Salı", "Tuesday"), ("Çarşamba", "Wednesday"), ("Perşembe", "Thursday"), ("Cuma", "Friday"), ("Cumartesi", "Saturday"), ("Pazar", "Sunday"),
    ("Yüksek", "High"), ("Normalin üstü", "Above normal"), ("Normalin altı", "Below normal"), ("Düşük", "Low"),
];
/// Sabit tablolardaki tek sözcükler.
pub fn w(tr: &'static str) -> &'static str { if en() { WORDS.iter().find(|x| x.0 == tr).map_or(tr, |x| x.1) } else { tr } }
