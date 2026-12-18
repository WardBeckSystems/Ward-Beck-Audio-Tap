# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# windows/install.ps1: its one list of changes and its one question (Tap #46), the Windows part of install-list.sh.
#
# Runs on any PowerShell 7 (CI: Linux). The installer runs from end to end in a child pwsh whose winget, firewall,
# elevation (Start-Process) and Task Scheduler commands are stand-ins that write to a log, with its own LOCALAPPDATA
# and APPDATA. It also parses the script and checks that it is plain ASCII (Windows PowerShell 5.1 reads a file with
# no BOM as ANSI). Not covered here: the real UAC prompt, winget, registry and Task Scheduler.
#
#   pwsh -NoProfile -File host/tests/install-list.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$src = Join-Path $root 'windows/install.ps1'
$tmp = Join-Path ([IO.Path]::GetTempPath()) "wbs-install-list-$PID"
New-Item -ItemType Directory -Force $tmp | Out-Null
$script:fail = 0
function Check([string]$what, [bool]$good) {
  if ($good) { Write-Host "  ok  $what" } else { Write-Host "  FAIL $what"; $script:fail = 1; $script:out | ForEach-Object { Write-Host "       | $_" }; $script:calls | ForEach-Object { Write-Host "       > $_" } }
}

$out = @(); $calls = @()
$errs = $null
[void][Management.Automation.Language.Parser]::ParseFile($src, [ref]$null, [ref]$errs)
Check 'install.ps1 parses' (-not $errs)
Check 'install.ps1 is ASCII' (-not (Select-String -Path $src -Pattern '[^\x00-\x7F]'))

# the downloads: with and without the site
foreach ($p in 'plain', 'withsite') {
  New-Item -ItemType Directory -Force "$tmp/$p" | Out-Null
  Copy-Item $src "$tmp/$p/install.ps1"
  Set-Content "$tmp/$p/ward-beck-audio-tap.exe" 'exe'
}
New-Item -ItemType Directory -Force "$tmp/withsite/site" | Out-Null
Set-Content "$tmp/withsite/site/index.html" 'xtm'

# The stand-ins, then the installer. An elevated command is written to the log as its text.
@'
function Log([string]$t) { Add-Content $env:WBS_TEST_CALLS $t }
function winget { Log "winget $args" }
function Get-Process { }
function Start-Sleep { }
function Start-Process {
  param($FilePath, $Verb, [switch]$Wait, [switch]$PassThru, $WindowStyle, $ArgumentList)
  if ($Verb) { Log "ELEVATED $([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($ArgumentList[-1])))" } else { Log "open $FilePath" }
  [pscustomobject]@{ ExitCode = 0 }
}
function New-ScheduledTaskAction { param($Execute, $Argument) $Argument }
function New-ScheduledTaskTrigger { param([switch]$AtLogOn, $User) 1 }
function New-ScheduledTaskSettingsSet { param([switch]$AllowStartIfOnBatteries, [switch]$DontStopIfGoingOnBatteries, $RestartCount, $RestartInterval, $ExecutionTimeLimit) 1 }
function Register-ScheduledTask { param($TaskName, $Action, $Trigger, $Settings, [switch]$Force) Log "task $TaskName runs $Action" }
function Start-ScheduledTask { param($TaskName) Log "start $TaskName" }
function Invoke-RestMethod { throw 'no Tap here' }
$script = $args[0]; $named = @{}
foreach ($a in $args[1..9]) { if ($a) { $k, $v = $a -split '=', 2; $named[$k] = if ($null -eq $v) { $true } else { $v } } }
& $script @named
exit $LASTEXITCODE
'@ | Set-Content "$tmp/wrap.ps1"

$J = "$tmp/home/roaming/Ward-Beck Audio Tap/tap.json"
$D = "$tmp/home/local/Ward-Beck/Audio Tap"
function New-Home { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue "$tmp/home"; New-Item -ItemType Directory -Force "$tmp/home/local", "$tmp/home/roaming" | Out-Null }
# Run <package> <answers, or $null for no person> <Name or Name=value ...>
function Run([string]$pkg, $answers, [string[]]$named) {
  $env:LOCALAPPDATA = "$tmp/home/local"; $env:APPDATA = "$tmp/home/roaming"; $env:WBS_TEST_CALLS = "$tmp/calls"
  $env:WBS_INSTALL_TTY = $(if ($null -eq $answers) { '' } else { '1' })
  Set-Content "$tmp/calls" $null
  $inp = $(if ($null -eq $answers) { @() } else { $answers })
  $script:out = @($inp | pwsh -NoProfile -File "$tmp/wrap.ps1" "$tmp/$pkg/install.ps1" @named 2>&1 | ForEach-Object { "$_" })
  $script:rc = $LASTEXITCODE
  $script:calls = @(Get-Content "$tmp/calls" | Where-Object { $_ })
}
function Ran([string]$re) { [bool](($script:calls -join "`n") -match $re) }
function Says([string]$t) { [bool](($script:out -join "`n").Contains($t)) }
function Untouched { $script:calls.Count -eq 0 -and -not (Get-ChildItem -Recurse -File "$tmp/home") }
function Line([string]$name) { foreach ($l in $script:out) { if ($l -match "^ \[.\] +(\d+)  $name ") { return $Matches[1] } } }
function Cfg { Get-Content -Raw $J | ConvertFrom-Json }

