# device-as-system.ps1: run the `device` example as SYSTEM, the account
# released Virgil's Windows service runs as. Dante Controller's monitoring
# service (also SYSTEM) holds 0.0.0.0:8800; Windows lets another SYSTEM
# process bind 8800 on the interface beside it, but not a process of a user.
# A bench tool, not part of the library.
#
# Run from an elevated PowerShell, after
#   cargo build --release -p dante-net --example device
# for example:
#   .\tools\device-as-system.ps1 192.168.1.65 vd-test 4 4 300
#
# It registers a one-off scheduled task, prints the device's output (with
# --trace) as it comes, and removes the task when the device stops or on
# Ctrl-C. The output is also kept in %ProgramData%\virgil-dante\device.log.

param(
    [Parameter(Mandatory = $true)][string]$Interface,
    [string]$Name = 'vd-test',
    [int]$Tx = 4,
    [int]$Rx = 4,
    [int]$Seconds = 300
)
$ErrorActionPreference = 'Stop'

$exe = (Resolve-Path (Join-Path $PSScriptRoot '..\target\release\examples\device.exe')).Path
$dir = Join-Path $env:ProgramData 'virgil-dante'
New-Item -ItemType Directory -Force $dir | Out-Null
$log = Join-Path $dir 'device.log'
Remove-Item $log -ErrorAction SilentlyContinue
$task = 'virgil-dante-device'

$arguments = "/c `"`"$exe`" --trace $Interface $Name $Tx $Rx $Seconds > `"$log`" 2>&1`""
$action = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument $arguments
$principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
Register-ScheduledTask -TaskName $task -Action $action -Principal $principal -Settings $settings -Force | Out-Null

$shown = 0
function Show-NewLines {
    if (Test-Path $log) {
        $lines = @(Get-Content $log -ErrorAction SilentlyContinue)
        if ($lines.Count -gt $script:shown) {
            $lines[$script:shown..($lines.Count - 1)] | ForEach-Object { $_ }
            $script:shown = $lines.Count
        }
    }
}

try {
    Start-ScheduledTask -TaskName $task
    "device running as SYSTEM for $Seconds s; output also in $log"
    Start-Sleep -Seconds 2
    while ((Get-ScheduledTask -TaskName $task).State -eq 'Running') {
        Show-NewLines
        Start-Sleep -Milliseconds 500
    }
    Show-NewLines
} finally {
    Stop-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue
    Get-Process device -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $exe } |
        Stop-Process -Force -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue
}
