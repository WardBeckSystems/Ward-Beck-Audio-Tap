# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Ward-Beck Audio Tap for Windows: installs the Tap for this user and starts it at sign-in.
#   Right-click > Run with PowerShell, or:  powershell -ExecutionPolicy Bypass -File install.ps1
# Everything installs for this user. One step asks for administrator rights (a single UAC
# prompt): the firewall rule for the Tap (SAP / PTP / AES67 / RTSP, Private + Domain networks)
# and the browser policy that lets the Ward-Beck sites reach the Tap on localhost (Chrome's
# Local Network Access; Chrome and Edge). Declined: Windows Firewall and Chrome each ask once.
#
# With the XTM ("Tap with benefits"): the -site download has site\ beside this script and installs it on its own
# (or -Site); http://localhost:8467/ is then the XTM, offline. -NoSite installs the Tap only and removes a site
# installed before; the plain download over a with-site install keeps the site.
#
# SNMP (-Snmp / -NoSnmp): MIB receivers, and an agent on UDP 161 sending the IS-12 tree and the tallies (1161 when the
# Windows SNMP service holds 161). A new install asks; an upgrade keeps the choice ("snmp" in tap.json).
#
# Profile (-Profile listen|local|full): what the Tap may do on the network (docs\INSTALL-PROFILES.md section 2).
# A new install asks with a menu (no default); without a console -Profile is required (exit 2). An upgrade keeps the
# profile in tap.json unless -Profile is given. Lab is Linux only (it runs Docker). Firewall per profile:
#   local   no rule
#   listen  inbound UDP only, for the Tap: 319/320 (PTP), 5353 (mDNS), 9875 (SAP), 5004-65535 (RTP); no TCP
#   full    the program rule (everything the Tap listens on), as before
param([switch]$Site, [switch]$NoSite, [switch]$Snmp, [switch]$NoSnmp, [Alias('Profile')][string]$TapProfile)

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$dest = Join-Path $env:LOCALAPPDATA 'Ward-Beck\Audio Tap'
$exe = Join-Path $dest 'ward-beck-audio-tap.exe'
$task = 'Ward-Beck Audio Tap'
$srcSite = Join-Path $here 'site'
$haveSite = Test-Path (Join-Path $srcSite 'index.html')
if ($Site -and -not $haveSite) { throw '-Site: this download has no site folder (get ward-beck-audio-tap-windows-site.zip)' }

# The install profile, chosen before anything is installed: -Profile, else the one in tap.json, else the menu.
$tapJson = Join-Path $env:APPDATA 'Ward-Beck Audio Tap\tap.json'
$cfg = [ordered]@{}
if (Test-Path $tapJson) {
  try { (Get-Content -Raw $tapJson | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $cfg[$_.Name] = $_.Value } } catch { }
}
$interactive = [Environment]::UserInteractive -and $Host.Name -eq 'ConsoleHost'
if ($TapProfile) {
  $profileName = $TapProfile.ToLower()
  if ($profileName -eq 'lab') { Write-Host 'X -Profile lab: Linux only (the lab runs the NMOS toolkit and the CBC stack in Docker)'; exit 2 }
  if ($profileName -notin 'listen', 'local', 'full') { Write-Host "X -Profile ${TapProfile}: not a profile (listen, local, full)"; exit 2 }
} elseif ($cfg.Contains('profile') -and ($cfg['profile'] -in 'listen', 'local', 'full')) {
  $profileName = [string]$cfg['profile']
} elseif ($interactive) {
  Write-Host 'Install profile (what this Tap may do on the network):'
  Write-Host '  1  Listen only   receive and meter streams; sends and announces nothing'
  Write-Host '  2  Full node     receive, transmit and announce (SAP, RAVENNA, NMOS, RTSP)'
  Write-Host '  3  Local only    this computer only: no network at all'
  $profileName = $null
  while (-not $profileName) {
    switch ("$(Read-Host 'Profile [1-3]')".Trim().ToLower()) {
      { $_ -in '1', 'listen' } { $profileName = 'listen' }
      { $_ -in '2', 'full' } { $profileName = 'full' }
      { $_ -in '3', 'local' } { $profileName = 'local' }
      default { Write-Host '  Type a number from 1 to 3 (there is no default).' }
    }
  }
} else {
  Write-Host 'X New install and no console to ask: give -Profile listen|local|full'; exit 2
}

