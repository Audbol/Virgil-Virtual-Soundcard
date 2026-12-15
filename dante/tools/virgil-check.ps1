<#
virgil-dante: Virgil check (Windows).

Runs Virgil's own daemon, built on virgil-dante's Dante library instead of
the one Virgil ships, as a test device "vd-virgil" for someone to route in
Dante Controller, with a test signal on its transmit channels and a listener
on its receive channels. The installed Virgil service is stopped for the
run and started again at the end; the test keeps its own settings in the
results folder and never touches Virgil's.

  Double-click run.cmd, or in an administrator PowerShell:
    powershell -ExecutionPolicy Bypass -File .\virgil-check.ps1 [-Interface IP] [-Minutes 3]

The signal: transmit channel n carries a tone at 250 x n Hz (TX 1 250 Hz,
TX 2 500 Hz ... TX 8 2000 Hz) peaking at -20 dBFS (-23 dBFS RMS, as the
listener reports a return that stays digital), and every channel a click
once a second. Every 30 seconds the listener reports, for each receive channel,
its level, which transmit channel's tone it carries, where the clicks land
(the latency) and any gaps.

What it records: Virgil's log and its control panel's status, network and
diagnostics pages, the listener's reports, UDP 319/320 (PTP), 4440, 4455,
5353, 8700, 8702, 8708, 8800 and 24440-24443 with Windows' own pktmon, and
a description of this computer (adapters, Dante software, ports in use).

Files expected next to it: virgild.exe and vd_tone.exe (tools/build-virgil,
built with -DVIRGIL_STATIC_RUNTIME=ON).
#>
param(
    [string]$Interface,
    # How long it keeps listening after its last step. Dante Controller
    # looks devices up again about every 3 minutes, so 3 shows a renamed
    # channel or a new id; give more for a soak. (Until check 7r the kit
    # ran 20 minutes from its start, most of it waiting.)
    [double]$Minutes = 3,
    [string]$Name = 'vd-virgil',
    [ValidateRange(2, 16)] [int]$Channels = 8,
    [switch]$NoCapture,
    [switch]$NoFirewallRule,
    # No questions and no Explorer window: for running it over SSH. Steps 5
    # and 6 then wait for a file go-multicast or go-receive in the results
    # folder instead of Enter, and a file stop there ends the check as Q
    # does.
    [switch]$Unattended,
    # Only steps 5 and 6 (multicast flows), not the restarts of steps 1 to 4.
    [switch]$MulticastOnly,
    # Only step 6 (receiving an AVIO's multicast flow).
    [switch]$ReceiveOnly,
    # Lets vd-virgil lead the PTP clock when no leader is heard (Virgil's
    # [ptp] master_capable), for a network without one: a home network with
    # only Dante Virtual Soundcard, which is "Follower Only".
    [switch]$PtpLeader,
    # The sample rate vd-virgil runs at (Virgil's [device] sample_rate). Set
    # the other devices to the same rate in Dante Controller or Dante
    # Virtual Soundcard first.
    [ValidateSet(44100, 48000, 88200, 96000)] [int]$Rate = 48000
)

$ErrorActionPreference = 'Continue'

# A double-clicked run closes its window when the script ends: after an
# error that stops the script, keep the window open until Enter so the
# message can be read (check 6 closed on one nobody could read).
trap {
    Write-Host "The check stopped: $_" -ForegroundColor Red
    if ($log) { Add-Content -Path $log -Value "The check stopped: $_" -Encoding utf8 -ErrorAction SilentlyContinue }
    if (-not $Unattended) { $null = Read-Host 'Press Enter to close this window' }
    exit 1
}

# A click in this window starts a text selection, and while one is open
# Windows stops the script at its next line of output (QuickEdit mode; run
# 10 stopped showing anything after 5 minutes). Turn that off for this
# window; vd-test itself is never paused by it.
function Disable-QuickEdit {
    try {
        Add-Type -Namespace VirgilDante -Name ConsoleMode -MemberDefinition @'
[DllImport("kernel32.dll")] public static extern IntPtr GetStdHandle(int which);
[DllImport("kernel32.dll")] public static extern bool GetConsoleMode(IntPtr handle, out uint mode);
[DllImport("kernel32.dll")] public static extern bool SetConsoleMode(IntPtr handle, uint mode);
'@
        $handle = [VirgilDante.ConsoleMode]::GetStdHandle(-10)  # standard input
        [uint32]$mode = 0
        if (-not [VirgilDante.ConsoleMode]::GetConsoleMode($handle, [ref]$mode)) { return $null }
        $quickEdit = 0x40; $extended = 0x80
        if ($mode -band $quickEdit) { $mode = $mode - $quickEdit }
        $mode = $mode -bor $extended
        if ([VirgilDante.ConsoleMode]::SetConsoleMode($handle, [uint32]$mode)) { return $mode }
    } catch {}
    return $null
}
$null = Disable-QuickEdit

