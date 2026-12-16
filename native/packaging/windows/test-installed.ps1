# Disposable hosted Windows guest only. The synthetic handoff uses this account's DPAPI.
param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Seed
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes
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
$uninstaller = Join-Path $dir 'uninstall.exe'
$stage = Join-Path $dir '.invid-install-stage'
$startMenu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Invid Desktop.lnk'
$defaultDir = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Invid Desktop'
if ((Test-Path -LiteralPath $profile) -or (Test-Path -LiteralPath $registry)) { throw 'Expected an empty profile and registry.' }

function Show-Registration([string]$Phase) {
    $record = Get-ItemProperty -LiteralPath $registry -ErrorAction SilentlyContinue
    Write-Host "$Phase registration: version=$($record.DisplayVersion) native=$($record.InvidNative) binary=$($record.MainBinaryName) location=$($record.InstallLocation)"
}

function Invoke-Setup([string]$Installer, [string]$Arguments, [string]$Phase) {
    Write-Host "Running $Phase ($Arguments)."
    Show-Registration 'Before'
    $process = Start-Process -FilePath $Installer -ArgumentList $Arguments -PassThru
    # Windows PowerShell keeps the exit code only once the handle is open.
    $null = $process.Handle
    if (!$process.WaitForExit(120000)) { $process.Kill(); throw "Setup timed out during $Phase." }
    Show-Registration 'After'
    return $process.ExitCode
}

function Install-Package([string]$Installer, [string]$Arguments, [string]$Version, [string]$Phase) {
    $code = Invoke-Setup $Installer $Arguments $Phase
    if ($code -ne 0) { throw "Installer exited with $code during $Phase." }
    $record = Get-ItemProperty -LiteralPath $registry
    if ($record.DisplayVersion -ne $Version -or $record.InstallLocation.Trim('"') -ne $dir) {
        throw "Unexpected installation registration for $Version."
    }
}

function Get-State {
    $record = Get-ItemProperty -LiteralPath $registry -ErrorAction SilentlyContinue
    $files = foreach ($file in $exe, $uninstaller) {
        if (Test-Path -LiteralPath $file) { (Get-FileHash -LiteralPath $file).Hash } else { 'missing' }
    }
    "$($record.DisplayVersion)|$($record.InvidNative)|$($record.InstallLocation)|$($files -join '|')|$(Test-Path -LiteralPath $stage)"
}

# A refusal exits with its code and changes nothing.
function Test-Refusal([string]$Installer, [string]$Arguments, [int]$Expected, [string]$Phase) {
    $before = Get-State
    $code = Invoke-Setup $Installer $Arguments $Phase
    if ($code -ne $Expected) { throw "Expected exit code $Expected during $Phase, got $code." }
    if ((Get-State) -ne $before) { throw "Setup changed the installation during $Phase." }
}

function Test-Profile {
    $handoff = Join-Path $profile 'handoff-v1.sealed'
    foreach ($file in $handoff, (Join-Path $profile 'native-profile-v1.sealed')) {
        if ((Get-FileHash -LiteralPath $file).Hash -ne $profileHash) { throw 'Protected profile changed.' }
    }
}

function Open-Desktop([string]$Phase) {
    $app = Start-Process -FilePath $exe -PassThru
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds(60)
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            if ($app.HasExited) { throw "The native desktop exited with $($app.ExitCode) after $Phase." }
            if ([DateTime]::UtcNow -ge $deadline) { throw "The installed desktop did not open its native window after $Phase." }
        } until ($app.MainWindowHandle -ne 0 -and $app.MainWindowTitle -eq 'Invid' -and $app.Responding)
        if ($app.Modules.ModuleName -match 'WebView2|WebKit|libnode') { throw 'Unexpected browser module.' }
        Test-Profile
    } finally {
        if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
    }
}

function Save-Screen([string]$Name) {
    $folder = New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP 'invid-setup-ui')
    $area = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = New-Object Drawing.Bitmap $area.Width, $area.Height
    $canvas = [Drawing.Graphics]::FromImage($picture)
    $canvas.CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
    $picture.Save((Join-Path $folder.FullName "$Name.png"))
    $canvas.Dispose()
    $picture.Dispose()
}

