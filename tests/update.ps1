# 배포가 끝난 뒤, 이전 버전이 업데이트 알림을 띄우고 새 버전으로 바뀌는지 확인합니다. (GitHub Actions용)
param([Parameter(Mandatory)][string]$Latest)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  public static string Text(IntPtr h) { var s = new StringBuilder(500); GetWindowText(h, s, 500); return s.ToString(); }
}
'@
$exe = "$env:LOCALAPPDATA\Programs\RamJigi\RamJigi.exe"
function Version { (Get-Item $exe).VersionInfo.FileVersion }
function WaitFor($what, [scriptblock]$test) {
  foreach ($i in 1..60) {
    if (& $test) { Write-Host "통과: $what"; return }
    Start-Sleep 1
  }
  throw "실패: $what"
}
function Dialog { [W]::FindWindow('#32770', '램지기 업데이트') }

Start-Process (Get-ChildItem dist/RamJigi-Setup-*.exe).FullName '/S' -Wait
Write-Host "설치된 이전 버전: $(Version)"
$null = Start-Process $exe '--tray' -PassThru
WaitFor '업데이트 알림' { (Dialog) -ne [IntPtr]::Zero }
Write-Host ([W]::Text([W]::GetDlgItem((Dialog), 0xFFFF)))
$null = [W]::PostMessage([W]::GetDlgItem((Dialog), 6), 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) # "예" 누르기
WaitFor "새 버전 $Latest 설치" { (Test-Path $exe) -and (Version) -like "$Latest*" }
WaitFor '새 버전 자동 실행' { [W]::FindWindow('RamJigiWindow', [NullString]::Value) -ne [IntPtr]::Zero }
Start-Sleep 10
if ((Dialog) -ne [IntPtr]::Zero) { throw '실패: 최신 버전인데 알림이 또 나옴' }
Write-Host '통과: 최신 버전에서는 알림 없음'
