//! 운영체제와 무관한 판단 로직. 리눅스에서도 단위 테스트할 수 있습니다.

pub const THRESHOLD_MIN: u32 = 50;
pub const THRESHOLD_MAX: u32 = 95;
pub const THRESHOLD_STEP: u32 = 5;
pub const THRESHOLD_DEFAULT: u32 = 80;

const BASE_COOLDOWN_MS: u64 = 5 * 60 * 1000;
const MAX_COOLDOWN_MS: u64 = 60 * 60 * 1000;
/// 순간적으로 튄 값에 반응하지 않도록, 연속으로 넘어야 하는 측정 횟수.
const REQUIRED_SAMPLES: u32 = 3;

pub fn clamp_threshold(v: u32) -> u32 {
    let v = v.clamp(THRESHOLD_MIN, THRESHOLD_MAX);
    v - v % THRESHOLD_STEP
}

/// 자동 최적화를 언제 실행할지 결정합니다.
///
/// 효과가 거의 없는데 계속 반복하면 디스크만 쓰게 되므로, 확보량이 전체의 3% 미만이거나
/// 5분 뒤까지 유지되지 않으면 다음 실행까지의 간격을 두 배씩 늘립니다.
pub struct AutoPolicy {
    over: u32,
    last_run: Option<u64>,
    cooldown: u64,
    /// 이번 최적화의 효과를 이미 평가했는지.
    judged: bool,
}

impl Default for AutoPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoPolicy {
    pub const fn new() -> Self {
        Self { over: 0, last_run: None, cooldown: BASE_COOLDOWN_MS, judged: true }
    }

    /// 측정값을 하나 넣고, 지금 최적화해야 하면 true를 돌려줍니다.
    pub fn sample(&mut self, now_ms: u64, percent: u32, threshold: u32) -> bool {
        if percent < threshold {
            self.over = 0;
            return false;
        }
        self.over = self.over.saturating_add(1);
        self.over >= REQUIRED_SAMPLES
            && self.last_run.is_none_or(|t| now_ms.saturating_sub(t) >= self.cooldown)
    }

    /// 수동/자동 최적화가 끝났을 때 결과를 알려줍니다.
    pub fn finished(&mut self, now_ms: u64, freed: u64, total: u64) {
        self.over = 0;
        self.last_run = Some(now_ms);
        self.judged = false;
        if is_minor(freed, total) {
            self.back_off();
        }
    }

    /// 최적화하고 5분이 지난 뒤 남아 있는 효과를 알려줍니다.
    pub fn retained(&mut self, kept: u64, total: u64) {
        if self.judged {
            return;
        }
        if is_minor(kept, total) {
            self.back_off();
        } else {
            self.judged = true;
            self.cooldown = BASE_COOLDOWN_MS;
        }
    }

    fn back_off(&mut self) {
        self.judged = true;
        self.cooldown = (self.cooldown * 2).min(MAX_COOLDOWN_MS);
    }
}

fn is_minor(bytes: u64, total: u64) -> bool {
    bytes.saturating_mul(100) < total.saturating_mul(3)
}

/// 최적화 직후 메모리가 회수되는 동안 기다렸다가, 수치가 안정되면 알려줍니다.
pub struct Settler {
    high: u64,
    grew_at: u64,
    step: u64,
}

impl Settler {
    const QUIET_MS: u64 = 2_000;
    const LIMIT_MS: u64 = 10_000;

    pub fn new(avail: u64, total: u64) -> Self {
        // 전체의 약 0.3%(16GB에서 50MB) 이상 늘 때만 회수 중으로 봅니다.
        Self { high: avail, grew_at: 0, step: total / 300 }
    }

    /// 경과 시간과 현재 사용 가능 메모리를 넣습니다. 측정을 끝내도 되면 true.
    pub fn update(&mut self, elapsed_ms: u64, avail: u64) -> bool {
        if avail > self.high.saturating_add(self.step) {
            self.high = avail;
            self.grew_at = elapsed_ms;
        }
        elapsed_ms >= Self::LIMIT_MS || elapsed_ms.saturating_sub(self.grew_at) >= Self::QUIET_MS
    }
}

/// 최적화하고 5분 뒤에도 여유 메모리가 늘어난 채인지 확인합니다.
/// 순간값에 흔들리지 않도록 마지막 30초의 평균을 씁니다.
pub struct RetentionCheck {
    done_at: u64,
    before: u64,
    sum: u64,
    count: u64,
}

impl RetentionCheck {
    pub const DELAY_MS: u64 = 5 * 60 * 1000;
    const WINDOW_MS: u64 = 30_000;

    /// `before`: 최적화하기 직전의 사용 가능 메모리.
    pub fn new(done_at: u64, before: u64) -> Self {
        Self { done_at, before, sum: 0, count: 0 }
    }

