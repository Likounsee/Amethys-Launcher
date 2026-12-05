param([switch]$SkipValidation, [switch]$SkipIpcSmokeTest)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$Manifest = Join-Path $RepoRoot "apps/desktop/Cargo.toml"
$TargetDir = Join-Path $RepoRoot "target"
$StageDir = Join-Path $RepoRoot "dist/Amethys"
$Archive = Join-Path $RepoRoot "dist/Amethys-Windows-x64.zip"

if (-not (Test-Path (Join-Path $RepoRoot "vendor/ghostengine/Cargo.toml"))) {
    throw "Vendored GhostEngine source is missing from this Amethys-Launcher checkout."
}

$env:CARGO_TARGET_DIR = $TargetDir
Push-Location $RepoRoot
try {
    if (-not (Test-Path (Join-Path $RepoRoot "Cargo.lock"))) {
        cargo generate-lockfile
        if ($LASTEXITCODE -ne 0) { throw "Generating the Core workspace lockfile failed." }
    }
    if (-not (Test-Path (Join-Path $RepoRoot "apps/desktop/Cargo.lock"))) {
        cargo update --workspace --manifest-path $Manifest
        if ($LASTEXITCODE -ne 0) { throw "Generating the desktop application lockfile failed." }
    }

    if (-not $SkipValidation) {
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { throw "Workspace Rust formatting check failed." }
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
    New-Item -ItemType Directory -Force (Join-Path $StageDir "languages") | Out-Null

    Copy-Item (Join-Path $TargetDir "release/amethys-agent.exe") $StageDir
    Copy-Item (Join-Path $TargetDir "release/amethysctl.exe") $StageDir
    Copy-Item (Join-Path $TargetDir "release/amethys-launcher.exe") $StageDir
    & (Join-Path $RepoRoot "scripts/set-windows-app-icon.ps1") -LauncherPath (Join-Path $StageDir "amethys-launcher.exe") -OutputDir $StageDir
    $FontSource = Join-Path $RepoRoot "apps/desktop/assets/fonts"
    $CoverSource = Join-Path $RepoRoot "apps/desktop/assets/covers"
    foreach ($RequiredDir in @($FontSource, $CoverSource)) {
        if (-not (Test-Path $RequiredDir -PathType Container)) {
            throw "Required desktop assets are missing: $RequiredDir"
        }
    }
    Copy-Item $FontSource (Join-Path $StageDir "assets") -Recurse
    Copy-Item $CoverSource (Join-Path $StageDir "assets") -Recurse
    $LanguageSource = Join-Path $RepoRoot "apps/desktop/languages"
    if (-not (Test-Path (Join-Path $LanguageSource "locales.json") -PathType Leaf)) {
        throw "Language JSON files are missing: $LanguageSource"
    }
    Copy-Item (Join-Path $LanguageSource "*") (Join-Path $StageDir "languages")
    Copy-Item (Join-Path $RepoRoot "README.md") $StageDir
    Copy-Item (Join-Path $RepoRoot "LICENSE") $StageDir
    Copy-Item (Join-Path $RepoRoot "doc/technical/RELEASES.md") $StageDir

    @'
Amethys Launcher — Windows x64 (development build)

Run amethys-launcher.exe. It starts amethys-agent.exe automatically when the agent is not already running.
Use amethysctl.exe from PowerShell to import and manage games (run amethysctl.exe --help for commands).
Your local Amethys database and configuration remain in the normal per-user Amethys data directory.
Language files are editable JSON files in the languages directory beside the executables.
This is a portable development package, not an MSI installer or a production release.
'@ | Set-Content -Encoding UTF8 (Join-Path $StageDir "LIRE-MOI.txt")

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

    # Verify the archive itself, not only the staged source directory.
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

        $ExpectedFiles = [System.Collections.Generic.HashSet[string]]::new(
            [System.StringComparer]::OrdinalIgnoreCase
        )
        foreach ($Line in Get-Content -LiteralPath $StagedManifest) {
            $Parts = $Line -split '  ', 2
            if ($Parts.Count -ne 2 -or
                -not [regex]::IsMatch($Parts[0], '^[0-9a-fA-F]{64}$')) {
                throw "Malformed staged checksum entry: $Line"
            }
            $RelativePath = $Parts[1].Replace("/", "\")
            if ([System.IO.Path]::IsPathRooted($RelativePath) -or
                $RelativePath.Split("\") -contains ".." -or
                $RelativePath -eq "." -or
                $RelativePath -eq "SHA256SUMS.txt") {
                throw "Unsafe or unexpected staged checksum path: $RelativePath"
            }
            if (-not $ExpectedFiles.Add($RelativePath)) {
                throw "Duplicate staged checksum entry: $RelativePath"
            }

            $VerifiedFile = Join-Path $VerifyDir $RelativePath
            $VerifiedFullPath = [System.IO.Path]::GetFullPath($VerifiedFile)
            $VerifyRoot = [System.IO.Path]::GetFullPath($VerifyDir).TrimEnd("\") + "\"
            if (-not $VerifiedFullPath.StartsWith($VerifyRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "Staged checksum path escapes the verification directory: $RelativePath"
            }
            if (-not (Test-Path -LiteralPath $VerifiedFullPath -PathType Leaf)) {
                throw "Portable archive is missing $RelativePath."
            }
            $VerifiedHash = (Get-FileHash -LiteralPath $VerifiedFullPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($VerifiedHash -ne $Parts[0].ToLowerInvariant()) {
                throw "Portable archive checksum mismatch: $RelativePath."
            }
        }

        # The checksum file is not self-referential; all other archive files
        # must match the complete staged inventory exactly.
        $ActualFiles = @(Get-ChildItem -LiteralPath $VerifyDir -File -Recurse |
            ForEach-Object { $_.FullName.Substring($VerifyDir.Length + 1) })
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

        foreach ($Binary in @("amethys-agent.exe", "amethysctl.exe", "amethys-launcher.exe")) {
            $BinaryPath = Join-Path $VerifyDir $Binary
            if ((Get-Item -LiteralPath $BinaryPath).Length -le 0) {
                throw "Portable archive contains an empty binary: $Binary."
            }
        }

        $ExpectedVersion = [regex]::Match(
            (Get-Content -LiteralPath (Join-Path $RepoRoot "Cargo.toml") -Raw),
            '(?s)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"',
            [System.Text.RegularExpressions.RegexOptions]::Multiline
        ).Groups[1].Value
        if ([string]::IsNullOrWhiteSpace($ExpectedVersion)) {
            throw "Could not read the Core workspace version from Cargo.toml."
        }
        $CliVersion = (& (Join-Path $VerifyDir "amethysctl.exe") --version | Out-String).Trim()
        if ($LASTEXITCODE -ne 0 -or $CliVersion -ne "Amethys Launcher $ExpectedVersion") {
            throw "Packaged CLI version mismatch: '$CliVersion' (expected Amethys Launcher $ExpectedVersion)."
        }
        $CliHelp = (& (Join-Path $VerifyDir "amethysctl.exe") --help | Out-String)
        if ($LASTEXITCODE -ne 0 -or
            -not $CliHelp.Contains("games scan") -or
            -not $CliHelp.Contains("games locations <id>")) {
            throw "Packaged CLI help is incomplete or failed to execute."
        }

        if (-not $SkipIpcSmokeTest) {
        # Exercise the binaries from the extracted archive together, using an
        # isolated data directory so packaging validation never touches a real
        # user's Amethys database or named-pipe state.
        $PreviousDataDir = $env:AMETHYS_DATA_DIR
        $SmokeDataDir = Join-Path $env:TEMP ("amethys-package-smoke-" + [guid]::NewGuid())
        $AgentProcess = $null
        try {
            New-Item -ItemType Directory -Force $SmokeDataDir | Out-Null
            $env:AMETHYS_DATA_DIR = $SmokeDataDir
            $AgentPath = Join-Path $VerifyDir "amethys-agent.exe"
            $CliPath = Join-Path $VerifyDir "amethysctl.exe"
            $AgentProcess = Start-Process -FilePath $AgentPath -PassThru -NoNewWindow

            $AgentReady = $false
            for ($Attempt = 0; $Attempt -lt 30; $Attempt++) {
                if ($AgentProcess.HasExited) {
                    throw "Packaged Amethys Core exited during IPC smoke test (code $($AgentProcess.ExitCode))."
                }
                $PingOutput = (& $CliPath ping 2>&1 | Out-String)
                if ($LASTEXITCODE -eq 0) {
                    $AgentReady = $true
                    break
                }
                Start-Sleep -Seconds 1
            }
            if (-not $AgentReady) {
                throw "Packaged Amethys Core did not become ready through the packaged CLI."
            }

            $StatusOutput = (& $CliPath status 2>&1 | Out-String)
            if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($StatusOutput)) {
                throw "Packaged CLI could not retrieve Core status: $StatusOutput"
            }
            Write-Host "Extracted package agent/CLI IPC smoke test passed."
        }
        finally {
            if ($AgentProcess -and -not $AgentProcess.HasExited) {
                Stop-Process -Id $AgentProcess.Id -Force
                Wait-Process -Id $AgentProcess.Id -ErrorAction SilentlyContinue
            }
            if ($null -eq $PreviousDataDir) {
                Remove-Item Env:AMETHYS_DATA_DIR -ErrorAction SilentlyContinue
            } else {
                $env:AMETHYS_DATA_DIR = $PreviousDataDir
            }
            if (Test-Path -LiteralPath $SmokeDataDir) {
                Remove-Item -LiteralPath $SmokeDataDir -Recurse -Force
            }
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
