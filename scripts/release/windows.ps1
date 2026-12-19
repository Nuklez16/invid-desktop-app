param([string]$From = '1.0.0', [switch]$PlanOnly)
# Disposable Actions guest only. Never touch an existing profile.
$ErrorActionPreference = 'Stop'
$metadata = & python (Join-Path $PSScriptRoot 'rehearsal.py') windows $From
if ($LASTEXITCODE) { throw 'Unknown upgrade source.' }
if ($PlanOnly) { $metadata; return }
$release = $metadata | ConvertFrom-Json
$version = $release.version
$previousVersion = $release.previous
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_REPOSITORY -ne 'Nuklez16/invid-desktop-app' -or
    $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch' -or $env:GITHUB_REF -notin @('refs/heads/master','refs/heads/develop','refs/heads/release-sequence-1.2.8-1.2.9')) { throw 'Expected a hosted signed upgrade rehearsal.' }
$reg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Invid Desktop'
$profile = Join-Path $env:APPDATA 'au.invid.desktop'
if ((Test-Path $reg) -or (Test-Path $profile)) { throw 'Existing installation or profile.' }
$work = New-Item -Type Directory -Path (Join-Path $env:RUNNER_TEMP ('native-update-' + [guid]::NewGuid()))
$payload = (Resolve-Path candidate).Path
$serverScript = Join-Path $PSScriptRoot 'fixture.py'
Set-Location $work.FullName
$bridge = 'Invid.Desktop_1.0.0_x64-setup.exe'
Invoke-WebRequest "https://github.com/Nuklez16/invid-desktop-app/releases/download/v1.0.0/$bridge" -OutFile $bridge
if ((Get-FileHash $bridge).Hash -ne 'f99c8145d9a6e736cd8f8e023ba29188b7348ec7566384da2bae01a266df891b') { throw 'Bridge hash mismatch.' }
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Unknown release version.' }
$previous = ''
if ($From -eq $previousVersion) {
    # The published package, reached from 1.0.0 as its users reached it.
    $previous = (New-Item -Type Directory previous).FullName
    foreach ($part in '', '.sig', '.sha256') {
        $name = $release.previous_name + $part
        Invoke-WebRequest ($release.previous_url + $part) -OutFile (Join-Path $previous $name)
    }
}
function Wait-Marker($name) {
    for ($i=0; $i -lt 180; $i++) {
        if ($server.HasExited) { throw 'Fixture stopped.' }
        if (Test-Path $name) { return }
        Start-Sleep -Milliseconds 500
    }
    throw "Timeout waiting for $name"
}
function New-TestCertificate {
    & openssl @args
    if ($LASTEXITCODE) { throw 'Certificate generation failed.' }
}
New-TestCertificate req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=NativeTest -keyout ca.key -out ca.pem
New-TestCertificate req -newkey rsa:2048 -nodes -subj /CN=updates.invid.au -keyout leaf.key -out leaf.csr
"subjectAltName=DNS:updates.invid.au`nextendedKeyUsage=serverAuth" | Set-Content extensions -Encoding ascii
New-TestCertificate x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile extensions -out leaf.pem
New-TestCertificate x509 -in ca.pem -outform DER -out ca.cer
Remove-Item ca.key
$hostsFile = "$env:windir\System32\drivers\etc\hosts"
$original = [IO.File]::ReadAllBytes($hostsFile)
try {
    $env:NO_PROXY = 'updates.invid.au'
    $serverArgs = @("`"$serverScript`"", "`"$payload`"", 'windows')
    if ($previous) { $serverArgs += "`"$previous`"" }
    $server = Start-Process python -WorkingDirectory $work.FullName -ArgumentList $serverArgs -PassThru -NoNewWindow
    Wait-Marker ready
    $cert = Import-Certificate -FilePath "$PWD\ca.cer" -CertStoreLocation Cert:\LocalMachine\Root
    [IO.File]::AppendAllText($hostsFile, "`r`n127.0.0.1 updates.invid.au`r`n")
    Clear-DnsClientCache
    if (([Net.Dns]::GetHostAddresses('updates.invid.au').IPAddressToString -join ',') -ne '127.0.0.1') { throw 'Unexpected resolution.' }
    $dir = Join-Path $work.FullName 'Invid Desktop'
    $install = Start-Process "$PWD\$bridge" -ArgumentList "/S /D=$dir" -Wait -PassThru
    if ($install.ExitCode -ne 0 -or (Get-ItemProperty $reg).DisplayVersion -ne '1.0.0') { throw 'Bridge installation failed.' }
    $exe = Join-Path $dir (Get-ItemProperty $reg).MainBinaryName
    function Get-App { @(Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($exe)) -ErrorAction SilentlyContinue | Where-Object Path -eq $exe) }
    function Wait-Window {
        for ($i=0; $i -lt 90; $i++) {
            $found = @(Get-App)
            if ($found.Count -eq 1 -and $found[0].Responding -and $found[0].MainWindowTitle -eq 'Invid') { return $found[0] }
            Start-Sleep -Milliseconds 500
        }
        throw 'Expected one responsive native window.'
    }
    if ($From -eq $previousVersion) {
        New-Item first-retry -Type File | Out-Null
        Start-Process $exe
        Wait-Marker first-valid
        Wait-Marker first-restarted
        $app = Wait-Window
        if ((Get-ItemProperty $reg).DisplayVersion -ne $previousVersion) { throw "$previousVersion was not installed." }
        $identity = (Get-FileHash "$profile\native-profile-v1.sealed").Hash
        $app.Kill()
        if (!$app.WaitForExit(10000)) { throw "$previousVersion did not stop." }
        New-Item advance -Type File | Out-Null
    }
    $before = (Get-FileHash $exe).Hash
    $old = Start-Process $exe -PassThru
    Wait-Marker corrupt
    Start-Sleep 4
    if ($old.HasExited -or (Get-FileHash $exe).Hash -ne $before -or ($From -eq '1.0.0' -and (Test-Path "$profile\handoff-v1.sealed"))) { throw 'Modified update affected the installation.' }
    $old.Kill()
    if (!$old.WaitForExit(10000)) { throw 'The old version did not stop.' }
    New-Item retry -Type File | Out-Null
    Start-Process $exe
    Wait-Marker valid
    Wait-Marker restarted
    $entry = Get-ItemProperty $reg
    if ($entry.InvidNative -ne 1 -or $entry.DisplayVersion -ne $version -or $entry.InstallLocation.Trim('"') -ne $dir -or (Get-FileHash $exe).Hash -eq $before) { throw 'Wrong installation.' }
    if ((Get-FileHash "$profile\handoff-v1.sealed").Hash -ne (Get-FileHash "$profile\native-profile-v1.sealed").Hash) { throw 'Handoff was not preserved.' }
    if ($identity -and (Get-FileHash "$profile\native-profile-v1.sealed").Hash -ne $identity) { throw 'The protected profile changed.' }
    $app = Wait-Window
    if ($app.Modules.ModuleName -match 'WebView2') { throw 'WebView2 was loaded.' }
    Write-Host "The $From updater rejected tampering, installed $version and reopened the protected profile."
} finally {
    [IO.File]::WriteAllBytes($hostsFile, $original)
    if ($cert) { Remove-Item -LiteralPath "Cert:\LocalMachine\Root\$($cert.Thumbprint)" }
    if ($server -and !$server.HasExited) { $server.Kill() }
    Clear-DnsClientCache
}