Write-Host 'Windows: nothing before the answer'
New-Home
Run 'plain' $null 'TapProfile=full'
Check 'new install, no console, no -Yes: exit 2, nothing written or run' ($rc -eq 2 -and (Untouched) -and (Says 'give -Yes'))
Run 'plain' 'n' 'TapProfile=full'
Check 'n: exit 2, nothing written or run' ($rc -eq 2 -and (Untouched))
Check 'no clock service on the list' (-not (Says 'chrony'))
Run 'plain' $null 'TapProfile=full', 'Yes', 'Without=nonsense'
Check 'a name that is not on the list: exit 2, nothing written or run' ($rc -eq 2 -and (Untouched))
Run 'plain' @('2', 'n') @()
Check 'the profile menu, then the question' ($rc -eq 2 -and (Untouched) -and (Says 'rule of the full profile'))

Write-Host 'Windows: Enter, -Yes'
foreach ($how in 'Enter', '-Yes') {
  New-Home
  if ($how -eq 'Enter') { Run 'plain' '' 'TapProfile=full' } else { Run 'plain' $null 'TapProfile=full', 'Yes' }
  Check "${how}: GStreamer, firewall, browser policy, task" ($rc -eq 0 -and (Ran 'winget install') -and (Ran 'New-NetFirewallRule') -and (Ran 'Policies\\Google\\Chrome') -and (Ran 'task Ward-Beck Audio Tap runs --keep --no-browser'))
  Check "${how}: the Tap and tap.json, SNMP too (select all)" ((Test-Path "$D/ward-beck-audio-tap.exe") -and (Cfg).snmp -eq $true -and (Cfg).left_out -eq '' -and (Cfg).profile -eq 'full')
}
$elevated = ($calls -join "`n") -replace '(?s)^.*?ELEVATED ' -replace '(?s)\ntask Ward-Beck.*$'
$errs = $null; [void][Management.Automation.Language.Parser]::ParseInput($elevated, [ref]$null, [ref]$errs)
Check 'the elevated command parses' (-not $errs -and $elevated -match 'wbsps\.ca')

Write-Host 'Windows: SNMP on unless left out'
foreach ($how in 'Snmp', 'With=snmp') {
  New-Home
  Run 'plain' $null 'TapProfile=full', 'Yes', $how
  Check "-${how}: SNMP" ((Cfg).snmp -eq $true)
}
foreach ($how in 'NoSnmp', 'Without=snmp') {
  New-Home
  Run 'plain' $null 'TapProfile=full', 'Yes', $how
  Check "-${how}: no SNMP" ($rc -eq 0 -and (Cfg).snmp -eq $false)
}
Run 'plain' $null @()
Check 'an update with no console: SNMP on again (every line starts ticked)' ($rc -eq 0 -and (Cfg).snmp -eq $true)
Run 'plain' '' @()
Check 'an update with Enter: SNMP stays on' ($rc -eq 0 -and (Cfg).snmp -eq $true)
Run 'plain' "$(Line 'snmp')" @()
Check 'an update with its number: SNMP off' ($rc -eq 0 -and (Cfg).snmp -eq $false)
Set-Content $J '{"profile": "full", "snmp": false}'
Run 'plain' $null 'Yes'
Check 'an update of a tap.json with SNMP off: on' ((Cfg).snmp -eq $true)
Set-Content $J '{"profile": "full"}'
Run 'plain' $null 'Yes'
Check 'an update of a tap.json with no SNMP in it: on' ((Cfg).snmp -eq $true)

Write-Host 'Windows: numbers, and an update'
New-Home
Run 'withsite' 'n' 'TapProfile=full'
$all = ('site', 'gstreamer', 'firewall', 'browsers', 'snmp' | ForEach-Object { Line $_ }) -join ' '
Run 'withsite' @('99', 'abc', $all) 'TapProfile=full'
Check 'a wrong number and a word are asked again; every line left out: no winget, no administrator' ($rc -eq 0 -and -not (Ran 'winget|ELEVATED') -and (Ran 'task Ward-Beck'))
Check '  it says what that means' ((Says 'GStreamer not installed') -and (Says 'Firewall left as it is') -and (Says 'Browser policy left out') -and (Says 'SNMP not installed') -and (Says 'The XTM left out'))
Check '  kept in tap.json' ((Cfg).left_out -eq 'site gstreamer firewall browsers' -and (Cfg).snmp -eq $false -and -not (Test-Path "$D/site"))
Run 'withsite' $null @()
Check 'an update with no console goes on with every line on again' ($rc -eq 0 -and (Ran 'winget install') -and (Ran 'ELEVATED') -and (Test-Path "$D/site/index.html") -and (Cfg).snmp -eq $true -and (Cfg).left_out -eq '')
Run 'plain' $null 'Yes', 'Without=gstreamer,browsers'
Check '-Without gstreamer,browsers: only those left out' ((Ran 'New-NetFirewallRule') -and -not (Ran 'Policies') -and -not (Ran 'winget') -and (Cfg).snmp -eq $true -and (Cfg).left_out -eq 'gstreamer browsers')
Run 'withsite' $null 'Yes', 'NoSite'
Check '-NoSite takes the XTM away' (-not (Test-Path "$D/site") -and (Cfg).left_out -eq 'site')
Run 'withsite' $null 'Yes', 'Site'
Check '-Site puts the XTM in' ((Test-Path "$D/site/index.html") -and (Cfg).left_out -eq '')
Run 'plain' $null 'Yes'
Check 'the plain download keeps it' (Test-Path "$D/site/index.html")

Remove-Item -Recurse -Force $tmp
Write-Host ''
if ($script:fail) { Write-Host 'install-list (Windows): FAILED' } else { Write-Host 'install-list (Windows): all passed' }
exit $script:fail
