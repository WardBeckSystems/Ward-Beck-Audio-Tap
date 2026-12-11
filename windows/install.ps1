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
param([switch]$Site, [switch]$NoSite)

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$dest = Join-Path $env:LOCALAPPDATA 'Ward-Beck\Audio Tap'
$exe = Join-Path $dest 'ward-beck-audio-tab.exe'
$task = 'Ward-Beck Audio Tap'
$srcSite = Join-Path $here 'site'
$haveSite = Test-Path (Join-Path $srcSite 'index.html')
if ($Site -and -not $haveSite) { throw '-Site: this download has no site folder (get ward-beck-audio-tap-windows-site.zip)' }

Write-Host '===================================================================='
Write-Host ' Installing Ward-Beck Audio Tap (Windows)'
Write-Host '===================================================================='

# Stop a running copy so the exe can be replaced.
Get-Process -Name 'ward-beck-audio-tab' -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -Force (Join-Path $here 'ward-beck-audio-tab.exe') $exe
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
$sites = @('https://[*.]wbsps.ca', 'https://[*.]ward-beck.ca', 'https://[*.]ward-beck.com', 'https://wardbecksystems.github.io', 'https://[*.]apk.audio', 'https://[*.]like.audio', 'https://[*.]mccurdyradio.com', 'https://[*.]mccurdyradio.ca', 'https://[*.]mediaexchangelayer.com')
$admin = @"
`$ErrorActionPreference = 'Stop'
Get-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
New-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap' -Direction Inbound -Program '$exe' -Action Allow -Profile Private,Domain | Out-Null
foreach (`$k in 'HKLM:\SOFTWARE\Policies\Google\Chrome\LocalNetworkAccessAllowedForUrls', 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\LocalNetworkAccessAllowedForUrls') {
  New-Item -Force -Path `$k | Out-Null
  `$i = 1; foreach (`$s in '$($sites -join "','")') { New-ItemProperty -Force -Path `$k -Name "`$i" -Value `$s -PropertyType String | Out-Null; `$i++ }
}
"@
try {
  $p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden `
    -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($admin))
  if ($p.ExitCode -eq 0) {
    Write-Host 'OK Firewall open for the Tap; Chrome and Edge allow the Ward-Beck sites to reach it (restart the browser)'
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
  Start-Process 'http://localhost:8467/'
} else {
  Write-Host 'Installed: the Tap only. Open https://ward-beck.ca (or xtm.wbsps.ca) to meter and route.'
}
Write-Host "Log file:    $env:LOCALAPPDATA\Ward-Beck\Audio Tap\logs\tap.log"
Write-Host 'Diagnostics: http://127.0.0.1:8467/api/diagnostics/bundle  (send this file with any report)'
Write-Host '===================================================================='
