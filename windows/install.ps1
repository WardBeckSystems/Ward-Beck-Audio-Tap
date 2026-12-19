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
# Windows SNMP service holds 161). On like every line of the list; -NoSnmp (or its number) leaves it out ("snmp" in tap.json).
#
# Profile (-Profile listen|local|full): what the Tap may do on the network (docs\INSTALL-PROFILES.md section 2).
# A new install asks with a menu (no default); without a console -Profile is required (exit 2). An upgrade keeps the
# profile in tap.json unless -Profile is given. Lab is Linux only (it runs Docker). Firewall per profile:
#   local   no rule
#   listen  inbound UDP only, for the Tap: 319/320 (PTP), 5353 (mDNS), 9875 (SAP), 5004-65535 (RTP); no TCP
#   full    the program rule (everything the Tap listens on), as before
#
# After the profile, the installer prints one list of everything it will change and asks one time: Enter = as marked,
# numbers = change those lines. Nothing is installed or written before the answer. Every line starts ticked, on an
# update too (user, 2026-12-17: "select all should be the default"); what was left out is noted in tap.json
# ("left_out"). Windows' own clock service is never touched.
#   -Yes                 no question: accepts the list (for scripts; with -Profile on a new install)
#   -Without NAME,NAME   leaves lines of the list out
#   -With NAME,NAME      puts lines in (they start ticked; kept for scripts)
#                        names: gstreamer browsers firewall snmp site
# With no console and no -Yes, an update goes on with every line ticked and a new install stops with exit 2.
param([switch]$Site, [switch]$NoSite, [switch]$Snmp, [switch]$NoSnmp, [Alias('Profile')][string]$TapProfile,
  [switch]$Yes, [string[]]$With, [string[]]$Without)

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$dest = Join-Path $env:LOCALAPPDATA 'Ward-Beck\Audio Tap'
$exe = Join-Path $dest 'ward-beck-audio-tap.exe'
$task = 'Ward-Beck Audio Tap'
$srcSite = Join-Path $here 'site'
$haveSite = Test-Path (Join-Path $srcSite 'index.html')
# -With and -Without: "a,b" from -File comes as one text. -Site and -Snmp are the same choices.
$names = 'gstreamer', 'browsers', 'firewall', 'snmp', 'site'
$putIn = @(@($With) -split '[,\s]+' | Where-Object { $_ } | ForEach-Object { $_.ToLower() })
$takeOut = @(@($Without) -split '[,\s]+' | Where-Object { $_ } | ForEach-Object { $_.ToLower() })
if ($Site) { $putIn += 'site' }
if ($Snmp) { $putIn += 'snmp' }
if ($NoSite) { $takeOut += 'site' }
if ($NoSnmp) { $takeOut += 'snmp' }
foreach ($n in $putIn + $takeOut) {
  if ($n -notin $names) { Write-Host "X -With / -Without ${n}: not a line of the list ($($names -join ', '))"; exit 2 }
}
foreach ($n in $putIn) { if ($n -in $takeOut) { Write-Host "X ${n}: asked for and left out at the same time"; exit 2 } }
$Site = 'site' -in $putIn
$NoSite = 'site' -in $takeOut
if ($Site -and -not $haveSite) { throw '-Site: this download has no site folder (get ward-beck-audio-tap-windows-site.zip)' }

# The install profile, chosen before anything is installed: -Profile, else the one in tap.json, else the menu.
$tapJson = Join-Path $env:APPDATA 'Ward-Beck Audio Tap\tap.json'
$cfg = [ordered]@{}
if (Test-Path $tapJson) {
  try { (Get-Content -Raw $tapJson | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $cfg[$_.Name] = $_.Value } } catch { }
}
# A script or a CI runner has the console host too, but its input is not a person's: never wait for an answer there.
# Test hook: WBS_INSTALL_TTY=1 asks anyway.
$interactive = ([Environment]::UserInteractive -and $Host.Name -eq 'ConsoleHost' -and -not [Console]::IsInputRedirected) -or $env:WBS_INSTALL_TTY -eq '1'
$update = $cfg.Contains('profile') -and ($cfg['profile'] -in 'listen', 'local', 'full')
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

