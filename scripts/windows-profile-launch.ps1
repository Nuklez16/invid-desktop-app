# Invoked through Explorer in a disposable Windows desktop session.
param([string]$Client, [string]$ProfileDir, [int]$Port)
$ErrorActionPreference = 'Stop'
$env:NO_PROXY = 'updates.invid.au'
$env:WEBVIEW2_USER_DATA_FOLDER = $ProfileDir
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port --remote-debugging-address=127.0.0.1"
Start-Process $Client
