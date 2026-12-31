# Run with $since (epoch seconds) prepended. Returns the events after it and the versions of what is installed now.
$ProgressPreference = $ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$from = [DateTimeOffset]::FromUnixTimeSeconds($since).LocalDateTime
$events = New-Object Collections.Generic.List[object]
function Add-Events($kind, $log, $provider, $ids, [switch]$named) {
  Get-WinEvent -FilterHashtable @{ LogName = $log; ProviderName = $provider; Id = $ids; StartTime = $from } -MaxEvents 3000 -ErrorAction SilentlyContinue | ForEach-Object {
    $events.Add(@{ at = [DateTimeOffset]::new($_.TimeCreated).ToUnixTimeSeconds(); kind = $kind; name = $(if ($named) { "$($_.Properties[0].Value)" } else { '' }) })
  }
}
Add-Events 'crash' 'Application' 'Application Error' 1000 -named
Add-Events 'hang' 'Application' 'Application Hang' 1002 -named
Add-Events 'shutdown' 'System' 'Microsoft-Windows-Kernel-Power' 41
Add-Events 'bluescreen' 'System' 'Microsoft-Windows-WER-SystemErrorReporting' 1001
Add-Events 'hardware' 'System' 'Microsoft-Windows-WHEA-Logger' @(17, 18, 19, 47)
Add-Events 'graphics' 'System' 'Display' 4101
Add-Events 'disk' 'System' 'disk' @(7, 51, 153)
Add-Events 'throttle' 'System' 'Microsoft-Windows-Kernel-Processor-Power' 37
Add-Events 'update' 'System' 'Microsoft-Windows-WindowsUpdateClient' 19 -named

# This may need administrator rights, so leave it empty if it cannot be read.
$stability = @(Get-CimInstance Win32_ReliabilityStabilityMetrics | ForEach-Object { @{ at = [DateTimeOffset]::new($_.EndMeasurementDate).ToUnixTimeSeconds(); value = $_.SystemStabilityIndex } })
$drivers = @(Get-CimInstance Win32_PnPSignedDriver | Where-Object { $_.DeviceName -and $_.DriverProviderName -and $_.DriverProviderName -ne 'Microsoft' } |
  ForEach-Object { @{ name = "$($_.DeviceName)"; version = "$($_.DriverVersion)" } })
$windows = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$power = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes'
@{
  events = $events; stability = $stability; drivers = $drivers
  windows = @(@{ name = 'Windows'; version = "$($windows.CurrentBuildNumber).$($windows.UBR)" })
  power = @(@{ name = 'power'; version = "$($power.ActivePowerScheme) $($power.ActiveOverlayAcPowerScheme)".Trim() })
} | ConvertTo-Json -Depth 4 -Compress
