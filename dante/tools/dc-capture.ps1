# virgil-dante: records what Dante Controller sends while the owner changes
# an AVIO's latency (and, if they like, adds a multicast flow), with Windows'
# own pktmon. Run on the PC where Dante Controller runs, as administrator
# (dc-capture.cmd does that). Everything UDP at the network card is recorded
# while the window is open; only the Dante packets are kept in the repository.

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$stamp = Get-Date -Format 'yyyy-MM-dd-HHmmss'
$out = Join-Path $here "results-dc-$stamp"
New-Item -ItemType Directory -Path $out | Out-Null
$etl = Join-Path $out 'dc.etl'

function Mark([string]$text) {
    $line = "$(Get-Date -Format 'HH:mm:ss.fff')  $text"
    Add-Content -Path (Join-Path $out 'steps.txt') -Value $line -Encoding utf8
    Write-Host $line
}

& pktmon stop | Out-Null
& pktmon filter remove | Out-Null
& pktmon filter add dc-udp -t UDP | Out-Null
$said = & pktmon start --capture --comp nics --pkt-size 0 --file-name $etl --file-size 300 2>&1
if ($LASTEXITCODE -ne 0) {
    Write-Host "pktmon did not start: $(($said | Out-String).Trim())" -ForegroundColor Red
    $null = Read-Host 'Press Enter to close this window'
    exit 1
}

try {
    Mark 'Recording.'
    Write-Host ''
    Write-Host 'In Dante Controller, pick an AVIO nobody is listening to (its audio'
    Write-Host 'stops for a moment). Double-click it, open Device Config.'
    $old = Read-Host 'Type the Latency it shows now (for example 1.0), then Enter'
    Mark "latency shown before: $old"
    Write-Host 'Choose another latency in the menu and confirm with Yes.'
    $new = Read-Host 'Type the latency you chose, then Enter'
    Mark "latency chosen: $new"
    Write-Host 'Now set it back to the old value and confirm.'
    $null = Read-Host 'Press Enter when it shows the old value again'
    Mark 'latency set back'

    Write-Host ''
    Write-Host 'Optional: on an AVIO input adapter (AVIOAI2), Transmit tab, Add a'
    Write-Host 'multicast flow with CH1, wait 10 seconds, then Delete it again.'
    $mc = Read-Host 'Type y if you did that, or just press Enter to skip'
    Mark "multicast flow added and deleted: $mc"
} finally {
    & pktmon stop | Out-Null
    & pktmon filter remove | Out-Null
    Mark 'Stopped recording.'
    & pktmon etl2pcap $etl --out (Join-Path $out 'dc.pcapng') | Out-Null
    if (Test-Path (Join-Path $out 'dc.pcapng')) { Remove-Item $etl }
    $zip = "$out.zip"
    Compress-Archive -Path (Join-Path $out '*') -DestinationPath $zip -Force
    Write-Host ''
    Write-Host "Done. Send this file back: $zip" -ForegroundColor Green
    Start-Process explorer.exe "/select,`"$zip`""
}
