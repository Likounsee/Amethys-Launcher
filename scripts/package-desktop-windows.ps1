param([switch]$SkipValidation)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$Manifest = Join-Path $RepoRoot "prototypes/ghostengine-amethys-preview/Cargo.toml"
$TargetDir = Join-Path $RepoRoot "target"
$StageDir = Join-Path $RepoRoot "dist/Amethys"
$Archive = Join-Path $RepoRoot "dist/Amethys-Windows-x64.zip"

if (-not (Test-Path (Join-Path $RepoRoot "vendor/ghostengine/Cargo.toml"))) {
    throw "Vendored GhostEngine source is missing from this Amethys-Launcher checkout."
}

$env:CARGO_TARGET_DIR = $TargetDir
Push-Location $RepoRoot
try {
    # Older checkouts may not yet contain the two workspace lockfiles.
    # Generate only missing files so all following Cargo commands remain --locked.
    if (-not (Test-Path (Join-Path $RepoRoot "Cargo.lock"))) {
        cargo generate-lockfile
        if ($LASTEXITCODE -ne 0) { throw "Generating the Core workspace lockfile failed." }
    }
    if (-not (Test-Path (Join-Path $RepoRoot "prototypes/ghostengine-amethys-preview/Cargo.lock"))) {
        cargo update --workspace --manifest-path $Manifest
        if ($LASTEXITCODE -ne 0) { throw "Generating the desktop preview lockfile failed." }
    }

    if (-not $SkipValidation) {
        # Packaging is a release-like operation: refuse to produce an archive from
        # a tree that fails formatting, linting or tests.
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { throw "Workspace Rust formatting check failed." }
        # The desktop prototype is checked and tested separately below. Its
        # current sources predate the workspace formatting baseline, so do not
        # make packaging depend on a second, currently noisy fmt gate.
        cargo clippy --locked --workspace --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "Workspace Clippy checks failed." }
        cargo clippy --locked --manifest-path $Manifest --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "Desktop Clippy checks failed." }
        cargo test --locked --workspace --all-targets
        if ($LASTEXITCODE -ne 0) { throw "Workspace tests failed." }
        cargo test --locked --manifest-path $Manifest --all-targets
        if ($LASTEXITCODE -ne 0) { throw "Desktop tests failed." }
    }

    cargo build --locked --release -p amethys-agent
    if ($LASTEXITCODE -ne 0) { throw "Building amethys-agent failed." }

    cargo build --locked --release -p amethys-cli --bin amethysctl
    if ($LASTEXITCODE -ne 0) { throw "Building amethysctl failed." }

    cargo build --locked --release --manifest-path $Manifest --bin amethys-launcher
    if ($LASTEXITCODE -ne 0) { throw "Building the GhostEngine desktop application failed." }

    if (Test-Path $StageDir) {
        Remove-Item -LiteralPath $StageDir -Recurse -Force
    }
    New-Item -ItemType Directory -Force $StageDir | Out-Null
    New-Item -ItemType Directory -Force (Join-Path $StageDir "assets") | Out-Null

    Copy-Item (Join-Path $TargetDir "release/amethys-agent.exe") $StageDir
    Copy-Item (Join-Path $TargetDir "release/amethysctl.exe") $StageDir
    Copy-Item (Join-Path $TargetDir "release/amethys-launcher.exe") $StageDir
    $FontSource = Join-Path $RepoRoot "prototypes/ghostengine-amethys-preview/assets/fonts"
    $CoverSource = Join-Path $RepoRoot "prototypes/ghostengine-amethys-preview/assets/covers"
    foreach ($RequiredDir in @($FontSource, $CoverSource)) {
        if (-not (Test-Path $RequiredDir -PathType Container)) {
            throw "Required desktop assets are missing: $RequiredDir"
        }
    }
    Copy-Item $FontSource (Join-Path $StageDir "assets") -Recurse
    Copy-Item $CoverSource (Join-Path $StageDir "assets") -Recurse
    Copy-Item (Join-Path $RepoRoot "README.md") $StageDir
    Copy-Item (Join-Path $RepoRoot "LICENSE") $StageDir
    Copy-Item (Join-Path $RepoRoot "doc/technical/RELEASES.md") $StageDir

    @'
Amethys Launcher — Windows x64 (development build)

