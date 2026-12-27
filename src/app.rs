//! 창, 트레이 아이콘, 사용자 조작 처리.

use crate::canvas::{coverage, Canvas, Rgb};
use crate::sys::{self, wide, Mem, Settings};
use crate::update;
use ramjigi_core::*;
use std::cell::{Cell, RefCell};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "RamJigiWindow";
const TITLE: &str = "램지기";

const WM_TRAY: u32 = WM_APP + 1;
const WM_DONE: u32 = WM_APP + 2;
const WM_SHOW: u32 = WM_APP + 3;
const WM_QUIT_APP: u32 = WM_APP + 4;

const ID_OPTIMIZE: i32 = 101;
const ID_AUTO: i32 = 102;
const ID_MINUS: i32 = 103;
const ID_PLUS: i32 = 104;
const ID_AUTOSTART: i32 = 105;
const ID_OPEN: i32 = 106;
const ID_EXIT: i32 = 107;
const ID_WARN: i32 = 108;
/// 앱 목록의 종료 버튼은 줄마다 201, 202, … 을 씁니다.
const ID_CLOSE_APP: i32 = 201;

const TICK_MS: u32 = 2000;
/// 창이 보일 때 앱 목록을 새로 읽는 간격(측정 횟수 기준, 약 6초).
const APPS_EVERY: u32 = 3;
/// 쉬는 앱을 가려내기 위해 CPU 사용 시간을 재는 간격(약 30초).
const IDLE_EVERY: u32 = 15;

// 화면 크기와 배치 (96dpi 기준)
const W: i32 = 380;
const H: i32 = 624;
/// (id, 접근성 이름, x, y, 너비, 높이)
const BUTTONS: [(i32, &str, i32, i32, i32, i32); 10] = [
    (ID_OPTIMIZE, "지금 최적화", 20, 198, 340, 44),
    (ID_CLOSE_APP, "첫째 앱 종료", 306, 324, 40, 20),
    (ID_CLOSE_APP + 1, "둘째 앱 종료", 306, 348, 40, 20),
    (ID_CLOSE_APP + 2, "셋째 앱 종료", 306, 372, 40, 20),
    (ID_CLOSE_APP + 3, "넷째 앱 종료", 306, 396, 40, 20),
    (ID_CLOSE_APP + 4, "다섯째 앱 종료", 306, 420, 40, 20),
    (ID_AUTO, "자동 최적화", 300, 500, 44, 24),
    (ID_MINUS, "자동 최적화 기준 낮추기", 176, 498, 28, 28),
    (ID_PLUS, "자동 최적화 기준 높이기", 254, 498, 28, 28),
    (ID_AUTOSTART, "윈도우 시작 시 자동 실행", 300, 558, 44, 24),
];

const BG: Rgb = 0x181F2A;
const CARD: Rgb = 0x232C39;
const RAISED: Rgb = 0x364254;
const TEXT: Rgb = 0xF2F5F9;
const MUTED: Rgb = 0xA9B4C3;
const BLUE: Rgb = 0x60CDFF;
const AMBER: Rgb = 0xFFC24B;
const RED: Rgb = 0xFF7A70;
const INK: Rgb = 0x0C1A26;

fn level_color(percent: u32) -> Rgb {
    match percent {
        0..=74 => BLUE,
        75..=89 => AMBER,
        _ => RED,
    }
}

struct Fonts {
    dpi: i32,
    huge: HFONT,
    bold: HFONT,
    body: HFONT,
    small: HFONT,
}

struct App {
    hwnd: Cell<HWND>,
    mem: Cell<Mem>,
    settings: Cell<Settings>,
    autostart: Cell<bool>,
    busy: Cell<bool>,
    /// 실행 중인 최적화가 트레이 메뉴에서 시작됐는지 (끝나면 알림을 띄웁니다).
    notify: Cell<bool>,
    icon: Cell<HICON>,
    icon_percent: Cell<u32>,
    taskbar_msg: Cell<u32>,
    fonts: Cell<Option<&'static Fonts>>,
    status: RefCell<String>,
    /// 5분 뒤 효과 확인 결과를 보여주는 둘째 줄.
    status_later: RefCell<String>,
    retention: RefCell<Option<RetentionCheck>>,
    apps: RefCell<Vec<AppUsage>>,
    idle: RefCell<IdleTracker>,
    warning: RefCell<WarnPolicy>,
    /// 종료를 요청한 앱과 그 시각.
    closing: RefCell<Option<(AppUsage, u64)>>,
    ticks: Cell<u32>,
    /// 마지막 조작이 키보드였는지.
    keyboard: Cell<bool>,
    history: RefCell<History>,
    policy: RefCell<AutoPolicy>,
}

