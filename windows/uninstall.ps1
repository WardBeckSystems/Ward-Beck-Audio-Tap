# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Removes the Ward-Beck Audio Tap for this user (the log folder is kept), and its firewall rules of every profile.
# tap.json (the profile, TEST MODE, the SNMP choice) stays for a reinstall; -Purge removes it too.
param([switch]$Purge)

$task = 'Ward-Beck Audio Tap'
$dest = Join-Path $env:LOCALAPPDATA 'Ward-Beck\Audio Tap'
Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue
Get-Process -Name 'ward-beck-audio-tap', 'ward-beck-audio-tab' -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
# Firewall rule + browser policy (administrator; skipped if declined)
$admin = @'
Get-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap*' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
Remove-Item -Force -ErrorAction SilentlyContinue 'HKLM:\SOFTWARE\Policies\Google\Chrome\LocalNetworkAccessAllowedForUrls', 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\LocalNetworkAccessAllowedForUrls'
'@
try { Start-Process powershell -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '-NoProfile', '-EncodedCommand', ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($admin))) } catch {}
Get-ChildItem $dest -File -ErrorAction SilentlyContinue | Remove-Item -Force
# the XTM site (with-benefits install) and its swap folders; logs stay
foreach ($d in 'site', 'site.new', 'site.prev') { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $dest $d) }
$tapJson = Join-Path $env:APPDATA 'Ward-Beck Audio Tap\tap.json'
if ($Purge) {
  Remove-Item -Force -ErrorAction SilentlyContinue $tapJson
  Write-Host 'tap.json removed (-Purge)'
} elseif (Test-Path $tapJson) { Write-Host "Kept $tapJson (the profile for a reinstall; -Purge removes it)" }
Write-Host "Ward-Beck Audio Tap removed. Logs kept in $dest\logs"
