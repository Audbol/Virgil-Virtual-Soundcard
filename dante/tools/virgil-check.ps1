<#
virgil-dante: Virgil check (Windows).

Runs Virgil's own daemon, built on virgil-dante's Dante library instead of
the one Virgil ships, as a test device "vd-virgil" for someone to route in
Dante Controller, with a test signal on its transmit channels and a listener
on its receive channels. The installed Virgil service is stopped for the
run and started again at the end; the test keeps its own settings in the
results folder and never touches Virgil's.

  Double-click run.cmd, or in an administrator PowerShell:
    powershell -ExecutionPolicy Bypass -File .\virgil-check.ps1 [-Interface IP] [-Minutes 20]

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
    [double]$Minutes = 20,
    [string]$Name = 'vd-virgil',
    [ValidateRange(2, 16)] [int]$Channels = 8,
    [switch]$NoCapture,
    [switch]$NoFirewallRule,
    # No questions and no Explorer window: for running it over SSH.
    [switch]$Unattended
)

$ErrorActionPreference = 'Continue'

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

function Test-Quit {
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

Get-ChildItem -Path $here -File | Unblock-File -ErrorAction SilentlyContinue
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
Say "virgil-dante Virgil check, $stamp, on $env:COMPUTERNAME"
foreach ($exe in $virgild, $tone) {
    if (-not (Test-Path $exe)) { Say "Missing ${exe}: unzip the whole folder and run it from there."; exit 1 }
}
$service = Get-Service -Name 'Virgil' -ErrorAction SilentlyContinue
if ($service -and $service.Status -eq 'Running' -and -not $admin) {
    Say 'The Virgil service is running, and only an administrator can stop it for the test.'
    Say 'Run run.cmd (it asks for administrator rights) instead.'
    exit 1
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
    Say 'No network adapter chosen. Run it again with -Interface ADDRESS (the computer''s address on the Dante network).'
    exit 1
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
$proc = $null
$player = $null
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
        if (Start-Capture (Join-Path $out 'control.etl') $controlFilters 0) {
            Say 'Recording Dante traffic (pktmon).'
        } else {
            Say 'pktmon did not start: no traffic recording this time.'
        }
    }

    # The test device's settings: Virgil's format, its own shared memory and
    # control panel port, so nothing of the installed Virgil is used.
    @(
        '# virgil-dante Virgil check: Virgil on virgil-dante, apart from the installed Virgil',
        '[device]',
        "name = `"$Name`"",
        "interface = `"$ip`"",
        "shm_name = `"$($env:VIRGIL_SHM_NAME)`"",
        'sample_rate = 48000',
        "tx_channels = $Channels",
        "rx_channels = $Channels",
        'control_port = 8481'
    ) | Set-Content -Path $conf -Encoding ascii

    $secs = [int][Math]::Round($Minutes * 60)
    Say ''
    Say "Starting '$Name' (Virgil on virgil-dante) on $ip with $Channels transmit and $Channels receive channels for $Minutes minutes."
    $proc = Start-Process -FilePath $virgild -ArgumentList '-c', "`"$conf`"", '--log', "`"$vlog`"" -NoNewWindow -PassThru `
        -RedirectStandardOutput (Join-Path $out 'virgild-out.txt') -RedirectStandardError (Join-Path $out 'virgild-errors.txt')
    $up = $false
    foreach ($try in 1..40) {
        Start-Sleep -Milliseconds 500
        if ($proc.HasExited) { break }
        if ((& $virgild --status -c $conf 2>&1 | Out-String) -match 'alive\s+yes') { $up = $true; break }
    }
    Show-VirgilLog
    if (-not $up) {
        Say "virgild did not come up (exit code $(if ($proc.HasExited) { $proc.ExitCode } else { 'none, still running' })). Its log:"
        Get-Content $vlog, (Join-Path $out 'virgild-errors.txt') -ErrorAction SilentlyContinue | Select-Object -Last 15 | ForEach-Object { Say "  $_" }
        return
    }
    $player = Start-Process -FilePath $tone -ArgumentList 'play', ($secs + 120) -NoNewWindow -PassThru `
        -RedirectStandardOutput (Join-Path $out 'tone-out.txt') -RedirectStandardError (Join-Path $out 'tone-errors.txt')

    $top = [Math]::Min($Channels, 8)
    Say ''
    Say ("$Name is up. Its transmit channels carry: " + ((1..$top | ForEach-Object { "TX $_ $(250 * $_) Hz" }) -join ', ') + ',')
    Say 'each with a click once a second. KEEP SPEAKER AND HEADPHONE VOLUME LOW.'
    Say ''
    Say 'In Dante Controller (on this or any computer on this network):'
    Say "  1. Wait for $Name to show up (a minute or two)."
    Say "  2. AVIO: route $Name TX 1 -> AVIOAO2-2fc3a0 CH1 and listen: a steady low tone"
    Say '     with a tick once a second, and no crackle.'
    Say "     Route AVIOAI2-61b6ac CH1 -> $Name RX 1. If the AVIOAO2's output is cabled into the"
    Say "     AVIOAI2's input, this window shows TX 1's tone coming back, and its delay."
    Say "  3. Tesira: route $Name TX 3 and TX 4 to two of the Tesira's Dante inputs, and two of"
    Say "     its Dante outputs to $Name RX 3 and RX 4. If the Tesira's design passes those"
    Say '     inputs to those outputs, this window shows TX 3 and TX 4 coming back.'
    Say "  4. Any other device's channels into $Name RX 5 to RX $Channels show up here too."
    Say "  5. In ${Name}'s Device View, rename one transmit and one receive channel; this window"
    Say '     says when Virgil sees it. Rename them back (or leave them: they stay in this test only).'
    Say "  6. Screenshots of the routing view and of ${Name}'s Device View (Status, Latency) help."
    Say 'Press Q to stop early (the results are kept).'
    Say ''

    $start = Get-Date
    $next = 20
    while (-not $proc.HasExited) {
        Start-Sleep -Milliseconds 500
        $elapsed = ((Get-Date) - $start).TotalSeconds
        Show-VirgilLog
        if ($elapsed -ge $next) { Show-Listen $elapsed; $next = $elapsed + 30 }
        if (Test-Quit) { Say 'Stopping early.'; break }
        if ($elapsed -ge $secs) { break }
    }
    if ($proc.HasExited) { Say "virgild stopped by itself (exit code $($proc.ExitCode))." }

    Say ''
    Say 'Saving Virgil''s status, network and diagnostics pages...'
    $null = Save-Page '/api/status' 'status.json'
    $null = Save-Page '/api/network' 'network.json'
    $null = Save-Page '/api/diagnostics' 'diagnostics.json'
    $null = Save-Page '/api/diagnostics/report' 'diagnostics-report.txt'
    $null = Save-Page '/api/config' 'config.json'
    # Stop the audio engine the way the control panel does, so the device
    # leaves the network properly, then end the daemon.
    try {
        $null = Invoke-WebRequest -UseBasicParsing -TimeoutSec 10 -Method Post -Uri "$panel/api/stop" -Headers @{ 'X-Virgil-Request' = '1' }
        Start-Sleep -Seconds 2
    } catch { Add-Content -Path $log -Value "POST /api/stop failed: $($_.Exception.Message)" -Encoding utf8 }
    Show-VirgilLog
    $report = Join-Path $out 'diagnostics-report.txt'
    if (Test-Path $report) {
        Say 'Virgil''s diagnostics:'
        Get-Content $report | Where-Object { $_ -match '\S' } | Select-Object -First 25 | ForEach-Object { Say "  $_" }
    }
} finally {
    if ($player -and -not $player.HasExited) { Stop-Process -Id $player.Id -Force -ErrorAction SilentlyContinue }
    if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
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
