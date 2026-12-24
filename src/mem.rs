//! Bellek denetimi: boşaltma, sınır koyma, sızıntı takibi.
use crate::lang::tl;
use crate::nt::*;
use crate::sampler::Key;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;

#[link(name = "ntdll")]
extern "system" { fn NtSetSystemInformation(class: u32, buf: *mut c_void, len: u32) -> i32; }

pub fn avail() -> u64 {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { let _ = GlobalMemoryStatusEx(&mut m); }
    m.ullAvailPhys
}

/// Süreçlerin o an kullanmadığı sayfaları bırakır. Hiçbir şey kapanmaz; gereken sayfa geri yüklenir.
pub fn trim(ids: &[Key]) -> (u32, u64) {
    let before = avail();
    let mut n = 0;
    for &(pid, ct) in ids {
        let Ok(h) = open(pid, PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION) else { continue };
        if create_time(h.0) != Some(ct) { continue; }
        if unsafe { EmptyWorkingSet(h.0) }.is_ok() { n += 1; }
    }
    std::thread::sleep(std::time::Duration::from_millis(400));
    (n, avail().saturating_sub(before))
}

/// Nabız'ın kendi boş yığınını ve kullanmadığı sayfalarını geri verir.
pub fn shrink_self() { unsafe { if let Ok(h) = GetProcessHeap() { HeapCompact(h, HEAP_FLAGS(0)); } let _ = EmptyWorkingSet(GetCurrentProcess()); } }

/// Bekleme listesini (dosya önbelleği) boşaltır. Yönetici ister.
pub fn purge_standby() -> bool {
    unsafe {
        let mut t = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut t).is_err() { return false; }
        let t = H(t);
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(None, windows::core::w!("SeProfileSingleProcessPrivilege"), &mut luid).is_err() { return false; }
        let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        let _ = AdjustTokenPrivileges(t.0, false, Some(&tp), 0, None, None);
        let mut cmd = 4i32; // MemoryPurgeStandbyList
        NtSetSystemInformation(80, &mut cmd as *mut _ as _, 4) == 0
    }
}

/// Bir sürecin fiziksel RAM'de tutabileceği üst sınır. `None` sınırı kaldırır.
pub fn cap(key: Key, mb: Option<u32>) -> Result<(), String> {
    let h = open(key.0, PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION).map_err(|e| err_text(&e))?;
    if create_time(h.0) != Some(key.1) { return Err(tl("süreç artık yok", "the process is gone").into()); }
    let (max, fl) = match mb {
        Some(m) => ((m.max(32) as usize) << 20, QUOTA_LIMITS_HARDWS_MIN_DISABLE.0 | QUOTA_LIMITS_HARDWS_MAX_ENABLE.0),
        None => (1413120, QUOTA_LIMITS_HARDWS_MIN_DISABLE.0 | QUOTA_LIMITS_HARDWS_MAX_DISABLE.0),
    };
    unsafe { SetProcessWorkingSetSizeEx(h.0, 204800, max, SETPROCESSWORKINGSETSIZEEX_FLAGS(fl)) }.map_err(|e| err_text(&e))
}

use windows::Win32::System::Memory::SETPROCESSWORKINGSETSIZEEX_FLAGS;

/// Belleği dakikalar boyunca hiç inmeden büyüyen süreçleri yakalar.
pub struct Leaks { hist: HashMap<Key, Vec<u64>>, last: Option<Instant> }
const STEP: u64 = 15;
impl Leaks {
    pub fn new() -> Self { Leaks { hist: HashMap::new(), last: None } }
    pub fn feed(&mut self, procs: impl Iterator<Item = (Key, u64)>) {
        if self.last.is_some_and(|l| l.elapsed().as_secs() < STEP) { return; }
        self.last = Some(Instant::now());
        let mut old = std::mem::take(&mut self.hist);
        for (k, m) in procs {
            let mut v = old.remove(&k).unwrap_or_default();
            if v.len() >= 40 { v.remove(0); }
            v.push(m);
            self.hist.insert(k, v);
        }
    }
    /// (büyüme, saniye)
    pub fn growth(&self, k: &Key) -> Option<(u64, u64)> { grow(self.hist.get(k)?) }
}
fn grow(v: &[u64]) -> Option<(u64, u64)> {
    if v.len() < 12 { return None; }
    let (a, b) = (v[0], *v.last()?);
    let ups = v.windows(2).filter(|w| w[1] >= w[0]).count();
    let rising = v[v.len() / 2] > a && b > v[v.len() / 2];
    let g = b.saturating_sub(a);
    (g > 100 << 20 && g > a / 4 && rising && ups * 100 >= (v.len() - 1) * 85).then_some((g, (v.len() as u64 - 1) * STEP))
}

#[cfg(test)]
mod tests {
    use super::grow;
    const M: u64 = 1 << 20;
    #[test] fn sizinti_yakalanir() { let v: Vec<u64> = (0..20).map(|i| (200 + i * 20) * M).collect(); assert_eq!(grow(&v), Some((380 * M, 285))); }
    #[test] fn dalgalanma_sizinti_degil() { let v: Vec<u64> = (0..20).map(|i| (200 + (i % 2) * 300) * M).collect(); assert_eq!(grow(&v), None); }
    #[test] fn sinir_ve_bosaltma_gercek_surecte() {
        // 200 MB tutan ayrı bir süreç aç, boşalt, sonra 64 MB sınır koyup belleği yeniden kullandır.
        use std::io::{BufRead, Write};
        let mut c = std::process::Command::new("powershell").args(["-NoProfile", "-Command", "$b=New-Object byte[] 200MB; function T { for($i=0;$i -lt $b.Length;$i+=4096){$b[$i]=1} }; T; 'hazir'; [void][Console]::ReadLine(); T; 'tamam'; [void][Console]::ReadLine()"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut o = std::io::BufReader::new(c.stdout.take().unwrap()); let mut l = String::new(); o.read_line(&mut l).unwrap();
        let k = (c.id(), super::create_time(super::open(c.id(), super::PROCESS_QUERY_LIMITED_INFORMATION).unwrap().0).unwrap());
        let ws = || { let mut m = super::PROCESS_MEMORY_COUNTERS::default(); let h = super::open(k.0, super::PROCESS_QUERY_LIMITED_INFORMATION).unwrap(); unsafe { super::GetProcessMemoryInfo(h.0, &mut m, std::mem::size_of_val(&m) as u32).unwrap(); } m.WorkingSetSize as u64 / M };
        let a = ws(); let n = super::trim(&[k]).0; let b = ws();
        let r = super::cap(k, Some(64)); writeln!(c.stdin.as_mut().unwrap()).unwrap(); l.clear(); o.read_line(&mut l).unwrap(); let d = ws();
        let u = super::cap(k, None); let _ = c.kill(); let _ = c.wait();
        assert!(a > 200 && n == 1 && b < a / 2, "boşaltma: {a} -> {b}"); assert!(r.is_ok() && d <= 65, "sınır: {d} MB {r:?}"); assert!(u.is_ok(), "{u:?}");
    }
    #[test] fn tek_sicrama_sizinti_degil() { let mut v = vec![200 * M; 20]; for x in &mut v[1..] { *x = 900 * M; } assert_eq!(grow(&v), None); }
}
