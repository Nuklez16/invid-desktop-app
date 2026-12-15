# Disposable hosted Windows guest only. Use the synthetic DPAPI fixture,
# never the runner's standard profile or installed application.
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:RUNNER_TEMP ("gpui-" + [guid]::NewGuid())
$exe = (Resolve-Path "target/debug/invid-shell.exe").Path
$seed = (Resolve-Path "target/debug/examples/seed_profile.exe").Path
# Closing the window minimizes it when the notification area is available.
# Exercise the explicit Quit action through the same UI Automation provider
# a screen reader uses. Restrict all searches to the synthetic profile window.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
function Invoke-InvidButton([IntPtr]$Handle, [string]$Name, [string]$Action = 'Invoke') {
    $window = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
    $match = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    do {
        $element = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $match)
        if ($element) {
            if ($Action -eq 'Invoke') {
                $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            } else {
                $pattern = $element.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
                if ($Action -eq 'Expand') { $pattern.Expand() } else { $pattern.Collapse() }
                $expected = if ($Action -eq 'Expand') { 'Expanded' } else { 'Collapsed' }
                while ($pattern.Current.ExpandCollapseState.ToString() -ne $expected) {
                    if ([DateTime]::UtcNow -gt $deadline) { throw "$Name did not become $expected" }
                    Start-Sleep -Milliseconds 100
                }
            }
            return
        }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Missing Invid action: $Name"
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
        Invoke-InvidButton $proc.MainWindowHandle 'Account' 'Expand'
        Invoke-InvidButton $proc.MainWindowHandle 'Account' 'Collapse'
        Invoke-InvidButton $proc.MainWindowHandle 'Account' 'Expand'
        Invoke-InvidButton $proc.MainWindowHandle 'Quit Invid'
        if (!$proc.WaitForExit(10000)) { throw "GPUI still running ten seconds after Quit during $phase." }
        if ($null -eq $proc.ExitCode) { throw "Missing exit code after $phase." }
        if ($proc.ExitCode -ne 0) { throw "GPUI exited after $phase with code $($proc.ExitCode)." }
        $proc.Dispose()
        $proc = $null
        if ($phase -eq 'import') { Remove-Item -LiteralPath (Join-Path $root 'handoff-v1.sealed') }
        Write-Host "GPUI $phase window and shutdown passed."
    }
} finally {
    if ($proc -and !$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
