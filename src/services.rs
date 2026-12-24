//! Windows hizmetleri, başlangıç programları ve ağ bağlantıları.
use crate::lang::tl;
use crate::nt::*;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Services::*;

struct Sc(SC_HANDLE);
impl Drop for Sc { fn drop(&mut self) { unsafe { let _ = CloseServiceHandle(self.0); } } }

#[derive(Clone)]
pub struct Svc { pub name: String, pub disp: String, pub state: u32, pub pid: u32, pub start: u32, pub can_stop: bool }
impl Svc {
    pub fn state_text(&self) -> &'static str { match self.state { 1 => tl("Durdu", "Stopped"), 2 => tl("Başlıyor", "Starting"), 3 => tl("Duruyor", "Stopping"), 4 => tl("Çalışıyor", "Running"), 5 => tl("Devam ediyor", "Resuming"), 6 => tl("Duraklıyor", "Pausing"), _ => tl("Duraklatıldı", "Paused") } }
    pub fn start_text(&self) -> &'static str { match self.start { 2 => tl("Otomatik", "Automatic"), 3 => tl("Elle", "Manual"), 4 => tl("Devre dışı", "Disabled"), 0 | 1 => tl("Sistem", "System"), _ => "—" } }
}

pub fn list(with_config: bool) -> Vec<Svc> {
    let mut out = vec![];
    unsafe {
        let Ok(m) = OpenSCManagerW(None, None, SC_MANAGER_ENUMERATE_SERVICE) else { return out };
        let m = Sc(m);
        let mut buf = vec![0u64; 32 * 1024];
        let mut resume = 0u32;
        loop {
            let (mut need, mut n) = (0u32, 0u32);
            let b = std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8);
            let r = EnumServicesStatusExW(m.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, Some(b), &mut need, &mut n, Some(&mut resume), None);
            for s in std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, n as usize) {
                let mut start = 99;
                if with_config {
                    if let Ok(h) = OpenServiceW(m.0, PCWSTR(s.lpServiceName.0), SERVICE_QUERY_CONFIG) {
                        let h = Sc(h);
                        let mut c = [0u64; 1024];
                        let mut nn = 0;
                        if QueryServiceConfigW(h.0, Some(c.as_mut_ptr() as _), 8192, &mut nn).is_ok() { start = (*(c.as_ptr() as *const QUERY_SERVICE_CONFIGW)).dwStartType.0; }
                    }
                }
                let st = &s.ServiceStatusProcess;
                out.push(Svc { name: from_pw(s.lpServiceName), disp: from_pw(s.lpDisplayName), state: st.dwCurrentState.0, pid: st.dwProcessId, start, can_stop: st.dwControlsAccepted & 1 != 0 });
            }
            match r { Err(e) if e.code() == ERROR_MORE_DATA.to_hresult() && n > 0 => continue, _ => break }
        }
    }
    out
}

/// Bu hizmet durursa birlikte duracak çalışan hizmetler: (ad, görünen ad)
pub fn dependents(name: &str) -> Vec<(String, String)> {
    unsafe {
        let Ok(m) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else { return vec![] };
        let m = Sc(m);
        let Ok(h) = OpenServiceW(m.0, pw(&wide(name)), SERVICE_ENUMERATE_DEPENDENTS) else { return vec![] };
        let h = Sc(h);
        let mut b = vec![0u64; 8192];
        let (mut need, mut n) = (0, 0);
        if EnumDependentServicesW(h.0, SERVICE_ACTIVE, Some(b.as_mut_ptr() as _), 65536, &mut need, &mut n).is_err() { return vec![]; }
        std::slice::from_raw_parts(b.as_ptr() as *const ENUM_SERVICE_STATUSW, n as usize).iter().map(|s| (from_pw(s.lpServiceName), from_pw(s.lpDisplayName))).collect()
    }
}

