# Runs as SYSTEM once an hour. Reads disk health and boot times, and writes only next to itself.
$ErrorActionPreference = 'SilentlyContinue'
$env:PSModulePath = "$PSHOME\Modules"
$disks = @(Get-PhysicalDisk | Get-StorageReliabilityCounter | ForEach-Object { @{ temp = $_.Temperature; wear = $_.Wear } })
$log = @{ LogName = 'Microsoft-Windows-Diagnostics-Performance/Operational'; Id = 100 }
$boots = @(Get-WinEvent -FilterHashtable $log -MaxEvents 200 | ForEach-Object {
  $fields = @{}
  ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $fields[$_.Name] = $_.'#text' }
  if ($fields.BootTime) { , @([DateTimeOffset]::new($_.TimeCreated).ToUnixTimeSeconds(), ([double]$fields.BootTime / 1000)) }
})
$json = @{ at = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds(); disks = $disks; boots = $boots } | ConvertTo-Json -Depth 4 -Compress
[IO.File]::WriteAllText("$PSScriptRoot\hardware.tmp", $json)
Move-Item -LiteralPath "$PSScriptRoot\hardware.tmp" "$PSScriptRoot\hardware.json" -Force
