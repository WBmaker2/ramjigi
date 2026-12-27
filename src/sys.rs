//! 메모리 측정, 최적화, 설정 저장 등 윈도우 API 묶음.

use ramjigi_core::{clamp_threshold, top_apps, Settler, THRESHOLD_DEFAULT};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[derive(Clone, Copy, Default)]
pub struct Mem {
    pub percent: u32,
    pub total: u64,
    pub avail: u64,
}

impl Mem {
    pub fn read() -> Mem {
        unsafe {
            let mut m: MEMORYSTATUSEX = zeroed();
            m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut m) == 0 {
                return Mem::default();
            }
            Mem { percent: m.dwMemoryLoad, total: m.ullTotalPhys, avail: m.ullAvailPhys }
        }
    }
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.avail)
    }
}

/// 작업 관리자의 "메모리" 열과 같은 기준(개인 작업 집합)의 자체 사용량.
/// 이 값을 지원하지 않는 이전 윈도우에서는 공유분까지 포함한 전체 작업 집합을 씁니다.
pub fn own_memory() -> u64 {
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS_EX2 = zeroed();
        let ptr = &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS;
        let full = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), ptr, full) != 0 && c.PrivateWorkingSetSize > 0 {
            return c.PrivateWorkingSetSize as u64;
        }
        let basic = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), ptr, basic);
        c.WorkingSetSize as u64
    }
}

pub fn trim_self() {
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

struct Process(HANDLE);

impl Process {
    fn open(pid: u32, access: u32) -> Option<Process> {
        let h = unsafe { OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Process(h))
    }

    /// 실행 파일 경로를 buf에 쓰고 그 부분을 돌려줍니다.
    fn path<'a>(&self, buf: &'a mut [u16]) -> &'a [u16] {
        let mut n = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(self.0, 0, buf.as_mut_ptr(), &mut n) };
        if ok == 0 {
            n = 0;
        }
        &buf[..n as usize]
    }

    fn working_set(&self) -> usize {
        unsafe {
            let mut c: PROCESS_MEMORY_COUNTERS = zeroed();
            let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            K32GetProcessMemoryInfo(self.0, &mut c, size);
            c.WorkingSetSize
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn foreground_path() -> Vec<u16> {
    let mut pid = 0;
    unsafe {
        let w = GetForegroundWindow();
        if !w.is_null() {
            GetWindowThreadProcessId(w, &mut pid);
        }
    }
    if pid == 0 {
        return Vec::new();
    }
    let mut buf = [0u16; 1024];
    Process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)
        .map(|p| p.path(&mut buf).to_vec())
        .unwrap_or_default()
}

/// 최적화 결과(바이트).
pub struct Outcome {
    /// 최적화하기 직전의 사용 가능 메모리.
    pub before: u64,
    pub freed: u64,
}

/// 이보다 작은 프로세스는 비워도 얻는 것이 거의 없어 건너뜁니다.
const MIN_WORKING_SET: usize = 10 * 1024 * 1024;

/// 각 프로세스가 당장 쓰지 않는 메모리를 윈도우에 돌려주게 합니다.
/// 프로그램을 종료하지 않으며, 다시 필요한 부분은 윈도우가 알아서 불러옵니다.
///
/// `spare_foreground`: 지금 쓰고 있는 프로그램(같은 실행 파일 전체)은 건드리지 않습니다.
pub fn optimize(spare_foreground: bool) -> Outcome {
    let spare = if spare_foreground { foreground_path() } else { Vec::new() };
    let before = Mem::read();
    let me = std::process::id();

    let mut pids = vec![0u32; 1024];
    let mut bytes = 0u32;
    loop {
        let cap = (pids.len() * 4) as u32;
        if unsafe { K32EnumProcesses(pids.as_mut_ptr(), cap, &mut bytes) } == 0 {
            return Outcome { before: before.avail, freed: 0 };
        }
        if bytes < cap {
            break;
        }
        let bigger = pids.len() * 2;
        pids.resize(bigger, 0);
    }

    let mut buf = [0u16; 1024];
    for &pid in &pids[..bytes as usize / 4] {
        if pid == 0 || pid == 4 || pid == me {
            continue;
        }
        // 권한이 없는 시스템 프로세스는 열리지 않으므로 자연스럽게 제외됩니다.
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA;
        let Some(p) = Process::open(pid, access) else { continue };
        if p.working_set() < MIN_WORKING_SET {
            continue;
        }
        if !spare.is_empty() && p.path(&mut buf) == spare.as_slice() {
            continue;
        }
        unsafe {
            K32EmptyWorkingSet(p.0);
        }
    }

    // 정리한 메모리는 몇 초에 걸쳐 회수되므로, 수치가 안정될 때까지 지켜봅니다.
    let start = std::time::Instant::now();
    let mut settler = Settler::new(before.avail, before.total);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let now = Mem::read().avail;
        if settler.update(start.elapsed().as_millis() as u64, now) {
            return Outcome { before: before.avail, freed: now.saturating_sub(before.avail) };
        }
    }
}