unsafe fn wait_state(h: SC_HANDLE, want: SERVICE_STATUS_CURRENT_STATE) -> bool {
    for _ in 0..80 {
        let mut s = SERVICE_STATUS::default();
        if QueryServiceStatus(h, &mut s).is_err() { return false; }
        if s.dwCurrentState == want { return true; }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    false
}
fn stop(m: &Sc, name: &str) -> windows::core::Result<()> {
    unsafe {
        let h = Sc(OpenServiceW(m.0, pw(&wide(name)), SERVICE_STOP | SERVICE_QUERY_STATUS)?);
        let mut s = SERVICE_STATUS::default();
        QueryServiceStatus(h.0, &mut s)?;
        if s.dwCurrentState == SERVICE_STOPPED { return Ok(()); }
        ControlService(h.0, SERVICE_CONTROL_STOP, &mut s)?;
        if wait_state(h.0, SERVICE_STOPPED) { Ok(()) } else { Err(ERROR_SERVICE_REQUEST_TIMEOUT.into()) }
    }
}
fn start(m: &Sc, name: &str) -> windows::core::Result<()> {
    unsafe {
        let h = Sc(OpenServiceW(m.0, pw(&wide(name)), SERVICE_START | SERVICE_QUERY_STATUS)?);
        StartServiceW(h.0, None)?;
        if wait_state(h.0, SERVICE_RUNNING) { Ok(()) } else { Err(ERROR_SERVICE_REQUEST_TIMEOUT.into()) }
    }
}
/// op: "baslat" | "durdur" | "yenile"
pub fn control(op: &str, name: &str) -> windows::core::Result<()> {
    let m = Sc(unsafe { OpenSCManagerW(None, None, SC_MANAGER_CONNECT)? });
    if op == "baslat" { return start(&m, name); }
    let deps = dependents(name);
    for d in &deps { stop(&m, &d.0)?; }
    stop(&m, name)?;
    if op == "yenile" { start(&m, name)?; for d in deps.iter().rev() { start(&m, &d.0)?; } }
    Ok(())
}

#[derive(Clone)]
pub struct Startup { pub name: String, pub cmd: String, pub machine: bool, pub kind: u8, pub enabled: bool }
impl Startup {
    pub fn source(&self) -> &'static str { match (self.machine, self.kind) { (_, 2) => tl("Başlangıç klasörü", "Startup folder"), (true, _) => tl("Tüm kullanıcılar", "All users"), _ => tl("Bu kullanıcı", "This user") } }
}
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN32: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\";
fn hive(m: bool) -> HKEY { if m { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER } }
fn sub(kind: u8) -> &'static str { ["Run", "Run32", "StartupFolder"][kind.min(2) as usize] }

fn values(h: HKEY, path: &str) -> Vec<(String, Vec<u8>)> {
    let mut v = vec![];
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(h, pw(&wide(path)), None, KEY_READ, &mut k) != ERROR_SUCCESS { return v; }
        for i in 0.. {
            let mut n = [0u16; 1024];
            let mut nl = 1024u32;
            let mut d = vec![0u8; 8192];
            let mut dl = 8192u32;
            let r = RegEnumValueW(k, i, Some(PWSTR(n.as_mut_ptr())), &mut nl, None, None, Some(d.as_mut_ptr()), Some(&mut dl));
            if r == ERROR_MORE_DATA { continue; }
            if r != ERROR_SUCCESS { break; }
            d.truncate(dl as usize);
            v.push((String::from_utf16_lossy(&n[..nl as usize]), d));
        }
        let _ = RegCloseKey(k);
    }
    v
}
pub fn startup_list() -> Vec<Startup> {
    let mut out = vec![];
    for (m, kind, path) in [(false, 0u8, RUN), (true, 0, RUN), (true, 1, RUN32)] {
        let ap = values(hive(m), &format!("{APPROVED}{}", sub(kind)));
        for (name, d) in values(hive(m), path) {
            if name.is_empty() { continue; }
            let w: Vec<u16> = d.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let enabled = ap.iter().find(|a| a.0 == name).map(|a| a.1.first().is_none_or(|b| b & 1 == 0)).unwrap_or(true);
            out.push(Startup { name, cmd: from_wide(&w), machine: m, kind, enabled });
        }
    }
    for (m, var) in [(false, "APPDATA"), (true, "ProgramData")] {
        let Ok(b) = std::env::var(var) else { continue };
        let ap = values(hive(m), &format!("{APPROVED}StartupFolder"));
        for e in std::fs::read_dir(format!("{b}\\Microsoft\\Windows\\Start Menu\\Programs\\Startup")).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("desktop.ini") { continue; }
            let enabled = ap.iter().find(|a| a.0 == name).map(|a| a.1.first().is_none_or(|b| b & 1 == 0)).unwrap_or(true);
            out.push(Startup { name, cmd: e.path().to_string_lossy().into_owned(), machine: m, kind: 2, enabled });
        }
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}
/// Görev Yöneticisi ile aynı yeri yazar; kayıt silinmez, istenince geri açılır.
pub fn startup_set(machine: bool, kind: u8, name: &str, on: bool) -> windows::core::Result<()> {
    let mut d = [0u8; 12];
    d[0] = if on { 2 } else { 3 };
    if !on {
        let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
        d[4..8].copy_from_slice(&t.dwLowDateTime.to_le_bytes());
        d[8..12].copy_from_slice(&t.dwHighDateTime.to_le_bytes());
    }
    unsafe {
        let mut k = HKEY::default();
        RegCreateKeyExW(hive(machine), pw(&wide(&format!("{APPROVED}{}", sub(kind)))), None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut k, None).ok()?;
        let r = RegSetValueExW(k, pw(&wide(name)), None, REG_BINARY, Some(&d)).ok();
        let _ = RegCloseKey(k);
        r
    }
}