    /// 5분이 지나면 최적화 전보다 늘어나 있는 양(없으면 0)을 돌려줍니다.
    pub fn sample(&mut self, now_ms: u64, avail: u64) -> Option<u64> {
        let elapsed = now_ms.saturating_sub(self.done_at);
        if elapsed < Self::DELAY_MS - Self::WINDOW_MS {
            return None;
        }
        self.sum += avail;
        self.count += 1;
        (elapsed >= Self::DELAY_MS).then(|| (self.sum / self.count).saturating_sub(self.before))
    }
}

pub const TOP_APPS: usize = 5;

/// 같은 실행 파일끼리 합쳐서 메모리를 많이 쓰는 순서로 5개를 고릅니다.
pub fn top_apps(processes: impl Iterator<Item = (String, u64)>) -> Vec<(String, u64)> {
    let mut apps: Vec<(String, u64)> = Vec::new();
    for (name, bytes) in processes {
        match apps.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            Some(app) => app.1 += bytes,
            None => apps.push((name, bytes)),
        }
    }
    apps.sort_by(|a, b| b.1.cmp(&a.1));
    apps.truncate(TOP_APPS);
    for (name, _) in &mut apps {
        *name = friendly_name(name);
    }
    apps
}

/// 이름만으로 알기 어려운 실행 파일을 알아보기 쉽게 바꿉니다.
fn friendly_name(exe: &str) -> String {
    let lower = exe.to_ascii_lowercase();
    let base = lower.strip_suffix(".exe").unwrap_or(&lower);
    let known = match base {
        "chrome" => "Chrome",
        "msedge" => "Edge",
        "whale" => "네이버 웨일",
        "firefox" => "Firefox",
        "msedgewebview2" => "앱 속 웹 화면 (WebView2)",
        "kakaotalk" => "카카오톡",
        "ramjigi" => "램지기",
        "explorer" => "파일 탐색기",
        "winword" => "Word",
        "excel" => "Excel",
        "powerpnt" => "PowerPoint",
        "hwp" => "한글",
        "code" => "VS Code",
        "msmpeng" => "Windows 보안",
        "svchost" => "윈도우 서비스",
        "dwm" => "윈도우 화면 표시",
        "searchhost" | "searchindexer" => "윈도우 검색",
        "memory compression" => "윈도우 메모리 압축",
        "vmmem" | "vmmemwsl" => "가상 머신 (WSL 등)",
        _ => return exe[..base.len()].to_string(),
    };
    known.to_string()
}

/// 최근 사용률 기록 (고정 크기, 추가 메모리 할당 없음).
pub struct History {
    buf: [u8; History::CAP],
    len: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub const CAP: usize = 60;

    pub const fn new() -> Self {
        Self { buf: [0; Self::CAP], len: 0 }
    }

    pub fn push(&mut self, percent: u32) {
        if self.len == Self::CAP {
            self.buf.copy_within(1.., 0);
            self.len -= 1;
        }
        self.buf[self.len] = percent.min(100) as u8;
        self.len += 1;
    }