$here = $PSScriptRoot
$virgild = Join-Path $here 'virgild.exe'
$tone = Join-Path $here 'vd_tone.exe'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$out = Join-Path $here "results-virgil-$($env:COMPUTERNAME)-$stamp"
$null = New-Item -ItemType Directory -Path $out
$log = Join-Path $out 'console.txt'
$rule = 'virgil-dante Virgil check'
$panel = 'http://127.0.0.1:8481'
# vd-virgil's own shared memory, apart from the installed Virgil's.
$env:VIRGIL_SHM_NAME = 'vdcheck'
# vd-virgil's receive routes, kept from one start to the next, in the results.
$env:VIRGIL_DANTE_STATE_DIR = Join-Path $out 'state'
$ports = 319, 320, 4440, 4455, 5353, 8700, 8702, 8708, 8800, 24440, 24441, 24442, 24443

function Say([string]$text = '') {
    Write-Host $text
    Add-Content -Path $log -Value $text -Encoding utf8
}

function Ask([string]$question) {
    if ($Unattended) { return '' }
    $answer = Read-Host $question
    Add-Content -Path $log -Value "$question $answer" -Encoding utf8
    return $answer
}

# Waits for Enter, or when unattended for the file $flag in the results
# folder (made over SSH once the step is done), showing Virgil's log.
function Wait-Go([string]$question, [string]$flag) {
    if (-not $Unattended) { $null = Ask $question; return }
    $path = Join-Path $out $flag
    Say "  Unattended: waiting for $flag in the results folder."
    while (-not (Test-Path $path)) {
        Start-Sleep -Milliseconds 500
        Show-VirgilLog
        if ($script:proc.HasExited -or (Test-Quit)) { return }
    }
}

# Ends the check after a problem, as the trap above does.
function Stop-Check([string]$text) {
    Write-Host $text -ForegroundColor Red
    Add-Content -Path $log -Value $text -Encoding utf8 -ErrorAction SilentlyContinue
    if (-not $Unattended) { $null = Read-Host 'Press Enter to close this window' }
    exit 1
}

function Test-Quit {
    if (Test-Path (Join-Path $out 'stop')) { return $true }
    try {
        while ([Console]::KeyAvailable) {
            if ([Console]::ReadKey($true).Key -eq 'Q') { return $true }
        }
    } catch {}
    return $false
}

function Start-Capture([string]$file, [object[]]$filters, [int]$size) {
    # Stop any recording still running first: one left by an earlier run
    # whose window was closed (kit 10) made kit 11's start fail. pktmon says
    # 0 both when it stops one and when none runs.
    & pktmon stop | Out-Null
    & pktmon filter remove | Out-Null
    foreach ($f in $filters) { & pktmon filter add @f | Out-Null }
    $said = & pktmon start --capture --comp nics --pkt-size $size --file-name $file --file-size 300 2>&1
    $script:capturing = ($LASTEXITCODE -eq 0) -and -not ($said -match 'already')
    if (-not $script:capturing) {
        Add-Content -Path $log -Value ("pktmon start (exit $LASTEXITCODE): " + (($said | Out-String).Trim())) -Encoding utf8
    }
    return $script:capturing
}

function Stop-Capture {
    if ($script:capturing) { & pktmon stop | Out-Null }
    $script:capturing = $false
}


# Virgil's control panel page $path, saved as $file; $true if it answered.
function Save-Page([string]$path, [string]$file) {
    try {
        $r = Invoke-WebRequest -UseBasicParsing -TimeoutSec 5 -Uri "$panel$path"
        [IO.File]::WriteAllText((Join-Path $out $file), $r.Content)
        return $true
    } catch {
        Add-Content -Path $log -Value "GET $path failed: $($_.Exception.Message)" -Encoding utf8
        return $false
    }
}

