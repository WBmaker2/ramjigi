//! 새 버전 확인과 업데이트.
//!
//! 네트워크 기능이 상주 프로그램의 메모리를 차지하지 않도록, 확인할 때만
//! 별도 프로세스(`RamJigi.exe --check-update`)로 잠깐 실행됩니다.

use crate::sys::wide;
use ramjigi_core::{parse_version, version_from_release_url, Version};
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const HOST: &str = "github.com";
const REPO: &str = "/WBmaker2/ramjigi";
const TITLE: &str = "램지기 업데이트";
/// 설치 파일은 1MB도 되지 않습니다. 비정상적으로 큰 응답은 받지 않습니다.
const MAX_DOWNLOAD: usize = 50 * 1024 * 1024;

pub const CHECK_ARG: &str = "--check-update";

/// 프로그램을 시작할 때 한 번, 별도 프로세스로 새 버전을 확인합니다.
pub fn check_in_background() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg(CHECK_ARG).creation_flags(CREATE_NO_WINDOW).spawn();
    }
}

/// `--check-update` 프로세스의 본체.
pub fn run() {
    let Some(current) = parse_version(env!("CARGO_PKG_VERSION")) else { return };
    let Some(latest) = latest_version() else { return };
    if latest <= current {
        return;
    }
    let question = format!(
        "최신 업데이트가 있습니다. 업데이트 하시겠습니까?\n\n현재 버전 {current} → 최신 버전 {latest}"
    );
    if message(&question, MB_YESNO | MB_ICONINFORMATION) != IDYES {
        return;
    }
    let started = download(latest).is_some_and(|setup| {
        // 이 프로세스가 끝나야 실행 파일이 교체되므로, 설치를 시작하고 바로 종료합니다.
        Command::new(setup).args(["/S", "/RELAUNCH"]).spawn().is_ok()
    });
    if !started {
        message(
            "업데이트를 내려받지 못했습니다.\n인터넷 연결을 확인하고 램지기를 다시 실행해 주세요.",
            MB_OK | MB_ICONWARNING,
        );
    }
}

fn message(text: &str, style: u32) -> i32 {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            wide(TITLE).as_ptr(),
            style | MB_SETFOREGROUND | MB_TOPMOST,
        )
    }
}

/// GitHub의 최신 릴리스 주소가 어디로 연결되는지만 봅니다.
/// 로그인 직후에는 네트워크가 늦게 연결될 수 있어 몇 번 더 시도합니다.
fn latest_version() -> Option<Version> {
    for wait in [0, 15, 30, 60] {
        std::thread::sleep(Duration::from_secs(wait));
        if let Some(r) = Response::get(&format!("{REPO}/releases/latest"), false) {
            // 연결은 됐지만 릴리스가 없으면 다시 시도하지 않습니다.
            return version_from_release_url(&r.location()?);
        }
    }
    None
}

fn download(v: Version) -> Option<PathBuf> {
    let name = format!("RamJigi-Setup-{v}.exe");
    let r = Response::get(&format!("{REPO}/releases/download/v{v}/{name}"), true)?;
    if r.status() != 200 {
        return None;
    }
    let data = r.body()?;
    if !data.starts_with(b"MZ") {
        return None;
    }
    let dir = std::env::temp_dir().join("RamJigi-Update");
    std::fs::create_dir_all(&dir).ok()?;
    write_file(&dir.join(name), &data)
}

fn write_file(path: &Path, data: &[u8]) -> Option<PathBuf> {
    let mut f = std::fs::File::create(path).ok()?;
    f.write_all(data).ok()?;
    f.sync_all().ok()?;
    Some(path.to_path_buf())
}

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Option<Handle> {
        (!h.is_null()).then_some(Handle(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

/// HTTPS 응답. 필드는 선언 순서대로 닫힙니다.
struct Response {
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

impl Response {
    fn get(path: &str, follow_redirects: bool) -> Option<Response> {
        unsafe {
            let session = Handle::new(WinHttpOpen(
                wide("RamJigi").as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ))?;
            WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000);
            let host = wide(HOST);
            let connection =
                Handle::new(WinHttpConnect(session.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0))?;
            let request = Handle::new(WinHttpOpenRequest(
                connection.0,
                wide("GET").as_ptr(),
                wide(path).as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            if !follow_redirects {
                let off = WINHTTP_DISABLE_REDIRECTS;
                let p = &off as *const u32 as *const c_void;
                if WinHttpSetOption(request.0, WINHTTP_OPTION_DISABLE_FEATURE, p, 4) == 0 {
                    return None;
                }
            }
            let ok = WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) != 0
                && WinHttpReceiveResponse(request.0, null_mut()) != 0;
            ok.then_some(Response { request, _connection: connection, _session: session })
        }
    }

    fn number(&self, header: u32) -> Option<u32> {
        let (mut v, mut size) = (0u32, 4u32);
        let ok = unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                header | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                &mut v as *mut u32 as *mut c_void,
                &mut size,
                null_mut(),
            )
        };
        (ok != 0).then_some(v)
    }

    fn status(&self) -> u32 {
        self.number(WINHTTP_QUERY_STATUS_CODE).unwrap_or(0)
    }

    fn location(&self) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let ok = unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                buf.as_mut_ptr() as *mut c_void,
                &mut size,
                null_mut(),
            )
        };
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..size as usize / 2]))
    }

    /// 본문 전체. 중간에 끊겼거나 길이가 맞지 않으면 None.
    fn body(&self) -> Option<Vec<u8>> {
        let expected = self.number(WINHTTP_QUERY_CONTENT_LENGTH)? as usize;
        let mut data = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let mut n = 0;
            let ok = unsafe {
                WinHttpReadData(self.request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut n)
            };
            if ok == 0 || data.len() > MAX_DOWNLOAD {
                return None;
            }
            if n == 0 {
                return (data.len() == expected).then_some(data);
            }
            data.extend_from_slice(&chunk[..n as usize]);
        }
    }
}