thread_local! {
    static APP: App = App {
        hwnd: Cell::new(null_mut()),
        mem: Cell::new(Mem::read()),
        settings: Cell::new(Settings::load()),
        autostart: Cell::new(sys::autostart_enabled()),
        busy: Cell::new(false),
        notify: Cell::new(false),
        icon: Cell::new(null_mut()),
        icon_percent: Cell::new(u32::MAX),
        taskbar_msg: Cell::new(0),
        fonts: Cell::new(None),
        status: RefCell::new(String::new()),
        status_later: RefCell::new(String::new()),
        retention: RefCell::new(None),
        apps: RefCell::new(Vec::new()),
        idle: RefCell::new(IdleTracker::new()),
        warning: RefCell::new(WarnPolicy::new()),
        closing: RefCell::new(None),
        ticks: Cell::new(0),
        keyboard: Cell::new(false),
        history: RefCell::new(History::new()),
        policy: RefCell::new(AutoPolicy::new()),
    };
}

pub fn run() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let class = wide(CLASS);
    unsafe {
        if arg == "--quit" {
            quit_running(&class);
            return;
        }
        if arg == update::CHECK_ARG {
            update::run();
            return;
        }
        if !sys::claim_single_instance() {
            let other = FindWindowW(class.as_ptr(), null());
            if !other.is_null() && arg != "--tray" {
                let mut pid = 0;
                GetWindowThreadProcessId(other, &mut pid);
                AllowSetForegroundWindow(pid);
                PostMessageW(other, WM_SHOW, 0, 0);
            }
            return;
        }

        let inst = GetModuleHandleW(null());
        let mut wc: WNDCLASSEXW = zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = inst;
        wc.hIcon = LoadIconW(inst, 1 as _);
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc);

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let hwnd = CreateWindowExW(
            0, class.as_ptr(), wide(TITLE).as_ptr(), style,
            CW_USEDEFAULT, CW_USEDEFAULT, W, H,
            null_mut(), null_mut(), inst, null(),
        );
        if hwnd.is_null() {
            return;
        }
        update::check_in_background();
        if arg == "--tray" {
            sys::trim_self();
        } else {
            show(hwnd);
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // 초점 테두리는 키보드로 조작할 때만 보여줍니다.
            match msg.message {
                WM_KEYDOWN => APP.with(|a| a.keyboard.set(true)),
                WM_LBUTTONDOWN => APP.with(|a| a.keyboard.set(false)),
                _ => {}
            }
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// 설치·제거 프로그램이 파일을 바꾸기 전에 실행 중인 램지기를 정상 종료합니다.
unsafe fn quit_running(class: &[u16]) {
    let other = FindWindowW(class.as_ptr(), null());
    if other.is_null() {
        return;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(other, &mut pid);
    let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
    PostMessageW(other, WM_QUIT_APP, 0, 0);
    if !process.is_null() {
        WaitForSingleObject(process, 5000);
        CloseHandle(process);
    }
}

fn dpi(hwnd: HWND) -> i32 {
    (unsafe { GetDpiForWindow(hwnd) } as i32).max(96)
}

fn px(v: i32, dpi: i32) -> i32 {
    (v * dpi + 48) / 96
}

fn rect(x: i32, y: i32, w: i32, h: i32, dpi: i32) -> RECT {
    RECT { left: px(x, dpi), top: px(y, dpi), right: px(x + w, dpi), bottom: px(y + h, dpi) }
}

fn make_font(height: i32, weight: u32) -> HFONT {
    unsafe {
        CreateFontW(
            -height, 0, 0, 0, weight as _, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0,
            CLEARTYPE_QUALITY as _, 0, wide("맑은 고딕").as_ptr(),
        )
    }
}

fn fonts(dpi: i32) -> &'static Fonts {
    APP.with(|a| {
        if let Some(f) = a.fonts.get() {
            if f.dpi == dpi {
                return f;
            }
            // 화면 배율이 바뀐 경우: 이전 글꼴을 지우고 다시 만듭니다.
            unsafe {
                for h in [f.huge, f.bold, f.body, f.small] {
                    DeleteObject(h);
                }
            }
        }
        let f: &'static Fonts = Box::leak(Box::new(Fonts {
            dpi,
            huge: make_font(px(44, dpi), FW_BOLD),
            bold: make_font(px(15, dpi), FW_BOLD),
            body: make_font(px(14, dpi), FW_NORMAL),
            small: make_font(px(12, dpi), FW_NORMAL),
        }));
        a.fonts.set(Some(f));
        f
    })
}

