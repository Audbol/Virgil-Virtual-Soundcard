# shop-soak.ps1: one long run of vd-virgil at the shop (M12). The tone out of
# vd-virgil TX 1 to AVIO-DAO2 CH1, cabled back into AVIO-DAI2 CH1, routed to
# vd-virgil RX 1, both flows unicast. Every hour: where the click lands and
# the gaps (vd_tone listen), Virgil's diagnostics report. Every minute: the
# daemon's memory, handles, threads and CPU time. The installed Virgil
# service is stopped for the run and started again.
#
# Runs from the folder that holds virgild.exe, vd_tone.exe and route.exe
# (Virgil built on virgil-dante, `tools/build-virgil`). Start it detached so
# it outlives the SSH session, e.g.
#   Invoke-CimMethod Win32_Process Create @{ CommandLine = 'powershell
#     -NoProfile -ExecutionPolicy Bypass -File <folder>\shop-soak.ps1 -Hours 24' }
# End it early by creating <folder>\soak-stop; it stops within a minute.
param([double]$Hours = 24, [string]$Setting = '500-1500-2500', [string]$Virgild = '',
      [string]$Label = 'm12-soak', [int]$ChunkSecs = 3600)
$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here ('results-' + $Label + '-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
New-Item -ItemType Directory -Force -Path $out | Out-Null
$log = Join-Path $out 'run.txt'
$stopFile = Join-Path $here 'soak-stop'
Remove-Item $stopFile -ErrorAction SilentlyContinue
function Say([string]$t) { $l = (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + ' ' + $t; Add-Content -Path $log -Value $l -Encoding utf8 }
if (-not $Virgild) { $Virgild = Join-Path $here 'virgild.exe' }
Say ('virgild: ' + $Virgild + ' (' + (Get-Item $Virgild).LastWriteTime.ToString('yyyy-MM-dd HH:mm') + ', ' + (Get-Item $Virgild).Length + ' bytes)')
Say ("soak: $Hours h in chunks of $ChunkSecs s, pid $PID")
$tone = Join-Path $here 'vd_tone.exe'
$route = Join-Path $here 'route.exe'
$ip = '192.168.8.227'
$panel = 'http://127.0.0.1:8481'
$env:VIRGIL_SHM_NAME = 'vdm13'
$env:VIRGIL_DANTE_STATE_DIR = Join-Path $out 'state'
$conf = Join-Path $out 'vd-virgil.conf'
$vlog = Join-Path $out 'virgild.log'
$samples = Join-Path $out 'samples.csv'
$s = @($Setting.Split('-') | ForEach-Object { [int]$_ })  # tick us, receive us, transmit us

$svc = Get-Service -Name 'Virgil' -ErrorAction SilentlyContinue
$wasRunning = $svc -and $svc.Status -eq 'Running'
if ($wasRunning) {
    Say 'stopping the installed Virgil service'
    Stop-Service -Name 'Virgil' -Force -ErrorAction SilentlyContinue
    foreach ($i in 1..30) { if ((Get-Service Virgil).Status -eq 'Stopped') { break }; Start-Sleep 1 }
    Say ('service: ' + (Get-Service Virgil).Status)
}
$proc = $null; $player = $null; $listener = $null
function Stop-Vd {
    if ($script:listener -and -not $script:listener.HasExited) { Stop-Process -Id $script:listener.Id -Force -ErrorAction SilentlyContinue }
    if ($script:proc -and -not $script:proc.HasExited) {
        try { $null = Invoke-WebRequest -UseBasicParsing -TimeoutSec 10 -Method Post -Uri "$panel/api/stop" -Headers @{ 'X-Virgil-Request' = '1' } } catch {}
        Start-Sleep 2
    }
    if ($script:player -and -not $script:player.HasExited) { Stop-Process -Id $script:player.Id -Force -ErrorAction SilentlyContinue }
    if ($script:proc -and -not $script:proc.HasExited) { Stop-Process -Id $script:proc.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep 1
}
function Sample {
    $p = Get-Process -Id $script:proc.Id -ErrorAction SilentlyContinue
    if (-not $p) { return }
    '{0},{1},{2},{3},{4},{5:N1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $p.WorkingSet64, $p.PrivateMemorySize64,
        $p.HandleCount, $p.Threads.Count, $p.TotalProcessorTime.TotalSeconds | Add-Content -Path $samples -Encoding ascii
}
try {
    Say "=== tick $($s[0]) us, receive $($s[1]) us, transmit $($s[2]) us"
    @('[device]', 'name = "vd-virgil"', "interface = `"$ip`"", 'shm_name = "vdm13"', 'sample_rate = 48000',
      'tx_channels = 8', 'rx_channels = 8', 'control_port = 8481', "tick_us = $($s[0])",
      "latency_us = $($s[1])", "tx_latency_us = $($s[2])") | Set-Content -Path $conf -Encoding ascii
    $script:proc = Start-Process -FilePath $Virgild -ArgumentList '-c', "`"$conf`"", '--log', "`"$vlog`"" -NoNewWindow -PassThru `
        -RedirectStandardOutput (Join-Path $out 'virgild-out.txt') -RedirectStandardError (Join-Path $out 'virgild-err.txt')
    $up = $false
    foreach ($i in 1..40) { Start-Sleep -Milliseconds 500; if ((& $Virgild --status -c $conf 2>&1 | Out-String) -match 'alive\s+yes') { $up = $true; break } }
    if (-not $up) { Say 'virgild did not come up'; return }
    'time,working_set,private_bytes,handles,threads,cpu_s' | Set-Content -Path $samples -Encoding ascii
    $total = [int]($Hours * 3600)
    $script:player = Start-Process -FilePath $tone -ArgumentList 'play', "$($total + 900)" -NoNewWindow -PassThru `
        -RedirectStandardOutput (Join-Path $out 'play.txt') -RedirectStandardError (Join-Path $out 'play-err.txt')
    $t0 = Get-Date
    $unmuted = $false
    foreach ($i in 1..240) { Start-Sleep 1; if (Select-String -Path $vlog -Pattern 'audio unmuted' -SimpleMatch -Quiet) { $unmuted = $true; break } }
    Say ("unmuted: $unmuted after {0:N0} s" -f ((Get-Date) - $t0).TotalSeconds)
    & $route 'CH1@AVIOAI2-61b6ac' $ip 1 2>&1 | Out-File -FilePath (Join-Path $out 'route.txt') -Encoding utf8
    Start-Sleep 8
    & pktmon stop | Out-Null
    & pktmon filter remove | Out-Null
    & pktmon filter add vd-udp -i $ip -t UDP | Out-Null
    $etl = Join-Path $out 'media.etl'
    & pktmon start --capture --comp nics --pkt-size 128 --file-name $etl --file-size 100 | Out-Null
    Start-Sleep 5
    & pktmon stop | Out-Null
    & pktmon filter remove | Out-Null
    & pktmon etl2pcap $etl --out (Join-Path $out 'media.pcapng') | Out-Null
    Remove-Item $etl -ErrorAction SilentlyContinue
    $start = Get-Date
    $n = 0
    while (((Get-Date) - $start).TotalSeconds -lt $total) {
        $n++
        $secs = [int][Math]::Min($ChunkSecs, $total - ((Get-Date) - $start).TotalSeconds)
        if ($secs -lt 10) { break }
        $tag = '{0:D2}' -f $n
        $script:listener = Start-Process -FilePath $tone -ArgumentList 'listen', "$secs" -NoNewWindow -PassThru `
            -RedirectStandardOutput (Join-Path $out "listen-$tag.txt") -RedirectStandardError (Join-Path $out "listen-err-$tag.txt")
        $k = 0
        while (-not $script:listener.HasExited) {
            if (($k % 12) -eq 0) { Sample }
            if ($script:proc.HasExited -or (Test-Path $stopFile)) { break }
            Start-Sleep 5; $k++
        }
        if ($script:proc.HasExited) { Say "virgild exited, code $($script:proc.ExitCode)"; break }
        if (Test-Path $stopFile) { Say 'stop file: ending early'; break }
        Get-Content (Join-Path $out "listen-$tag.txt") -ErrorAction SilentlyContinue | Where-Object { $_ -match '^rx\s+1\s' } | ForEach-Object { Say "  $tag $_" }
        try { (Invoke-WebRequest -UseBasicParsing -TimeoutSec 10 -Uri "$panel/api/diagnostics/report").Content | Set-Content -Path (Join-Path $out "diag-$tag.txt") -Encoding utf8 } catch { Say "diagnostics: $($_.Exception.Message)" }
        Get-Content (Join-Path $out "diag-$tag.txt") -ErrorAction SilentlyContinue | Where-Object { $_ -match '^\s*(network-late|engine-late|network-send-late)\s' } | ForEach-Object { Say "  $tag $($_.Trim())" }
    }
    & $Virgild --status -c $conf 2>&1 | Set-Content -Path (Join-Path $out 'status.txt') -Encoding utf8
} finally {
    Stop-Vd
    & pktmon stop | Out-Null
    & pktmon filter remove | Out-Null
    if ($wasRunning) { Start-Service -Name 'Virgil' -ErrorAction SilentlyContinue; Say ('service: ' + (Get-Service Virgil).Status) }
    Say "done: $out"
}
