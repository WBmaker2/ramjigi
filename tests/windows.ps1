# 실제 윈도우에서 설치 → 실행 → 최적화 → 제거를 확인합니다. (GitHub Actions용)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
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
$shown = PrivateMB $app.Id

# 쓰고 나서 가만히 있는 1GB 프로그램을 만들어 정리되는지 봅니다.
$hog = Start-Process pwsh -PassThru -ArgumentList '-NoProfile', '-Command', '$b = [byte[]]::new(1GB); for ($i = 0; $i -lt 1GB; $i += 4096) { $b[$i] = 1 }; Start-Sleep 300; $b.Length'
Start-Sleep 25
$before = AvailMB
$hogBefore = PrivateMB $hog.Id
$null = [W]::PostMessage([W]::GetDlgItem((Window), 101), 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) # BM_CLICK
Start-Sleep 14
$after = AvailMB
$hogAfter = PrivateMB $hog.Id
Check (-not $app.HasExited) '최적화 뒤에도 정상 실행'
Check ($hogAfter -lt $hogBefore / 2) "쉬는 프로그램의 메모리 정리 ($hogBefore → $hogAfter MB)"
Check (-not $hog.HasExited) '정리된 프로그램도 계속 실행'
Stop-Process $hog

Check ($hidden -lt 15 -and $shown -lt 25) "자체 메모리 (트레이 $hidden MB, 창 $shown MB)"
Write-Host "::notice title=측정값::자체 메모리 트레이 $hidden MB, 창 $shown MB / 쉬는 프로그램 $hogBefore → $hogAfter MB / 사용 가능 $before → $after MB"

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
