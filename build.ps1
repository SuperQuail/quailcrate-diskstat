[CmdletBinding()]
param([string]$Version)

$ErrorActionPreference = 'Stop'
$overrideVersion = $PSBoundParameters.ContainsKey('Version')
if ($overrideVersion) {
    $number = '(?:0|[1-9][0-9]*)'
    $identifiers = '[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*'
    $semver = '\A{0}\.{0}\.{0}(?:-(?<prerelease>{1}))?(?:\+{1})?\z' -f $number, $identifiers
    if ($Version -cnotmatch $semver -or ($Matches.prerelease -split '\.' -match '^0[0-9]+$')) {
        throw 'Version must be a semantic version such as 0.2.0 or 0.2.0-alpha.1.'
    }
}

Push-Location -LiteralPath $PSScriptRoot
$previousWebOutput = $env:QUAILCRATE_DISKSTAT_WEB_OUT_DIR
try {
    $webOutput = Join-Path $PSScriptRoot 'target/stage/web'
    $env:QUAILCRATE_DISKSTAT_WEB_OUT_DIR = $webOutput
    if (!(Test-Path -LiteralPath 'web/node_modules/.bin/vite.CMD') -or
        !(Test-Path -LiteralPath 'web/node_modules/.bin/tsc.CMD')) {
        pnpm --dir web install --frozen-lockfile
        if ($LASTEXITCODE -ne 0) { throw 'Frontend dependency installation failed' }
    }
    pnpm --dir web run build
    if ($LASTEXITCODE -ne 0) { throw 'Frontend build failed' }
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }

    $packageRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot 'target/package'))
    $package = Join-Path $packageRoot 'superquail.diskstat'
    if (Test-Path -LiteralPath $package) {
        $existing = Get-Item -LiteralPath $package
        if ($existing.FullName -ne $package -or $existing.Parent.FullName -ne $packageRoot -or
            ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected package path $($existing.FullName)"
        }
        Remove-Item -LiteralPath $existing.FullName -Recurse -Force
    }
    New-Item -ItemType Directory -Path $package -Force | Out-Null
    $manifestPath = Join-Path $package 'manifest.json'
    if ($overrideVersion) {
        $manifest = Get-Content -Raw -Encoding UTF8 -LiteralPath 'plugin.json' | ConvertFrom-Json
        $manifest.version = $Version
        $json = $manifest | ConvertTo-Json -Depth 16
        [IO.File]::WriteAllText($manifestPath, $json, [Text.UTF8Encoding]::new($false))
    } else {
        Copy-Item -LiteralPath 'plugin.json' -Destination $manifestPath
    }
    Copy-Item -LiteralPath 'target/x86_64-pc-windows-msvc/release/diskstat.dll' -Destination $package
    Copy-Item -LiteralPath $webOutput -Destination (Join-Path $package 'web') -Recurse
    foreach ($asset in 'assets', 'locales') {
        Copy-Item -LiteralPath $asset -Destination (Join-Path $package $asset) -Recurse
    }

    $dist = Join-Path $PSScriptRoot 'dist'
    New-Item -ItemType Directory -Path $dist -Force | Out-Null
    $archiveName = 'superquail.diskstat.qcplugin.zip'
    $archive = Join-Path $dist $archiveName
    $tempArchive = Join-Path $dist ([IO.Path]::GetRandomFileName())
    try {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::CreateFromDirectory($package, $tempArchive, [IO.Compression.CompressionLevel]::Optimal, $false)
        $hash = (Get-FileHash -LiteralPath $tempArchive -Algorithm SHA256).Hash.ToLowerInvariant()
        Set-Content -LiteralPath "$tempArchive.sha256" -Value "$hash  $archiveName" -Encoding ascii
        Move-Item -LiteralPath $tempArchive -Destination $archive -Force
        Move-Item -LiteralPath "$tempArchive.sha256" -Destination "$archive.sha256" -Force
    } finally {
        [IO.File]::Delete($tempArchive)
        [IO.File]::Delete("$tempArchive.sha256")
    }
    Write-Host "Built $archive and $archive.sha256"
    Write-Output $package
} finally {
    $env:QUAILCRATE_DISKSTAT_WEB_OUT_DIR = $previousWebOutput
    Pop-Location
}
