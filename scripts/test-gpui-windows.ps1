# Disposable hosted Windows guest only. Use the synthetic DPAPI fixture,
# never the runner's standard profile or installed application.
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:RUNNER_TEMP ("gpui-" + [guid]::NewGuid())
$exe = (Resolve-Path "target/debug/invid-shell.exe").Path
$seed = (Resolve-Path "target/debug/examples/seed_profile.exe").Path
# A console program opens a command window beside the app.
$bytes = [IO.File]::ReadAllBytes($exe)
if ([BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 0x3c) + 92) -ne 2) { throw 'The app is built as a console program.' }
Remove-Variable bytes
$icons = Add-Type -PassThru -Name Icons -Namespace Invid -MemberDefinition '[DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern uint ExtractIconExW(string file, int index, IntPtr[] large, IntPtr[] small, uint count);'
if ($icons::ExtractIconExW($exe, -1, $null, $null, 0) -lt 1) { throw 'The app has no icon.' }
# Use the same UI Automation provider a screen reader uses, restricted to the
# windows of the process under test.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class InvidWindows {
    public delegate bool Visit(IntPtr window, IntPtr extra);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern bool EnumWindows(Visit visit, IntPtr extra);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder name, int size);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] public static extern IntPtr GetWindowLongPtr(IntPtr window, int index);
    [DllImport("user32.dll", SetLastError = true)] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr window, uint attribute, out Rect rect, int size);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll", SetLastError = true)] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    public static string ClassOf(IntPtr window) {
        var name = new StringBuilder(256);
        GetClassName(window, name, name.Capacity);
        return name.ToString();
    }
    public static IntPtr[] Of(int process) {
        var found = new List<IntPtr>();
        EnumWindows((window, extra) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner == (uint)process) found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
}
'@
[void][InvidWindows]::SetProcessDPIAware()
$shots = Join-Path $env:RUNNER_TEMP 'invid-ui'
[void](New-Item -ItemType Directory -Force -Path $shots)

function Find-InvidElement([int]$ProcessId, [string]$Name, [int]$Seconds = 20, [switch]$WindowHandle) {
    $match = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    $deadline = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        foreach ($handle in [InvidWindows]::Of($ProcessId)) {
            if (![InvidWindows]::IsWindowVisible($handle)) { continue }
            try {
                $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
                $element = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $match)
                if ($element) {
                    if ($WindowHandle) { return $handle }
                    return $element
                }
            } catch [System.Windows.Automation.ElementNotAvailableException] { }
        }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Missing accessible name: $Name"
}

