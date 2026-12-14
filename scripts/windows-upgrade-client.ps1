# Part of test-installed-windows.ps1. Never use an existing user profile.
param([ValidateSet('installed','profile')][string]$Check, [switch]$StandardUser)
$ErrorActionPreference = 'Stop'
if ($PWD.Path -notmatch '^C:\\ProgramData\\InvidCheck-[0-9a-f]{32}$' -or !(Test-Path ready)) { throw 'Expected disposable guest fixture' }
$reg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Invid Desktop'
if (Test-Path $reg) { throw 'Existing install' }
$work = Get-Item $PWD.Path
if ($StandardUser) {
  $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
  if ([Security.Principal.WindowsPrincipal]::new($identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) -or
      $identity.Name -notmatch '\\Invid[a-f0-9]{10}$') { throw 'Expected temporary standard account' }
  Write-Host 'Standard user confirmed'
  $work = Get-Item "$PWD\client"
  $env:USERPROFILE = [Environment]::GetFolderPath('UserProfile')
  $env:LOCALAPPDATA = [Environment]::GetFolderPath('LocalApplicationData')
  $env:APPDATA = [Environment]::GetFolderPath('ApplicationData')
  $env:TEMP = $env:TMP = $work.FullName
}
$env:INVID_PROFILE_DIGEST = Join-Path $work.FullName 'profile.digest'
$dir = Join-Path $work.FullName 'Bridge Check'
if ((Get-FileHash old.exe).Hash -ne '4fc2933bda2b7f0b3960f54299beb2aa96aa104ef96973fa93d628b3c9b678c1') { throw 'Unexpected legacy installer' }
$legacy = Start-Process -FilePath "$PWD\old.exe" -ArgumentList "/S /D=$dir" -Wait -PassThru
if ($legacy.ExitCode -ne 0 -or (Get-ItemProperty $reg).DisplayVersion -ne '0.7.0') { throw 'Legacy install failed' }
$exe = Join-Path $dir (Get-ItemProperty $reg).MainBinaryName
$before = (Get-FileHash $exe).Hash
function Wait-ForMarker($name) {
  for ($i=0; $i -lt 120; $i++) {
    if ($server -and $server.HasExited) { throw 'Fixture stopped' }
    if (Test-Path $name) { Write-Host "Observed $name"; return }
    Start-Sleep -Milliseconds 500
  }
  throw "Timeout waiting for $name"
}
try {
  $env:NO_PROXY = 'updates.invid.au'
  if ($Check -eq 'profile') {
    # Playwright examines only this disposable, synthetic WebView2 profile.
    # Reserve an empty test-only WebView2 directory. Never automate the
    # default browser profile or pre-existing operator data.
    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $work.FullName 'WebView2'
    $probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $probe.Start()
    $env:INVID_TEST_PORT = $probe.LocalEndpoint.Port
    $probe.Stop()
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$env:INVID_TEST_PORT --remote-debugging-address=127.0.0.1"
  }
  $app = Start-Process $exe -PassThru
  Wait-ForMarker legacy
  Wait-ForMarker interrupted
  Start-Sleep 4
  if ($app.HasExited -or (Get-FileHash $exe).Hash -ne $before -or (Get-ItemProperty $reg).DisplayVersion -ne '0.7.0' -or (Test-Path restarted)) { throw 'Interrupted download changed installation' }
  $app.Kill()
  if (!$app.WaitForExit(10000)) { throw 'Client still running after truncated download' }
  New-Item (Join-Path $work.FullName resume) -ItemType File | Out-Null
  Start-Sleep 2
  $app = Start-Process $exe -PassThru
  Wait-ForMarker corrupt
  Start-Sleep 6
  if ($app.HasExited -or (Get-FileHash $exe).Hash -ne $before -or (Get-ItemProperty $reg).DisplayVersion -ne '0.7.0' -or (Test-Path restarted)) { throw 'Modified package changed installation' }
  if ($Check -eq 'profile') {
    Write-Host "Isolated WebView2 folder created: $(Test-Path $env:WEBVIEW2_USER_DATA_FOLDER)"
    $webviews = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" |
      Where-Object { $_.CommandLine -like "*--remote-debugging-port=$env:INVID_TEST_PORT*" })
    $runtime = @(Get-Process -Name msedgewebview2 -ErrorAction SilentlyContinue | Select-Object -ExpandProperty ProductVersion -Unique)
    Write-Host "WebView2 versions: $runtime"
    foreach ($base in @('HKLM:', 'HKCU:')) {
      foreach ($product in @('Edge', 'EdgeWebView')) {
        $policy = Get-ItemProperty "$base\Software\Policies\Microsoft\$product" -ErrorAction SilentlyContinue
        if ($policy) { Write-Host "$base $product RemoteDebuggingAllowed=$($policy.RemoteDebuggingAllowed) DeveloperToolsAvailability=$($policy.DeveloperToolsAvailability)" }
      }
    }
    Write-Host "Fixture WebView processes with automation port: $($webviews.Count)"
    Get-NetTCPConnection -LocalPort $env:INVID_TEST_PORT -State Listen -ErrorAction SilentlyContinue |
      ForEach-Object { Write-Host "Test listener address: $($_.LocalAddress)" }
    & node (Join-Path $PSScriptRoot 'check-windows-profile.mjs') seed
    if ($LASTEXITCODE) { throw 'Could not prepare isolated profile' }
    Start-Sleep 2
  }
  $app.Kill()
  if (!$app.WaitForExit(10000)) { throw 'Legacy app did not close' }
  New-Item (Join-Path $work.FullName retry) -ItemType File | Out-Null
  Start-Process $exe
  Wait-ForMarker valid
  Wait-ForMarker restarted
  $entry = Get-ItemProperty $reg
  if ($entry.DisplayVersion -ne '1.0.0' -or $entry.InstallLocation.Trim('"') -ne $dir -or (Get-FileHash $exe).Hash -eq $before) { throw 'Wrong installation after restart' }
  if ($Check -eq 'profile') {
    # The updater restarts via the shell. Launch the upgraded exe once more
    # from this test process to give WebView2 the same automation arguments.
    Start-Sleep 3
    $newApp = @(Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($exe)) | Where-Object { $_.Path -eq $exe })
    if ($newApp.Count -ne 1) { throw 'Expected one restarted client' }
    $newApp[0].Kill()
    if (!$newApp[0].WaitForExit(10000)) { throw 'Bridge did not exit' }
    Start-Sleep 3
    Start-Process $exe
    Start-Sleep 5
    & node (Join-Path $PSScriptRoot 'check-windows-profile.mjs') verify
    if ($LASTEXITCODE) { throw 'Profile check failed after update' }
  }
  Write-Host 'Installed signed 1.0.0 in place after rejecting modified package'
} finally {
  Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($exe)) -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force -ErrorAction SilentlyContinue
}
