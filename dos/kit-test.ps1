# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
<#
.SYNOPSIS
  The IP Plant Kit install test (Windows), self-test only: steps 3-8 of linux/kit-test.sh against the Tap already
  running. It writes a report file.

.DESCRIPTION
  Why: the Windows result of the 2.3 test (XTM#11) must be a file that a tester sends, not a description (XTM#7).

    3 tap         the Tap answers on 127.0.0.1:8467
    4 xtm         XTM opens at https://xtm.wbsps.ca and may talk to the Tap (CORS + private network)
    5 meters      the meter stream runs and a meter has level
    6 discovery   Discovery lists the Tap's own AES67 sender, and its SAP announcement is on the wire
    7 playback    an AES67 receiver gets that sender (RTP packets with audio in them)
    8 nmos        the Tap's NMOS IS-04 node shows up in the NMOS toolkit's registry

  Steps 1-2 (download, start) are done by hand: unzip, double-click WARD-BECK-TAP.bat. The person's questions of the Linux test are not here: do them by
  hand (play a sound, see XTM's meters move) and write what you saw in the report.

  The steps follow the Tap's profile (GET /api/profile), as in the Linux test: in listen and local the Tap must send and
  announce nothing, so step 6 checks that no transmitter runs, step 7 is skipped and step 8 checks the registry does
  not list the Tap. With TEST MODE off the Tap holds its test flows: step 6 checks none runs and step 7 is skipped.

  Exit status: 0 when every step passed, 1 otherwise. Report:
  %LOCALAPPDATA%\Ward-Beck\Audio Tap\kit-test-<time>.txt

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File kit-test.ps1 --check
  powershell -NoProfile -ExecutionPolicy Bypass -File kit-test.ps1 -Check -Port 8467 -Keep
#>
param(
  [switch]$Check,
  [int]$Port = 8467,
  [switch]$Keep,
  [Parameter(ValueFromRemainingArguments = $true)] [string[]]$Rest
)
$ErrorActionPreference = 'Continue'
# The Linux spelling (--check, --keep, --port=N) works too.
foreach ($a in $Rest) {
  switch -regex ($a) {
    '^--check$' { $Check = $true }
    '^--keep$' { $Keep = $true }
    '^--port=(\d+)$' { $Port = [int]$Matches[1] }
    '^(-h|--help)$' { Get-Help $PSCommandPath -Detailed; exit 0 }
    default { Write-Host "unknown option: $a (see --help)"; exit 2 }
  }
}
if (-not $Check) {
  Write-Host 'Only the self-test is here: run it with --check (the person''s steps are in docs\manual\windows.html).'
  exit 2
}

$TAP = "http://127.0.0.1:$Port"
$XTM = 'https://xtm.wbsps.ca'
$STATE = Join-Path $env:LOCALAPPDATA 'Ward-Beck\Audio Tap'
New-Item -ItemType Directory -Force -Path $STATE | Out-Null
$REPORT = Join-Path $STATE ("kit-test-{0}.txt" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
$T0 = Get-Date
$script:PASS = 0; $script:FAIL = 0

# Why (each helper): the same report lines as kit-test.sh (PASS/FAIL/SKIP <s> <text>), so one reader reads both.
function El { [int]((Get-Date) - $T0).TotalSeconds }
function Log([string]$t) { Add-Content -Path $REPORT -Value $t -Encoding UTF8 }
function Ok([string]$t) { $script:PASS++; Write-Host "  + $t" -ForegroundColor Green; Log "PASS $(El)s $t" }
function No([string]$t, [string]$hint = '') {
  $script:FAIL++; Write-Host "  x $t" -ForegroundColor Red
  if ($hint) { Write-Host "    $hint" -ForegroundColor Yellow; Log "FAIL $(El)s $t :: $hint" } else { Log "FAIL $(El)s $t" }
}
function Skip([string]$t) { Write-Host "  - $t" -ForegroundColor Yellow; Log "SKIP $(El)s $t" }
function Step([string]$t) { Write-Host ""; Write-Host "$t  ($(El)s)" -ForegroundColor White; Log "-- $t at $(El)s" }
# Why: GET and POST give $null on any fault, so one failed call fails one check, not the run.
function Get-Tap([string]$path, [int]$sec = 30) {
  try { Invoke-RestMethod -Uri "$TAP$path" -TimeoutSec $sec -UseBasicParsing } catch { $null }
}
function Post-Tap([string]$path, [string]$body) {
  try { Invoke-RestMethod -Uri "$TAP$path" -Method Post -ContentType 'application/json' -Body $body -TimeoutSec 30 -UseBasicParsing } catch { $null }
}
# Why: a UDP socket that has joined a multicast group, for the SAP and RTP checks (Windows binds to the port, not the group).
function Join-Group([string]$group, [int]$port) {
  $u = New-Object System.Net.Sockets.UdpClient
  $u.Client.SetSocketOption([System.Net.Sockets.SocketOptionLevel]::Socket, [System.Net.Sockets.SocketOptionName]::ReuseAddress, $true)
  $u.Client.Bind((New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Any, $port)))
  $u.JoinMulticastGroup([System.Net.IPAddress]::Parse($group))
  $u.Client.ReceiveTimeout = 500
  $u
}

Log "Ward-Beck Audio Tap - IP Plant Kit install test (Windows) - $(Get-Date -Format o) - $([Environment]::OSVersion.VersionString) - check=1"
Write-Host "Ward-Beck Audio Tap - IP Plant Kit install test (Windows)  (report: $REPORT)"

# ---- 3 the Tap answers ---------------------------------------------------------------------------
Step '3 tap'
$up = $false
for ($i = 0; $i -lt 30; $i++) { if (Get-Tap '/api/status' 5) { $up = $true; break }; Start-Sleep 1 }
if (-not $up) {
  No "no Tap on $TAP" 'start WARD-BECK-TAP.bat; log: %LOCALAPPDATA%\Ward-Beck\Audio Tap\logs\tap.log'
  Write-Host 'The Tap is not running: the other steps need it.' -ForegroundColor Red; Log 'ABORT no tap'; exit 1
}
$d = Get-Tap '/api/diagnostics' 10
$ver = if ($d) { "$($d.tap.version) $($d.tap.os) $($d.tap.arch)" } else { '' }
Ok "Tap answers on $TAP ($ver)"
if ($d) { Log "AUDIO $($d.tap.audio_backend)" }
$p = Get-Tap '/api/profile' 10
$PROF = 'full'; $TMODE = 'on'; $ANNOUNCE = 'yes'
if ($p) {
  if ($p.profile) { $PROF = $p.profile }
  $TMODE = if ($p.test_mode) { 'on' } else { 'off' }
  if ($p.gates -and $p.gates.announce -eq $false) { $ANNOUNCE = 'no' }
}
Write-Host "  Profile: $PROF - TEST MODE $TMODE - announce $ANNOUNCE"
Log "PROFILE $PROF test_mode=$TMODE announce=$ANNOUNCE"

# ---- 4 XTM ---------------------------------------------------------------------------------------
Step '4 xtm'
$st = Get-Tap '/api/status' 30
if ($st -and $st.site -and $st.site.dir) {
  try {
    $r = Invoke-WebRequest -Uri "$TAP/" -TimeoutSec 10 -UseBasicParsing
    if ($r.Headers['Content-Type'] -like 'text/html*' -and $r.Content -match 'type="module"') { Ok "the Tap serves the XTM on $TAP/ (site $($st.site.dir))" }
    else { No "the Tap has a site ($($st.site.dir)) but / is not the XTM" 'use the ward-beck-audio-tap-dos-site download' }
  } catch { No "the Tap has a site ($($st.site.dir)) but / does not answer" 'use the ward-beck-audio-tap-dos-site download' }
  try {
    $r = Invoke-WebRequest -Uri "$TAP/tap" -TimeoutSec 10 -UseBasicParsing
    if ($r.Content -match 'api/stream/') { Ok "the Tap page is at $TAP/tap" } else { No "no Tap page at $TAP/tap" }
  } catch { No "no Tap page at $TAP/tap" }
}
try { Invoke-WebRequest -Uri "$XTM/" -TimeoutSec 20 -UseBasicParsing | Out-Null; Ok "$XTM answers" }
catch { No "$XTM does not answer" 'check the internet connection' }
try {
  $r = Invoke-WebRequest -Uri "$TAP/api/status" -TimeoutSec 10 -UseBasicParsing -Headers @{ 'Origin' = $XTM; 'Access-Control-Request-Private-Network' = 'true' }
  $acao = $r.Headers['Access-Control-Allow-Origin']; $pna = $r.Headers['Access-Control-Allow-Private-Network']
} catch { $acao = $null; $pna = $null }
if ($acao -eq $XTM -or $acao -eq '*') { Ok "the Tap lets $XTM in (CORS)" } else { No "the Tap does not allow $XTM" 'check that this is the newest build' }
if ("$pna" -eq 'true') { Ok 'private-network access allowed (Chrome LNA)' } else { No 'no private-network header' 'Chrome will block the page from reaching 127.0.0.1' }

# ---- 5 meters ------------------------------------------------------------------------------------
Step '5 meters'
$ev = 0
try {
  $req = [System.Net.HttpWebRequest]::Create("$TAP/api/stream/meters")
  $req.Timeout = 5000; $req.ReadWriteTimeout = 1500
  $resp = $req.GetResponse(); $rd = New-Object System.IO.StreamReader($resp.GetResponseStream())
  $end = (Get-Date).AddSeconds(4)
  while ((Get-Date) -lt $end) { $line = $rd.ReadLine(); if ($null -eq $line) { break }; if ($line.StartsWith('data:')) { $ev++ } }
  $resp.Close()
} catch { }
if ($ev -ge 2) { Ok "meter stream runs ($ev updates in 4 s)" } else { No 'meter stream silent' "GET $TAP/api/stream/meters sends nothing" }
$best = 'none'; $bestDb = -100.0
if ($st -and $st.source_meters) {
  foreach ($m in $st.source_meters.PSObject.Properties) { if ([double]$m.Value.db -gt $bestDb) { $bestDb = [double]$m.Value.db; $best = $m.Name } }
}
if ($bestDb -gt -60) { Ok "a meter has level: $best at $bestDb dBFS" }
else { No "no meter has level (best $best $bestDb)" 'play the Bit Buddy tone (or any sound) on this PC: the WASAPI loopback feeds the meters' }

# ---- 6 discovery: the Tap's own AES67 sender -----------------------------------------------------
Step '6 discovery'
$STARTED = ''; $QUIET = ''; $SYNTH = ''; $SIZE = ''
if ($PROF -eq 'listen' -or $PROF -eq 'local') { $QUIET = "${PROF}: the Tap transmits nothing" }
elseif ($TMODE -eq 'off') { $QUIET = 'TEST MODE off: the Tap holds its test flows (XTM SETTINGS -> TEST MODE to test 6-7)' }
$testPre = @('wbs-flow-ref-tone', 'wbs-flow-bit-spitter', 'wbs-flow-batch-')
# Why: counts the running transmitters (all, or the test flows only) to check a quiet Tap.
function Count-Running([bool]$testOnly) {
  $a = Get-Tap '/api/aes67' 60; if (-not $a) { return $null }
  $on = @($a.transmitters | Where-Object { $_.running })
  if ($testOnly) { $on = @($on | Where-Object { $id = $_.flow_id; @($testPre | Where-Object { $id.StartsWith($_) }).Count -gt 0 }) }
  $on.Count
}
# Why: gives the first running Bit Spitter transmitter (a known tone), or $null.
function Pick-Tx {
  $a = Get-Tap '/api/aes67' 60; if (-not $a) { return $null }
  @($a.transmitters | Where-Object { $_.running -and $_.flow_id.StartsWith('wbs-flow-bit-spitter-') })[0]
}
$TX = $null
if ($QUIET) {
  # read only: nothing is switched on to test a Tap that must stay quiet
  $all = ($PROF -eq 'listen' -or $PROF -eq 'local')
  $what = if ($all) { 'AES67 transmitter' } else { 'test-flow transmitter' }
  $n = Count-Running (-not $all)
  if ($n -eq 0) { Ok "${QUIET}: no $what runs" } else { No "$QUIET, but $n ${what}s run" "GET $TAP/api/aes67" }
  if ($all) {
    $disc = Get-Tap '/api/discovery' 60
    $mine = if ($disc) { @($disc.mine | Where-Object { $_.running }).Count } else { $null }
    if ($mine -eq 0) { Ok "Discovery announces nothing of the Tap's" } else { No "Discovery lists $mine running stream(s) of the Tap's in $PROF" "GET $TAP/api/discovery -> mine" }
  }
} else {
  $TX = Pick-Tx
  if (-not $TX) {
    # no Bit Spitter sending: switch on the 2-channel one (a known test tone onto the network) for the test
    if (Post-Tap '/api/aes67' '{"flow_id":"wbs-flow-bit-spitter-2","enabled":true}') { $STARTED = 'wbs-flow-bit-spitter-2'; Start-Sleep 3; $TX = Pick-Tx }
  }
  if ($TX) {
    # the Bit Spitter's synth (M452S on MXL) must run too, or its transmitter sends nothing
    if ($TX.flow_id -match '^wbs-flow-bit-spitter-(\d+)') {
      $SIZE = $Matches[1]; $bs = Get-Tap "/api/bitspitter/$SIZE"
      if (-not ($bs -and $bs.active) -and (Post-Tap "/api/bitspitter/$SIZE" '{"active":true}')) { $SYNTH = 'started'; Start-Sleep 2 }
    }
    $tail = if ($STARTED) { ', switched on for the test' } else { '' }
    Ok "the Tap sends AES67: $($TX.label) -> $($TX.multicast_ip):$($TX.port) ($($TX.channels) ch $($TX.encoding))$tail"
    $seen = ''
    for ($i = 0; $i -lt 5 -and -not $seen; $i++) {
      $disc = Get-Tap '/api/discovery' 60
      if ($disc) { $m = @($disc.mine | Where-Object { $_.multicast_ip -eq $TX.multicast_ip -and $_.running })[0]; if ($m) { $seen = $m.name } }
      if (-not $seen) { Start-Sleep 2 }
    }
    if ($seen) { Ok "Discovery lists it: $seen" } else { No "Discovery does not list $($TX.multicast_ip)" 'GET /api/discovery -> mine' }
    $sap = $false
    try {
      $u = Join-Group '239.255.255.255' 9875; $ep = New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Any, 0)
      $end = (Get-Date).AddSeconds(35); $want = "c=IN IP4 $($TX.multicast_ip)"
      while ((Get-Date) -lt $end -and -not $sap) {
        try { $b = $u.Receive([ref]$ep); if ([System.Text.Encoding]::ASCII.GetString($b).Contains($want)) { $sap = $true } } catch { }
      }
      $u.Close()
    } catch { }
    if ($sap) { Ok 'its SAP announcement is on the network (239.255.255.255:9875)' }
    else { No "no SAP announcement for $($TX.multicast_ip) heard in 35 s" 'Windows Firewall may block UDP 9875 (allow ward-beck-audio-tap on Private networks), or SAP is off for this sender' }
  } else {
    No 'the Tap sends no AES67 stream' 'AES67 card: switch a transmitter on'
  }
}

# ---- 7 playback: an AES67 receiver ---------------------------------------------------------------
Step '7 playback'
if ($QUIET) {
  Skip "nothing to receive: $QUIET"
} elseif ($TX) {
  $pk = 0; $peak = 0; $w = if ($TX.encoding -eq 'L24') { 3 } else { 2 }
  try {
    $u = Join-Group $TX.multicast_ip ([int]$TX.port); $ep = New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Any, 0)
    $end = (Get-Date).AddSeconds(3)
    while ((Get-Date) -lt $end) {
      try { $b = $u.Receive([ref]$ep) } catch { continue }
      # the Tap's own packets only (other streams share the port on Windows: the socket is bound to the port)
      if ($TX.source_ip -and $ep.Address.ToString() -ne $TX.source_ip) { continue }
      if ($b.Length -lt 12 -or ($b[0] -shr 6) -ne 2) { continue }
      $pk++; $h = 12 + 4 * ($b[0] -band 15)
      if ($b[0] -band 16) { $h += 4 + 4 * (([int]$b[$h + 2] -shl 8) -bor $b[$h + 3]) }
      for ($i = $h; $i + $w -le $b.Length; $i += $w * 7) {
        $v = ([int]$b[$i] -shl 8) -bor $b[$i + 1]; if ($w -eq 3) { $v = ($v -shl 8) -bor $b[$i + 2] }
        $full = 1 -shl (8 * $w - 1); if ($v -ge $full) { $v -= 2 * $full }
        $a = [Math]::Abs($v); if ($a -gt $peak) { $peak = $a }
      }
    }
    $u.Close()
  } catch { }
  $full = 1 -shl (8 * $w - 1)
  $db = if ($peak -gt 0) { [Math]::Round(20 * [Math]::Log10($peak / $full), 1) } else { -144 }
  if ($pk -gt 100) { Ok "received $pk RTP packets in 3 s from $($TX.multicast_ip):$($TX.port) (sent by $($TX.source_ip))" }
  else { No "no RTP from $($TX.multicast_ip):$($TX.port)" 'multicast is not reaching this computer: IGMP snooping, Windows Firewall, or the wrong interface' }
  if ($db -gt -60) { Ok "with audio in it: peak $db dBFS" } else { No "the packets are silent (peak $db dBFS)" "the sender's source has no signal" }
} else {
  No 'nothing to receive (step 6 found no sender)'
}