const MENU: [&str; 3] = ["Software\\Classes\\*\\shell\\Nabiz", "Software\\Classes\\Directory\\shell\\Nabiz", "Software\\Classes\\Drive\\shell\\Nabiz"];
pub fn menu_installed() -> bool { !values(HKEY_CURRENT_USER, MENU[0]).is_empty() }
/// Dosya Gezgini sağ tık menüsü (yalnız bu kullanıcı).
pub fn menu_set(on: bool) -> windows::core::Result<()> {
    let exe = std::env::current_exe().unwrap_or_default().to_string_lossy().into_owned();
    unsafe {
        for p in MENU {
            if !on { let _ = RegDeleteTreeW(HKEY_CURRENT_USER, pw(&wide(p))); continue; }
            let set = |path: &str, name: PCWSTR, val: &str| {
                let d = wide(val);
                RegSetKeyValueW(HKEY_CURRENT_USER, pw(&wide(path)), name, REG_SZ.0, Some(d.as_ptr() as _), d.len() as u32 * 2).ok()
            };
            set(p, PCWSTR::null(), tl("Nabız: Bunu kim kullanıyor?", "Nabız: Who is using this?"))?;
            set(p, w!("Icon"), &exe)?;
            // Sürücü yolu "E:\" ters bölüyle bittiği için tırnağı bozmasın diye sona nokta eklenir.
            set(&format!("{p}\\command"), PCWSTR::null(), &format!("\"{exe}\" --kilit \"%1\\.\""))?;
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct Conn { pub proto: &'static str, pub local: String, pub lport: u16, pub remote: String, pub state: &'static str, pub pid: u32 }
fn port(p: u32) -> u16 { u16::from_be(p as u16) }
fn v4(a: u32) -> String { std::net::Ipv4Addr::from(a.to_ne_bytes()).to_string() }
fn v6(a: [u8; 16]) -> String { format!("[{}]", std::net::Ipv6Addr::from(a)) }
fn st(s: u32) -> &'static str { match s { 1 => tl("Kapalı", "Off"), 2 => tl("Dinliyor", "Listening"), 3 | 4 => tl("Bağlanıyor", "Connecting"), 5 => tl("Bağlı", "Connected"), 11 => tl("Bekliyor", "Waiting"), _ => tl("Kapanıyor", "Closing") } }

fn table(f: impl Fn(Option<*mut std::ffi::c_void>, &mut u32) -> u32) -> Vec<u64> {
    let mut n = 0u32;
    f(None, &mut n);
    for _ in 0..5 {
        n += 8192;
        let mut b = vec![0u64; n as usize / 8 + 1];
        let r = f(Some(b.as_mut_ptr() as _), &mut n);
        if r == 0 { return b; }
        if r != ERROR_INSUFFICIENT_BUFFER.0 { break; }
    }
    vec![0; 2]
}
pub fn connections() -> Vec<Conn> {
    let mut o = vec![];
    unsafe {
        let b = table(|p, n| GetExtendedTcpTable(p, n, false, 2, TCP_TABLE_OWNER_PID_ALL, 0));
        let t = &*(b.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
        for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
            o.push(Conn { proto: "TCP", lport: port(r.dwLocalPort), local: v4(r.dwLocalAddr), remote: if r.dwState == 2 { String::new() } else { format!("{}:{}", v4(r.dwRemoteAddr), port(r.dwRemotePort)) }, state: st(r.dwState), pid: r.dwOwningPid });
        }
        let b = table(|p, n| GetExtendedTcpTable(p, n, false, 23, TCP_TABLE_OWNER_PID_ALL, 0));
        let t = &*(b.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
        for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
            o.push(Conn { proto: "TCP6", lport: port(r.dwLocalPort), local: v6(r.ucLocalAddr), remote: if r.dwState == 2 { String::new() } else { format!("{}:{}", v6(r.ucRemoteAddr), port(r.dwRemotePort)) }, state: st(r.dwState), pid: r.dwOwningPid });
        }
        let b = table(|p, n| GetExtendedUdpTable(p, n, false, 2, UDP_TABLE_OWNER_PID, 0));
        let t = &*(b.as_ptr() as *const MIB_UDPTABLE_OWNER_PID);
        for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
            o.push(Conn { proto: "UDP", lport: port(r.dwLocalPort), local: v4(r.dwLocalAddr), remote: String::new(), state: tl("Açık", "On"), pid: r.dwOwningPid });
        }
        let b = table(|p, n| GetExtendedUdpTable(p, n, false, 23, UDP_TABLE_OWNER_PID, 0));
        let t = &*(b.as_ptr() as *const MIB_UDP6TABLE_OWNER_PID);
        for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
            o.push(Conn { proto: "UDP6", lport: port(r.dwLocalPort), local: v6(r.ucLocalAddr), remote: String::new(), state: tl("Açık", "On"), pid: r.dwOwningPid });
        }
    }
    o.sort_by_key(|c| (c.state != tl("Dinliyor", "Listening"), c.lport));
    o
}

/// Nabız'ı Windows ile birlikte, penceresiz (saatin yanındaki simgede) başlatır.
pub fn autostart_on() -> bool {
    let exe = std::env::current_exe().unwrap_or_default().to_string_lossy().to_lowercase();
    values(HKEY_CURRENT_USER, RUN).iter().any(|v| v.0 == "Nabiz" && from_wide(&v.1.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).to_lowercase().contains(&exe))
}
pub fn autostart_set(on: bool) -> windows::core::Result<()> {
    let n = wide(crate::setup::tag());
    unsafe {
        if !on { return RegDeleteKeyValueW(HKEY_CURRENT_USER, pw(&wide(RUN)), pw(&n)).ok(); }
        let d = wide(&format!("\"{}\" --tepsi", std::env::current_exe().unwrap_or_default().display()));
        RegSetKeyValueW(HKEY_CURRENT_USER, pw(&wide(RUN)), pw(&n), REG_SZ.0, Some(d.as_ptr() as _), d.len() as u32 * 2).ok()?;
    }
    startup_set(false, 0, crate::setup::tag(), true)
}
