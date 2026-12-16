[CmdletBinding()]
param(
    [string]$OutputPath
)

$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
    throw 'Windows installer packaging must run on Windows.'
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
    $OutputPath = Join-Path $repositoryRoot "dist\drift-v$($package.version)-windows-x64-setup.exe"
}
if ([System.IO.Path]::IsPathRooted($OutputPath)) {
    $absoluteOutputPath = [System.IO.Path]::GetFullPath($OutputPath)
}
else {
    $absoluteOutputPath = [System.IO.Path]::GetFullPath((Join-Path $repositoryRoot $OutputPath))
}
if (Test-Path -LiteralPath $absoluteOutputPath) {
    throw "Refusing to overwrite existing installer: $absoluteOutputPath"
}
$outputDirectory = Split-Path -Parent $absoluteOutputPath
if (-not (Test-Path -LiteralPath $outputDirectory)) {
    New-Item -ItemType Directory -Path $outputDirectory | Out-Null
}

$compiler = Get-Command ISCC.exe -ErrorAction SilentlyContinue
if ($null -ne $compiler) {
    $compilerPath = $compiler.Source
}
else {
    $compilerCandidates = @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        (Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Inno Setup 6\ISCC.exe'),
        (Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Inno Setup 6\ISCC.exe')
    )
    $compilerPath = $compilerCandidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
}
if ([string]::IsNullOrWhiteSpace($compilerPath)) {
    throw 'Inno Setup 6 compiler (ISCC.exe) was not found. Install Inno Setup 6 and retry.'
}

$scriptPath = Join-Path $repositoryRoot 'installer\drift.iss'
$executablePath = Join-Path $repositoryRoot 'target\release\drift.exe'
$tempRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath()).TrimEnd('\')
$workName = "drift-installer-$PID-$([guid]::NewGuid().ToString('N'))"
$workDirectory = [System.IO.Path]::GetFullPath((Join-Path $tempRoot $workName))
$expectedPrefix = "$tempRoot\"
if (-not $workDirectory.StartsWith($expectedPrefix, [System.StringComparison]::OrdinalIgnoreCase) -or
    (Split-Path -Leaf $workDirectory) -ne $workName) {
    throw "Refusing to use unexpected temporary directory: $workDirectory"
}
New-Item -ItemType Directory -Path $workDirectory | Out-Null

Push-Location $repositoryRoot
try {
    & cargo build --release --locked --offline --bin drift
    if ($LASTEXITCODE -ne 0) {
        throw 'Release build failed.'
    }
    if (-not (Test-Path -LiteralPath $executablePath -PathType Leaf)) {
        throw "Release executable not found: $executablePath"
    }

    Push-Location (Join-Path $repositoryRoot 'installer')
    try {
        & $compilerPath "/DAppVersion=$($package.version)" "/O$workDirectory" "/Fdrift-v$($package.version)-windows-x64-setup" $scriptPath
        if ($LASTEXITCODE -ne 0) {
            throw "Inno Setup compilation failed with exit code $LASTEXITCODE."
        }
    }
    finally {
        Pop-Location
    }

    $builtInstaller = Join-Path $workDirectory "drift-v$($package.version)-windows-x64-setup.exe"
    if (-not (Test-Path -LiteralPath $builtInstaller -PathType Leaf)) {
        throw "Inno Setup did not produce the expected installer: $builtInstaller"
    }
    if (Test-Path -LiteralPath $absoluteOutputPath) {
        throw "Refusing to overwrite existing installer: $absoluteOutputPath"
    }
    Move-Item -LiteralPath $builtInstaller -Destination $absoluteOutputPath

    $installer = Get-Item -LiteralPath $absoluteOutputPath
    $hash = (Get-FileHash -LiteralPath $absoluteOutputPath -Algorithm SHA256).Hash
    Write-Output "Created $absoluteOutputPath ($($installer.Length) bytes, SHA-256 $hash)."
}
finally {
    Pop-Location
    if (Test-Path -LiteralPath $workDirectory -PathType Container) {
        $resolvedWorkDirectory = [System.IO.Path]::GetFullPath($workDirectory)
        if ($resolvedWorkDirectory.StartsWith($expectedPrefix, [System.StringComparison]::OrdinalIgnoreCase) -and
            (Split-Path -Leaf $resolvedWorkDirectory) -eq $workName) {
            Remove-Item -LiteralPath $resolvedWorkDirectory -Recurse -Force
        }
    }
}
