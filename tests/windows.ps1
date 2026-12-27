# 실제 윈도우에서 설치 → 실행 → 최적화 → 제거를 확인합니다. (GitHub Actions용)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr process, uint kind);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  public static string Text(IntPtr h) { var s = new StringBuilder(500); GetWindowText(h, s, 500); return s.ToString(); }
}
'@
function Check($ok, $what) {
  if (-not $ok) {
    if ($app) {
      $app.Refresh()
      Write-Host "프로그램 종료됨: $($app.HasExited)  종료 코드: $('0x{0:X8}' -f $app.ExitCode)"
    }
    Get-Process RamJigi* -ErrorAction SilentlyContinue | Format-Table Id, MainWindowTitle, Responding, StartTime | Out-String | Write-Host
    Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'Application Error' } -MaxEvents 5 -ErrorAction SilentlyContinue |
      Where-Object Message -Match 'RamJigi' | ForEach-Object { Write-Host $_.Message }
    throw "실패: $what"
  }
  Write-Host "통과: $what"
}
function Window { [W]::FindWindow('RamJigiWindow', [NullString]::Value) }
function PrivateMB($id) {
  $c = Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$id"
  [math]::Round($c.WorkingSetPrivate / 1MB, 1)
}
function AvailMB { [math]::Round((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1KB) }

$setup = (Get-ChildItem dist/RamJigi-Setup-*.exe).FullName
$exe = "$env:LOCALAPPDATA\Programs\RamJigi\RamJigi.exe"
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

Start-Process $setup '/S' -Wait
Check (Test-Path $exe) '설치'
Check ((Get-ItemProperty $run).RamJigi -like '*--tray') '자동 실행 등록'

$app = Start-Process $exe '--tray' -PassThru
Start-Sleep 8
Check (-not $app.HasExited) '트레이로 실행'
Check ((Window) -ne [IntPtr]::Zero) '창 찾기'
Check (-not [W]::IsWindowVisible((Window))) '창이 숨겨진 채 시작'
$hidden = PrivateMB $app.Id

Start-Process $exe
Start-Sleep 8
Check ([W]::IsWindowVisible((Window))) '다시 실행하면 창이 열림'

# 쉬는 프로그램, 계속 일하는 프로그램, 창이 있는 프로그램을 하나씩 준비합니다.
# 윈도우도 오래 쉬는 프로그램을 스스로 조금씩 정리하므로, Idle은 누르기 직전까지 20초마다
# 메모리를 살짝 건드려 유지합니다. (CPU는 거의 쓰지 않아 램지기에는 쉬는 것으로 보입니다.)
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
$stop = "$env:TEMP\idle-stop"
function Build($name, $body) {
  Set-Content "$env:TEMP\$name.cs" "using System; using System.IO; using System.Threading; using System.Windows.Forms; public static class P { static byte[] b = new byte[300 << 20]; static void Touch() { for (int i = 0; i < b.Length; i += 4096) b[i]++; } [STAThread] public static void Main(string[] a) { new Random().NextBytes(b); $body } }"
  $null = & $csc /nologo /target:winexe "/out:$env:TEMP\$name.exe" "$env:TEMP\$name.cs"
}
Build Idle 'while (true) { if (!File.Exists(a[0])) Touch(); Thread.Sleep(20000); }'
Build Busy 'while (true) Touch();'
Build BigApp 'Application.Run(new Form { Text = "BigApp" });'
$idle = Start-Process "$env:TEMP\Idle.exe" "`"$stop`"" -PassThru
$busy = Start-Process "$env:TEMP\Busy.exe" -PassThru
$big = Start-Process "$env:TEMP\BigApp.exe" -PassThru

# 창을 연 채 두고 자체 메모리와 핸들이 계속 늘어나는지도 함께 봅니다.
function Usage { $app.Refresh(); [pscustomobject]@{
  Commit = [math]::Round($app.PrivateMemorySize64 / 1MB, 2); Handles = $app.HandleCount
  Gdi = [W]::GetGuiResources($app.Handle, 0); User = [W]::GetGuiResources($app.Handle, 1) } }
Start-Sleep 40
$u1 = Usage
Start-Sleep 210
$u2 = Usage
Check ($u2.Commit - $u1.Commit -lt 0.5 -and $u2.Handles - $u1.Handles -lt 10 -and $u2.Gdi - $u1.Gdi -lt 5 -and $u2.User - $u1.User -lt 5) "3분 반 동안 누수 없음 ($u1 → $u2)"

$BM_CLICK = 0x00F5
function Click($h) { $null = [W]::PostMessage($h, $BM_CLICK, [IntPtr]::Zero, [IntPtr]::Zero) }
Set-Content $stop ''
$before = AvailMB
$idleBefore = PrivateMB $idle.Id
$busyBefore = PrivateMB $busy.Id
Click ([W]::GetDlgItem((Window), 101))
Start-Sleep 14
$after = AvailMB
$idleAfter = PrivateMB $idle.Id
$busyAfter = PrivateMB $busy.Id
Check (-not $app.HasExited) '최적화 뒤에도 정상 실행'
Check ($idleBefore -gt 250) "정리 전에는 메모리를 차지하고 있음 ($idleBefore MB)"
Check ($idleAfter -lt $idleBefore / 2) "쉬는 프로그램은 정리 ($idleBefore → $idleAfter MB)"
Check ($busyAfter -gt $busyBefore * 0.9) "일하는 프로그램은 그대로 ($busyBefore → $busyAfter MB)"
Check (-not $idle.HasExited) '정리된 프로그램도 계속 실행'
$shown = PrivateMB $app.Id
Check ($hidden -lt 15 -and $shown -lt 25) "자체 메모리 (트레이 $hidden MB, 창 $shown MB)"
Write-Host "::notice title=측정값::자체 메모리 트레이 $hidden MB, 창 $shown MB / 쉬는 프로그램 $idleBefore → $idleAfter MB / 일하는 프로그램 $busyBefore → $busyAfter MB / 사용 가능 $before → $after MB"
Start-Sleep 60
$later = AvailMB
$idleLater = PrivateMB $idle.Id
Check ($idleLater -lt $idleBefore / 2) "1분 뒤에도 정리된 상태 유지 ($idleLater MB, 사용 가능 $before → $after → $later MB)"
Stop-Process $idle, $busy

# 종료 버튼: 목록에서 BigApp을 찾을 때까지 줄마다 눌러 확인 창의 내용을 봅니다.
function Ask { [W]::FindWindow('#32770', '램지기') }
$closed = $false
foreach ($row in 201..205) {
  $button = [W]::GetDlgItem((Window), $row)
  if (-not [W]::IsWindowVisible($button)) { continue }
  Click $button
  Start-Sleep 2
  $text = [W]::Text([W]::GetDlgItem((Ask), 0xFFFF))
  Write-Host "확인 창: $($text -replace '\s+', ' ')"
  if ($text -like 'BigApp*') {
    Click ([W]::GetDlgItem((Ask), 6)) # 예
    $closed = $big.WaitForExit(10000)
    break
  }
  Click ([W]::GetDlgItem((Ask), 7)) # 아니요
  Start-Sleep 1
}
Check $closed '종료 버튼으로 앱 종료'

# 실행 중 덮어쓰기 설치. 꺼 둔 자동 실행이 다시 켜지지 않아야 합니다.
Remove-ItemProperty $run RamJigi
# -Wait는 다시 실행된 램지기까지 기다리므로 설치 프로그램만 기다립니다.
(Start-Process $setup '/S /RELAUNCH' -PassThru).WaitForExit()
Start-Sleep 5
Check $app.HasExited '업데이트 설치 전에 이전 프로그램 종료'
Check ([W]::IsWindowVisible((Window))) '업데이트 뒤 자동으로 다시 실행'
Check ($null -eq (Get-ItemProperty $run).RamJigi) '꺼 둔 자동 실행 유지'

Start-Process "$env:LOCALAPPDATA\Programs\RamJigi\Uninstall.exe" '/S' -Wait
Start-Sleep 5
Check (-not (Test-Path $exe)) '제거'
Check ((Window) -eq [IntPtr]::Zero) '제거할 때 종료'