    pub fn values(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

pub fn format_bytes(b: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = b as f64 / MB;
    if mb >= 1000.0 {
        format!("{:.1}GB", mb / 1024.0)
    } else if mb >= 10.0 {
        format!("{mb:.0}MB")
    } else {
        format!("{mb:.1}MB")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version(pub u32, pub u32, pub u32);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// "1.2.3" 형식만 받습니다.
pub fn parse_version(s: &str) -> Option<Version> {
    let mut parts = s.split('.').map(|p| {
        let digits = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| p.parse().ok()).flatten()
    });
    let v = Version(parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// ".../releases/tag/v1.2.3" 주소에서 버전을 꺼냅니다.
pub fn version_from_release_url(url: &str) -> Option<Version> {
    parse_version(url.rsplit_once("/releases/tag/v")?.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: u64 = 1 << 30;
    const MIN: u64 = 60_000;

    fn feed(p: &mut AutoPolicy, now: u64, pct: u32) -> bool {
        (0..REQUIRED_SAMPLES).map(|_| p.sample(now, pct, 80)).last().unwrap()
    }

    #[test]
    fn ignores_short_spikes() {
        let mut p = AutoPolicy::new();
        assert!(!p.sample(0, 90, 80));
        assert!(!p.sample(0, 90, 80));
        assert!(!p.sample(0, 70, 80));
        assert!(!p.sample(0, 90, 80));
        assert!(!p.sample(0, 90, 80));
        assert!(p.sample(0, 80, 80));
    }

    #[test]
    fn waits_for_cooldown() {
        let mut p = AutoPolicy::new();
        assert!(feed(&mut p, 0, 90));
        p.finished(0, 2 * GB, 16 * GB);
        assert!(!feed(&mut p, 4 * MIN, 90));
        assert!(p.sample(5 * MIN, 90, 80));
    }

    #[test]
    fn backs_off_when_useless_then_recovers() {
        let mut p = AutoPolicy::new();
        p.finished(0, 0, 16 * GB);
        assert!(!feed(&mut p, 9 * MIN, 95));
        assert!(feed(&mut p, 10 * MIN, 95));
        for _ in 0..10 {
            p.finished(0, 0, 16 * GB);
        }
        assert!(!feed(&mut p, 59 * MIN, 95));
        assert!(feed(&mut p, 60 * MIN, 95));
        p.finished(0, 2 * GB, 16 * GB);
        p.retained(2 * GB, 16 * GB);
        assert!(feed(&mut p, 5 * MIN, 95));
    }

    #[test]
    fn backs_off_when_effect_does_not_last() {
        let mut p = AutoPolicy::new();
        p.finished(0, 2 * GB, 16 * GB);
        p.retained(0, 16 * GB);
        assert!(!feed(&mut p, 9 * MIN, 95));
        assert!(feed(&mut p, 10 * MIN, 95));
        // 처음부터 효과가 없었던 실행은 두 번 벌점을 주지 않습니다.
        let mut p = AutoPolicy::new();
        p.finished(0, 0, 16 * GB);
        p.retained(0, 16 * GB);
        assert!(feed(&mut p, 10 * MIN, 95));
    }

    #[test]
    fn settler_waits_while_memory_is_still_coming_back() {
        const MB: u64 = 1 << 20;
        let mut s = Settler::new(6000 * MB, 16 * GB);
        // 실제 PC에서처럼 1.5초에 538MB, 그 뒤 1.1GB까지 늘어나는 경우
        assert!(!s.update(1500, 6538 * MB));
        assert!(!s.update(3000, 7100 * MB));
        assert!(!s.update(4500, 7110 * MB));
        assert!(s.update(5000, 7105 * MB));
    }

    #[test]
    fn settler_ends_quickly_or_at_limit() {
        let mut s = Settler::new(GB, 16 * GB);
        assert!(!s.update(1500, GB));
        assert!(s.update(2000, GB));
        let mut s = Settler::new(GB, 16 * GB);
        for i in 1..20 {
            assert!(!s.update(i * 500, GB + i * GB / 4));
        }
        assert!(s.update(10_000, 9 * GB));
    }

    #[test]
    fn retention_averages_last_30_seconds() {
        let mut r = RetentionCheck::new(MIN, 4 * GB);
        assert_eq!(r.sample(2 * MIN, 100 * GB), None);
        assert_eq!(r.sample(6 * MIN - 20_000, 5 * GB), None);
        assert_eq!(r.sample(6 * MIN, 7 * GB), Some(2 * GB));
        let mut r = RetentionCheck::new(0, 4 * GB);
        assert_eq!(r.sample(8 * MIN, 3 * GB), Some(0));
    }

    #[test]
    fn versions() {
        let url = |s: &str| version_from_release_url(&format!("https://github.com/o/r/releases{s}"));
        assert_eq!(url("/tag/v1.10.0"), Some(Version(1, 10, 0)));
        assert!(url("/tag/v1.10.0") > parse_version("1.9.9"));
        for bad in ["", "/tag/1.2.3", "/tag/v1.2", "/tag/v1.2.3.4", "/tag/v1.2.3-beta", "/tag/v1.+2.3", "/tag/v1..3"] {
            assert_eq!(url(bad), None, "{bad}");
        }
        assert_eq!(Version(1, 2, 3).to_string(), "1.2.3");
    }

    #[test]
    fn groups_and_ranks_apps() {
        let list = [("a.exe", 5), ("chrome.exe", 30), ("b.exe", 6), ("Chrome.exe", 40),
            ("KakaoTalk.exe", 20), ("MyTool.EXE", 50), ("System", 1), ("c.exe", 2)];
        let top = top_apps(list.iter().map(|(n, b)| (n.to_string(), *b)));
        let names: Vec<_> = top.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        assert_eq!(names, [("Chrome", 70), ("MyTool", 50), ("카카오톡", 20), ("b", 6), ("a", 5)]);
    }

    #[test]
    fn history_drops_oldest() {
        let mut h = History::new();
        for i in 0..(History::CAP as u32 + 5) {
            h.push(i);
        }
        assert_eq!(h.values().len(), History::CAP);
        assert_eq!(h.values()[0], 5);
        h.push(300);
        assert_eq!(*h.values().last().unwrap(), 100);
    }

    #[test]
    fn threshold_and_format() {
        assert_eq!(clamp_threshold(0), 50);
        assert_eq!(clamp_threshold(83), 80);
        assert_eq!(clamp_threshold(400), 95);
        assert_eq!(format_bytes(3 * 1024 * 1024 + 200 * 1024), "3.2MB");
        assert_eq!(format_bytes(590 * 1024 * 1024), "590MB");
        assert_eq!(format_bytes(16 * GB), "16.0GB");
    }
}
