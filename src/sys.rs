//! 메모리 측정, 최적화, 설정 저장 등 윈도우 API 묶음.

use ramjigi_core::{clamp_threshold, is_closable, top_apps, AppUsage, Settler, THRESHOLD_DEFAULT};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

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

/// 실행 중인 프로세스 하나.
pub struct Proc {
    pub pid: u32,
    pub created: i64,
    /// 누적 CPU 사용 시간 (100ns 단위).
    pub cpu: i64,
    /// 작업 관리자의 "메모리" 열과 같은 개인 작업 집합.
    pub bytes: u64,
    pub exe: String,
}

pub fn foreground_pid() -> u32 {
    let mut pid = 0;
    unsafe {
        let w = GetForegroundWindow();
        if !w.is_null() {
            GetWindowThreadProcessId(w, &mut pid);
        }
    }
    pid
}

/// 최적화 결과(바이트).
pub struct Outcome {
    /// 최적화하기 직전의 사용 가능 메모리.
    pub before: u64,
    pub freed: u64,
}

/// 이보다 작은 프로세스는 비워도 얻는 것이 거의 없어 건너뜁니다.
pub const MIN_TRIM_BYTES: u64 = 10 * 1024 * 1024;

/// 주어진 프로세스들이 메모리를 윈도우에 돌려주게 합니다.
/// 프로그램을 종료하지 않으며, 다시 필요한 부분은 윈도우가 알아서 불러옵니다.
pub fn optimize(pids: &[u32]) -> Outcome {
    let before = Mem::read();
    for &pid in pids {
        unsafe {
            // 권한이 없는 시스템 프로세스는 열리지 않으므로 자연스럽게 제외됩니다.
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, 0, pid);
            if !h.is_null() {
                K32EmptyWorkingSet(h);
                CloseHandle(h);
            }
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

/// 실행 중인 모든 프로세스. 한 번의 호출로 시스템 프로세스까지 읽습니다.
pub fn processes() -> Vec<Proc> {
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

    let mut list: Vec<Proc> = Vec::with_capacity(256);
    let mut any_private = false;
    let mut offset = 0;
    while offset + HEADER <= len {
        let p = unsafe { &*(base.add(offset) as *const SYSTEM_PROCESS_INFORMATION) };
        // 공개 문서에는 예약 영역으로 표시되지만, 윈도우 비스타부터 다음과 같습니다.
        // 0: 개인 작업 집합, 24: 시작 시각, 32: 사용자 CPU 시간, 40: 커널 CPU 시간
        let field = |at: usize| i64::from_ne_bytes(p.Reserved1[at..at + 8].try_into().unwrap());
        let private = field(0) as u64;
        if !p.UniqueProcessId.is_null() && !p.ImageName.Buffer.is_null() {
            let chars = p.ImageName.Length as usize / 2;
            let name = unsafe { std::slice::from_raw_parts(p.ImageName.Buffer, chars) };
            any_private |= private > 0;
            list.push(Proc {
                pid: p.UniqueProcessId as usize as u32,
                created: field(24),
                cpu: field(32) + field(40),
                bytes: if any_private { private } else { p.WorkingSetSize as u64 },
                exe: String::from_utf16_lossy(name),
            });
        }
        if p.NextEntryOffset == 0 {
            break;
        }
        offset += p.NextEntryOffset as usize;
    }
    list
}

/// 작업 표시줄에 보일 만한 창과 그 프로세스 번호.
fn app_windows() -> Vec<(HWND, u32)> {
    unsafe extern "system" fn each(w: HWND, out: LPARAM) -> i32 {
        let out = &mut *(out as *mut Vec<(HWND, u32)>);
        let tool = GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0;
        if IsWindowVisible(w) != 0 && !tool && GetWindowTextLengthW(w) > 0 {
            // 화면에 없는데 "보임"으로 표시되는 스토어 앱의 숨은 창을 거릅니다.
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(w, DWMWA_CLOAKED as _, &mut cloaked as *mut u32 as *mut _, 4);
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            if cloaked == 0 && pid != 0 {
                out.push((w, pid));
            }
        }
        1
    }
    let mut out = Vec::new();
    unsafe {
        EnumWindows(Some(each), &mut out as *mut Vec<(HWND, u32)> as LPARAM);
    }
    out
}

/// 사용자가 직접 끌 수 있는(창이 열려 있는) 앱 가운데 메모리를 많이 쓰는 5개.
pub fn heavy_apps(list: &[Proc]) -> Vec<AppUsage> {
    let windows = app_windows();
    let mut open: Vec<&str> = list
        .iter()
        .filter(|p| is_closable(&p.exe) && windows.iter().any(|w| w.1 == p.pid))
        .map(|p| p.exe.as_str())
        .collect();
    open.dedup();
    top_apps(
        list.iter()
            .filter(|p| open.iter().any(|o| o.eq_ignore_ascii_case(&p.exe)))
            .map(|p| (p.exe.as_str(), p.bytes)),
    )
}

fn windows_of(exe: &str) -> Vec<HWND> {
    let list = processes();
    let same = |pid| list.iter().any(|p| p.pid == pid && p.exe.eq_ignore_ascii_case(exe));
    app_windows().into_iter().filter(|w| same(w.1)).map(|w| w.0).collect()
}

/// 앱의 창마다 닫기(X)를 누른 것과 같은 요청을 보냅니다. 강제로 끝내지 않습니다.
/// 하나라도 전달되면 true. 관리자 권한으로 실행된 앱에는 보낼 수 없습니다.
pub fn request_close(exe: &str) -> bool {
    windows_of(exe).into_iter().fold(false, |sent, w| {
        let ok = unsafe { PostMessageW(w, WM_CLOSE, 0, 0) } != 0;
        sent || ok
    })
}

pub enum CloseState {
    Closed,
    WindowOpen,
    /// 창은 닫혔지만 트레이 등에서 계속 실행 중.
    Background,
}

pub fn close_state(exe: &str) -> CloseState {
    if !processes().iter().any(|p| p.exe.eq_ignore_ascii_case(exe)) {
        CloseState::Closed
    } else if !windows_of(exe).is_empty() {
        CloseState::WindowOpen
    } else {
        CloseState::Background
    }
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
    /// 과부하가 이어질 때 알림을 띄울지.
    pub warn: bool,
    /// "닫아도 트레이에 남아 있다"는 안내를 이미 보여줬는지.
    pub tray_hint_shown: bool,
}

impl Settings {
    pub fn load() -> Settings {
        Settings {
            auto: read_dword("Auto").unwrap_or(1) != 0,
            threshold: clamp_threshold(read_dword("Threshold").unwrap_or(THRESHOLD_DEFAULT)),
            warn: read_dword("Warn").unwrap_or(1) != 0,
            tray_hint_shown: read_dword("TrayHintShown").unwrap_or(0) != 0,
        }
    }
    pub fn save(&self) {
        write_dword("Auto", self.auto as u32);
        write_dword("Threshold", self.threshold);
        write_dword("Warn", self.warn as u32);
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