function Save-Window([IntPtr]$Handle, [string]$Name) {
    [void][InvidWindows]::SetForegroundWindow($Handle)
    # A synthetic tray notification is not a real input event, so Windows can
    # refuse foreground activation. Temporarily raise the window for capture
    # without changing focus, then restore its original topmost state.
    $wasTopmost = ([InvidWindows]::GetWindowLongPtr($Handle, -20).ToInt64() -band 8) -ne 0
    if (![InvidWindows]::SetWindowPos($Handle, [IntPtr](-1), 0, 0, 0, 0, 0x13)) {
        throw "Could not raise $Name for its screenshot."
    }
    Start-Sleep -Milliseconds 700
    $rect = [InvidWindows+Rect]::new()
    if (![InvidWindows]::GetWindowRect($Handle, [ref]$rect)) { throw "No window to capture for $Name." }
    # Exclude the invisible resize border, which can contain another window's pixels.
    $visible = [InvidWindows+Rect]::new()
    if ([InvidWindows]::DwmGetWindowAttribute($Handle, 9, [ref]$visible, 16) -eq 0) { $rect = $visible }
    $width = $rect.Right - $rect.Left; $height = $rect.Bottom - $rect.Top
    $image = [System.Drawing.Bitmap]::new($width, $height)
    $graphics = [System.Drawing.Graphics]::FromImage($image)
    try {
        $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $image.Size)
        $image.Save((Join-Path $shots "$Name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
        $colours = [System.Collections.Generic.HashSet[int]]::new()
        for ($y = 5; $y -lt $height; $y += 11) {
            for ($x = 5; $x -lt $width; $x += 11) { [void]$colours.Add($image.GetPixel($x, $y).ToArgb()) }
        }
        if ($colours.Count -lt 4) { throw "$Name drew a blank window." }
    } finally {
        $graphics.Dispose(); $image.Dispose()
        if (!$wasTopmost) {
            if (![InvidWindows]::SetWindowPos($Handle, [IntPtr](-2), 0, 0, 0, 0, 0x13)) {
                throw "Could not restore $Name after its screenshot."
            }
        }
    }
}

# The notification area reports a right click to tray-icon's hidden window.
# Sending that message opens the app's own menu without hunting for the icon.
function Open-TrayMenu([int]$ProcessId) {
    $tray = [InvidWindows]::Of($ProcessId) | Where-Object { [InvidWindows]::ClassOf($_) -eq 'tray_icon_app' }
    if (!$tray) { throw 'The notification area icon is missing.' }
    foreach ($message in 0x0204, 0x0205) {
        if (![InvidWindows]::PostMessage(@($tray)[0], 6002, [IntPtr]::Zero, [IntPtr]$message)) {
            throw 'Could not reach the notification area icon.'
        }
    }
}

$proc = $null
try {
    & $seed $root
    if ($LASTEXITCODE) { throw 'Cannot seed the DPAPI fixture.' }
    $original = (Get-FileHash (Join-Path $root 'handoff-v1.sealed')).Hash
    foreach ($phase in 'import', 'reopen') {
        # Keep the original process handle. Windows PowerShell's Start-Process
        # can return a process whose ExitCode is unavailable after it exits.
        $start = [System.Diagnostics.ProcessStartInfo]::new()
        $start.FileName = $exe
        $start.Arguments = '"' + $root + '"'
        $start.UseShellExecute = $false
        $proc = [System.Diagnostics.Process]::Start($start)
        $deadline = [DateTime]::UtcNow.AddSeconds(45)
        do {
            Start-Sleep -Milliseconds 250
            $proc.Refresh()
            if ($proc.HasExited) { throw "GPUI exited during $phase with code $($proc.ExitCode)." }
            if ([DateTime]::UtcNow -gt $deadline) { throw "No Invid window during $phase." }
        } until ($proc.MainWindowHandle -ne 0 -and $proc.MainWindowTitle -eq 'Invid')
        Start-Sleep -Seconds 2
        $proc.Refresh()
        if ($proc.HasExited -or !$proc.Responding) { throw "Unresponsive GPUI window during $phase." }
        if ($proc.Modules.ModuleName -match 'WebView2|WebKitGTK') { throw 'Unexpected browser module.' }
        if ((Get-FileHash (Join-Path $root 'native-profile-v1.sealed')).Hash -ne $original) {
            throw 'Profile changed during import or restart.'
        }
        # No account is in the fixture, so the sign-in card is shown.
        foreach ($name in 'Username or email', 'Password', 'Log in') {
            [void](Find-InvidElement $proc.Id $name)
        }
        $main = $proc.MainWindowHandle
        Save-Window $main "app-$phase"
        # Both the native minimize command and close hide the main window,
        # leaving the same process/profile available through the tray menu.
        foreach ($action in 'minimize', 'close') {
            if ($action -eq 'minimize') {
                # WM_SYSCOMMAND / SC_MINIMIZE is the native title-bar action.
                if (![InvidWindows]::PostMessage($main, 0x0112, [IntPtr]0xF020, [IntPtr]::Zero)) {
                    throw 'Could not minimize the app.'
                }
            } else {
                if (![InvidWindows]::PostMessage($main, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)) {
                    throw 'Could not close the app to the tray.'
                }
            }
            $deadline = [DateTime]::UtcNow.AddSeconds(10)
            while ([InvidWindows]::IsWindowVisible($main)) {
                if ($proc.HasExited) { throw "$action ended the app during $phase." }
                if ([DateTime]::UtcNow -gt $deadline) { throw "$action left the window on the taskbar during $phase." }
                Start-Sleep -Milliseconds 200
            }
            if ($proc.HasExited) { throw "$action ended the app during $phase." }
            Open-TrayMenu $proc.Id
            $open = Find-InvidElement $proc.Id 'Open Invid Desktop'
            $menu = Find-InvidElement $proc.Id 'Open Invid Desktop' -WindowHandle
            Save-Window $menu "tray-$phase-$action"
            $open.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            $deadline = [DateTime]::UtcNow.AddSeconds(10)
            while (![InvidWindows]::IsWindowVisible($main) -or [InvidWindows]::IsIconic($main)) {
                if ($proc.HasExited) { throw 'Restoring the window ended the app.' }
                if ([DateTime]::UtcNow -gt $deadline) { throw 'Tray Open did not restore the original window.' }
                Start-Sleep -Milliseconds 200
            }
            [void](Find-InvidElement $proc.Id 'Log in')
            Save-Window $main "restored-$phase-$action"
            if ((Get-FileHash (Join-Path $root 'native-profile-v1.sealed')).Hash -ne $original) {
                throw 'Profile changed while hiding/restoring the window.'
            }
        }
        Open-TrayMenu $proc.Id
        $quit = Find-InvidElement $proc.Id 'Quit Invid Desktop'
        $quit.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        if (!$proc.WaitForExit(10000)) { throw "GPUI still running ten seconds after Quit during $phase." }
        if ($null -eq $proc.ExitCode) { throw "Missing exit code after $phase." }
        if ($proc.ExitCode -ne 0) { throw "GPUI exited after $phase with code $($proc.ExitCode)." }
        $proc.Dispose()
        $proc = $null
        if ($phase -eq 'import') { Remove-Item -LiteralPath (Join-Path $root 'handoff-v1.sealed') }
        Write-Host "GPUI $phase window and shutdown passed."
    }

    # Draw the main screens with sample data: fonts and the window frame use
    # different code on Windows. No account, network or profile is involved.
    $preview = 'target/debug/examples/preview.exe'
    if (Test-Path $preview) {
        $preview = (Resolve-Path $preview).Path
        $cases = @($env:INVID_PREVIEW_STATES -split '\s+' | Where-Object { $_ } | ForEach-Object {
            @{ State = $_; Scale = '100'; Name = "preview-$_" }
        }) + @(
            @{ State = 'thread'; Scale = '150'; Name = 'preview-thread-scale150' },
            @{ State = 'thread'; Scale = '200'; Name = 'preview-thread-scale200' }
        )
        foreach ($case in $cases) {
            $state = $case.State
            $env:INVID_PREVIEW_SCALE = $case.Scale
            # The preview is a console executable; keep its console from covering the UI.
            $proc = Start-Process -FilePath $preview -ArgumentList $state, '1000x700' -NoNewWindow -PassThru
            $deadline = [DateTime]::UtcNow.AddSeconds(45)
            do {
                Start-Sleep -Milliseconds 250
                $proc.Refresh()
                if ($proc.HasExited) { throw "Preview $state exited with code $($proc.ExitCode)." }
                if ([DateTime]::UtcNow -gt $deadline) { throw "No preview window for $state." }
            } until ($proc.MainWindowHandle -ne 0)
            Start-Sleep -Seconds 2
            Save-Window $proc.MainWindowHandle $case.Name
            $proc.Kill(); $proc.WaitForExit(); $proc.Dispose(); $proc = $null
        }
    }
} finally {
    if ($proc -and !$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
