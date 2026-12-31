# Copyright (C) 2026 Dan1el0sky
# SPDX-License-Identifier: GPL-3.0-only

# Builds the programs and, if Inno Setup is installed, the installer in release\.
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
Set-Location $root

# Keeps this machine's folder names out of the programs, and builds the C runtime in.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$root=nodoff"
) -join [char]0x1f
cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { Write-Warning 'Inno Setup 6 not found: built the programs only.'; return }
# A build for a pull request says so, in the program (NODOFF_PR, NODOFF_BUILD) and in its name.
$name = if ($env:NODOFF_BUILD) { "Nodoff-Dev-Setup-$version-pr$($env:NODOFF_PR)-b$($env:NODOFF_BUILD)" } else { "Nodoff-Setup-$version" }
& $iscc "/DVersion=$version" "/DName=$name" installer\nodoff.iss
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed' }
Get-FileHash "release\$name.exe" -Algorithm SHA256 | Format-List Hash, Path