/// 메모리를 많이 쓰는 앱 목록. 한 번의 호출로 시스템 프로세스까지 모두 읽습니다.
/// 값은 작업 관리자의 "메모리" 열과 같은 개인 작업 집합 기준입니다.
pub fn heavy_apps() -> Vec<(String, u64)> {
    const HEADER: usize = size_of::<SYSTEM_PROCESS_INFORMATION>();
    // 8바이트 정렬을 맞추기 위해 u64로 잡습니다. 함수가 끝나면 바로 해제됩니다.
    let mut buf: Vec<u64> = Vec::new();
    let mut need = 256 * 1024u32;
    let mut filled = false;
    for _ in 0..6 {
        buf = Vec::with_capacity(need as usize / 8);
        let size = (buf.capacity() * 8) as u32;
        let status = unsafe {
            NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr().cast(), size, &mut need)
        };
        if status >= 0 {
            filled = true;
            break;
        }
        // 버퍼가 작으면 필요한 크기를 알려줍니다. 그 사이 늘어날 몫을 더합니다.
        need = need.max(size) + 64 * 1024;
    }
    if !filled {
        return Vec::new();
    }
    let len = (need as usize).min(buf.capacity() * 8);
    let base = buf.as_ptr() as *const u8;

    let mut rows: Vec<(String, u64, u64)> = Vec::new();
    let mut offset = 0;
    while offset + HEADER <= len {
        let p = unsafe { &*(base.add(offset) as *const SYSTEM_PROCESS_INFORMATION) };
        // 공개 문서에는 예약 영역으로 표시되지만, 윈도우 비스타부터 첫 8바이트가
        // 개인 작업 집합 크기(WorkingSetPrivateSize)입니다.
        let private = u64::from_ne_bytes(p.Reserved1[..8].try_into().unwrap());
        if !p.UniqueProcessId.is_null() && !p.ImageName.Buffer.is_null() {
            let chars = p.ImageName.Length as usize / 2;
            let name = unsafe { std::slice::from_raw_parts(p.ImageName.Buffer, chars) };
            rows.push((String::from_utf16_lossy(name), private, p.WorkingSetSize as u64));
        }
        if p.NextEntryOffset == 0 {
            break;
        }
        offset += p.NextEntryOffset as usize;
    }
    let has_private = rows.iter().any(|r| r.1 > 0);
    top_apps(rows.into_iter().map(|(n, private, all)| (n, if has_private { private } else { all })))
}

const APP_KEY: &str = "Software\\RamJigi";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "RamJigi";

fn read_dword(name: &str) -> Option<u32> {
    let mut v = 0u32;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(APP_KEY).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut v as *mut u32 as *mut _,
            &mut size,
        )
    };
    (r == 0).then_some(v)
}

fn write_dword(name: &str, v: u32) {
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(APP_KEY).as_ptr(),
            wide(name).as_ptr(),
            REG_DWORD,
            &v as *const u32 as *const _,
            4,
        );
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    pub auto: bool,
    pub threshold: u32,
    /// "닫아도 트레이에 남아 있다"는 안내를 이미 보여줬는지.
    pub tray_hint_shown: bool,
}

impl Settings {
    pub fn load() -> Settings {
        Settings {
            auto: read_dword("Auto").unwrap_or(1) != 0,
            threshold: clamp_threshold(read_dword("Threshold").unwrap_or(THRESHOLD_DEFAULT)),
            tray_hint_shown: read_dword("TrayHintShown").unwrap_or(0) != 0,
        }
    }
    pub fn save(&self) {
        write_dword("Auto", self.auto as u32);
        write_dword("Threshold", self.threshold);
        write_dword("TrayHintShown", self.tray_hint_shown as u32);
    }
}

pub fn autostart_enabled() -> bool {
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(RUN_VALUE).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            null_mut(),
        ) == 0
    }
}

pub fn set_autostart(on: bool) {
    let (key, name) = (wide(RUN_KEY), wide(RUN_VALUE));
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return };
            let cmd = wide(&format!("\"{}\" --tray", exe.display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                cmd.as_ptr() as *const _,
                (cmd.len() * 2) as u32,
            );
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
        }
    }
}

/// 이미 실행 중이면 false.
pub fn claim_single_instance() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    unsafe {
        // 핸들은 프로그램이 끝날 때까지 일부러 열어 둡니다.
        let h = CreateMutexW(null(), 0, wide("Local\\RamJigi.SingleInstance").as_ptr());
        !(h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS)
    }
}
