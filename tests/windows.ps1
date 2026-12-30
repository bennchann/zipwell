# Installs, uses, updates and removes the real app on Windows.
# windows.ps1 <version> <setup> <old setup that asks 127.0.0.1:8099 for updates>
param($Version, $Setup, $OldSetup)
$ErrorActionPreference = "Stop"
$app = "$env:LOCALAPPDATA\Programs\Zipwell"
$exe = "$app\Zipwell.exe"
$data = "$env:APPDATA\Zipwell"
$classes = "HKCU:\Software\Classes"
function Check($ok, $what) { if (-not $ok) { throw "Failed: $what" }; "ok: $what" }
function Run($file, $arguments, $seconds = 60) {
  $p = Start-Process $file $arguments -PassThru
  $null = $p.Handle
  if (-not $p.WaitForExit($seconds * 1000)) { throw "$file $arguments didn't finish" }
  $p.ExitCode
}
function Settle($what, $test) {
  $end = (Get-Date).AddSeconds(90)
  while (-not (& $test)) {
    if ((Get-Date) -gt $end) {
      Get-ChildItem $app, $data -Recurse -ErrorAction SilentlyContinue | Out-Host
      Get-Process Zipwell -ErrorAction SilentlyContinue | Format-Table Id, MainWindowTitle, Responding | Out-Host
      Get-Content "$data\update-error.txt" -ErrorAction SilentlyContinue | Out-Host
      throw "Failed: $what"
    }
    Start-Sleep 1
  }
  "ok: $what"
}

New-Item -ItemType Directory $data -Force | Out-Null
'{"open_folder":false,"auto_update":false}' | Set-Content "$data\settings.json"
Check ((Run $Setup "/S") -eq 0 -and (Test-Path $exe)) "installs"
$command = (Get-Item -LiteralPath "$classes\SystemFileAssociations\.zip\shell\Zipwell.Extract\command").GetValue("")
Check ($command -eq "`"$exe`" --extract `"%1`"") "right-click item"

# A downloaded zip: opens, extracts, closes, and its files keep the download warning
$work = "$env:RUNNER_TEMP\use it"
New-Item -ItemType Directory $work | Out-Null
Copy-Item target\fixtures\one-folder.zip "$work\my zip.zip"
Set-Content "$work\my zip.zip" -Stream Zone.Identifier "[ZoneTransfer]`r`nZoneId=3`r`nHostUrl=https://example.com/a.zip"
# This machine has no OpenGL, so the first copy hands over to one that uses Direct3D
Run $exe "`"$work\my zip.zip`"" | Out-Null
Settle "extracts by itself" { (Get-ChildItem "$work\report" -Recurse -File -ErrorAction SilentlyContinue).Count -eq 300 }
Settle "closes by itself" { -not (Get-Process Zipwell -ErrorAction SilentlyContinue) }
$mark = Get-Content "$work\report\part5\file250.txt" -Stream Zone.Identifier -Raw
Check ($mark -match "ZoneId=3" -and $mark -notmatch "example") "files keep the download mark"

# An installed old version finds the new one, and replaces itself once it is closed
$new = (Get-FileHash $exe).Hash
Check ((Run $OldSetup "/S") -eq 0 -and (Get-FileHash $exe).Hash -ne $new) "old version is in place"
$feed = Start-Process python "tests\update_feed.py 8099 `"$Setup`" 99.0.0" -PassThru
Start-Sleep 2
'{"open_folder":false}' | Set-Content "$data\settings.json"
Remove-Item "$data\last-check" -ErrorAction SilentlyContinue
Start-Process $exe
Settle "window opens" { Get-Process Zipwell -ErrorAction SilentlyContinue | Where-Object MainWindowTitle -eq "Zipwell" }
Settle "downloads the update" { Test-Path "$data\update\Zipwell-Setup.exe" }
Start-Sleep 5
Check ((Get-Process Zipwell | Where-Object MainWindowTitle -eq "Zipwell") -and (Get-FileHash $exe).Hash -ne $new) "waits while the window is open"
Get-Process Zipwell | Where-Object MainWindowTitle | ForEach-Object { $_.CloseMainWindow() | Out-Null }
Settle "updates itself after closing" { (Test-Path $exe) -and (Get-FileHash $exe).Hash -eq $new }
Settle "background copy ends" { -not (Get-Process Zipwell -ErrorAction SilentlyContinue) }
Stop-Process $feed.Id

Start-Process "$app\Uninstall.exe" "/S" -Wait
Settle "uninstalls" { -not (Test-Path $exe) -and -not (Test-Path $data) -and -not (Test-Path -LiteralPath "$classes\Zipwell.Archive") }
