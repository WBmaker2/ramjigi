function MB($id) { $c = Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$id"; $p = Get-Process -Id $id; "{0:N0}/{1:N0}/commit {2:N0}" -f ($c.WorkingSetPrivate/1MB), ($p.WorkingSet64/1MB), ($p.PrivateMemorySize64/1MB) }
$fill = '$b = [byte[]]::new(600MB); [Random]::new().NextBytes($b); '
$h = Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-Command', ($fill + 'Start-Sleep 900; $b.Length')
$app = $null
foreach ($i in 1..16) { Start-Sleep 15
  if ($i -eq 8) { Start-Process (Get-ChildItem dist/RamJigi-Setup-*.exe).FullName '/S' -Wait; Start-Process "$env:LOCALAPPDATA\Programs\RamJigi\RamJigi.exe" }
  Write-Host ("{0,4}s  {1}" -f ($i*15), (MB $h.Id)) }
Get-MMAgent | Out-String | Write-Host
