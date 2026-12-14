# Disposable hosted Windows guest only. Use the synthetic DPAPI fixture,
# never the runner's standard profile or installed application.
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:RUNNER_TEMP ("gpui-" + [guid]::NewGuid())
$exe = (Resolve-Path "target/debug/invid-shell.exe").Path
$seed = (Resolve-Path "target/debug/examples/seed_profile.exe").Path
$proc = $null
try {
    & $seed $root
    if ($LASTEXITCODE) { throw 'Cannot seed the DPAPI fixture.' }
    $original = (Get-FileHash (Join-Path $root 'handoff-v1.sealed')).Hash
    foreach ($phase in 'import', 'reopen') {
        $proc = Start-Process -FilePath $exe -ArgumentList ('"' + $root + '"') -PassThru -NoNewWindow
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
        if (!$proc.CloseMainWindow() -or !$proc.WaitForExit(10000) -or $proc.ExitCode -ne 0) {
            throw "GPUI did not exit cleanly after $phase."
        }
        if ($phase -eq 'import') { Remove-Item -LiteralPath (Join-Path $root 'handoff-v1.sealed') }
        Write-Host "GPUI $phase window and shutdown passed."
    }
} finally {
    if ($proc -and !$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