# Lines of Virgil's log not shown yet that someone watching wants to see.
$script:logSeen = 0
function Show-VirgilLog {
    $lines = @(Get-Content -Path $vlog -ErrorAction SilentlyContinue)
    $new = $lines | Select-Object -Skip $script:logSeen
    $script:logSeen = $lines.Count
    $new | Where-Object { $_ -match 'renamed|\[warn|\[error|following|leader|master|other Dante software|stopped|subscri' } |
        ForEach-Object { Say "  Virgil: $_" }
}

# The listener's report for a few seconds, shown and kept in listen.txt.
function Show-Listen([double]$elapsed) {
    $report = @(& $tone listen 3 2>&1)
    Add-Content -Path (Join-Path $out 'listen.txt') -Encoding utf8 `
        -Value (@(('--- {0:mm\:ss}' -f [TimeSpan]::FromSeconds($elapsed))) + $report)
    $silent = @($report | Where-Object { $_ -match '^rx\s+(\d+)\s+silent' } | ForEach-Object { $matches[1] })
    Say ('  {0:mm\:ss}  receive channels:' -f [TimeSpan]::FromSeconds($elapsed))
    $report | Where-Object { $_ -notmatch 'silent' } | ForEach-Object { Say "    $_" }
    if ($silent.Count -gt 0) { Say ('    silent: rx ' + ($silent -join ', ')) }
    $status = @(& $virgild --status -c $conf 2>&1)
    Add-Content -Path (Join-Path $out 'status.txt') -Encoding utf8 `
        -Value (@(('--- {0:mm\:ss}' -f [TimeSpan]::FromSeconds($elapsed))) + $status)
    $status | Where-Object { $_ -match '^(clock|scheduling)' } | ForEach-Object { Say "    $_" }
    # Asking for the network page starts Virgil's scan; the last answer is kept.
    $null = Save-Page '/api/network' 'network.json'
}

