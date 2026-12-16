[CmdletBinding()]
param(
    [string]$OutputPath
)

$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
    throw 'Windows packaging must run on Windows.'
}

$rustcInfo = & rustc -vV
if ($LASTEXITCODE -ne 0) {
    throw 'Could not read the Rust target triple.'
}
$hostTriple = ($rustcInfo | Where-Object { $_ -like 'host: *' } | Select-Object -First 1) -replace '^host: ', ''
if ($hostTriple -notmatch '^x86_64-pc-windows-') {
    throw "Windows x64 packaging requires an x86_64 Windows Rust host; found '$hostTriple'."
}

$repositoryRoot = Split-Path -Parent $PSScriptRoot
$metadataJson = & cargo metadata --no-deps --locked --offline --format-version 1
if ($LASTEXITCODE -ne 0) {
    throw 'cargo metadata failed.'
}

$metadata = $metadataJson | ConvertFrom-Json
$package = $metadata.packages | Where-Object { $_.name -eq 'drift' } | Select-Object -First 1
if ($null -eq $package) {
    throw 'Cargo metadata did not contain the Drift package.'
}

if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    $OutputPath = Join-Path $repositoryRoot "dist\drift-v$($package.version)-windows-x64.zip"
}
if ([System.IO.Path]::IsPathRooted($OutputPath)) {
    $absoluteOutputPath = [System.IO.Path]::GetFullPath($OutputPath)
}
else {
    $absoluteOutputPath = [System.IO.Path]::GetFullPath((Join-Path $repositoryRoot $OutputPath))
}
$outputDirectory = Split-Path -Parent $absoluteOutputPath
$temporaryArchive = "$absoluteOutputPath.$PID.tmp"

if (Test-Path -LiteralPath $absoluteOutputPath) {
    throw "Refusing to overwrite existing package: $absoluteOutputPath"
}
if (Test-Path -LiteralPath $temporaryArchive) {
    throw "Temporary package path already exists: $temporaryArchive"
}
if (-not (Test-Path -LiteralPath $outputDirectory)) {
    New-Item -ItemType Directory -Path $outputDirectory | Out-Null
}

Push-Location $repositoryRoot
try {
    & cargo build --release --locked --offline --bin drift
    if ($LASTEXITCODE -ne 0) {
        throw 'Release build failed.'
    }

    $executablePath = Join-Path $repositoryRoot 'target\release\drift.exe'
    if (-not (Test-Path -LiteralPath $executablePath -PathType Leaf)) {
        throw "Release executable not found: $executablePath"
    }

    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [System.IO.Compression.ZipFile]::Open(
        $temporaryArchive,
        [System.IO.Compression.ZipArchiveMode]::Create
    )
    try {
        $executableEntry = $archive.CreateEntry(
            'drift.exe',
            [System.IO.Compression.CompressionLevel]::Optimal
        )
        $source = [System.IO.File]::OpenRead($executablePath)
        $destination = $executableEntry.Open()
        try {
            $source.CopyTo($destination)
        }
        finally {
            $destination.Dispose()
            $source.Dispose()
        }

        $readme = @"
Drift v$($package.version) for Windows x64

Run drift.exe to start Drift. The application stores settings in the current
Windows user's %APPDATA%\Drift folder.

This ZIP contains the standalone executable. It does not install shell hooks;
those remain opt-in in Drift's Options screen.
"@
        $readmeEntry = $archive.CreateEntry('README.txt')
        $readmeStream = $readmeEntry.Open()
        try {
            $writer = [System.IO.StreamWriter]::new(
                $readmeStream,
                [System.Text.UTF8Encoding]::new($false)
            )
            try {
                $writer.Write($readme)
            }
            finally {
                $writer.Dispose()
            }
        }
        finally {
            $readmeStream.Dispose()
        }
    }
    finally {
        $archive.Dispose()
    }

    Move-Item -LiteralPath $temporaryArchive -Destination $absoluteOutputPath
    $size = (Get-Item -LiteralPath $absoluteOutputPath).Length
    Write-Output "Created $absoluteOutputPath ($size bytes)."
}
finally {
    Pop-Location
    if (Test-Path -LiteralPath $temporaryArchive -PathType Leaf) {
        Remove-Item -LiteralPath $temporaryArchive -Force
    }
}