unsafe fn layout(hwnd: HWND, position: Option<&RECT>) {
    let d = dpi(hwnd);
    let mut r = rect(0, 0, W, H, d);
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    AdjustWindowRectExForDpi(&mut r, style, 0, 0, d as u32);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    match position {
        Some(p) => {
            SetWindowPos(hwnd, null_mut(), p.left, p.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        None => {
            // 처음에는 트레이 가까운 오른쪽 아래에 둡니다.
            let mut wa: RECT = zeroed();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0);
            let m = px(16, d);
            let (x, y) = ((wa.right - w - m).max(wa.left), (wa.bottom - h - m).max(wa.top));
            SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    for (id, _, x, y, w, h) in BUTTONS {
        let r = rect(x, y, w, h, d);
        let child = GetDlgItem(hwnd, id);
        MoveWindow(child, r.left, r.top, r.right - r.left, r.bottom - r.top, 1);
    }
}

unsafe fn show(hwnd: HWND) {
    refresh_apps(hwnd, &sys::processes());
    ShowWindow(hwnd, SW_SHOWNORMAL);
    SetForegroundWindow(hwnd);
}

unsafe fn hide(hwnd: HWND) {
    ShowWindow(hwnd, SW_HIDE);
    APP.with(|a| {
        *a.apps.borrow_mut() = Vec::new();
        let mut s = a.settings.get();
        if !s.tray_hint_shown {
            s.tray_hint_shown = true;
            s.save();
            a.settings.set(s);
            balloon(a, "작업 표시줄 오른쪽 아이콘에서 계속 메모리를 지켜봅니다.");
        }
    });
    sys::trim_self();
}

// ───────────── 트레이 아이콘 ─────────────

unsafe fn tray_data(a: &App) -> NOTIFYICONDATAW {
    let mut n: NOTIFYICONDATAW = zeroed();
    n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    n.hWnd = a.hwnd.get();
    n.uID = 1;
    n
}

fn copy_text(dst: &mut [u16], s: &str) {
    let max = dst.len() - 1;
    for (d, c) in dst[..max].iter_mut().zip(s.encode_utf16()) {
        *d = c;
    }
}

unsafe fn make_percent_icon(percent: u32) -> HICON {
    let size = GetSystemMetrics(SM_CXSMICON).max(16);
    let Some(mut c) = Canvas::new(size, size) else { return null_mut() };
    c.clear(level_color(percent));
    let label = percent.min(99).to_string();
    let font = make_font(size * 13 / 16, FW_BOLD);
    let full = RECT { left: 0, top: 0, right: size, bottom: size };
    c.text(&label, RECT { left: -4, right: size + 4, ..full }, font, INK, DT_CENTER | DT_NOCLIP);
    DeleteObject(font);
    let radius = size as f32 / 5.0;
    for (i, p) in c.pixels().iter_mut().enumerate() {
        let (x, y) = (i as i32 % size, i as i32 / size);
        *p = (*p & 0xFF_FFFF) | ((coverage(&full, radius, x, y) * 255.0) as u32) << 24;
    }
    let mask = CreateBitmap(size, size, 1, 1, null());
    let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: c.bmp };
    let icon = CreateIconIndirect(&info);
    DeleteObject(mask);
    icon
}

unsafe fn update_tray(a: &App, action: NOTIFY_ICON_MESSAGE) {
    let m = a.mem.get();
    if action == NIM_MODIFY && a.icon_percent.get() == m.percent {
        return;
    }
    let icon = make_percent_icon(m.percent);
    let mut n = tray_data(a);
    n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    n.uCallbackMessage = WM_TRAY;
    n.hIcon = icon;
    let tip = format!("{TITLE} · 메모리 {}% ({} / {})", m.percent, format_bytes(m.used()), format_bytes(m.total));
    copy_text(&mut n.szTip, &tip);
    // 로그인 직후 작업 표시줄이 준비되지 않아 실패하면 다음 측정 때 다시 시도합니다.
    let ok = Shell_NotifyIconW(action, &n) != 0
        || (action == NIM_MODIFY && Shell_NotifyIconW(NIM_ADD, &n) != 0);
    a.icon_percent.set(if ok { m.percent } else { u32::MAX });
    let old = a.icon.replace(icon);
    if !old.is_null() {
        DestroyIcon(old);
    }
}

unsafe fn balloon(a: &App, text: &str) {
    let mut n = tray_data(a);
    n.uFlags = NIF_INFO;
    n.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
    copy_text(&mut n.szInfoTitle, TITLE);
    copy_text(&mut n.szInfo, text);
    Shell_NotifyIconW(NIM_MODIFY, &n);
}

unsafe fn tray_menu(hwnd: HWND) {
    let (s, autostart, busy) = APP.with(|a| (a.settings.get(), a.autostart.get(), a.busy.get()));
    let menu = CreatePopupMenu();
    let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    let add = |flags: u32, id: i32, s: &str| {
        AppendMenuW(menu, flags, id as usize, wide(s).as_ptr());
    };
    add(MF_STRING, ID_OPEN, "열기");
    add(if busy { MF_GRAYED } else { MF_STRING }, ID_OPTIMIZE, "지금 최적화");
    add(MF_SEPARATOR, 0, "");
    add(check(s.auto), ID_AUTO, "자동 최적화");
    add(check(s.warn), ID_WARN, "과부하가 이어지면 알림");
    add(check(autostart), ID_AUTOSTART, "윈도우 시작 시 자동 실행");
    add(MF_SEPARATOR, 0, "");
    add(MF_STRING, ID_EXIT, "종료");
    SetMenuDefaultItem(menu, ID_OPEN as u32, 0);

    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    // 메뉴 바깥을 누르면 닫히도록 하는 데 필요한 순서입니다.
    SetForegroundWindow(hwnd);
    let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, hwnd, null());
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
    match id {
        ID_OPTIMIZE => start_optimize(false, IsWindowVisible(hwnd) == 0),
        0 => {}
        id => command(hwnd, id),
    }
}

// ───────────── 동작 ─────────────

unsafe fn repaint(hwnd: HWND) {
    if IsWindowVisible(hwnd) != 0 {
        InvalidateRect(hwnd, null(), 0);
        for (id, ..) in BUTTONS {
            InvalidateRect(GetDlgItem(hwnd, id), null(), 0);
        }
    }
}

/// 최근 움직임이 없던 프로세스. 지금 앞에 있는 앱은 통째로 제외합니다.
fn idle_targets(a: &App, now: u64) -> Vec<u32> {
    let list = sys::processes();
    let front = sys::foreground_pid();
    let front_exe = list.iter().find(|p| p.pid == front).map_or("", |p| p.exe.as_str());
    let tracker = a.idle.borrow();
    list.iter()
        .filter(|p| {
            p.bytes >= sys::MIN_TRIM_BYTES
                && p.pid != std::process::id()
                && !p.exe.eq_ignore_ascii_case(front_exe)
                && tracker.is_idle(now, p.pid, p.created)
        })
        .map(|p| p.pid)
        .collect()
}

fn start_optimize(automatic: bool, notify: bool) {
    let started = APP.with(|a| {
        if a.busy.get() {
            return None;
        }
        let now = unsafe { GetTickCount64() };
        let targets = idle_targets(a, now);
        if targets.is_empty() {
            let text = if a.idle.borrow().ready(now) {
                "정리할 만한 쉬는 앱이 없습니다"
            } else {
                "쉬는 앱을 찾는 중입니다. 3분쯤 뒤에 다시 눌러 주세요"
            };
            if automatic {
                a.policy.borrow_mut().finished(now, 0, a.mem.get().total);
            } else {
                *a.status.borrow_mut() = text.into();
                a.status_later.borrow_mut().clear();
            }
            if notify {
                unsafe { balloon(a, text) };
            }
            return Some((a.hwnd.get(), targets));
        }
        a.busy.set(true);
        a.notify.set(notify);
        Some((a.hwnd.get(), targets))
    });
    let Some((hwnd, targets)) = started else { return };
    unsafe { repaint(hwnd) };
    if targets.is_empty() {
        return;
    }
    let target = hwnd as usize;
    let work = move || {
        let result = Box::into_raw(Box::new((automatic, sys::optimize(&targets))));
        unsafe {
            if PostMessageW(target as HWND, WM_DONE, 0, result as isize) == 0 {
                drop(Box::from_raw(result));
            }
        }
    };
    if std::thread::Builder::new().stack_size(128 * 1024).spawn(work).is_err() {
        APP.with(|a| a.busy.set(false));
    }
}

// ───────────── 앱 종료 ─────────────

/// 앱 목록을 새로 읽고, 줄 수에 맞춰 종료 버튼을 보이거나 숨깁니다.
unsafe fn refresh_apps(hwnd: HWND, list: &[sys::Proc]) {
    let count = APP.with(|a| {
        *a.apps.borrow_mut() = sys::heavy_apps(list);
        a.apps.borrow().len()
    });
    for i in 0..TOP_APPS {
        let show = if i < count { SW_SHOWNA } else { SW_HIDE };
        ShowWindow(GetDlgItem(hwnd, ID_CLOSE_APP + i as i32), show);
    }
}

unsafe fn close_app(hwnd: HWND, row: usize) {
    // 확인 창이 떠 있는 동안 목록이 바뀔 수 있으므로 대상을 먼저 복사합니다.
    let Some(app) = APP.with(|a| a.apps.borrow().get(row).cloned()) else { return };
    let question = format!(
        "{} 앱을 종료할까요? ({} 사용 중)\n\n이 앱의 창을 모두 닫습니다. 저장하지 않은 작업이 있으면 먼저 저장해 주세요.",
        app.label,
        format_bytes(app.bytes)
    );
    let style = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2;
    if MessageBoxW(hwnd, wide(&question).as_ptr(), wide(TITLE).as_ptr(), style) != IDYES {
        return;
    }
    let sent = sys::request_close(&app.exe);
    APP.with(|a| {
        a.status_later.borrow_mut().clear();
        *a.status.borrow_mut() = if sent {
            *a.closing.borrow_mut() = Some((app.clone(), GetTickCount64()));
            format!("{} 종료를 요청했습니다", app.label)
        } else {
            format!("{} 앱은 직접 종료해 주세요 (관리자 권한 등)", app.label)
        };
    });
    repaint(hwnd);
}

/// 종료를 요청하고 몇 초 뒤 실제로 끝났는지 알려줍니다.
fn check_closing(a: &App, now: u64) {
    let mut slot = a.closing.borrow_mut();
    let Some((app, since)) = slot.as_ref() else { return };
    let waited = now.saturating_sub(*since);
    if waited < 4_000 {
        return;
    }
    let text = match sys::close_state(&app.exe) {
        sys::CloseState::Closed => format!("{} 종료 · {} 사용 중이었습니다", app.label, format_bytes(app.bytes)),
        sys::CloseState::WindowOpen => format!("{} 창을 확인해 주세요 (저장 여부를 묻는 중일 수 있음)", app.label),
        sys::CloseState::Background => format!("{} 창은 닫혔지만 뒤에서 계속 실행 중입니다", app.label),
    };
    // 저장 창에 답하는 동안은 1분까지 더 지켜봅니다.
    let done = !matches!(sys::close_state(&app.exe), sys::CloseState::WindowOpen) || waited > 60_000;
    *a.status.borrow_mut() = text;
    if done {
        *slot = None;
    }
}

/// 과부하가 이어지면 원인이 되는 앱을 알려줍니다.
unsafe fn warn_overload(a: &App, list: &[sys::Proc]) {
    let percent = a.mem.get().percent;
    let text = match sys::heavy_apps(list).first() {
        Some(app) => format!(
            "메모리 사용률이 {percent}%입니다. {} 앱이 {}를 쓰고 있습니다. 여기를 눌러 확인해 보세요.",
            app.label,
            format_bytes(app.bytes)
        ),
        None => format!("메모리 사용률이 {percent}%입니다. 여기를 눌러 확인해 보세요."),
    };
    balloon(a, &text);
}

unsafe fn optimize_done(hwnd: HWND, automatic: bool, outcome: sys::Outcome) {
    let freed = outcome.freed;
    let visible = IsWindowVisible(hwnd) != 0;
    APP.with(|a| {
        a.busy.set(false);
        a.mem.set(Mem::read());
        let now = GetTickCount64();
        a.policy.borrow_mut().finished(now, freed, a.mem.get().total);
        let mut t: SYSTEMTIME = zeroed();
        GetLocalTime(&mut t);
        let result = if freed < 1024 * 1024 {
            "더 확보할 메모리가 없었습니다".to_string()
        } else {
            format!("{} 확보", format_bytes(freed))
        };
        // 확보한 것이 없으면 5분 뒤에 비교할 것도 없습니다.
        let check = freed >= 1024 * 1024;
        *a.retention.borrow_mut() = check.then(|| RetentionCheck::new(now, outcome.before));
        *a.status_later.borrow_mut() =
            if check { "5분 뒤에도 유지되는지 확인합니다".into() } else { String::new() };
        let kind = if automatic { "자동" } else { "수동" };
        *a.status.borrow_mut() = format!("{:02}:{:02} {kind} 최적화 · {result}", t.wHour, t.wMinute);
        update_tray(a, NIM_MODIFY);
        if a.notify.get() {
            balloon(a, &format!("최적화 완료: {result}"));
        }
    });
    repaint(hwnd);
    if !visible {
        sys::trim_self();
    } else {
        refresh_apps(hwnd, &sys::processes());
    }
}

/// 최적화하고 5분이 지났으면 남은 효과를 기록합니다.
fn check_retention(a: &App, now: u64, m: Mem) {
    let mut slot = a.retention.borrow_mut();
    let Some(kept) = slot.as_mut().and_then(|r| r.sample(now, m.avail)) else { return };
    *slot = None;
    a.policy.borrow_mut().retained(kept, m.total);
    *a.status_later.borrow_mut() = if kept < 50 * 1024 * 1024 {
        "5분 뒤: 여유 메모리가 최적화 전 수준으로 돌아왔습니다".into()
    } else {
        format!("5분 뒤: 최적화 전보다 여유 메모리 {} 많음", format_bytes(kept))
    };
}

unsafe fn tick(hwnd: HWND) {
    let visible = IsWindowVisible(hwnd) != 0;
    let run = APP.with(|a| {
        let m = Mem::read();
        a.mem.set(m);
        a.history.borrow_mut().push(m.percent);
        update_tray(a, NIM_MODIFY);
        let now = GetTickCount64();
        check_retention(a, now, m);
        a.ticks.set(a.ticks.get().wrapping_add(1));
        check_closing(a, now);
        let s = a.settings.get();
        let warn = a.warning.borrow_mut().sample(now, m.percent, s.threshold) && s.warn;
        let track = a.ticks.get() % IDLE_EVERY == 0;
        let list_apps = visible && a.ticks.get() % APPS_EVERY == 0;
        if warn || track || list_apps {
            let list = sys::processes();
            if track {
                let times = list.iter().map(|p| (p.pid, p.created, p.cpu));
                a.idle.borrow_mut().sample(now, times);
            }
            if warn {
                warn_overload(a, &list);
            }
            if list_apps {
                refresh_apps(hwnd, &list);
            }
        }
        s.auto
            && !a.busy.get()
            && a.policy.borrow_mut().sample(now, m.percent, s.threshold)
    });
    if visible {
        InvalidateRect(hwnd, null(), 0);
    }
    if run {
        start_optimize(true, false);
    }
}

unsafe fn command(hwnd: HWND, id: i32) {
    match id {
        ID_OPTIMIZE => start_optimize(false, false),
        ID_AUTO | ID_MINUS | ID_PLUS => APP.with(|a| {
            let mut s = a.settings.get();
            match id {
                ID_AUTO => s.auto = !s.auto,
                ID_MINUS => s.threshold = clamp_threshold(s.threshold - THRESHOLD_STEP),
                _ => s.threshold = clamp_threshold(s.threshold + THRESHOLD_STEP),
            }
            s.save();
            a.settings.set(s);
        }),
        ID_AUTOSTART => APP.with(|a| {
            sys::set_autostart(!a.autostart.get());
            a.autostart.set(sys::autostart_enabled());
        }),
        ID_WARN => APP.with(|a| {
            let mut s = a.settings.get();
            s.warn = !s.warn;
            s.save();
            a.settings.set(s);
        }),
        id if (ID_CLOSE_APP..ID_CLOSE_APP + TOP_APPS as i32).contains(&id) => {
            close_app(hwnd, (id - ID_CLOSE_APP) as usize)
        }
        ID_OPEN => show(hwnd),
        ID_EXIT => {
            DestroyWindow(hwnd);
            return;
        }
        _ => return,
    }
    repaint(hwnd);
}

// ───────────── 그리기 ─────────────

fn draw_window(a: &App, c: &mut Canvas, d: i32) {
    let f = fonts(d);
    let m = a.mem.get();
    let s = a.settings.get();
    let color = level_color(m.percent);
    let r = |x, y, w, h| rect(x, y, w, h, d);
    let rad = |v: i32| px(v, d) as f32;

    c.clear(BG);
    c.text("메모리 사용량", r(20, 14, 160, 20), f.body, MUTED, DT_LEFT);
    c.text(&format!("{}%", m.percent), r(18, 34, 160, 58), f.huge, TEXT, DT_LEFT);
    let used = format!("{} / {}", format_bytes(m.used()), format_bytes(m.total));
    c.text(&used, r(180, 44, 180, 22), f.bold, TEXT, DT_RIGHT);
    c.text(&format!("{} 사용 가능", format_bytes(m.avail)), r(180, 66, 180, 20), f.body, MUTED, DT_RIGHT);

    c.round_rect(r(20, 98, 340, 8), rad(4), RAISED);
    c.round_rect(r(20, 98, (340 * m.percent as i32 / 100).max(8), 8), rad(4), color);

    c.round_rect(r(20, 116, 340, 72), rad(8), CARD);
    let g = r(28, 122, 324, 60);
    if s.auto {
        let y = g.top + (g.bottom - g.top) * (100 - s.threshold as i32) / 100;
        c.dashes(g.left, g.right, y, px(4, d), 0x6B7A8F);
    }
    c.graph(g, a.history.borrow().values(), History::CAP, 2.0 * d as f32 / 96.0, color);

    let status = a.status.borrow();
    let later = a.status_later.borrow();
    let advice = if m.percent < COMFORTABLE_PERCENT.min(s.threshold) {
        "여유가 충분해 지금은 최적화가 필요 없습니다"
    } else {
        "쉬는 앱만 골라 정리합니다"
    };
    // 알릴 결과가 있으면 결과를, 빈 줄에는 지금 상태에 맞는 안내를 보여줍니다.
    let (first, second) = match (status.is_empty(), later.is_empty()) {
        (true, _) => (advice, ""),
        (_, true) => (status.as_str(), advice),
        _ => (status.as_str(), later.as_str()),
    };
    c.text(first, r(20, 247, 340, 18), f.small, TEXT, DT_CENTER);
    c.text(second, r(20, 265, 340, 18), f.small, MUTED, DT_CENTER);

    c.round_rect(r(20, 290, 340, 180), rad(8), CARD);
    c.text("끌 수 있는 앱", r(36, 299, 300, 22), f.bold, TEXT, DT_LEFT);
    let apps = a.apps.borrow();
    let most = apps.first().map_or(1, |x| x.bytes.max(1));
    for (i, app) in apps.iter().enumerate() {
        let y = 324 + i as i32 * 24;
        c.text(&app.label, r(36, y, 146, 20), f.small, TEXT, DT_LEFT);
        let bar = (48 * app.bytes / most) as i32;
        c.round_rect(r(188, y + 8, bar.max(4), 4), rad(2), 0x7F93AD);
        c.text(&format_bytes(app.bytes), r(238, y, 60, 20), f.small, TEXT, DT_RIGHT);
    }
    if apps.is_empty() {
        c.text("창이 열려 있는 앱이 없습니다", r(36, 324, 300, 20), f.small, MUTED, DT_LEFT);
    }
    let rest = m.used().saturating_sub(apps.iter().map(|x| x.bytes).sum());
    c.text("윈도우, 보안, 백그라운드 등", r(36, 444, 190, 20), f.small, MUTED, DT_LEFT);
    c.text(&format_bytes(rest), r(238, 444, 60, 20), f.small, MUTED, DT_RIGHT);

    c.round_rect(r(20, 478, 340, 66), rad(8), CARD);
    c.text("자동 최적화", r(36, 490, 134, 22), f.bold, TEXT, DT_LEFT);
    c.text("이 비율을 넘으면 실행", r(36, 512, 134, 18), f.small, MUTED, DT_LEFT);
    let value = if s.auto { TEXT } else { MUTED };
    c.text(&format!("{}%", s.threshold), r(204, 500, 50, 24), f.bold, value, DT_CENTER);

    c.round_rect(r(20, 552, 340, 36), rad(8), CARD);
    c.text("윈도우 시작 시 자동 실행", r(36, 558, 240, 24), f.bold, TEXT, DT_LEFT);

    let own = format!("램지기 {} · 자체 메모리 {}", env!("CARGO_PKG_VERSION"), format_bytes(sys::own_memory()));
    c.text(&own, r(20, 596, 340, 20), f.small, MUTED, DT_CENTER);
}

fn draw_button(a: &App, c: &mut Canvas, d: i32, id: i32, state: u32) {
    let f = fonts(d);
    let s = a.settings.get();
    let full = RECT { left: 0, top: 0, right: c.w, bottom: c.h };
    let pressed = state & ODS_SELECTED != 0;
    let focused = state & ODS_FOCUS != 0 && a.keyboard.get();
    let bg = if id == ID_OPTIMIZE { BG } else { CARD };
    let radius = match id {
        ID_OPTIMIZE => px(8, d) as f32,
        ID_MINUS | ID_PLUS => px(6, d) as f32,
        id if id >= ID_CLOSE_APP => px(5, d) as f32,
        _ => c.h as f32 / 2.0,
    };
    c.clear(bg);
    let mut body = full;
    if focused {
        let (o, i) = (px(2, d), px(3, d));
        c.round_rect(full, radius, TEXT);
        c.round_rect(inset(full, o), radius - o as f32, bg);
        body = inset(full, i);
    }
    match id {
        ID_OPTIMIZE => {
            let busy = a.busy.get();
            let (fill, ink) = match (busy, pressed) {
                (true, _) => (RAISED, TEXT),
                (_, true) => (0x46AEDD, INK),
                _ => (BLUE, INK),
            };
            c.round_rect(body, radius, fill);
            let label = if busy { "최적화하는 중…" } else { "지금 최적화" };
            c.text(label, full, f.bold, ink, DT_CENTER);
        }
        id if id >= ID_CLOSE_APP => {
            c.round_rect(body, radius, if pressed { 0x4A586D } else { RAISED });
            c.text("종료", full, f.small, TEXT, DT_CENTER);
        }
        ID_MINUS | ID_PLUS => {
            c.round_rect(body, radius, if pressed { 0x4A586D } else { RAISED });
            let t = px(1, d).max(1);
            let (cx, cy, l) = (c.w / 2, c.h / 2, px(5, d));
            c.round_rect(RECT { left: cx - l, top: cy - t, right: cx + l, bottom: cy + t }, 0.0, TEXT);
            if id == ID_PLUS {
                c.round_rect(RECT { left: cx - t, top: cy - l, right: cx + t, bottom: cy + l }, 0.0, TEXT);
            }
        }
        _ => {
            let on = if id == ID_AUTO { s.auto } else { a.autostart.get() };
            c.round_rect(body, radius, if on { BLUE } else { 0x56647A });
            let gap = px(4, d);
            let size = c.h - gap * 2;
            let left = if on { c.w - gap - size } else { gap };
            let knob = RECT { left, top: gap, right: left + size, bottom: gap + size };
            c.round_rect(knob, size as f32 / 2.0, if on { INK } else { TEXT });
        }
    }
}

fn inset(r: RECT, n: i32) -> RECT {
    RECT { left: r.left + n, top: r.top + n, right: r.right - n, bottom: r.bottom - n }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let dark = 1i32;
            // 20 = DWMWA_USE_IMMERSIVE_DARK_MODE
            DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as *const _, 4);
            let inst = GetModuleHandleW(null());
            for (id, name, ..) in BUTTONS {
                CreateWindowExW(
                    0, wide("BUTTON").as_ptr(), wide(name).as_ptr(),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
                    0, 0, 0, 0, hwnd, id as usize as _, inst, null(),
                );
            }
            APP.with(|a| {
                a.hwnd.set(hwnd);
                a.taskbar_msg.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
                a.history.borrow_mut().push(a.mem.get().percent);
                update_tray(a, NIM_ADD);
            });
            layout(hwnd, None);
            APP.with(|a| {
                let list = sys::processes();
                let times = list.iter().map(|p| (p.pid, p.created, p.cpu));
                a.idle.borrow_mut().sample(GetTickCount64(), times);
            });
            // 다른 타이머와 묶어 깨어나게 해 배터리를 아낍니다.
            SetCoalescableTimer(hwnd, 1, TICK_MS, None, 500);
            0
        }
        WM_TIMER => {
            tick(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r: RECT = zeroed();
            GetClientRect(hwnd, &mut r);
            if let Some(mut c) = Canvas::new(r.right, r.bottom) {
                APP.with(|a| draw_window(a, &mut c, dpi(hwnd)));
                BitBlt(dc, 0, 0, c.w, c.h, c.dc, 0, 0, SRCCOPY);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DRAWITEM => {
            let di = &*(lp as *const DRAWITEMSTRUCT);
            let r = di.rcItem;
            if let Some(mut c) = Canvas::new(r.right - r.left, r.bottom - r.top) {
                APP.with(|a| draw_button(a, &mut c, dpi(hwnd), di.CtlID as i32, di.itemState));
                BitBlt(di.hDC, r.left, r.top, c.w, c.h, c.dc, 0, 0, SRCCOPY);
            }
            1
        }
        WM_COMMAND => {
            // Esc를 누르면 IDCANCEL이 옵니다. 창만 숨깁니다.
            match (wp & 0xFFFF) as i32 {
                IDCANCEL => hide(hwnd),
                id => command(hwnd, id),
            }
            0
        }
        WM_DPICHANGED => {
            layout(hwnd, Some(&*(lp as *const RECT)));
            repaint(hwnd);
            0
        }
        WM_TRAY => {
            match lp as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => show(hwnd),
                WM_RBUTTONUP => tray_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_DONE => {
            let (automatic, outcome) = *Box::from_raw(lp as *mut (bool, sys::Outcome));
            optimize_done(hwnd, automatic, outcome);
            0
        }
        WM_SHOW => {
            show(hwnd);
            0
        }
        WM_CLOSE => {
            hide(hwnd);
            0
        }
        WM_QUIT_APP => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            APP.with(|a| Shell_NotifyIconW(NIM_DELETE, &tray_data(a)));
            PostQuitMessage(0);
            0
        }
        m if m != 0 && APP.with(|a| a.taskbar_msg.get()) == m => {
            // 탐색기가 다시 시작되면 아이콘을 다시 등록합니다.
            APP.with(|a| update_tray(a, NIM_ADD));
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