# The list of changes, and the one question. Up to the answer this script only looks; it installs and writes nothing.
$siteDest = Join-Path $dest 'site'
$gst = (Get-Command 'gst-launch-1.0.exe' -ErrorAction SilentlyContinue) -or $env:GSTREAMER_1_0_ROOT_MSVC_X86_64 -or (Test-Path 'C:\gstreamer\1.0\msvc_x86_64\bin\gst-launch-1.0.exe')
$leftBefore = @("$($cfg['left_out'])" -split '\s+' | Where-Object { $_ })
$always = @(
  "the Tap: $dest, and its settings ($tapJson)"
  "its start at sign-in, and started now (Task Scheduler: '$task')"
)
$lines = New-Object System.Collections.ArrayList
# Why: how a line stands: -With / -Without, else on (user, 2026-12-17: "select all should be the default")
function Add-Line([string]$name, [bool]$on, [string]$text) {
  $on = $true
  if ($name -in $putIn) { $on = $true }
  if ($name -in $takeOut) { $on = $false }
  [void]$lines.Add([pscustomobject]@{ Name = $name; On = $on; Text = $text })
}
# Why: each step below asks this first. A name that is not on the list is off.
function Test-Line([string]$name) { [bool]($lines | Where-Object { $_.Name -eq $name -and $_.On }) }
if ($haveSite) { Add-Line 'site' $true "the XTM web app, offline copy ($siteDest)" }
elseif ($NoSite -and (Test-Path $siteDest)) { $always += "the XTM removed (-NoSite: $siteDest)" }
if (-not $gst -and (Get-Command 'winget' -ErrorAction SilentlyContinue)) {
  Add-Line 'gstreamer' $true 'program for the GStreamer streams (winget install gstreamerproject.gstreamer)'
}
$fwText = switch ($profileName) {
  'local' { 'none open, the rules of other profiles removed' }
  'listen' { 'UDP 319, 320, 5353, 9875, 5004-65535 in' }
  default { 'the Tap may take every connection' }
}
Add-Line 'firewall' $true "Windows Firewall rule of the $profileName profile (administrator; Private and Domain networks): $fwText"
Add-Line 'browsers' $true 'Chrome and Edge policy: the Ward-Beck sites may reach the Tap on this computer (administrator, registry)'
# SNMP: ticked like every line, on an update too; -NoSnmp or its number leaves it out (user, 2026-12-17)
Add-Line 'snmp' $true 'SNMP in the Tap: MIB receivers, and an agent on UDP 161 sending the IS-12 tree and the tallies'
if ($gst) { Write-Host 'Already here, not touched: GStreamer' }
Write-Host 'Nothing is installed or changed yet. This install will do these:'
foreach ($a in $always) { Write-Host "  -     $a" }
for ($i = 0; $i -lt $lines.Count; $i++) {
  Write-Host (' [{0}] {1,2}  {2,-11} {3}' -f $(if ($lines[$i].On) { 'x' } else { ' ' }), ($i + 1), $lines[$i].Name, $lines[$i].Text)
}
if ($Yes) { Write-Host '-Yes: going on as marked' }
elseif ($interactive) {
  Write-Host '[x] = will be done. A number changes its line: [x] is left out, [ ] goes in.'
  while ($true) {
    $ans = "$(Read-Host 'Enter = go on as marked, numbers (like: 2 5) = change those lines and go on, n = stop')".Trim()
    if ($ans -match '^(n|no|q)$') { Write-Host 'Stopped: nothing was installed'; exit 2 }
    if ($ans -match '^(y|yes)$') { $ans = '' }
    if ($ans -notmatch '^[0-9,\s]*$') { Write-Host '  Only the numbers of the list, please.'; continue }
    $picked = @($ans -split '[,\s]+' | Where-Object { $_ } | ForEach-Object { [decimal]$_ } | Select-Object -Unique)
    $bad = @($picked | Where-Object { $_ -lt 1 -or $_ -gt $lines.Count })
    if ($bad.Count) { Write-Host "  There is no line $($bad[0]) (1 to $($lines.Count))."; continue }
    foreach ($n in $picked) { $l = $lines[[int]$n - 1]; $l.On = -not $l.On }
    break
  }
} elseif ($update) { Write-Host 'Update with no console to ask: going on as marked' }
else {
  Write-Host 'X New install and no console to ask: give -Yes to accept the list (-Without NAME leaves a line out, -With NAME puts one in). Nothing was installed.'; exit 2
}
$off = @($lines | Where-Object { -not $_.On } | ForEach-Object { $_.Name })
Write-Host "Left out: $(if ($off.Count) { $off -join ' ' } else { 'nothing' })"
Write-Host '--------------------------------------------------------------------'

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
if ($haveSite -and -not (Test-Line 'site')) { $NoSite = $true }
if ($NoSite) {
  foreach ($d in $siteDest, "$siteDest.new", "$siteDest.prev") { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $d }
  Write-Host '- The XTM left out: use https://xtm.wbsps.ca, or install again with -Site'
} elseif ($haveSite) {
  Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$siteDest.new", "$siteDest.prev"
  Copy-Item -Recurse -Force $srcSite "$siteDest.new"
  if (Test-Path $siteDest) { Rename-Item $siteDest 'site.prev' }
  Rename-Item "$siteDest.new" 'site'
  Write-Host "OK The XTM installed to: $siteDest"
}
$withSite = Test-Path (Join-Path $siteDest 'index.html')