# Finds something in a window by the name a screen reader gives it. A step in
# the progress list can share its button's name.
function Find-Named($Process, [string]$Name, [int]$Seconds, [switch]$Button) {
    $match = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    if ($Button) {
        $match = [System.Windows.Automation.AndCondition]::new($match,
            [System.Windows.Automation.PropertyCondition]::new(
                [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                [System.Windows.Automation.ControlType]::Button))
    }
    $deadline = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        Start-Sleep -Milliseconds 250
        if ($Process.HasExited) { throw "The window closed before it showed '$Name'." }
        $Process.Refresh()
        try {
            $window = [System.Windows.Automation.AutomationElement]::FromHandle($Process.MainWindowHandle)
            $found = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $match)
            if ($found) { return $found }
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
    } while ([DateTime]::UtcNow -lt $deadline)
    Save-Screen 'missing'
    throw "The window never showed '$Name'."
}

# Runs setup or the uninstaller as a person would: opens it, presses its
# button, waits for it to say it is done, then closes it.
function Use-Window([string]$Program, [string]$ProcessName, [string]$Button, [string]$Done) {
    Write-Host "Pressing $Button in the window."
    Start-Process -FilePath $Program
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    do {
        Start-Sleep -Milliseconds 250
        if ([DateTime]::UtcNow -ge $deadline) { throw "No window opened to $Button." }
        $shown = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue |
            Where-Object { $_.MainWindowTitle -eq 'Invid.au Setup' -and $_.Responding } | Select-Object -First 1
    } until ($shown)
    $press = Find-Named $shown $Button 30 -Button
    # The folder is checked just after the options appear.
    Start-Sleep -Seconds 2
    Save-Screen $Button
    $press.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    $null = Find-Named $shown $Done 120
    Save-Screen "$Button-done"
    $null = $shown.CloseMainWindow()
    if (!$shown.WaitForExit(20000)) { $shown.Kill(); throw "The window did not close after $Button." }
}

function Wait-Uninstalled {
    # The uninstaller's temporary copy removes it once the original has exited.
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    while ((Test-Path -LiteralPath $uninstaller) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 250 }
    if ((Test-Path -LiteralPath $uninstaller) -or (Test-Path -LiteralPath $exe) -or (Test-Path -LiteralPath $registry)) {
        throw 'Uninstall left the app or its registration.'
    }
    Test-Profile
}

# The notification area reports a right click to this hidden window.
$tray = Add-Type -PassThru -Name Tray -Namespace Invid -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string type, string title);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
'@

# Right-clicks the app's notification area icon and chooses from its menu.
function Select-TrayItem($Process, [string]$Name) {
    $icon = $tray::FindWindowW('tray_icon_app', [NullString]::Value)
    $owner = [uint32]0
    $null = $tray::GetWindowThreadProcessId($icon, [ref]$owner)
    if ($owner -ne $Process.Id) { throw 'The notification area icon is missing.' }
    foreach ($message in 0x0204, 0x0205) { $null = $tray::PostMessageW($icon, 6002, [IntPtr]::Zero, [IntPtr]$message) }
    (Find-InProcess $Process $Name).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

# Finds something by name in any window of a process.
function Find-InProcess($Process, [string]$Name) {
    $automation = [System.Windows.Automation.AutomationElement]
    $ours = [System.Windows.Automation.PropertyCondition]::new($automation::ProcessIdProperty, $Process.Id)
    $named = [System.Windows.Automation.PropertyCondition]::new($automation::NameProperty, $Name)
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    do {
        Start-Sleep -Milliseconds 250
        if ($Process.HasExited) { throw "The app exited with $($Process.ExitCode) before it showed '$Name'." }
        try {
            foreach ($window in $automation::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, $ours)) {
                $found = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $named)
                if ($found) { return $found }
            }
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
    } while ([DateTime]::UtcNow -lt $deadline)
    Save-Screen 'missing'
    throw "The app never showed '$Name'."
}

# A launch at sign-in stays in the notification area, with no window. Choosing
# Open there closes the menu, then the only window, and the app carries on.
function Open-FromTray {
    Write-Host 'Starting hidden, as at sign-in.'
    $app = Start-Process -FilePath $exe -ArgumentList '--hidden' -PassThru
    $null = $app.Handle
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds(45)
        while ($tray::FindWindowW('tray_icon_app', [NullString]::Value) -eq [IntPtr]::Zero) {
            Start-Sleep -Milliseconds 250
            if ($app.HasExited) { throw "The hidden launch exited with $($app.ExitCode)." }
            if ([DateTime]::UtcNow -ge $deadline) { throw 'The hidden launch has no notification area icon.' }
        }
        Start-Sleep -Seconds 4
        $app.Refresh()
        if ($app.HasExited -or $app.MainWindowHandle -ne 0) { throw 'The hidden launch ended or showed a window.' }
        Select-TrayItem $app 'Open Invid Desktop'
        $null = Find-InProcess $app 'Username or email'
        Save-Screen 'opened-from-tray'
        Select-TrayItem $app 'Quit Invid Desktop'
        if (!$app.WaitForExit(15000)) { throw 'The app did not quit from the notification area.' }
        if ($app.ExitCode -ne 0) { throw "The app quit with $($app.ExitCode)." }
        Test-Profile
    } finally {
        if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
    }
}

