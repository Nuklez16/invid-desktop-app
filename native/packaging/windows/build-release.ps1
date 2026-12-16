param([Parameter(Mandatory)][string]$Binary)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
Set-Location $root
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$' -or
    !(Select-String -LiteralPath native/shell/Cargo.toml -SimpleMatch "version = `"$version`"")) {
    throw 'The native shell and release versions must match.'
}
$app = (Resolve-Path $Binary).Path
$stream = [IO.File]::OpenRead($app)
$reader = [IO.BinaryReader]::new($stream)
try {
    $stream.Position = 0x3c
    $header = $reader.ReadUInt32()
    $stream.Position = $header
    if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) {
        throw 'The native app must be a Windows x64 executable.'
    }
    # Subsystem 2 is a window; 3 opens a command window beside the app.
    $stream.Position = $header + 92
    if ($reader.ReadUInt16() -ne 2) { throw 'The native app would open a console window.' }
} finally {
    $reader.Dispose()
}
$icons = Add-Type -PassThru -Name Icons -Namespace Invid -MemberDefinition '[DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern uint ExtractIconExW(string file, int index, IntPtr[] large, IntPtr[] small, uint count);'
if ($icons::ExtractIconExW($app, -1, $null, $null, 0) -lt 1) { throw 'The app has no icon.' }

$tool = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ('nsis-' + [guid]::NewGuid()))
$archive = Join-Path $tool.FullName 'nsis.zip'
Invoke-WebRequest 'https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip' -OutFile $archive
if ((Get-FileHash -LiteralPath $archive).Hash -ne 'ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8') {
    throw 'Unexpected NSIS compiler checksum.'
}
Expand-Archive -LiteralPath $archive -DestinationPath $tool.FullName
$installerDir = New-Item -ItemType Directory 'windows-artifact'
$zipDir = New-Item -ItemType Directory 'zip-artifact'
$installer = Join-Path $installerDir.FullName "Invid.Desktop_${version}_x64-setup.exe"
$zip = Join-Path $zipDir.FullName "Invid.Desktop_${version}_x64.zip"
& "$tool/nsis-3.13/makensis.exe" /V3 /WX "/DINVID_VERSION=$version" "/DINVID_EXE=$app" "/DINVID_OUTPUT=$installer" "$PSScriptRoot/installer.nsi"
if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $installer -PathType Leaf)) {
    throw 'NSIS failed to build the Windows installer.'
}

# Compress-Archive accepts only the basename from its input. Preserve the installed name.
$payload = Join-Path $tool.FullName 'invid-desktop-app.exe'
Copy-Item -LiteralPath $app -Destination $payload
Compress-Archive -LiteralPath $payload -DestinationPath $zip
$unpacked = Join-Path $tool.FullName 'unpacked'
Expand-Archive -LiteralPath $zip -DestinationPath $unpacked
if ((Get-FileHash -LiteralPath "$unpacked/invid-desktop-app.exe").Hash -ne (Get-FileHash -LiteralPath $app).Hash) {
    throw 'ZIP payload failed its extraction check.'
}
foreach ($package in $installer, $zip) {
    $digest = (Get-FileHash -LiteralPath $package).Hash.ToLowerInvariant()
    $name = [IO.Path]::GetFileName($package)
    Set-Content -LiteralPath "$package.sha256" -Value "$digest  $name" -Encoding ascii
}