Write-Host '===================================================================='
Write-Host ' Installing Ward-Beck Audio Tap (Windows)'
Write-Host '===================================================================='

# Stop a running copy so the exe can be replaced.
# The old name too (ward-beck-audio-tab, until 2026-12-13): stopped, and its exe removed below.
Get-Process -Name 'ward-beck-audio-tap', 'ward-beck-audio-tab' -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -Force (Join-Path $here 'ward-beck-audio-tap.exe') $exe
Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $dest 'ward-beck-audio-tab.exe')
foreach ($f in 'README.md', 'LICENSE', 'uninstall.ps1') {
  $p = Join-Path $here $f
  if (Test-Path $p) { Copy-Item -Force $p $dest }
}
Write-Host "OK Executable installed to: $exe"

# The site (the XTM) beside the exe, where the Tap looks: copied as site.new, swapped in, the one before kept as site.prev
$siteDest = Join-Path $dest 'site'
if ($NoSite) {
  foreach ($d in $siteDest, "$siteDest.new", "$siteDest.prev") { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $d }
  Write-Host 'OK Tap only (-NoSite): no XTM installed'
} elseif ($haveSite) {
  Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$siteDest.new", "$siteDest.prev"
  Copy-Item -Recurse -Force $srcSite "$siteDest.new"
  if (Test-Path $siteDest) { Rename-Item $siteDest 'site.prev' }
  Rename-Item "$siteDest.new" 'site'
  Write-Host "OK The XTM installed to: $siteDest"
}
$withSite = Test-Path (Join-Path $siteDest 'index.html')

# SNMP, an install option (SNMP.WBSps.ca): "snmp" in tap.json, beside the Tap's other settings ($cfg read above)
if ($Snmp) { $snmpOn = $true }
elseif ($NoSnmp) { $snmpOn = $false }
elseif ($cfg.Contains('snmp')) { $snmpOn = [bool]$cfg['snmp'] }
elseif ([Environment]::UserInteractive -and $Host.Name -eq 'ConsoleHost') {
  $snmpOn = (Read-Host 'Install SNMP? MIB receivers, and an agent on UDP 161 sending the IS-12 tree and the tallies [y/N]') -match '^[yY]'
} else { $snmpOn = $false }
$cfg['snmp'] = $snmpOn
$cfg['profile'] = $profileName
if (-not $cfg.Contains('test_mode')) { $cfg['test_mode'] = $false }
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $tapJson) | Out-Null
# UTF-8 without a BOM: the Tap reads tap.json as JSON, and a BOM is not JSON
[IO.File]::WriteAllText($tapJson, ($cfg | ConvertTo-Json -Depth 8), (New-Object Text.UTF8Encoding $false))
Write-Host "OK Profile: $profileName (in $tapJson; install again with -Profile to change it and its firewall rule)"
if ($snmpOn) { Write-Host "OK SNMP installed (UDP 161; the Discovery bay's SNMP tab)" } else { Write-Host '- SNMP not installed (install again with -Snmp to add it)' }

# ipMXL-67-30-gst (optional): GStreamer runs the twin transmitters and the gst receivers.
# The Tap also looks in GSTREAMER_1_0_ROOT_MSVC_X86_64 and C:\gstreamer, so PATH need not change.
$gst = (Get-Command 'gst-launch-1.0.exe' -ErrorAction SilentlyContinue) -or $env:GSTREAMER_1_0_ROOT_MSVC_X86_64 -or (Test-Path 'C:\gstreamer\1.0\msvc_x86_64\bin\gst-launch-1.0.exe')
if ($gst) {
  Write-Host 'OK GStreamer found (ipMXL-67-30-gst)'
} elseif (Get-Command 'winget' -ErrorAction SilentlyContinue) {
  try {
    winget install --id gstreamerproject.gstreamer -e --silent --accept-package-agreements --accept-source-agreements | Out-Null
    Write-Host 'OK GStreamer installed (ipMXL-67-30-gst)'
  } catch {
    Write-Host '- GStreamer not installed: the ipMXL-67-30-gst twins wait for it (runtime installer: gstreamer.freedesktop.org)'
  }
} else {
  Write-Host '- GStreamer not installed: the ipMXL-67-30-gst twins wait for it (runtime installer: gstreamer.freedesktop.org)'
}

