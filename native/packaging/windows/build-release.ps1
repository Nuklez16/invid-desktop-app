param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Setup
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
Set-Location $root
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$' -or
    !(Select-String -LiteralPath native/shell/Cargo.toml -SimpleMatch "version = `"$version`"") -or
    !(Select-String -LiteralPath native/setup/Cargo.toml -SimpleMatch "version = `"$version`"")) {
    throw 'The native shell, setup and release versions must match.'
}
$app = (Resolve-Path $Binary).Path
$program = (Resolve-Path $Setup).Path
$pack = Join-Path (Split-Path -Parent $program) 'invid-setup-pack.exe'
$icons = Add-Type -PassThru -Name Icons -Namespace Invid -MemberDefinition '[DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern uint ExtractIconExW(string file, int index, IntPtr[] large, IntPtr[] small, uint count);'
foreach ($exe in $app, $program) {
    $stream = [IO.File]::OpenRead($exe)
    $reader = [IO.BinaryReader]::new($stream)
    try {
        $stream.Position = 0x3c
        $header = $reader.ReadUInt32()
        $stream.Position = $header
        if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "$exe must be a Windows x64 executable."
        }
        # Subsystem 2 is a window; 3 opens a command window beside the program.
        $stream.Position = $header + 92
        if ($reader.ReadUInt16() -ne 2) { throw "$exe would open a console window." }
    } finally {
        $reader.Dispose()
    }
    if ($icons::ExtractIconExW($exe, -1, $null, $null, 0) -lt 1) { throw "$exe has no icon." }
}

$tool = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ('package-' + [guid]::NewGuid()))
$installerDir = New-Item -ItemType Directory 'windows-artifact'
$zipDir = New-Item -ItemType Directory 'zip-artifact'
$installer = Join-Path $installerDir.FullName "Invid.Desktop_${version}_x64-setup.exe"
$zip = Join-Path $zipDir.FullName "Invid.Desktop_${version}_x64.zip"
# Appends the compressed app to the setup program, then unpacks it to check.
& $pack $program $app $installer
if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $installer -PathType Leaf)) {
    throw 'Could not build the Windows installer.'
}
Write-Host "Installer: $((Get-Item -LiteralPath $installer).Length) bytes."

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
