$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$keys = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
$starts = @{}
$names = @{}
$storeError = ''
try {
  foreach ($app in Get-StartApps) {
    $starts[$app.Name] = $app.AppID
    if ($app.AppID -like '*!*') { $names[($app.AppID -split '!')[0]] = $app }
  }
} catch { $storeError = "$_" }
# 설치 위치를 적지 않은 앱은 제거 프로그램이 있는 폴더로 본다. 아이콘도 그 안에 있을 때만 믿는다.
function Get-AppFolder($app) {
  if ("$($app.InstallLocation)".Trim('" ')) { return $app.InstallLocation }
  if ("$($app.UninstallString)" -notmatch '^"?([a-z]:\\[^"]+)\\[^\\"]+\.exe') { return '' }
  $folder = $Matches[1]
  if ($folder -notlike "$env:windir*" -and "$($app.DisplayIcon)".Trim('"').StartsWith("$folder\", 'OrdinalIgnoreCase')) { $folder } else { '' }
}
$desktop = @(Get-ItemProperty $keys -ErrorAction SilentlyContinue |
  Where-Object { $_.DisplayName -and $_.SystemComponent -ne 1 -and -not $_.ParentKeyName } |
  ForEach-Object { @{ name = "$($_.DisplayName)"; version = "$($_.DisplayVersion)"; detail = "$($_.Publisher)"; path = "$(Get-AppFolder $_)"; date = "$($_.InstallDate)"; size = [long]$_.EstimatedSize * 1024; icon = "$($_.DisplayIcon)"; appId = "$(@($starts["$($_.DisplayName)".Trim()], $starts["$($_.DisplayName)" -replace '\s+v?\d[\d.]*\s*$'])[0..1] -ne $null | Select-Object -First 1)" } })
$store = @()
try {
  $store = @(Get-AppxPackage -ErrorAction Stop | Where-Object { $names[$_.PackageFamilyName] } |
    ForEach-Object { @{ name = "$($names[$_.PackageFamilyName].Name)"; appId = "$($names[$_.PackageFamilyName].AppID)"; version = "$($_.Version)"; detail = "$($_.Name)"; path = "$($_.InstallLocation)" } })
} catch { $storeError = "$_" }
$wsl = @()
$wslVersion = "$((Get-AppxPackage MicrosoftCorporationII.WindowsSubsystemForLinux -ErrorAction SilentlyContinue).Version)"
$wsl = @(Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss\*' -ErrorAction SilentlyContinue | Where-Object DistributionName |
  ForEach-Object { @{ name = "$($_.DistributionName)"; generation = "WSL $($_.Version)"; path = "$($_.BasePath)"; disk = "$(if ($_.VhdFileName) { $_.VhdFileName } else { 'ext4.vhdx' })" } })
@{ wsl = $wsl; wslVersion = $wslVersion; desktop = $desktop; store = $store; storeError = $storeError } | ConvertTo-Json -Depth 4 -Compress
