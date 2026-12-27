$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$approved = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved'
$run = 'Software\Microsoft\Windows\CurrentVersion\Run'

# 명령에는 토큰 같은 인수가 붙을 수 있으므로 실행 파일 경로만 남긴다.
function Get-Exe($command) {
  $text = [Environment]::ExpandEnvironmentVariables("$command").Trim()
  if ($text -match '^"([^"]+)"' -or $text -match '^(.+?\.exe)(\s|$)') { $Matches[1] } else { '' }
}
function Get-Label($exe) {
  if ($exe -and (Test-Path -LiteralPath $exe)) { "$((Get-Item -LiteralPath $exe -Force).VersionInfo.FileDescription)".Trim() } else { '' }
}
function New-Startup($name, $exe, $hive, $list) {
  $bytes = (Get-Item "${hive}:\$approved\$list" -ErrorAction SilentlyContinue).GetValue($name)
  @{ name = "$name"; path = "$exe"; detail = "$(Get-Label $exe)"; list = $list; mine = ($hive -eq 'HKCU'); state = $(if ($bytes) { [int]$bytes[0] } else { 2 }) }
}

$startup = @(
  foreach ($place in @('HKCU', $run, 'Run'), @('HKLM', $run, 'Run'), @('HKLM', ($run -replace 'Software', 'Software\WOW6432Node'), 'Run32')) {
    $key = Get-Item "$($place[0]):\$($place[1])" -ErrorAction SilentlyContinue
    if ($key) { foreach ($name in $key.GetValueNames()) { if ($name) { New-Startup $name (Get-Exe $key.GetValue($name)) $place[0] $place[2] } } }
  }
  $shell = New-Object -ComObject WScript.Shell
  foreach ($place in @('HKCU', 'Startup'), @('HKLM', 'CommonStartup')) {
    $folder = [Environment]::GetFolderPath($place[1])
    if ($folder) {
      Get-ChildItem -LiteralPath $folder -File -Force -ErrorAction SilentlyContinue | Where-Object Name -ne 'desktop.ini' | ForEach-Object {
        $target = if ($_.Extension -eq '.lnk') { $shell.CreateShortcut($_.FullName).TargetPath } else { $_.FullName }
        New-Startup $_.Name $target $place[0] 'StartupFolder'
      }
    }
  }
)

# Store 앱의 시작 작업. State는 2와 4가 켜짐이다.
$storeStartup = @(Get-AppxPackage -ErrorAction SilentlyContinue | ForEach-Object {
  $package = $_
  Get-ChildItem "HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData\$($package.PackageFamilyName)" -ErrorAction SilentlyContinue |
    Where-Object { $null -ne $_.GetValue('State') -and $null -ne $_.GetValue('UserEnabledStartupOnce') } |
    ForEach-Object { @{ family = $package.PackageFamilyName; name = $package.Name; path = "$($package.InstallLocation)"; on = ($_.GetValue('State') -in 2, 4) } }
})
if ($storeStartup) {
  $titles = @{}
  foreach ($app in Get-StartApps) { if ($app.AppID -like '*!*') { $titles[($app.AppID -split '!')[0]] = $app.Name } }
  foreach ($item in $storeStartup) { if ($titles[$item.family]) { $item.name = $titles[$item.family] } }
}

$me = [Security.Principal.WindowsIdentity]::GetCurrent()
$tasks = @(Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object { $_.TaskPath -notlike '\Microsoft\*' -and $_.TaskPath -notlike '\SoftLanding\*' } | ForEach-Object {
  $exe = Get-Exe "$(@($_.Actions)[0].Execute)"
  if (-not $exe) { $exe = "$(@($_.Actions)[0].Execute)" }
  $owner = "$($_.Principal.UserId)"
  @{ name = $_.TaskName; id = "$($_.TaskPath)$($_.TaskName)"; path = $exe; detail = "$(Get-Label $exe)"; on = ("$($_.State)" -ne 'Disabled')
    mine = ("$($_.Principal.RunLevel)" -eq 'Limited' -and $owner -and $owner -in $me.Name, ($me.Name -split '\\')[-1], $me.User.Value)
    triggers = @($_.Triggers | Where-Object { $_ } | ForEach-Object { $_.CimClass.CimClassName }) }
})

$services = @(Get-CimInstance Win32_Service -Filter "StartMode='Auto'" -ErrorAction SilentlyContinue |
  Where-Object { $_.PathName -and $_.PathName -notlike "*$env:windir\*" } |
  ForEach-Object { @{ name = $_.DisplayName; path = "$(Get-Exe $_.PathName)"; running = ($_.State -eq 'Running') } })

$listeners = @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue)
$processes = @{}
Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | ForEach-Object { $processes[[int]$_.ProcessId] = $_ }
$ports = @($listeners | Group-Object OwningProcess | ForEach-Object {
  $process = $processes[[int]$_.Name]
  $exe = "$($process.ExecutablePath)"
  # Windows 자체가 여는 포트는 뺀다. 경로를 읽을 수 없는 시스템 프로세스는 이름으로 가린다.
  if ($process -and $exe -notlike "$env:windir\*" -and $process.Name -notin 'System', 'svchost.exe', 'lsass.exe', 'wininit.exe', 'services.exe', 'spoolsv.exe') {
    # 개발 서버를 알아보게 스크립트 경로만 남긴다. 다른 인수에는 비밀이 있을 수 있다.
    $script = if ("$($process.CommandLine)" -match '"([A-Za-z]:[\\/][^"]+\.(?:[cm]?[jt]s|py))"|(?<=\s)([A-Za-z]:[\\/][^"\s]+\.(?:[cm]?[jt]s|py))(?=\s|$)') { "$($Matches[1])$($Matches[2])" } else { '' }
    @{ name = ($process.Name -replace '\.exe$'); detail = "$(Get-Label $exe)"; path = $exe; script = $script
      started = $(if ($process.CreationDate) { $process.CreationDate.ToUniversalTime().ToString('o') } else { '' })
      ports = @($_.Group.LocalPort | Sort-Object -Unique)
      open = [bool]@($_.Group.LocalAddress | Where-Object { $_ -notlike '127.*' -and $_ -ne '::1' }) }
  }
})

# 변수의 값에는 API 키가 들어 있을 수 있으므로 PATH 말고는 이름만 읽는다.
$variables = @(); $folders = @()
foreach ($place in @('user', 'HKCU:\Environment'), @('system', 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment')) {
  $key = Get-Item $place[1] -ErrorAction SilentlyContinue
  if ($key) {
    $variables += @($key.GetValueNames() | Where-Object { $_ -and $_ -ne 'Path' } | ForEach-Object { @{ name = $_; scope = $place[0] } })
    $folders += @("$($key.GetValue('Path'))" -split ';' | Where-Object { $_.Trim() } | ForEach-Object { @{ path = $_.Trim().Trim('"'); scope = $place[0] } })
  }
}
@{ startup = $startup; storeStartup = $storeStartup; tasks = $tasks; services = $services; ports = $ports; variables = $variables; folders = $folders } | ConvertTo-Json -Depth 4 -Compress