# Firewall + browser policy: both need administrator rights, so one elevated PowerShell does both.
# Every Tap rule ('Ward-Beck Audio Tap*', any profile) goes first, so a profile change leaves no stale rule.
switch ($profileName) {
  'local' { $fwRule = '' }
  'listen' { $fwRule = "New-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap UDP' -Direction Inbound -Program '$exe' -Protocol UDP -LocalPort '319','320','5353','9875','5004-65535' -Action Allow -Profile Private,Domain | Out-Null" }
  default { $fwRule = "New-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap' -Direction Inbound -Program '$exe' -Action Allow -Profile Private,Domain | Out-Null" }
}
$sites = @('https://[*.]wbsps.ca', 'https://[*.]ward-beck.ca', 'https://[*.]ward-beck.com', 'https://wardbecksystems.github.io', 'https://[*.]apk.audio', 'https://[*.]like.audio', 'https://[*.]mccurdyradio.com', 'https://[*.]mccurdyradio.ca', 'https://[*.]mediaexchangelayer.com')
$admin = @"
`$ErrorActionPreference = 'Stop'
Get-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap*' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
$fwRule
foreach (`$k in 'HKLM:\SOFTWARE\Policies\Google\Chrome\LocalNetworkAccessAllowedForUrls', 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\LocalNetworkAccessAllowedForUrls') {
  New-Item -Force -Path `$k | Out-Null
  `$i = 1; foreach (`$s in '$($sites -join "','")') { New-ItemProperty -Force -Path `$k -Name "`$i" -Value `$s -PropertyType String | Out-Null; `$i++ }
}
"@
try {
  $p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden `
    -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($admin))
  if ($p.ExitCode -eq 0) {
    Write-Host "OK Firewall for the Tap: $(if ($profileName -eq 'local') { 'no rule (local only)' } elseif ($profileName -eq 'listen') { 'UDP in only (listen)' } else { 'open (full)' }); Chrome and Edge allow the Ward-Beck sites to reach it (restart the browser)"
  } else { throw "exit $($p.ExitCode)" }
} catch {
  Write-Host '- Firewall / browser policy not set (administrator declined): Windows Firewall and Chrome each ask once, choose Allow'
}

# Start at sign-in, for this user, hidden, restarted if it stops.
$action = New-ScheduledTaskAction -Execute $exe -Argument '--no-browser'
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
  -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -ExecutionTimeLimit ([TimeSpan]::Zero)
Register-ScheduledTask -TaskName $task -Action $action -Trigger $trigger -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $task
Write-Host "OK Starts at sign-in (Task Scheduler: '$task') and is running now"

Start-Sleep -Seconds 3
try {
  $d = Invoke-RestMethod -Uri 'http://127.0.0.1:8467/api/diagnostics' -TimeoutSec 5
  Write-Host "OK The Tap answers on http://127.0.0.1:8467 (version $($d.tap.version), audio: $($d.tap.audio_backend))"
} catch {
  Write-Host "!! The Tap did not answer yet. Log: $env:LOCALAPPDATA\Ward-Beck\Audio Tap\logs\tap.log"
}
Write-Host ''
if ($withSite) {
  Write-Host 'Installed: the Tap with the XTM. Open http://localhost:8467/ (works offline; the Tap''s page: http://localhost:8467/tap)'
  # no browser (a server, a CI runner): the install is still done, so a failed open is not an error
  try { Start-Process 'http://localhost:8467/' } catch { Write-Host '- No browser opened: open http://localhost:8467/ by hand' }
} else {
  Write-Host 'Installed: the Tap only. Open https://ward-beck.ca (or xtm.wbsps.ca) to meter and route.'
}
Write-Host "Log file:    $env:LOCALAPPDATA\Ward-Beck\Audio Tap\logs\tap.log"
Write-Host 'Diagnostics: http://127.0.0.1:8467/api/diagnostics/bundle  (send this file with any report)'
Write-Host '===================================================================='