# ---- 8 NMOS IS-04 node in the toolkit ------------------------------------------------------------
Step '8 nmos'
$node = $null
try { $node = Invoke-RestMethod -Uri 'http://127.0.0.1:9012/x-nmos/node/v1.3/self' -TimeoutSec 5 -UseBasicParsing } catch { }
$kit = Get-Tap '/api/nmos-toolkit' 20
$kquery = if ($kit -and $kit.running -and $kit.links) { $kit.links.query } else { '' }
# Why: asks the toolkit's registry for the Tap's node.
function In-Registry { try { Invoke-RestMethod -Uri "${kquery}v1.3/nodes/$($node.id)" -TimeoutSec 5 -UseBasicParsing | Out-Null; $true } catch { $false } }
if ($ANNOUNCE -eq 'no') {
  # listen / local: the Tap must not register; only a registry already running can show it
  if ($node -and $kquery) {
    if (In-Registry) { No "the toolkit's registry lists the Tap's node in $PROF" "announce is off in ${PROF}: GET $TAP/api/profile" }
    else { Ok "the toolkit's registry does not list the Tap ($PROF announces nothing)" }
  } else { Skip "$PROF announces nothing: no NMOS registration to check" }
} else {
  if ($node) { Ok "the Tap's IS-04 node is up: $($node.label) ($($node.id))" } else { No 'no IS-04 node on :9012' "GET $TAP/api/nmos" }
  if ($kquery) {
    Ok "the NMOS toolkit runs (registry $($kquery -replace 'x-nmos.*$',''))"
    $found = $false
    for ($i = 0; $i -lt 10 -and $node -and -not $found; $i++) { if (In-Registry) { $found = $true } else { Start-Sleep 3 } }
    if ($found) { Ok "the toolkit's registry lists the Tap's node" } else { No "the registry does not list the Tap's node" 'the Tap registers when it hears _nmos-register._tcp (mDNS: Windows Firewall UDP 5353)' }
  } else {
    $dock = if ($kit) { $kit.docker } else { '?' }
    No "the NMOS toolkit is not running (docker: $dock)" "XTM: NMOS -> NMOS IS-04 -> TOOLKIT; or POST $TAP/api/nmos-toolkit {""do"":""launch""}"
  }
}

# ---- the end -------------------------------------------------------------------------------------
if ($STARTED -and -not $Keep) { if (Post-Tap '/api/aes67' "{""flow_id"":""$STARTED"",""enabled"":false}") { Write-Host '  (switched the test sender off again)' } }
if ($SYNTH -eq 'started' -and -not $Keep) { Post-Tap "/api/bitspitter/$SIZE" '{"active":false}' | Out-Null }
$T = El
Log "END $T s profile=$PROF pass=$($script:PASS) fail=$($script:FAIL)"
Write-Host ''
if ($script:FAIL -eq 0) { Write-Host "All $($script:PASS) checks passed in $([Math]::Floor($T / 60)) min $($T % 60) s." -ForegroundColor Green; exit 0 }
Write-Host "$($script:FAIL) of $($script:PASS + $script:FAIL) checks failed ($([Math]::Floor($T / 60)) min $($T % 60) s). Report: $REPORT" -ForegroundColor Red
exit 1
