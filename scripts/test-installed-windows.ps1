# Run only on a clean, disposable hosted Windows guest with no signing credentials.
param([Parameter(Mandatory)][ValidateSet('profile','installed')][string]$Check)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_REPOSITORY -ne 'Nuklez16/invid-desktop-app' -or
    $env:GITHUB_REF -ne 'refs/heads/develop' -or $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch') { throw 'Wrong environment' }
$installer = @(Get-ChildItem candidate -Recurse -Filter '*_x64-setup.exe')
if ($installer.Count -ne 1) { throw 'Expected one signed installer' }
$package = $installer[0].FullName
if ((Get-FileHash $package).Hash -ne '5451ab1e1ed8b3e5461f6d8fc13cbecfc0869e1db8d60e2e106371fcc1ec83e1' -or
    (Get-FileHash "$package.sig").Hash -ne '9eca7b49c1cd75f6471fa4e54494d18591778db26993785625a52072740a4057') { throw 'Unexpected bridge artifact' }
$reg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Invid Desktop'
if (Test-Path $reg) { throw 'Existing install' }
$dir = Join-Path $env:RUNNER_TEMP 'Bridge Check'
$fixture = Join-Path $PSScriptRoot 'windows-update-fixture.py'
$work = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP 'bridge-fixture')
Set-Location $work.FullName
Invoke-WebRequest 'https://github.com/Nuklez16/invid-desktop-app/releases/download/v0.7.0/Invid.Desktop_0.7.0_x64-setup.exe' -OutFile old.exe
if ((Get-FileHash old.exe).Hash -ne '4fc2933bda2b7f0b3960f54299beb2aa96aa104ef96973fa93d628b3c9b678c1') { throw 'Unexpected legacy installer' }
$legacy = Start-Process -FilePath "$PWD\old.exe" -ArgumentList "/S /D=$dir" -Wait -PassThru
if ($legacy.ExitCode -ne 0 -or (Get-ItemProperty $reg).DisplayVersion -ne '0.7.0') { throw 'Legacy install failed' }
$exe = Join-Path $dir (Get-ItemProperty $reg).MainBinaryName
$before = (Get-FileHash $exe).Hash
function Wait-ForMarker($name) {
  for ($i=0; $i -lt 120; $i++) {
    if ($server.HasExited) { throw 'Fixture stopped' }
    if (Test-Path $name) { Write-Host "Observed $name"; return }
    Start-Sleep -Milliseconds 500
  }
  throw "Timeout waiting for $name"
}
function New-TestCertificate {
  & openssl @args
  if ($LASTEXITCODE) { throw 'Certificate generation failed' }
}
New-TestCertificate req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=BridgeTest -keyout ca.key -out ca.pem
New-TestCertificate req -newkey rsa:2048 -nodes -subj /CN=updates.invid.au -keyout leaf.key -out leaf.csr
"subjectAltName=DNS:updates.invid.au`nextendedKeyUsage=serverAuth" | Set-Content extensions -Encoding ascii
New-TestCertificate x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile extensions -out leaf.pem
New-TestCertificate x509 -in ca.pem -outform DER -out ca.cer
$hostsFile = "$env:windir\System32\drivers\etc\hosts"
$original = [IO.File]::ReadAllBytes($hostsFile)
try {
  $server = Start-Process python -ArgumentList "`"$fixture`" `"$package`"" -PassThru -NoNewWindow
  Wait-ForMarker ready
  # The per-user root store can prompt on an unattended desktop. Only use
  # this temporary CA on an empty, single-use GitHub VM. Remove its key first.
  Remove-Item -LiteralPath ca.key
  $cert = Import-Certificate -FilePath "$PWD\ca.cer" -CertStoreLocation Cert:\LocalMachine\Root
  [IO.File]::AppendAllText($hostsFile, "`r`n127.0.0.1 updates.invid.au`r`n")
  Clear-DnsClientCache
  if (([Net.Dns]::GetHostAddresses('updates.invid.au').IPAddressToString -join ',') -ne '127.0.0.1') { throw 'Unexpected address' }
  Write-Host 'Disposable guest has loopback-only test resolution'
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
    # Microsoft documents both the environment and executable-specific
    # settings for WebView2 test automation. Never overwrite an existing value.
    # https://learn.microsoft.com/microsoft-edge/webview2/how-to/debug-visual-studio-code
    $arguments = "--remote-debugging-port=$env:INVID_TEST_PORT"
    if ([Environment]::OSVersion.Version.Build -ge 26100) {
      $argsPath = 'HKCU:\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments'
      $clientName = [IO.Path]::GetFileName($exe)
      if (!(Test-Path $argsPath)) { New-Item -Path $argsPath -Force | Out-Null }
      if ((Get-Item $argsPath).GetValueNames() -contains '*' -or (Get-Item $argsPath).GetValueNames() -contains $clientName) {
        throw 'Existing browser arguments on disposable runner'
      }
      New-ItemProperty -Path $argsPath -Name $clientName -PropertyType String -Value $arguments | Out-Null
      $testArgsAdded = $true
    } else {
      $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $arguments
    }
  }
  $app = Start-Process $exe -PassThru
  Wait-ForMarker legacy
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
  New-Item retry -ItemType File | Out-Null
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
  [IO.File]::WriteAllBytes($hostsFile, $original)
  if ($testArgsAdded) { Remove-ItemProperty -Path $argsPath -Name $clientName }
  if ($cert) { Remove-Item -LiteralPath "Cert:\LocalMachine\Root\$($cert.Thumbprint)" }
  Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($exe)) -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force -ErrorAction SilentlyContinue
  if ($server -and !$server.HasExited) { $server.Kill() }
  Clear-DnsClientCache
}
