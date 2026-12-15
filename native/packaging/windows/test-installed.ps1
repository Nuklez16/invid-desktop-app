# Disposable hosted Windows guest only. The synthetic handoff uses this account's DPAPI.
param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Seed
)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Use a disposable hosted guest.' }
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
$native = (Resolve-Path "windows-artifact/Invid.Desktop_${version}_x64-setup.exe").Path
$binaryHash = (Get-FileHash -LiteralPath $Binary).Hash
$work = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ('Invid Check ' + [guid]::NewGuid()))
$dir = Join-Path $work.FullName 'Installed'
$profile = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'au.invid.desktop'
$registry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Invid Desktop'
$old = Join-Path $work.FullName 'bridge.exe'
$exe = Join-Path $dir 'invid-desktop-app.exe'
if ((Test-Path -LiteralPath $profile) -or (Test-Path -LiteralPath $registry)) { throw 'Expected an empty profile and registry.' }

function Show-Registration([string]$Phase) {
    $record = Get-ItemProperty -LiteralPath $registry -ErrorAction SilentlyContinue
    Write-Host "$Phase registration: version=$($record.DisplayVersion) native=$($record.InvidNative) binary=$($record.MainBinaryName) location=$($record.InstallLocation)"
}

function Install-Package([string]$Installer, [string]$Arguments, [string]$Version, [string]$Phase) {
    Write-Host "Running $Phase (version $Version)."
    Show-Registration 'Before'
    $process = Start-Process -FilePath $Installer -ArgumentList $Arguments -PassThru
    if (!$process.WaitForExit(90000)) { $process.Kill(); throw "Installer timed out during $Phase." }
    Show-Registration 'After'
    if ($process.ExitCode -ne 0) { throw "Installer exited with $($process.ExitCode) during $Phase." }
    $record = Get-ItemProperty -LiteralPath $registry
    if ($record.DisplayVersion -ne $Version -or $record.InstallLocation.Trim('"') -ne $dir) {
        throw "Unexpected installation registration for $Version."
    }
}

Invoke-WebRequest 'https://github.com/Nuklez16/invid-desktop-app/releases/download/v1.0.0/Invid.Desktop_1.0.0_x64-setup.exe' -OutFile $old
if ((Get-FileHash -LiteralPath $old).Hash -ne 'f99c8145d9a6e736cd8f8e023ba29188b7348ec7566384da2bae01a266df891b') {
    throw 'Unexpected bridge installer checksum.'
}
Install-Package $old "/S /D=$dir" '1.0.0' 'bridge install'
$bridgeHash = (Get-FileHash -LiteralPath $exe).Hash
& $Seed $profile
if ($LASTEXITCODE -ne 0) { throw 'Could not generate a protected bridge handoff.' }
$handoff = Join-Path $profile 'handoff-v1.sealed'
$profileHash = (Get-FileHash -LiteralPath $handoff).Hash
Install-Package $native '/S /UPDATE' $version 'native upgrade'
$installed = Get-ItemProperty -LiteralPath $registry
if ($installed.InvidNative -ne 1 -or (Get-FileHash -LiteralPath $exe).Hash -ne $binaryHash) {
    throw 'NSIS did not install the native payload byte for byte.'
}
$recovery = Join-Path $dir '.invid-bridge-recovery/previous-app.exe'
if ((Get-FileHash -LiteralPath $recovery).Hash -ne $bridgeHash) {
    throw 'The original bridge executable is missing from recovery.'
}

$app = Start-Process -FilePath $exe -PassThru
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    do {
        Start-Sleep -Milliseconds 250
        $app.Refresh()
        if ($app.HasExited) { throw "The native desktop exited with $($app.ExitCode)." }
        if ([DateTime]::UtcNow -ge $deadline) { throw 'The installed desktop did not open its native window.' }
    } until ($app.MainWindowHandle -ne 0 -and $app.MainWindowTitle -eq 'Invid' -and $app.Responding)
    if ($app.Modules.ModuleName -match 'WebView2|WebKit|libnode') { throw 'Unexpected browser module.' }
    foreach ($file in $handoff, (Join-Path $profile 'native-profile-v1.sealed')) {
        if ((Get-FileHash -LiteralPath $file).Hash -ne $profileHash) { throw 'Protected profile changed during migration.' }
    }
} finally {
    if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
}
Install-Package $native '/S /UPDATE' $version 'native reinstall'
if ((Get-FileHash -LiteralPath $exe).Hash -ne $binaryHash -or
    (Get-FileHash -LiteralPath $recovery).Hash -ne $bridgeHash) {
    throw 'Native reinstall changed the payload or retained bridge.'
}
Write-Host "Installed $version over 1.0.0, opened the protected profile in GPUI, and verified reinstall and recovery bytes."
