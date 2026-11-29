[CmdletBinding()]
param([string]$Version)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$source = Get-Content -Raw -Encoding utf8 -LiteralPath (Join-Path $root 'plugin.json') | ConvertFrom-Json
if (-not $PSBoundParameters.ContainsKey('Version')) {
    $Version = $source.version
}

$filename = 'superquail.diskstat.qcplugin.zip'
$path = Join-Path $root "dist/$filename"
$hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
$checksum = (Get-Content -Raw -Encoding utf8 -LiteralPath "$path.sha256").TrimEnd([char[]]"`r`n")
if ($checksum -cne "$hash  $filename") {
    throw 'The SHA-256 or filename in the checksum file does not match the ZIP.'
}

function Get-PackageFile($zip, [string]$name) {
    $entry = $zip.GetEntry($name)
    if ($null -eq $entry -or $entry.Length -eq 0) {
        throw "Missing or empty file in the package: $name"
    }
    return $entry
}

function Read-PackageText($zip, [string]$name) {
    $reader = [IO.StreamReader]::new((Get-PackageFile $zip $name).Open())
    try { return $reader.ReadToEnd() } finally { $reader.Dispose() }
}

$zip = [IO.Compression.ZipFile]::OpenRead($path)
try {
    $manifest = Read-PackageText $zip 'manifest.json' | ConvertFrom-Json
    if ($manifest.id -cne 'superquail.diskstat' -or $manifest.version -cne $Version -or
        $manifest.runtime -cne 'dll' -or $manifest.platform -cne 'windows/amd64' -or
        $manifest.abiVersion -ne 2 -or $manifest.entry -cne $source.entry -or $manifest.icon -cne $source.icon) {
        throw "Unexpected manifest in the Storage Cleaner package for version $Version."
    }
    $null = Get-PackageFile $zip $manifest.entry
    $null = Get-PackageFile $zip $manifest.icon
    foreach ($locale in $source.localizations.PSObject.Properties.Name) {
        $null = Read-PackageText $zip "locales/$locale.json" | ConvertFrom-Json
    }

    $html = Read-PackageText $zip 'web/index.html'
    $assets = [regex]::Matches($html, '(?i)<(?:script|link)\b[^>]*?\s(?:src|href)\s*=\s*["'']([^"'']+)["'']')
    $refs = foreach ($asset in $assets) {
        $ref = $asset.Groups[1].Value -replace '^\./', ''
        $null = Get-PackageFile $zip "web/$ref"
        $ref
    }
    if (-not ($refs -like '*.js') -or -not ($refs -like '*.css')) {
        throw 'The packaged web/index.html must reference the built JavaScript and stylesheet.'
    }
} finally {
    $zip.Dispose()
}

Write-Host "Verified $filename ($Version)"