# A new profile needs a person: silent installs into an empty account are refused.
Test-Refusal $native '/S' 26 'silent fresh install'
Test-Refusal $native '/S /UPDATE' 25 'silent update without an installation'
if ((Test-Path -LiteralPath $defaultDir) -or (Test-Path -LiteralPath $registry)) { throw 'A refused install left files behind.' }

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
    throw 'Setup did not install the native payload byte for byte.'
}
if ((Get-Item -LiteralPath $uninstaller).Length -ge (Get-Item -LiteralPath $native).Length) {
    throw 'The uninstaller should be the setup program without the app.'
}
$recovery = Join-Path $dir '.invid-bridge-recovery/previous-app.exe'
if ((Get-FileHash -LiteralPath $recovery).Hash -ne $bridgeHash) {
    throw 'The original bridge executable is missing from recovery.'
}

Open-Desktop 'the upgrade'
Open-FromTray
Install-Package $native '/S /UPDATE' $version 'native reinstall'
Install-Package $native '/S' $version 'silent reinstall'
$state = Get-State
Use-Window $native ([IO.Path]::GetFileNameWithoutExtension($native)) 'Reinstall' 'Launch Invid Desktop'
if ((Get-State) -ne $state) { throw 'Reinstalling from the window changed the installation.' }

# As an installed app's updater starts it: a window, then the app again.
Install-Package $native '/P /UPDATE /R' $version 'update with a window'
$deadline = [DateTime]::UtcNow.AddSeconds(60)
do {
    Start-Sleep -Milliseconds 250
    if ([DateTime]::UtcNow -ge $deadline) { throw 'The update did not start the app again.' }
    $app = Get-Process -Name 'invid-desktop-app' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $exe -and $_.MainWindowTitle -eq 'Invid' } | Select-Object -First 1
} until ($app)
$app.Kill()
$app.WaitForExit()
if ((Get-FileHash -LiteralPath $exe).Hash -ne $binaryHash -or
    (Get-FileHash -LiteralPath $recovery).Hash -ne $bridgeHash) {
    throw 'Native reinstall changed the payload or retained bridge.'
}

# A damaged setup file is refused before it changes anything.
$bytes = [IO.File]::ReadAllBytes($native)
$damaged = Join-Path $work.FullName "Invid.Desktop_${version}_x64-setup.exe"
$flipped = [byte[]]$bytes.Clone()
$flipped[[int]($bytes.Length / 2)] = $flipped[[int]($bytes.Length / 2)] -bxor 1
[IO.File]::WriteAllBytes($damaged, $flipped)
Test-Refusal $damaged '/S /UPDATE' 13 'damaged setup'
$cut = New-Object byte[] ($bytes.Length - 1000)
[Array]::Copy($bytes, $cut, $cut.Length)
[IO.File]::WriteAllBytes($damaged, $cut)
Test-Refusal $damaged '/S /UPDATE' 13 'truncated setup'

# Setup refuses to replace a running app.
$app = Start-Process -FilePath $exe -PassThru
try {
    Start-Sleep -Seconds 3
    if ($app.HasExited) { throw "The native desktop exited with $($app.ExitCode)." }
    Test-Refusal $native '/S' 17 'install while the app runs'
} finally {
    if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
}

# Uninstalling removes the app and its registration and keeps the profile.
$code = Invoke-Setup $uninstaller '/S' 'silent uninstall'
if ($code -ne 0) { throw "Uninstaller exited with $code." }
Wait-Uninstalled
if ((Get-FileHash -LiteralPath $recovery).Hash -ne $bridgeHash) { throw 'Uninstall removed the bridge recovery files.' }

# A profile the native app opened installs again silently, without a new profile.
Install-Package $native "/S /D=$dir" $version 'returning install'
if ((Get-FileHash -LiteralPath $exe).Hash -ne $binaryHash -or !(Test-Path -LiteralPath $startMenu)) {
    throw 'The returning install is incomplete.'
}
Open-Desktop 'the returning install'
Use-Window $uninstaller 'uninstall' 'Uninstall' 'Invid Desktop is uninstalled'
Wait-Uninstalled
Write-Host "Installed $version over 1.0.0, opened the protected profile in GPUI, reinstalled, refused damaged files and a running app, uninstalled and installed again."