# SNMP, an install option (SNMP.WBSps.ca): "snmp" in tap.json, beside the Tap's other settings ($cfg read above)
$snmpOn = Test-Line 'snmp'
$cfg['snmp'] = $snmpOn
$cfg['profile'] = $profileName
# The lines left out, so that an update leaves them out too (SNMP has its own key). One that is not on this list (a
# download without the site, GStreamer there already) keeps the choice made before.
$listed = @($lines | ForEach-Object { $_.Name })
$cfg['left_out'] = (@($leftBefore | Where-Object { $_ -notin $listed }) + @($off | Where-Object { $_ -ne 'snmp' })) -join ' '
if (-not $cfg.Contains('test_mode')) { $cfg['test_mode'] = $false }
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $tapJson) | Out-Null
# UTF-8 without a BOM: the Tap reads tap.json as JSON, and a BOM is not JSON
[IO.File]::WriteAllText($tapJson, ($cfg | ConvertTo-Json -Depth 8), (New-Object Text.UTF8Encoding $false))
Write-Host "OK Profile: $profileName (in $tapJson; install again with -Profile to change it and its firewall rule)"
if ($snmpOn) { Write-Host "OK SNMP installed (UDP 161; the Discovery bay's SNMP tab)" } else { Write-Host '- SNMP not installed (install again with -Snmp to add it)' }

# ipMXL-67-30-gst (optional): GStreamer runs the twin transmitters and the gst receivers.
# The Tap also looks in GSTREAMER_1_0_ROOT_MSVC_X86_64 and C:\gstreamer, so PATH need not change.
if ($gst) {
  Write-Host 'OK GStreamer found (ipMXL-67-30-gst)'
} elseif (Test-Line 'gstreamer') {
  try {
    winget install --id gstreamerproject.gstreamer -e --silent --accept-package-agreements --accept-source-agreements | Out-Null
    Write-Host 'OK GStreamer installed (ipMXL-67-30-gst)'
  } catch {
    Write-Host '- GStreamer not installed: the ipMXL-67-30-gst twins wait for it (runtime installer: gstreamer.freedesktop.org)'
  }
} else {
  Write-Host '- GStreamer not installed: the ipMXL-67-30-gst twins and the gst receivers stay off; the rest of the Tap works (runtime installer: gstreamer.freedesktop.org)'
}

