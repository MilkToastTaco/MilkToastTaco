#Requires -Version 5.1
[CmdletBinding(SupportsShouldProcess = $true, ConfirmImpact = 'High')]
param()

$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
    throw 'This script builds the Windows desktop release and must run on Windows.'
}

$repoRoot = (Resolve-Path -LiteralPath $PSScriptRoot).Path
$manifestPath = Join-Path $repoRoot 'Cargo.toml'
$outputDirectory = Join-Path $repoRoot 'mtt-release'
$stagingDirectory = Join-Path $repoRoot ('.mtt-release-staging-' + [guid]::NewGuid().ToString('N'))

if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
    throw "Cargo workspace manifest not found: $manifestPath"
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Cargo was not found. Install Rust and Cargo before building a release.'
}
if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
    throw 'Git was not found. Run this script from a Git checkout of Milk Toast Taco.'
}

Push-Location $repoRoot
try {
    Write-Host 'Building every workspace crate in release mode...'
    $metadataOutput = & cargo metadata --format-version 1 --no-deps --locked
    if ($LASTEXITCODE -ne 0) {
        throw 'Cargo could not read the workspace metadata.'
    }
    $metadata = ($metadataOutput -join [Environment]::NewLine) | ConvertFrom-Json

    $originalRustFlags = $env:RUSTFLAGS
    $originalEncodedRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
    try {
        # Ship the MSVC C runtime inside each executable for a standalone ZIP.
        if (-not [string]::IsNullOrWhiteSpace($originalEncodedRustFlags)) {
            $env:CARGO_ENCODED_RUSTFLAGS = $originalEncodedRustFlags + [char]31 + '-Ctarget-feature=+crt-static'
        }
        elseif (-not [string]::IsNullOrWhiteSpace($originalRustFlags)) {
            $env:RUSTFLAGS = $originalRustFlags + ' -C target-feature=+crt-static'
        }
        else {
            $env:RUSTFLAGS = '-C target-feature=+crt-static'
        }

        & cargo build --workspace --release --locked
        if ($LASTEXITCODE -ne 0) {
            throw 'The release build failed.'
        }
    }
    finally {
        $env:RUSTFLAGS = $originalRustFlags
        $env:CARGO_ENCODED_RUSTFLAGS = $originalEncodedRustFlags
    }

    New-Item -ItemType Directory -Path $stagingDirectory | Out-Null
    $releaseBinaries = Join-Path $metadata.target_directory 'release'
    $binaries = @(
        @{ Source = 'mtt_launcher.exe'; Destination = 'mtt-launcher.exe' },
        @{ Source = 'mtt_game.exe'; Destination = 'mtt_game.exe' },
        @{ Source = 'mtt_game3d.exe'; Destination = 'mtt_game3d.exe' },
        @{ Source = 'mmt.exe'; Destination = 'mmt.exe' }
    )
    foreach ($binary in $binaries) {
        $source = Join-Path $releaseBinaries $binary.Source
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
            throw "Expected release executable was not produced: $source"
        }
        Copy-Item -LiteralPath $source -Destination (Join-Path $stagingDirectory $binary.Destination)
    }

    # Copy versioned runtime files, excluding Blender source files that are not
    # loaded by the game. Untracked local mods and maps stay out of the release.
    $runtimeFiles = & git -c core.quotepath=false ls-files --cached -- assets data
    if ($LASTEXITCODE -ne 0) {
        throw 'Git could not enumerate the runtime files.'
    }
    $runtimeFiles = @(
        $runtimeFiles | Where-Object {
            $_ -match '^(assets|data)/' -and $_ -notmatch '^assets/3D/blend/'
        }
    )
    if ($runtimeFiles.Count -eq 0) {
        throw 'No runtime files were found under assets/ or data/.'
    }
    foreach ($relativePath in $runtimeFiles) {
        $windowsPath = $relativePath.Replace('/', '\')
        $source = Join-Path $repoRoot $windowsPath
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
            throw "Runtime file is missing from the working tree: $relativePath"
        }
        $destination = Join-Path $stagingDirectory $windowsPath
        $destinationParent = Split-Path -Parent $destination
        New-Item -ItemType Directory -Path $destinationParent -Force | Out-Null
        Copy-Item -LiteralPath $source -Destination $destination
    }

    $patchNotesDirectory = Join-Path $stagingDirectory 'docs\patch_notes'
    New-Item -ItemType Directory -Path $patchNotesDirectory -Force | Out-Null
    $patchNotes = Get-ChildItem -LiteralPath (Join-Path $repoRoot 'docs\patch_notes') -File |
        Where-Object { $_.Name -match '^\d{2}_\d{2}_\d{4}\.md$' }
    foreach ($patchNote in $patchNotes) {
        Copy-Item -LiteralPath $patchNote.FullName -Destination $patchNotesDirectory
    }

    foreach ($fileName in @('LICENSE.md', 'CREDITS.md', 'version.xml')) {
        $source = Join-Path $repoRoot $fileName
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
            throw "Required release file is missing: $source"
        }
        Copy-Item -LiteralPath $source -Destination (Join-Path $stagingDirectory $fileName)
    }

    # This file marks the install root without copying the developer's settings.
    @'
<?xml version="1.0" encoding="UTF-8"?>
<main_config />
'@ | Set-Content -LiteralPath (Join-Path $stagingDirectory 'main_config.xml') -Encoding UTF8

    @'
Milk Toast Taco

To play, extract the entire folder from the ZIP and open mtt-launcher.exe.
Keep the files together; the launcher needs the game data beside it.

The Modding Toolkit is available from the launcher's Tools menu.
mtt_game3d.exe is an experimental standalone demo.
'@ | Set-Content -LiteralPath (Join-Path $stagingDirectory 'README.txt') -Encoding UTF8

    if (Test-Path -LiteralPath $outputDirectory) {
        $action = 'Replace the existing release folder, including its local saves and settings'
        if (-not $PSCmdlet.ShouldProcess($outputDirectory, $action)) {
            Write-Host 'Existing release folder was left unchanged.'
            return
        }
        Remove-Item -LiteralPath $outputDirectory -Recurse -Force
    }

    Move-Item -LiteralPath $stagingDirectory -Destination $outputDirectory
    Write-Host "Release folder ready: $outputDirectory"
}
finally {
    Pop-Location
    if (Test-Path -LiteralPath $stagingDirectory) {
        Remove-Item -LiteralPath $stagingDirectory -Recurse -Force
    }
}
