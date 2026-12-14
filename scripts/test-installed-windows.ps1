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

$fixture = Join-Path $PSScriptRoot 'windows-update-fixture.py'
$work = New-Item -ItemType Directory -Path (Join-Path $env:ProgramData ('InvidCheck-' + [guid]::NewGuid().ToString('N')))
Set-Location $work.FullName
Invoke-WebRequest 'https://github.com/Nuklez16/invid-desktop-app/releases/download/v0.7.0/Invid.Desktop_0.7.0_x64-setup.exe' -OutFile old.exe
if ((Get-FileHash old.exe).Hash -ne '4fc2933bda2b7f0b3960f54299beb2aa96aa104ef96973fa93d628b3c9b678c1') { throw 'Unexpected legacy installer' }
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
  $client = Join-Path $PSScriptRoot 'windows-upgrade-client.ps1'
  if ($Check -eq 'profile' -and [Environment]::OSVersion.Version.Build -ge 26100) {
    # The whole installed client lifecycle uses one non-administrative user.
    # Only this disposable CI machine creates the temporary account.
    $name = 'Invid' + [guid]::NewGuid().ToString('N').Substring(0,10)
    $password = ConvertTo-SecureString ('Ab1!' + [Convert]::ToBase64String([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))) -AsPlainText -Force
    $guest = New-LocalUser -Name $name -Password $password -AccountExpires (Get-Date).AddHours(1)
    if (!(Get-LocalGroupMember -SID 'S-1-5-32-545' | Where-Object SID -eq $guest.SID)) { Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $guest }
    $cred = [pscredential]::new("$env:COMPUTERNAME\$name", $password)
    $sandbox = New-Item -ItemType Directory -Path "$work\client"
    & icacls $sandbox.FullName /grant "*$($guest.SID.Value):(OI)(CI)M" | Out-Null
    if ($LASTEXITCODE) { throw 'Guest directory unavailable' }
    $worker = Start-Process -FilePath (Get-Process -Id $PID).Path -Credential $cred -LoadUserProfile -PassThru `
      -WorkingDirectory $work.FullName -ArgumentList "-NoProfile -NonInteractive -File `"$client`" -Check profile -StandardUser" `
      -RedirectStandardOutput "$work\result.log" -RedirectStandardError "$work\diagnostic.log"
    if (!$worker.WaitForExit(360000)) { throw 'Client fixture timed out' }
    Get-Content "$work\result.log" | Where-Object { $_ -match '^(Verified |Observed |WebView2 versions|Fixture WebView|Test listener|Installed signed|Standard user)' }
    if ($worker.ExitCode -ne 0) {
      Get-Content "$work\diagnostic.log" | Select-Object -Last 18 | ForEach-Object { $_.Substring(0,[Math]::Min(180,$_.Length)) }
      throw 'Standard user validation failed'
    }
  } else {
    & $client -Check $Check
  }
} finally {
  [IO.File]::WriteAllBytes($hostsFile, $original)
  if ($cert) { Remove-Item -LiteralPath "Cert:\LocalMachine\Root\$($cert.Thumbprint)" }
  if ($guest) { Remove-LocalUser -SID $guest.SID }
  if ($server -and !$server.HasExited) { $server.Kill() }
  Clear-DnsClientCache
}