# The test device's settings, written afresh before each start: stopping
# through the control panel saves `enabled = false` in them.
function Write-Config {
    @(
        '# virgil-dante Virgil check: Virgil on virgil-dante, apart from the installed Virgil',
        '[device]',
        "name = `"$Name`"",
        "interface = `"$ip`"",
        "shm_name = `"$($env:VIRGIL_SHM_NAME)`"",
        "sample_rate = $Rate",
        "tx_channels = $Channels",
        "rx_channels = $Channels",
        'control_port = 8481'
    ) + @(if ($PtpLeader) { '[ptp]', 'master_capable = true' }) | Set-Content -Path $conf -Encoding ascii
}

# How many times virgild's log says vd-virgil's audio was unmuted.
function Get-UnmuteCount {
    if (-not (Test-Path $vlog)) { return 0 }
    return @(Select-String -Path $vlog -Pattern 'audio unmuted' -SimpleMatch -ErrorAction SilentlyContinue).Count
}

# Starts virgild and the test signal; $advertiseUs '' is the library's own
# choice, else the latency (us) vd-virgil's channels advertise. $true once
# the daemon answers.
function Start-Virgil([string]$advertiseUs) {
    if ($advertiseUs) { $env:VIRGIL_DANTE_ADVERTISE_US = $advertiseUs }
    else { Remove-Item Env:VIRGIL_DANTE_ADVERTISE_US -ErrorAction SilentlyContinue }
    Write-Config
    $script:part++
    $tag = $script:part
    $unmutes = Get-UnmuteCount
    $t0 = Get-Date
    $script:proc = Start-Process -FilePath $virgild -ArgumentList '-c', "`"$conf`"", '--log', "`"$vlog`"" -NoNewWindow -PassThru `
        -RedirectStandardOutput (Join-Path $out "virgild-out-$tag.txt") -RedirectStandardError (Join-Path $out "virgild-errors-$tag.txt")
    $up = $false
    foreach ($try in 1..40) {
        Start-Sleep -Milliseconds 500
        if ($script:proc.HasExited) { break }
        if ((& $virgild --status -c $conf 2>&1 | Out-String) -match 'alive\s+yes') { $up = $true; break }
    }
    Show-VirgilLog
    if (-not $up) {
        Say "virgild did not come up (exit code $(if ($script:proc.HasExited) { $script:proc.ExitCode } else { 'none, still running' })). Its log:"
        Get-Content $vlog, (Join-Path $out "virgild-errors-$tag.txt") -ErrorAction SilentlyContinue | Select-Object -Last 15 | ForEach-Object { Say "  $_" }
        return $false
    }
    # The check has no fixed length now (steps, then -Minutes); the player is
    # stopped with vd-virgil, so a day is only an upper bound.
    $script:player = Start-Process -FilePath $tone -ArgumentList 'play', ([int]($Minutes * 60) + 86400) -NoNewWindow -PassThru `
        -RedirectStandardOutput (Join-Path $out "tone-out-$tag.txt") -RedirectStandardError (Join-Path $out "tone-errors-$tag.txt")
    # Virgil plays on its own clock until it locks to the Dante leader's;
    # vd-virgil keeps its audio muted until then, as Dante devices do. Wait
    # for it to unmute before anyone listens.
    Say 'Waiting for vd-virgil to lock to the Dante clock and unmute (up to a minute)...'
    $unmuted = $false
    foreach ($try in 1..60) {
        Start-Sleep -Seconds 1
        if ($script:proc.HasExited) { break }
        if ((Get-UnmuteCount) -gt $unmutes) { $unmuted = $true; break }
    }
    $took = [int]((Get-Date) - $t0).TotalSeconds
    $locked = (& $virgild --status -c $conf 2>&1 | Out-String) -match 'clock\s+ptp-locked'
    Show-VirgilLog
    if ($unmuted) {
        Start-Sleep -Seconds 1
        Say "Unmuted $took s after the start (Virgil's own lock test: $(if ($locked) { 'locked' } else { 'not yet' }))."
    } else { Say 'vd-virgil has not unmuted: it has not locked to the Dante clock. Going on anyway; the answers will show it.' }
    return $true
}

# Stops the audio engine the way the control panel does, so the device
# leaves the network properly, then ends the daemon and the signal.
function Stop-Virgil {
    if (-not $script:proc -or $script:proc.HasExited) { return }
    try {
        $null = Invoke-WebRequest -UseBasicParsing -TimeoutSec 10 -Method Post -Uri "$panel/api/stop" -Headers @{ 'X-Virgil-Request' = '1' }
        Start-Sleep -Seconds 2
    } catch { Add-Content -Path $log -Value "POST /api/stop failed: $($_.Exception.Message)" -Encoding utf8 }
    Show-VirgilLog
    if ($script:player -and -not $script:player.HasExited) { Stop-Process -Id $script:player.Id -Force -ErrorAction SilentlyContinue }
    if (-not $script:proc.HasExited) { Stop-Process -Id $script:proc.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 1
}

# All UDP to and from our address (vd-virgil's audio both ways) and PTP, the
# first 128 bytes of each packet, for 10 s; then the control recording goes on.
function Save-MediaSample([string]$tag) {
    if (-not ($admin -and -not $NoCapture)) { return }
    Stop-Capture
    $filters = New-Object System.Collections.ArrayList
    [void]$filters.Add(@('vd-udp', '-i', $ip, '-t', 'UDP'))
    [void]$filters.Add(@('vd-ptp', '-t', 'UDP', '-p', '319'))
    [void]$filters.Add(@('vd-ptp-general', '-t', 'UDP', '-p', '320'))
    # Multicast flows' audio (to a group, not our address) and our group
    # joins (IGMP, protocol 2).
    [void]$filters.Add(@('vd-multicast', '-t', 'UDP', '-p', '4321'))
    [void]$filters.Add(@('vd-igmp', '-t', '2'))
    if (Start-Capture (Join-Path $out "media-$tag.etl") $filters 128) {
        Say '  Recording 10 s of the audio packets...'
        Start-Sleep -Seconds 10
        Stop-Capture
    }
    # The control traffic from here on, until the next sample.
    $null = Start-Capture (Join-Path $out "control-after-$tag.etl") $controlFilters 0
}

Get-ChildItem -Path $here -File | Unblock-File -ErrorAction SilentlyContinue
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
Say "virgil-dante Virgil check, $stamp, on $env:COMPUTERNAME"
foreach ($exe in $virgild, $tone) {
    if (-not (Test-Path $exe)) {
        Stop-Check ("Missing ${exe}: unzip the whole folder and run run.cmd from there. If the folder " +
            'is unzipped and the file is gone, antivirus may have removed it (Windows Security, Protection history).')
    }
}
$service = Get-Service -Name 'Virgil' -ErrorAction SilentlyContinue
if ($service -and $service.Status -eq 'Running' -and -not $admin) {
    Stop-Check ('The Virgil service is running, and only an administrator can stop it for the test. ' +
        'Run run.cmd (it asks for administrator rights) instead.')
}
if (-not $admin) { Say 'Not running as administrator: no traffic recording and no firewall rule.' }

# --- Which network adapter
if (-not $Interface) {
    $skip = 'vEthernet|Loopback|Bluetooth|VMware|VirtualBox|Tailscale|ZeroTier|WSL|Hyper-V|VPN|TAP-'
    $up = @(Get-NetAdapter | Where-Object { $_.Status -eq 'Up' })
    $likely = @($up | Where-Object { ($_.Name + ' ' + $_.InterfaceDescription) -notmatch $skip })
    $addresses = @(Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue |
        Where-Object { $_.IPAddress -ne '127.0.0.1' -and ($up | ForEach-Object ifIndex) -contains $_.InterfaceIndex })
    $guess = @($addresses | Where-Object { ($likely | ForEach-Object ifIndex) -contains $_.InterfaceIndex })
    if ($guess.Count -eq 1) {
        $Interface = $guess[0].IPAddress
        Say "Using $Interface ($($guess[0].InterfaceAlias)). To use another adapter, run it with -Interface ADDRESS."
    } elseif ($addresses.Count -ge 1 -and -not $Unattended) {
        Say 'Network adapters:'
        for ($i = 0; $i -lt $addresses.Count; $i++) {
            $a = $up | Where-Object { $_.ifIndex -eq $addresses[$i].InterfaceIndex }
            Say ('  [{0}] {1,-15}  {2} ({3}, {4})' -f ($i + 1), $addresses[$i].IPAddress, $a.Name, $a.InterfaceDescription, $a.LinkSpeed)
        }
        $choice = Ask 'Which one is on the Dante network? Type its number'
        $n = 0
        if ([int]::TryParse($choice, [ref]$n) -and $n -ge 1 -and $n -le $addresses.Count) {
            $Interface = $addresses[$n - 1].IPAddress
        }
    }
}
$parsed = $null
if (-not $Interface -or -not [Net.IPAddress]::TryParse($Interface, [ref]$parsed)) {
    Stop-Check 'No network adapter chosen. Run it again with -Interface ADDRESS (the computer''s address on the Dante network).'
}
$ip = $Interface

# --- What this computer has
Say 'Writing info.txt (Windows version, adapters, Dante software, ports in use, time sync)...'
& {
    "virgil-dante Virgil check $stamp on $env:COMPUTERNAME, interface $ip, administrator: $admin"
    Get-CimInstance Win32_OperatingSystem | Format-List Caption, Version, BuildNumber | Out-String
    '== Adapters'
    Get-NetAdapter | Format-Table -AutoSize Name, InterfaceDescription, Status, LinkSpeed, MacAddress | Out-String -Width 220
    '== IPv4 addresses'
    Get-NetIPAddress -AddressFamily IPv4 | Format-Table -AutoSize InterfaceAlias, IPAddress, PrefixLength, PrefixOrigin | Out-String -Width 220
    '== Dante UDP ports in use'
    Get-NetUDPEndpoint -ErrorAction SilentlyContinue | Where-Object { $ports -contains $_.LocalPort } |
        Sort-Object LocalPort | ForEach-Object {
            $p = Get-Process -Id $_.OwningProcess -ErrorAction SilentlyContinue
            '{0,-16} {1,6}  pid {2,6}  {3}' -f $_.LocalAddress, $_.LocalPort, $_.OwningProcess, $p.ProcessName
        }
    ''
    '== Services'
    Get-Service | Where-Object { $_.DisplayName -match 'Dante|Virgil|Audinate|ConMon|Bonjour|mDNS' } |
        Format-Table -AutoSize Status, Name, DisplayName | Out-String -Width 220
    '== Processes'
    Get-Process | Where-Object { $_.ProcessName -match 'Dante|Virgil|conmon|mDNS' } |
        Format-Table -AutoSize Id, ProcessName, Path | Out-String -Width 220
    '== Time'
    cmd /c 'w32tm /query /status 2>&1'
} | Out-File -FilePath (Join-Path $out 'info.txt') -Encoding utf8

$installed = $null
if ($service) {
    $path = (Get-CimInstance Win32_Service -Filter "Name = 'Virgil'" -ErrorAction SilentlyContinue).PathName
    if ($path -match '^"([^"]+)"' -or $path -match '^(\S+)') {
        $installed = (Get-Item $matches[1] -ErrorAction SilentlyContinue).VersionInfo.ProductVersion
    }
    Add-Content -Path (Join-Path $out 'info.txt') -Encoding utf8 -Value "== Installed Virgil service: $($service.Status), $path, version $installed"
}

$restart = $false
$ruleAdded = $false
$script:proc = $null
$script:player = $null
$script:part = 0
$script:capturing = $false
$conf = Join-Path $out 'vd-virgil.conf'
$vlog = Join-Path $out 'virgild.log'
try {
    if ($service -and $service.Status -eq 'Running') {
        $yes = Ask "The installed Virgil ($installed) is running. Stop it for the test and start it again at the end? [Y/n]"
        if ($yes -match '^[nN]') { Say 'The test needs Virgil stopped (both use PTP on this computer). Nothing was changed.'; return }
        Stop-Service -Name 'Virgil' -Force -ErrorAction SilentlyContinue
        $restart = $true
        if ((Get-Service -Name 'Virgil').Status -ne 'Stopped') { Say 'The Virgil service did not stop; stopping the test.'; return }
        Say 'Stopped the Virgil service. Its tray icon now says Virgil is not running: leave it so until the end.'
    }

    if ($admin -and -not $NoFirewallRule) {
        Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue
        $null = New-NetFirewallRule -DisplayName $rule -Direction Inbound -Action Allow -Program $virgild -Profile Any
        $ruleAdded = $true
        Say "Added the firewall rule '$rule' for virgild; it is removed at the end."
    }

    $controlFilters = New-Object System.Collections.ArrayList
    foreach ($p in $ports) { [void]$controlFilters.Add(@("vd-$p", '-t', 'UDP', '-p', "$p")) }
    [void]$controlFilters.Add(@('vd-igmp', '-t', '2'))
    if ($admin -and -not $NoCapture) {
        if (Start-Capture (Join-Path $out 'control-from-start.etl') $controlFilters 0) {
            Say 'Recording Dante traffic (pktmon).'
        } else {
            Say 'pktmon did not start: no traffic recording this time.'
        }
    }


    $start = Get-Date
    Say ''
    Say "Starting '$Name' (Virgil on virgil-dante) on $ip with $Channels transmit and $Channels receive channels."
    if (-not (Start-Virgil '')) { return }
    $top = [Math]::Min($Channels, 8)
    Say ("Its transmit channels carry: " + ((1..$top | ForEach-Object { "TX $_ $(250 * $_) Hz" }) -join ', ') + ',')
    Say 'each with a click once a second. KEEP SPEAKER AND HEADPHONE VOLUME LOW.'
    Say ''
    $heard1 = $heard2 = $heard3 = $heard4 = $heard5 = $menu = ''
    if (-not ($MulticastOnly -or $ReceiveOnly)) {
    Say 'Step 1, in Dante Controller (on this or any computer on this network):'
    Say "  Wait for $Name to show up (a minute or two), then route $Name TX 1 -> AVIOAO2-2fc3a0 CH1"
    Say '  (it replaces the old route from vd-test) and listen to AVIOAO2 CH1.'
    Say "  If you can, also cable AVIOAO2's output CH1 into AVIOAI2-61b6ac's input CH1 and route"
    Say "  AVIOAI2-61b6ac CH1 -> $Name RX 1: then this window hears the tone come back by itself."
    $null = Ask 'Press Enter when the route is made'
    Start-Sleep -Seconds 10
    Show-Listen ((Get-Date) - $start).TotalSeconds
    Save-MediaSample 'advertise-1ms'
    $heard1 = Ask 'Do you hear a low tone (250 Hz) with a tick every second from AVIOAO2 CH1? [y/n]'

    Say ''
    Say "Step 2: $Name restarts the way it ran in the last test (its channels ask receivers for 6 ms)."
    Say '  Keep the route and keep listening; the AVIO finds it again within half a minute.'
    Say "  The tone cabled back should reach $Name RX 1 again by itself: $Name now keeps its receive routes."
    Stop-Virgil
    if (-not (Start-Virgil '6000')) { return }
    Start-Sleep -Seconds 30
    Show-Listen ((Get-Date) - $start).TotalSeconds
    Save-MediaSample 'advertise-6ms'
    $heard2 = Ask 'Do you hear the tone now? [y/n]'
    "with 1 ms: $heard1", "with 6 ms: $heard2" | Set-Content -Path (Join-Path $out 'answers.txt') -Encoding ascii

    Say ''
    Say "Step 3: $Name restarts as in step 1 for the rest of the test."
    Say '  Keep the route and keep listening. The tone cabled back should come back by itself again.'
    Stop-Virgil
    if (-not (Start-Virgil '')) { return }
    Start-Sleep -Seconds 30
    Show-Listen ((Get-Date) - $start).TotalSeconds
    $heard3 = Ask 'Do you hear the tone again? [y/n]'
    "with 1 ms: $heard1", "with 6 ms: $heard2", "with 1 ms again: $heard3" |
        Set-Content -Path (Join-Path $out 'answers.txt') -Encoding ascii

    Say ''
    Say "Step 4, in Dante Controller: double-click $Name, open Device Config. Under Device Latency,"
    Say '  choose 2.0 msec and confirm with Yes. Keep the route and keep listening.'
    $menu = Ask 'Could you choose it, and does it show 2.0 msec now (also after the refresh button)? [y/n]'
    Start-Sleep -Seconds 10
    Show-Listen ((Get-Date) - $start).TotalSeconds
    Save-MediaSample 'latency-2ms'
    $heard4 = Ask 'Do you still hear the tone from AVIOAO2 CH1? [y/n]'
    "with 1 ms: $heard1", "with 6 ms: $heard2", "with 1 ms again: $heard3",
    "latency menu set 2 ms: $menu", "heard at 2 ms: $heard4" |
        Set-Content -Path (Join-Path $out 'answers.txt') -Encoding ascii
    }

    if (-not $ReceiveOnly) {
    Say ''
    Say "Step 5, a multicast flow, in Dante Controller: double-click $Name, open its Transmit tab, click"
    Say '  the multicast flow button (the fourth in the toolbar), tick TX 1 and TX 2 and Create. Then route'
    Say "  $Name TX 2 -> AVIOAO2-2fc3a0 CH2 and listen to AVIOAO2 CH2 (500 Hz): the AVIO takes it from"
    Say '  the multicast flow, and the routing view says so when you hover over the route.'
    Wait-Go 'Press Enter when the flow and the route are made' 'go-multicast'
    Start-Sleep -Seconds 10
    Show-Listen ((Get-Date) - $start).TotalSeconds
    Save-MediaSample 'multicast'
    $heard5 = Ask 'Do you hear the 500 Hz tone from AVIOAO2 CH2? [y/n]'
    "with 1 ms: $heard1", "with 6 ms: $heard2", "with 1 ms again: $heard3",
    "latency menu set 2 ms: $menu", "heard at 2 ms: $heard4", "multicast TX 2 heard: $heard5" |
        Set-Content -Path (Join-Path $out 'answers.txt') -Encoding ascii
    }

    Say ''
    Say "Step 6, receiving a multicast flow, in Dante Controller: double-click AVIOAI2-61b6ac, open its"
    Say '  Transmit tab, click the multicast flow button (the fourth in the toolbar), tick CH1 and CH2 and'
    Say "  Create. Then route AVIOAI2-61b6ac CH1 -> $Name RX 1 and CH2 -> RX 2: $Name takes them from"
    Say '  the multicast flow (hovering over the route shows "Connected (multicast)"). With AVIOAO2 CH1'
    Say "  cabled into AVIOAI2 CH1, this window shows $Name TX 1 coming back on RX 1."
    Wait-Go 'Press Enter when the flow and the routes are made' 'go-receive'
    Start-Sleep -Seconds 10
    Show-Listen ((Get-Date) - $start).TotalSeconds
    $null = Save-Page '/api/status' 'status-receive.json'
    Save-MediaSample 'receive'
    Say "  - Tesira, if it is there: route $Name TX 3 and TX 4 to two of the Tesira's Dante inputs, and two of"
    Say "    its Dante outputs to $Name RX 3 and RX 4. If the Tesira's design passes those"
    Say '    inputs to those outputs, this window shows TX 3 and TX 4 coming back.'
    Say "  - Any other device's channels into $Name RX 5 to RX $Channels show up here too."
    Say "  - In ${Name}'s Device View, rename one transmit and one receive channel; this window"
    Say '    says when Virgil sees it (the names stay in this test only).'
    Say "  - Screenshots of the routing view and of AVIOAO2's and ${Name}'s Device View"
    Say '    (Status, Latency) help. If the routing view shows a warning triangle, hover over it'
    Say '    and take a screenshot of its message.'
    $quit = if ($Unattended) { 'A file stop in the results folder ends it' } else { 'Press Q to stop (the results are kept)' }
    Say "$quit; it stops by itself $Minutes minutes from now (-Minutes to change)."
    Say ''
    $now = ((Get-Date) - $start).TotalSeconds
    $end = $now + $Minutes * 60
    $next = $now + 20
    while (-not $script:proc.HasExited) {
        Start-Sleep -Milliseconds 500
        $elapsed = ((Get-Date) - $start).TotalSeconds
        Show-VirgilLog
        if ($elapsed -ge $next) { Show-Listen $elapsed; $next = $elapsed + 30 }
        if (Test-Quit) { Say 'Stopping early.'; break }
        if ($elapsed -ge $end) { break }
    }
    if ($script:proc.HasExited) { Say "virgild stopped by itself (exit code $($script:proc.ExitCode))." }
    Say ''
    Say 'Saving Virgil''s status, network and diagnostics pages...'
    $null = Save-Page '/api/status' 'status.json'
    $null = Save-Page '/api/network' 'network.json'
    $null = Save-Page '/api/diagnostics' 'diagnostics.json'
    $null = Save-Page '/api/diagnostics/report' 'diagnostics-report.txt'
    $null = Save-Page '/api/config' 'config.json'
    Stop-Virgil
    Say "Heard from AVIOAO2 CH1: with 1 ms '$heard1', with 6 ms '$heard2', with 1 ms again '$heard3', at 2 ms '$heard4'; multicast on CH2: '$heard5'."
    $routes = Join-Path $out "state\$Name.routes"
    if (Test-Path $routes) {
        Say "${Name}'s saved receive routes:"
        Get-Content $routes | ForEach-Object { Say "  $_" }
    }
    $report = Join-Path $out 'diagnostics-report.txt'
    if (Test-Path $report) {
        Say 'Virgil''s diagnostics:'
        Get-Content $report | Where-Object { $_ -match '\S' } | Select-Object -First 25 | ForEach-Object { Say "  $_" }
    }
} finally {
    if ($script:player -and -not $script:player.HasExited) { Stop-Process -Id $script:player.Id -Force -ErrorAction SilentlyContinue }
    if ($script:proc -and -not $script:proc.HasExited) { Stop-Process -Id $script:proc.Id -Force -ErrorAction SilentlyContinue }
    Stop-Capture
    if ($admin -and -not $NoCapture) { & pktmon filter remove | Out-Null }
    if ($ruleAdded) { Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue }
    if ($restart) {
        Start-Sleep -Seconds 1
        Start-Service -Name 'Virgil' -ErrorAction SilentlyContinue
        Say "Started the Virgil service again ($((Get-Service -Name 'Virgil').Status))."
    }
    foreach ($etl in @(Get-ChildItem -Path $out -Filter *.etl -ErrorAction SilentlyContinue)) {
        $pcap = [IO.Path]::ChangeExtension($etl.FullName, '.pcapng')
        & pktmon etl2pcap $etl.FullName --out $pcap | Out-Null
        if (Test-Path $pcap) { Remove-Item $etl.FullName }
    }
    $zip = "$out.zip"
    Compress-Archive -Path (Join-Path $out '*') -DestinationPath $zip -Force
    Say ''
    Say "Done. Send this file back: $zip"
    if (-not $Unattended) { Start-Process explorer.exe -ArgumentList "/select,`"$zip`"" }
}
