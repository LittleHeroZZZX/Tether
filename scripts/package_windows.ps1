param(
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$Version = "",
    [string]$OutDir = "dist",
    [switch]$SkipFrontend
)

$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $RootDir

if (-not $Version) {
    $CargoToml = Get-Content -Raw (Join-Path $RootDir "Cargo.toml")
    if ($CargoToml -match '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Failed to resolve version from Cargo.toml"
    }
}
$Version = $Version.TrimStart("v")

$ArchSlug = switch ($Target) {
    "x86_64-pc-windows-msvc" { "x64" }
    "aarch64-pc-windows-msvc" { "arm64" }
    default { throw "Unsupported Windows target triple: $Target" }
}

if (-not $SkipFrontend) {
    Write-Host "Building frontend..."
    Push-Location (Join-Path $RootDir "frontend")
    try {
        npm ci
        if ($LASTEXITCODE -ne 0) { throw "npm ci failed" }
        npm run typecheck
        if ($LASTEXITCODE -ne 0) { throw "npm run typecheck failed" }
        npm run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed" }
    } finally {
        Pop-Location
    }
}

Write-Host "Building tether-cli ($Target)..."
cargo build --release -p tether-cli --target $Target
if ($LASTEXITCODE -ne 0) { throw "cargo build -p tether-cli failed" }

$CliSrc = Join-Path $RootDir "target\$Target\release\tether.exe"
if (-not (Test-Path $CliSrc)) {
    throw "Expected CLI binary not found at $CliSrc"
}

$BinariesDir = Join-Path $RootDir "crates\tether-app\binaries"
New-Item -ItemType Directory -Force -Path $BinariesDir | Out-Null
$StagedSidecar = Join-Path $BinariesDir "tether-$Target.exe"
Copy-Item -Force $CliSrc $StagedSidecar

try {
    Write-Host "Building Tether Windows NSIS installer ($Target, v$Version)..."
    $TauriAppDir = Join-Path $RootDir "crates\tether-app"
    $BundleCfg = Join-Path $TauriAppDir "tauri.windows.bundle.conf.json"

    Push-Location $TauriAppDir
    try {
        npx --yes @tauri-apps/cli@2 build --target $Target --bundles nsis --config $BundleCfg
        if ($LASTEXITCODE -ne 0) { throw "tauri build failed" }
    } finally {
        Pop-Location
    }

    $NsisDir = Join-Path $RootDir "target\$Target\release\bundle\nsis"
    $Installer = Get-ChildItem -Path $NsisDir -Filter "*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $Installer) {
        throw "NSIS installer (*-setup.exe) not found in $NsisDir"
    }

    $ResolvedOutDir = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $RootDir $OutDir }
    New-Item -ItemType Directory -Force -Path $ResolvedOutDir | Out-Null

    $DestName = "Tether_${Version}_${ArchSlug}-setup.exe"
    $DestExe = Join-Path $ResolvedOutDir $DestName
    Copy-Item -Force $Installer.FullName $DestExe

    $SigSrc = "$($Installer.FullName).sig"
    $DestSig = "$DestExe.sig"
    if (Test-Path $SigSrc) {
        Copy-Item -Force $SigSrc $DestSig
    } elseif ($env:TAURI_SIGNING_PRIVATE_KEY -or $env:TAURI_SIGNING_PRIVATE_KEY_PATH) {
        Write-Host "Signing Windows installer with Tauri signer..."
        $SignArgs = @("--yes", "@tauri-apps/cli@2", "signer", "sign", $DestExe, "--app-version", $Version)
        if ($env:TAURI_SIGNING_PRIVATE_KEY) {
            $SignArgs += @("--private-key", $env:TAURI_SIGNING_PRIVATE_KEY)
        } elseif ($env:TAURI_SIGNING_PRIVATE_KEY_PATH) {
            $SignArgs += @("--private-key-path", $env:TAURI_SIGNING_PRIVATE_KEY_PATH)
        }
        $SignArgs += @("--password", ($env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? ""))
        & npx @SignArgs
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path $DestSig)) {
            throw "Failed to generate signature file $DestSig"
        }
    } else {
        Write-Host "Note: TAURI_SIGNING_PRIVATE_KEY not set; skipping .sig generation."
    }

    Write-Host "Windows release artifact ready:"
    $Hash = (Get-FileHash -Algorithm SHA256 $DestExe).Hash.ToLowerInvariant()
    Write-Host "$Hash  $DestName"
} finally {
    if (Test-Path $StagedSidecar) {
        Remove-Item -Force $StagedSidecar
    }
}
