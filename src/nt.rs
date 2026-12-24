//! Windows çekirdek çağrıları ve küçük yardımcılar.
use std::ffi::c_void;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;

#[link(name = "ntdll")]
extern "system" {
    pub fn NtQuerySystemInformation(class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
    pub fn NtQueryInformationProcess(h: HANDLE, class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
    pub fn NtQueryInformationFile(h: HANDLE, iosb: *mut [usize; 2], buf: *mut c_void, len: u32, class: u32) -> i32;
    pub fn NtSuspendProcess(h: HANDLE) -> i32;
    pub fn NtResumeProcess(h: HANDLE) -> i32;
}

pub const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;

#[repr(C)]
pub struct UStr { pub len: u16, pub max: u16, pub buf: *const u16 }
impl UStr {
    /// Yalnızca tampon hâlâ canlıyken çağrılmalı.
    pub unsafe fn get(&self) -> String {
        if self.buf.is_null() || self.len == 0 { return String::new(); }
        String::from_utf16_lossy(std::slice::from_raw_parts(self.buf, self.len as usize / 2))
    }
}

#[repr(C)]
pub struct Spi {
    pub next: u32, pub nthreads: u32, pub ws_private: i64, pub hard_faults: u32, pub thr_hw: u32,
    pub cycles: u64, pub create: i64, pub user: i64, pub kernel: i64, pub name: UStr,
    pub base_prio: i32, pub pid: usize, pub ppid: usize, pub handles: u32, pub session: u32,
    pub key: usize, pub peak_virt: usize, pub virt: usize, pub faults: u32, pub peak_ws: usize,
    pub ws: usize, pub q1: usize, pub q2: usize, pub q3: usize, pub q4: usize,
    pub pagefile: usize, pub peak_pagefile: usize, pub private: usize,
    pub rops: i64, pub wops: i64, pub oops: i64, pub rb: i64, pub wb: i64, pub ob: i64,
}
#[repr(C)]
pub struct Sti {
    pub kernel: i64, pub user: i64, pub create: i64, pub wait: u32, pub start: usize,
    pub cpid: usize, pub ctid: usize, pub prio: i32, pub base: i32, pub cs: u32,
    pub state: u32, pub reason: u32,
}
const _: () = assert!(std::mem::size_of::<Spi>() == 256);
const _: () = assert!(std::mem::size_of::<Sti>() == 80);

/// Boyutu bilinmeyen sistem bilgisini, tampon yetene kadar büyüterek okur.
pub fn query_system(class: u32, buf: &mut Vec<u64>) -> bool {
    static HINT: [std::sync::atomic::AtomicUsize; 128] = [const { std::sync::atomic::AtomicUsize::new(64 * 1024) }; 128];
    let hint = &HINT[class as usize % 128];
    if buf.is_empty() { buf.resize(hint.load(std::sync::atomic::Ordering::Relaxed), 0); }
    for _ in 0..12 {
        let mut need = 0u32;
        let len = (buf.len() * 8) as u32;
        let s = unsafe { NtQuerySystemInformation(class, buf.as_mut_ptr() as _, len, &mut need) };
        if s == 0 { return true; }
        if s != STATUS_INFO_LENGTH_MISMATCH { return false; }
        let n = (need as usize).max(buf.len() * 8) + 128 * 1024;
        *buf = Vec::new();
        buf.resize(n / 8 + 1, 0);
        hint.store(buf.len(), std::sync::atomic::Ordering::Relaxed);
    }
    false
}

/// Kapsam bitince kendini kapatan tutamaç.
pub struct H(pub HANDLE);
impl Drop for H { fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } } }

pub fn open(pid: u32, acc: PROCESS_ACCESS_RIGHTS) -> windows::core::Result<H> {
    unsafe { OpenProcess(acc, false, pid).map(H) }
}

pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }
pub fn pw(v: &[u16]) -> PCWSTR { PCWSTR(v.as_ptr()) }
pub fn from_wide(v: &[u16]) -> String {
    let n = v.iter().position(|&c| c == 0).unwrap_or(v.len());
    String::from_utf16_lossy(&v[..n])
}
pub unsafe fn from_pw(p: PWSTR) -> String {
    if p.is_null() { String::new() } else { p.to_string().unwrap_or_default() }
}

pub fn ft(f: &FILETIME) -> i64 { ((f.dwHighDateTime as i64) << 32) | f.dwLowDateTime as i64 }

/// Sürecin açılış zamanı. PID'ler yeniden kullanıldığı için kimlik her zaman (pid, açılış) çiftidir.
pub fn create_time(h: HANDLE) -> Option<i64> {
    let (mut a, mut b, mut c, mut d) = Default::default();
    unsafe { GetProcessTimes(h, &mut a, &mut b, &mut c, &mut d).ok()?; }
    Some(ft(&a))
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut t = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t).is_err() { return false; }
        let t = H(t);
        let mut e = TOKEN_ELEVATION::default();
        let mut n = 0;
        GetTokenInformation(t.0, TokenElevation, Some(&mut e as *mut _ as _), 4, &mut n).is_ok() && e.TokenIsElevated != 0
    }
}

/// Yöneticiyken diğer kullanıcıların süreçlerini de okuyabilmek için.
pub fn enable_debug_privilege() {
    unsafe {
        let mut t = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut t).is_err() { return; }
        let t = H(t);
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(None, windows::core::w!("SeDebugPrivilege"), &mut luid).is_ok() {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            let _ = AdjustTokenPrivileges(t.0, false, Some(&tp), 0, None, None);
        }
    }
}

pub fn err_text(e: &windows::core::Error) -> String {
    let m = e.message();
    let m = m.trim().trim_end_matches('.');
    if m.is_empty() { lf!("hata kodu 0x{:08X}", "error code 0x{:08X}", e.code().0) } else { m.to_string() }
}
