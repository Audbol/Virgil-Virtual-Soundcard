<#
virgil-dante hardware check (Windows).

Runs a test Dante device (vd-sine.exe, the `sine` example) on this computer
for someone to route in Dante Controller, records the Dante traffic with
Windows' own pktmon, and zips the logs and captures for sending back.

  Double-click run.cmd, or in an administrator PowerShell:
    powershell -ExecutionPolicy Bypass -File .\hardware-check.ps1 [-Interface IP] [-Minutes 15]

Without administrator rights it still runs the device, but records no
traffic, adds no firewall rule (Windows may ask to allow the programs:
allow them) and cannot stop a service that holds a Dante port.

What it records: UDP 319/320 (PTP), 4440, 4455, 5353, 8700, 8702, 8708,
8800 and 24440-24443 for the whole run, IGMP, and near the end a short
sample of the packets to and from vd-sine's own UDP ports (the audio),
128 bytes of each.

vd-sine also writes every request a controller sends it, with what it
answered, to requests.txt.

Files expected next to it: vd-sine.exe and vd-discover.exe (release builds
of the `sine` and `discover` examples).
#>
param(
    [string]$Interface,
    [double]$Minutes = 15,
    [string]$Name = 'vd-test',
    [int]$Tx = 8,
    [int]$Rx = 8,
    [switch]$NoCapture,
    [switch]$NoFirewallRule,
    # Step vd-test's send timing (-3, -1, 0, +1, +2, +3 ms against the media
    # time) every this many seconds, to see how receivers report it.
    [int]$Sweep = 0,
    # vd-test may lead PTP (as released Virgil does) when no better leader
    # is heard; with an AVIO on the network it keeps following the AVIO.
    [switch]$PtpLead,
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
$sine = Join-Path $here 'vd-sine.exe'
$discover = Join-Path $here 'vd-discover.exe'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$out = Join-Path $here "results-$($env:COMPUTERNAME)-$stamp"
$null = New-Item -ItemType Directory -Path $out
$log = Join-Path $out 'console.txt'
$rule = 'virgil-dante hardware check'
# UDP ports Dante uses: PTP, ARC, flow control, mDNS, conmon, and the
# alternates the test device moves to when other Dante software holds them.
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

# The program holding UDP $port on our address (or on all addresses).
function Get-Holder([int]$port) {
    $endpoint = Get-NetUDPEndpoint -LocalPort $port -ErrorAction SilentlyContinue |
        Where-Object { $_.LocalAddress -in '0.0.0.0', $ip } | Select-Object -First 1
    if (-not $endpoint) { return $null }
    $id = $endpoint.OwningProcess
    $process = Get-Process -Id $id -ErrorAction SilentlyContinue
    $service = Get-CimInstance Win32_Service -Filter "ProcessId = $id" -ErrorAction SilentlyContinue |
        Select-Object -First 1
    [pscustomobject]@{
        Port = $port; Id = $id; Process = $process.ProcessName
        Service = $service.Name; Display = $service.DisplayName
    }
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

# All UDP to and from our address: vd-test's audio both ways (the other
# devices' audio shows how they time their packets) and the PTP packets
# that place it in time.
function Get-SampleFilters {
    $list = New-Object System.Collections.ArrayList
    [void]$list.Add(@('vd-udp', '-i', $ip, '-t', 'UDP'))
    [void]$list.Add(@('vd-ptp', '-t', 'UDP', '-p', '319'))
    [void]$list.Add(@('vd-ptp-general', '-t', 'UDP', '-p', '320'))
    return ,$list
}

function Show-Status([double]$elapsed) {
    $line = Get-Content -Path $sineOut -Tail 5 -ErrorAction SilentlyContinue |
        Where-Object { $_ -match '^\s*\d+ s ' } | Select-Object -Last 1
    if ($line -match 'tx (\d+) rx (\d+) late (\d+) gaps (\d+).*ka out (\d+) in (\d+)') {
        Say ("  {0:mm\:ss}  audio packets sent {1}, received {2} (late {3}, gaps {4}); keepalives sent {5}, heard {6}" -f
            [TimeSpan]::FromSeconds($elapsed), $matches[1], $matches[2], $matches[3], $matches[4], $matches[5], $matches[6])
    }
    if ($line -match 'ptp (\w+) (\w+) syncs (\d+) delay ([\d.]+) us offset ([+-][\d.]+) us rate ([+-][\d.]+) ppm steps (\d+)') {
        Say ("         PTP {0}, leader {1}: {2} syncs, path delay {3} us, last offset {4} us, rate {5} ppm, steps {6}" -f
            $matches[1], $matches[2], $matches[3], $matches[4], $matches[5], $matches[6], $matches[7])
    } elseif ($line -match 'ptp off') {
        Say '         PTP off (see sine-errors.log)'
    }
    if ($Sweep -gt 0 -and $line -match 'send_delay (-?\d+) us') {
        Say ("         send timing: {0} us against the media time" -f $matches[1])
    }
}

Get-ChildItem -Path $here -File | Unblock-File -ErrorAction SilentlyContinue
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
Say "virgil-dante hardware check, $stamp, on $env:COMPUTERNAME"
if (-not $admin) {
    Say 'Not running as administrator: no traffic recording and no firewall rule.'
    Say 'If Windows asks whether to allow vd-sine or vd-discover on the network, allow them.'
}
foreach ($exe in $sine, $discover) {
    if (-not (Test-Path $exe)) { Say "Missing ${exe}: unzip the whole folder and run it from there."; exit 1 }
}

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
    "virgil-dante hardware check $stamp on $env:COMPUTERNAME, interface $ip, administrator: $admin"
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

$stopped = @()
$ruleAdded = $false
$joined = $null
$proc = $null
$script:capturing = $false
try {
    # --- Ports the test device cannot move: ARC (4440) and flow control (4455)
    foreach ($round in 1..3) {
        $held = @(4440, 4455 | ForEach-Object { Get-Holder $_ } | Where-Object { $_ })
        if ($held.Count -eq 0) { break }
        foreach ($h in ($held | Sort-Object Id -Unique)) {
            if ($h.Service -and $admin) {
                $yes = Ask "Port $($h.Port) is held by the service '$($h.Display)' ($($h.Process)). Stop it for the test and start it again at the end? [Y/n]"
                if ($Unattended -or $yes -notmatch '^[nN]') {
                    Stop-Service -Name $h.Service -Force -ErrorAction SilentlyContinue
                    $stopped += $h.Service
                    Say "Stopped $($h.Display)."
                }
            } else {
                $what = if ($h.Display) { "the service '$($h.Display)'" } else { "$($h.Process) (pid $($h.Id))" }
                Say "Port $($h.Port) is held by $what. The test device needs it: quit that program (Dante Virtual Soundcard: click Stop in its window)."
                if ($Unattended) { break }
                $null = Ask 'Press Enter when it is closed'
            }
        }
        Start-Sleep -Seconds 2
    }

    if ($admin -and -not $NoFirewallRule) {
        Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue
        foreach ($exe in $sine, $discover) {
            $null = New-NetFirewallRule -DisplayName $rule -Direction Inbound -Action Allow -Program $exe -Profile Any
        }
        $ruleAdded = $true
        Say "Added the firewall rule '$rule' for vd-sine and vd-discover; it is removed at the end."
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

    # Join the PTP groups so a switch with IGMP snooping forwards PTP here.
    try {
        $joined = [Net.Sockets.Socket]::new([Net.Sockets.AddressFamily]::InterNetwork,
            [Net.Sockets.SocketType]::Dgram, [Net.Sockets.ProtocolType]::Udp)
        $joined.Bind([Net.IPEndPoint]::new([Net.IPAddress]::Parse($ip), 0))
        foreach ($group in '224.0.1.129', '224.0.1.130', '224.0.1.131', '224.0.1.132') {
            $joined.SetSocketOption([Net.Sockets.SocketOptionLevel]::IP, [Net.Sockets.SocketOptionName]::AddMembership,
                [Net.Sockets.MulticastOption]::new([Net.IPAddress]::Parse($group), [Net.IPAddress]::Parse($ip)))
        }
    } catch { Say "Could not join the PTP groups: $($_.Exception.Message)" }

    # --- Which Dante devices are there
    Say ''
    Say 'Looking for Dante devices for 20 seconds...'
    $p = Start-Process -FilePath $discover -ArgumentList $ip, '-', 0, 20 -NoNewWindow -Wait -PassThru `
        -RedirectStandardOutput (Join-Path $out 'discover.txt') -RedirectStandardError (Join-Path $out 'discover-errors.txt')
    $found = @(Get-Content (Join-Path $out 'discover.txt') -ErrorAction SilentlyContinue |
        Where-Object { $_ -match '^\s*device ' } | ForEach-Object { $_.Trim() } | Sort-Object -Unique)
    if ($found.Count -eq 0) { Say '  No Dante devices found. Is this the adapter on the Dante network?' }
    $found | ForEach-Object { Say "  $_" }
    Get-Content (Join-Path $out 'discover-errors.txt') -ErrorAction SilentlyContinue | ForEach-Object { Say "  $_" }

    # --- The test device
    $secs = [int][Math]::Round($Minutes * 60)
    $sineOut = Join-Path $out 'sine.log'
    $sineErr = Join-Path $out 'sine-errors.log'
    $requests = Join-Path $out 'requests.txt'
    Say ''
    Say "Starting the test device '$Name' on $ip with $Tx transmit and $Rx receive channels for $Minutes minutes."
    Say 'In Dante Controller (on this or any computer on this network):'
    Say "  1. Wait for $Name to show up; it can take a few minutes."
    Say "  2. Route a few of ${Name}'s transmit channels (01, 02, ...) to another device's receive channels."
    Say "  3. Route another device's transmit channels to ${Name}'s receive channels."
    Say "  4. Open ${Name}'s Device View and click each tab (Status, Device Config,"
    Say '     Network Config) once, so vd-test logs what Dante Controller asks.'
    Say '  5. Note what Dante Controller shows for those routes; screenshots of the routing'
    Say "     view and of ${Name}'s Device View help."
    Say 'Press Q to stop early (the results are kept).'
    Say ''
    if ($Sweep -gt 0) {
        Say "This run steps vd-test's send timing every $Sweep seconds. AVIOAO2's output may"
        Say 'crackle in some steps: keep its volume down. Routes for this run:'
        Say '  - vd-test 01 -> AVIOAO2-2fc3a0 CH1 (and nothing else into CH1);'
        Say '  - AVIOAI2-61b6ac CH1, CH2 -> vd-test 01, 02 (as before);'
        Say '  - Virgil-CSL-PI4 01 -> AVIOAO2-2fc3a0 CH2 until this window says to change it.'
        Say ''
    }
    # The adapter's link speed in Mbit/s, which vd-test reports to Dante Controller.
    $speed = 0
    $ifIndex = (Get-NetIPAddress -IPAddress $ip -ErrorAction SilentlyContinue | Select-Object -First 1).InterfaceIndex
    if ($ifIndex) {
        $adapter = Get-NetAdapter -InterfaceIndex $ifIndex -ErrorAction SilentlyContinue
        if ($adapter -and $adapter.Speed) { $speed = [int64]($adapter.Speed / 1000000) }
    }
    $sineArgs = @('--trace', "`"$requests`"", '--speed', $speed)
    if ($Sweep -gt 0) { $sineArgs += @('--sweep', $Sweep) }
    if ($PtpLead) { $sineArgs += @('--ptp-lead') }
    $proc = Start-Process -FilePath $sine -ArgumentList ($sineArgs + @($ip, $Name, $Tx, $Rx, $secs)) -NoNewWindow -PassThru `
        -RedirectStandardOutput $sineOut -RedirectStandardError $sineErr
    $start = Get-Date
    $sample = [Math]::Min(20, [Math]::Max(5, [int]($secs / 3)))
    $sampleAt = [Math]::Max(0, $secs - $sample - 10)
    $sampled = -not ($admin -and -not $NoCapture)
    $lastShown = 0
    $told = 0
    while (-not $proc.HasExited) {
        Start-Sleep -Milliseconds 500
        $elapsed = ((Get-Date) - $start).TotalSeconds
        if ($Sweep -gt 0 -and $told -eq 0 -and $elapsed -ge $secs / 2) {
            Say ''
            Say '  >>> NOW, please: route AVIOAI2-61b6ac CH1 -> AVIOAO2-2fc3a0 CH2 instead of'
            Say '  >>> Virgil-CSL-PI4, then screenshot Network Status.'
            Say ''
            $told = 1
        }
        if ($Sweep -gt 0 -and $told -eq 1 -and $elapsed -ge $secs - 90) {
            Say ''
            Say '  >>> NOW, please: unroute vd-test 01 from AVIOAO2-2fc3a0 CH1, wait 30 s,'
            Say '  >>> then screenshot Network Status.'
            Say ''
            $told = 2
        }
        if ($elapsed - $lastShown -ge 15) { Show-Status $elapsed; $lastShown = $elapsed }
        $quit = Test-Quit
        if (-not $sampled -and ($quit -or $elapsed -ge $sampleAt)) {
            Stop-Capture
            $sampleFilters = Get-SampleFilters
            if ($sampleFilters.Count -gt 0 -and (Start-Capture (Join-Path $out 'media.etl') $sampleFilters 128)) {
                Say "Recording a $sample-second sample of the audio packets..."
                Start-Sleep -Seconds $sample
                Stop-Capture
            }
            $null = Start-Capture (Join-Path $out 'control-2.etl') $controlFilters 0
            $sampled = $true
        }
        if ($quit) { Say 'Stopping early.'; break }
    }
    if (-not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    } else {
        Show-Status ((Get-Date) - $start).TotalSeconds
    }
    Say ''
    Say 'Test device summary:'
    Get-Content $sineOut -ErrorAction SilentlyContinue |
        Where-Object { $_ -match '^(end|flows:|\s+rx\s)' } | ForEach-Object { Say "  $_" }
    Get-Content $sineErr -ErrorAction SilentlyContinue | ForEach-Object { Say "  $_" }
} finally {
    if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
    Stop-Capture
    if ($admin -and -not $NoCapture) { & pktmon filter remove | Out-Null }
    if ($ruleAdded) { Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue }
    if ($joined) { $joined.Close() }
    foreach ($s in $stopped) {
        Start-Service -Name $s -ErrorAction SilentlyContinue
        Say "Started $s again."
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