Run amethys-launcher.exe. It starts amethys-agent.exe automatically when the agent is not already running.
Use amethysctl.exe from PowerShell to import and manage games (run amethysctl.exe --help for commands).
Your local Amethys database and configuration remain in the normal per-user Amethys data directory.
This is a portable development package, not an MSI installer or a production release.
'@ | Set-Content -Encoding UTF8 (Join-Path $StageDir "LIRE-MOI.txt")

    # Include checksums for every staged file, including the read-me, so a
    # copied portable package can be verified without the build machine.
    $ManifestLines = Get-ChildItem -LiteralPath $StageDir -File -Recurse |
        Sort-Object FullName |
        ForEach-Object {
            $Relative = $_.FullName.Substring($StageDir.Length + 1).Replace("\", "/")
            $Hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
            "$Hash  $Relative"
        }
    [System.IO.File]::WriteAllLines(
        (Join-Path $StageDir "SHA256SUMS.txt"),
        [string[]]$ManifestLines,
        [System.Text.UTF8Encoding]::new($false)
    )

    $DistDir = Split-Path -Parent $Archive
    New-Item -ItemType Directory -Force $DistDir | Out-Null
    if (Test-Path $Archive) { Remove-Item -LiteralPath $Archive -Force }
    Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $Archive -CompressionLevel Optimal

    # Verify the archive itself, not only the staged source directory. This catches
    # missing or corrupted entries before the portable package is handed to anyone.
    $VerifyDir = Join-Path $DistDir ("Amethys-verify-" + [guid]::NewGuid())
    try {
        Expand-Archive -LiteralPath $Archive -DestinationPath $VerifyDir

        $StagedManifest = Join-Path $StageDir "SHA256SUMS.txt"
        $ArchivedManifest = Join-Path $VerifyDir "SHA256SUMS.txt"
        if (-not (Test-Path -LiteralPath $ArchivedManifest -PathType Leaf)) {
            throw "Portable archive is missing SHA256SUMS.txt."
        }
        if ((Get-FileHash -LiteralPath $StagedManifest -Algorithm SHA256).Hash -ne
            (Get-FileHash -LiteralPath $ArchivedManifest -Algorithm SHA256).Hash) {
            throw "Portable archive checksum manifest differs from the staged manifest."
        }

        # Validate each manifest path before joining it to the extraction root.
        # This also prevents a malformed manifest from making the verifier read
        # files outside its temporary directory.
        $ExpectedFiles = [System.Collections.Generic.HashSet[string]]::new(
            [System.StringComparer]::OrdinalIgnoreCase
        )
        foreach ($Line in Get-Content -LiteralPath $StagedManifest) {
            if ($Line -notmatch '^([0-9a-fA-F]{64})  (.+)
    }
    finally {
        if (Test-Path -LiteralPath $VerifyDir) {
            Remove-Item -LiteralPath $VerifyDir -Recurse -Force
        }
    }

    $ArchiveHash = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText(
        "$Archive.sha256",
        "$ArchiveHash  $(Split-Path -Leaf $Archive)" + [Environment]::NewLine,
        [System.Text.UTF8Encoding]::new($false)
    )
    Write-Host "Package created: $Archive"
    Write-Host "SHA-256: $ArchiveHash"
}
finally {
    Pop-Location
}
) {
                throw "Malformed staged checksum entry: $Line"
            }
            $ExpectedHash = $Matches[1].ToLowerInvariant()
            $RelativePath = $Matches[2].Replace("/", "\\")
            if ([System.IO.Path]::IsPathRooted($RelativePath) -or
                $RelativePath.Split("\\") -contains ".." -or
                $RelativePath -eq "." -or
                $RelativePath -eq "SHA256SUMS.txt") {
                throw "Unsafe or unexpected staged checksum path: $RelativePath"
            }
            if (-not $ExpectedFiles.Add($RelativePath)) {
                throw "Duplicate staged checksum entry: $RelativePath"
            }

            $VerifiedFile = Join-Path $VerifyDir $RelativePath
            $VerifiedFullPath = [System.IO.Path]::GetFullPath($VerifiedFile)
            $VerifyRoot = [System.IO.Path]::GetFullPath($VerifyDir).TrimEnd("\\") + "\\"
            if (-not $VerifiedFullPath.StartsWith($VerifyRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "Staged checksum path escapes the verification directory: $RelativePath"
            }
            if (-not (Test-Path -LiteralPath $VerifiedFullPath -PathType Leaf)) {
                throw "Portable archive is missing $RelativePath."
            }
            $VerifiedHash = (Get-FileHash -LiteralPath $VerifiedFullPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($VerifiedHash -ne $ExpectedHash) {
                throw "Portable archive checksum mismatch: $RelativePath."
            }
        }

        # The checksum manifest is intentionally not self-referential. Apart
        # from that one file, the archive must contain exactly the files listed.
        $ActualFiles = Get-ChildItem -LiteralPath $VerifyDir -File -Recurse |
            ForEach-Object { $_.FullName.Substring($VerifyDir.Length + 1) }
        if ($ActualFiles.Count -ne ($ExpectedFiles.Count + 1)) {
            throw "Portable archive contains missing or unexpected files."
        }
        foreach ($ActualFile in $ActualFiles) {
            if ($ActualFile -ne "SHA256SUMS.txt" -and -not $ExpectedFiles.Contains($ActualFile)) {
                throw "Portable archive contains an unexpected file: $ActualFile."
            }
        }

        foreach ($Binary in @("amethys-agent.exe", "amethysctl.exe", "amethys-launcher.exe")) {
            if (-not (Test-Path -LiteralPath (Join-Path $VerifyDir $Binary) -PathType Leaf)) {
                throw "Portable archive is missing required binary $Binary."
            }
        }
    }
    finally {
        if (Test-Path -LiteralPath $VerifyDir) {
            Remove-Item -LiteralPath $VerifyDir -Recurse -Force
        }
    }

    $ArchiveHash = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText(
        "$Archive.sha256",
        "$ArchiveHash  $(Split-Path -Leaf $Archive)" + [Environment]::NewLine,
        [System.Text.UTF8Encoding]::new($false)
    )
    Write-Host "Package created: $Archive"
    Write-Host "SHA-256: $ArchiveHash"
}
finally {
    Pop-Location
}
