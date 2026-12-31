# Copyright (C) 2026 Dan1el0sky
# SPDX-License-Identifier: GPL-3.0-only

# Installs the installer just built, uses it, updates to it from the latest release, and uninstalls.
# It installs and removes Nodoff for real, and clears the start-up list, so it only runs on GitHub's
# throwaway machines.
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'This installs and uninstalls Nodoff: it only runs on a machine of GitHub''s.' }

$root = Split-Path $PSScriptRoot
$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$installer = @(Get-ChildItem "$root\release\Nodoff*Setup-$version*.exe")
if ($installer.Count -ne 1) { throw "expected one installer for $version, found $($installer.Count)" }
$installer = $installer[0].FullName

$app = "$env:LOCALAPPDATA\Programs\Nodoff"
$data = "$env:LOCALAPPDATA\Nodoff"
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$programs = 'nodoff.exe', 'nodoff-camera.exe', 'nodoff-panel.exe', 'nodoff-camera-test.exe', 'nodoff-update.exe'

function Say($text) { Write-Host "-- $text" }
function Assert($condition, $what) { if (-not $condition) { throw "failed: $what" } }
function Wait-For($what, [scriptblock]$done, $seconds = 60) {
    $end = (Get-Date).AddSeconds($seconds)
    while (-not (& $done)) {
        if ((Get-Date) -gt $end) { throw "waited $seconds s for $what" }
        Start-Sleep -Milliseconds 200
    }
}
# Waits for the program itself only: the installer leaves Nodoff running behind it.
function Invoke-Program($path, $arguments, $seconds = 180) {
    $process = if ($arguments) { Start-Process $path -ArgumentList $arguments -PassThru } else { Start-Process $path -PassThru }
    $null = $process.Handle
    Assert ($process.WaitForExit($seconds * 1000)) "$path did not finish"
    $process.ExitCode
}
function Install($setup) {
    $code = Invoke-Program $setup '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
    Assert ($code -eq 0) "installing $setup gave $code"
    Wait-For 'Nodoff to be running' { Get-Process nodoff -ErrorAction SilentlyContinue }
}
function Stop-Nodoff {
    $null = Invoke-Program "$app\nodoff.exe" '--quit' 60
    Wait-For 'Nodoff to quit' { -not (Get-Process nodoff -ErrorAction SilentlyContinue) }
}
function Uninstall {
    $code = Invoke-Program "$app\unins000.exe" '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
    Assert ($code -eq 0) "uninstalling gave $code"
    # The uninstaller carries on in a copy of itself.
    Wait-For 'the program folder to go' { -not (Test-Path "$app\nodoff.exe") }
    Wait-For 'the settings to go' { -not (Test-Path $data) }
    Assert (-not (Get-Process nodoff -ErrorAction SilentlyContinue)) 'Nodoff still runs after uninstalling'
    Assert (-not (Get-ItemProperty $runKey -Name Nodoff -ErrorAction SilentlyContinue)) 'the start-up entry is still there'
}

# As on a new account, which may have no start-up list at all.
if (Test-Path $runKey) { Remove-Item $runKey -Recurse -Force }

Say "a first install of $([IO.Path]::GetFileName($installer))"
Install $installer
foreach ($file in $programs + 'LICENSE') { Assert (Test-Path "$app\$file") "$file is missing" }
foreach ($file in $programs) {
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$app\$file"))
    Assert (-not $text.Contains('signals.log')) "$file was built with the test fakes in it"
}
$built = (Get-Item "$app\nodoff.exe").VersionInfo.ProductVersion.Trim()
Assert ($built -eq $version) "the program says $built, not $version"
Wait-For 'the first-run settings' { Test-Path "$data\settings.txt" }
Wait-For 'the log' { (Test-Path "$data\nodoff.log") -and (Select-String -Path "$data\nodoff.log" -Pattern 'started' -Quiet) }
$entry = (Get-ItemProperty $runKey -Name Nodoff -ErrorAction SilentlyContinue).Nodoff
Assert ($entry -eq "`"$app\nodoff.exe`"") "the start-up entry is '$entry'"

Say 'the real camera helper, on a machine with no camera'
foreach ($argument in '--probe', '--list') {
    $code = Invoke-Program "$app\nodoff-camera.exe" $argument 60
    Say "nodoff-camera $argument gave $code"
    Assert ($code -in 0, 2, 11) "nodoff-camera $argument crashed"
}

Say 'the real update check, against GitHub'
$code = Invoke-Program "$app\nodoff-update.exe" '--check' 120
# GitHub limits unsigned requests by address, which these machines share.
if ($code -ne 0) { Write-Warning "the update check gave $code (no network, or GitHub's rate limit)" }

Say 'quitting and uninstalling'
Stop-Nodoff
Uninstall

Say 'updating from the latest release'
$old = "$env:RUNNER_TEMP\latest"
New-Item -ItemType Directory -Force $old | Out-Null
gh release download --repo $env:GITHUB_REPOSITORY --pattern 'Nodoff-Setup-*.exe' --dir $old --clobber
Assert ($LASTEXITCODE -eq 0) 'could not download the latest release'
Install (Get-ChildItem "$old\Nodoff-Setup-*.exe" | Select-Object -First 1).FullName
Set-Content "$data\settings.txt" 'every=60' -Encoding ascii
# As the updater runs it: over the running copy, silently.
$code = Invoke-Program $installer '/SILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
Assert ($code -eq 0) "updating gave $code"
Wait-For 'Nodoff to be running again' { Get-Process nodoff -ErrorAction SilentlyContinue }
$built = (Get-Item "$app\nodoff.exe").VersionInfo.ProductVersion.Trim()
Assert ($built -eq $version) "after updating the program says $built"
Assert ((Get-Content "$data\settings.txt") -contains 'every=60') 'the update lost the settings'
Stop-Nodoff
Uninstall
Say 'the installer is good'
