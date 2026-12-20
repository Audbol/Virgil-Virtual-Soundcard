# virgil-dante: records a multicast flow from creation to deletion, with a
# receiver subscribed to it, with Windows' own pktmon. Run on the PC where
# Dante Controller runs, as administrator (mc-capture.cmd does that).
# Once the flow exists, this PC joins its group, so the audio packets reach
# the recording; it asks the AVIO for the address with the same list request
# Dante Controller sends (0x2600, docs/protocol-facts.md).
param([string]$Device = 'AVIOAI2-61b6ac', [string]$Address = '')

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here ("results-mc-" + (Get-Date -Format 'yyyy-MM-dd-HHmmss'))
New-Item -ItemType Directory -Path $out | Out-Null
$etl = Join-Path $out 'mc.etl'

function Mark([string]$text) {
    $line = "$(Get-Date -Format 'HH:mm:ss.fff')  $text"
    Add-Content -Path (Join-Path $out 'steps.txt') -Value $line -Encoding utf8
    Write-Host $line
}

# The flow's group and port from the device's flow list: the address record
# is 08 02, the port, then the IPv4 address (239.x.x.x).
function Find-Group([string]$ip) {
    $req = [byte[]](0x28,0x09,0x00,0x22,0x7e,0x01,0x26,0x00,0x00,0x00, 0,0,0,0,0,0,0,1,0,1,0,1, 0,0,0,0,0,0,0,0,0,0,0,0)
    $u = New-Object Net.Sockets.UdpClient
    try {
        $u.Client.ReceiveTimeout = 2000
        [void]$u.Send($req, $req.Length, $ip, 4440)
        $from = New-Object Net.IPEndPoint([Net.IPAddress]::Any, 0)
        $b = $u.Receive([ref]$from)
        [IO.File]::WriteAllBytes((Join-Path $out 'flow-list.bin'), $b)
        for ($i = 0; $i + 7 -lt $b.Length; $i++) {
            if ($b[$i] -eq 8 -and $b[$i + 1] -eq 2 -and $b[$i + 4] -ge 224 -and $b[$i + 4] -le 239) {
                return @{ Group = "$($b[$i+4]).$($b[$i+5]).$($b[$i+6]).$($b[$i+7])"; Port = $b[$i + 2] * 256 + $b[$i + 3] }
            }
        }
    } catch {
        Mark "flow list request: $($_.Exception.Message)"
    } finally { $u.Close() }
    return $null
}

& pktmon stop | Out-Null
& pktmon filter remove | Out-Null
& pktmon filter add mc-udp -t UDP | Out-Null
& pktmon filter add mc-igmp -t 2 | Out-Null
$said = & pktmon start --capture --comp nics --pkt-size 0 --file-name $etl --file-size 300 2>&1
if ($LASTEXITCODE -ne 0) {
    Write-Host "pktmon did not start: $(($said | Out-String).Trim())" -ForegroundColor Red
    $null = Read-Host 'Press Enter to close this window'
    exit 1
}

$join = $null
try {
    Mark 'Recording.'
    $ip = $null
    try { $ip = ([Net.Dns]::GetHostAddresses("$Device.local") | Where-Object { $_.AddressFamily -eq 'InterNetwork' } | Select-Object -First 1).IPAddressToString } catch {}
    if (-not $ip) { $ip = Read-Host "Could not find $Device. Type its IP address (Dante Controller, Device Info tab)" }
    Mark "$Device is $ip"

    Write-Host ''
    Write-Host "1. In Dante Controller, open $Device's Device View and click the + button"
    Write-Host '   (Create Multicast Flow). Tick CH1 and click Create.'
    $null = Read-Host 'Press Enter when the flow is made'
    Mark 'flow created'
    $flow = $null
    if ($Address) { $flow = @{ Group = $Address; Port = 4321 } } else { $flow = Find-Group $ip }
    if (-not $flow) { $flow = @{ Group = (Read-Host 'Type the flow address if Dante Controller shows it (239....), or press Enter'); Port = 4321 } }
    if ($flow.Group) {
        try {
            # The route to the device says which adapter faces it.
            $local = (Find-NetRoute -RemoteIPAddress $ip | Where-Object { $_.IPAddress } | Select-Object -First 1).IPAddress
            # Any port: the join alone makes the switch send the group here.
            $join = New-Object Net.Sockets.UdpClient 0
            $join.JoinMulticastGroup([Net.IPAddress]::Parse($flow.Group), [Net.IPAddress]::Parse($local))
            Mark "joined $($flow.Group) (port $($flow.Port)) on $local"
        } catch {
            Mark "could not join $($flow.Group): $($_.Exception.Message)"
        }
    }

    Write-Host ''
    Write-Host "2. Route $Device CH1 -> AVIOAO2-2fc3a0 CH2 (it should use the multicast flow;"
    Write-Host '   keep the volume low). Wait about 10 seconds.'
    $null = Read-Host 'Press Enter when the route is made and has run 10 seconds'
    Mark 'receiver subscribed'
    Write-Host '3. Remove that route (click the green tick again).'
    $null = Read-Host 'Press Enter when it is removed'
    Mark 'receiver unsubscribed'
    Write-Host "4. Delete the multicast flow on $Device's Transmit tab."
    $null = Read-Host 'Press Enter when it is deleted'
    Mark 'flow deleted'
    Start-Sleep -Seconds 5
} finally {
    if ($join) { $join.Close() }
    & pktmon stop | Out-Null
    & pktmon filter remove | Out-Null
    Mark 'Stopped recording.'
    & pktmon etl2pcap $etl --out (Join-Path $out 'mc.pcapng') | Out-Null
    if (Test-Path (Join-Path $out 'mc.pcapng')) { Remove-Item $etl }
    $zip = "$out.zip"
    Compress-Archive -Path (Join-Path $out '*') -DestinationPath $zip -Force
    Write-Host ''
    Write-Host "Done. Send this file back: $zip" -ForegroundColor Green
    Start-Process explorer.exe "/select,`"$zip`""
}