# Firewall + browser policy: both need administrator rights, so one elevated PowerShell does the ones
# that are on the list; with both left out Windows asks for no administrator.
# Every Tap rule ('Ward-Beck Audio Tap*', any profile) goes first, so a profile change leaves no stale rule.
switch ($profileName) {
  'local' { $fwRule = '' }
  'listen' { $fwRule = "New-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap UDP' -Direction Inbound -Program '$exe' -Protocol UDP -LocalPort '319','320','5353','9875','5004-65535' -Action Allow -Profile Private,Domain | Out-Null" }
  default { $fwRule = "New-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap' -Direction Inbound -Program '$exe' -Action Allow -Profile Private,Domain | Out-Null" }
}
$sites = @('https://[*.]wbsps.ca', 'https://[*.]ward-beck.ca', 'https://[*.]ward-beck.com', 'https://wardbecksystems.github.io', 'https://[*.]apk.audio', 'https://[*.]like.audio', 'https://[*.]mccurdyradio.com', 'https://[*.]mccurdyradio.ca', 'https://[*.]mediaexchangelayer.com', 'https://[*.]leitchclocks.com', 'https://[*.]leitchtechnology.com', 'https://[*.]leitchtechnology.ca')
$admin = "`$ErrorActionPreference = 'Stop'`n"
if (Test-Line 'firewall') {
  $admin += @"
Get-NetFirewallRule -DisplayName 'Ward-Beck Audio Tap*' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
$fwRule

"@
} else { Write-Host '- Firewall left as it is, rules of an earlier install too: Windows Firewall may ask once about the Tap' }
if (Test-Line 'browsers') {
  $admin += @"
foreach (`$k in 'HKLM:\SOFTWARE\Policies\Google\Chrome\LocalNetworkAccessAllowedForUrls', 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\LocalNetworkAccessAllowedForUrls') {
  New-Item -Force -Path `$k | Out-Null
  `$i = 1; foreach (`$s in '$($sites -join "','")') { New-ItemProperty -Force -Path `$k -Name "`$i" -Value `$s -PropertyType String | Out-Null; `$i++ }
}
"@
} else { Write-Host '- Browser policy left out: Chrome and Edge ask once if a Ward-Beck site may reach this computer; choose Allow. A policy from an earlier install stays (uninstall.ps1 removes it)' }
if ((Test-Line 'firewall') -or (Test-Line 'browsers')) {
  try {
    # the brackets around [Convert]::... matter: without them PowerShell passes that text itself, and the step fails
    $p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden `
      -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($admin)))
    if ($p.ExitCode -ne 0) { throw "exit $($p.ExitCode)" }
    if (Test-Line 'firewall') { Write-Host "OK Firewall for the Tap: $(if ($profileName -eq 'local') { 'no rule (local only)' } elseif ($profileName -eq 'listen') { 'UDP in only (listen)' } else { 'open (full)' })" }
    if (Test-Line 'browsers') { Write-Host 'OK Chrome and Edge allow the Ward-Beck sites to reach the Tap (restart the browser)' }
  } catch {
    Write-Host '- Firewall / browser policy not set (administrator declined): Windows Firewall and Chrome each ask once, choose Allow'
  }
}

# Start at sign-in, for this user, hidden. --keep starts the Tap again after every exit (3 s later, at most 5 starts in
# 60 s) except an ABANDON (exit 75), as the Linux service does (#41). Task Scheduler's own restart has no such rule (no
# restart after exit 0, no exception for 75), so it is not set.
$action = New-ScheduledTaskAction -Execute $exe -Argument '--keep --no-browser'
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero)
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
