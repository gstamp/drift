[CmdletBinding()]
param(
    # Run the installer without any wizard pages or message boxes. Inno Setup
    # skips the post-install launch in silent mode, so no window is opened.
    [switch]$Silent
)

$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
    throw 'Build and install must run on Windows.'
}

$repositoryRoot = Split-Path -Parent $PSScriptRoot
$tempRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath()).TrimEnd('\')
$workName = "drift-build-install-$PID-$([guid]::NewGuid().ToString('N'))"
$workDirectory = [System.IO.Path]::GetFullPath((Join-Path $tempRoot $workName))
$expectedPrefix = "$tempRoot\"
if (-not $workDirectory.StartsWith($expectedPrefix, [System.StringComparison]::OrdinalIgnoreCase) -or
    (Split-Path -Leaf $workDirectory) -ne $workName) {
    throw "Refusing to use unexpected temporary directory: $workDirectory"
}

$installerPath = Join-Path $workDirectory 'drift-setup.exe'
New-Item -ItemType Directory -Path $workDirectory | Out-Null

Push-Location $repositoryRoot
try {
    & (Join-Path $PSScriptRoot 'package-installer-windows.ps1') -OutputPath $installerPath
    if (-not (Test-Path -LiteralPath $installerPath -PathType Leaf)) {
        throw "Installer packaging did not produce the expected installer: $installerPath"
    }

    $installerArguments = @()
    if ($Silent) {
        $installerArguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
        Write-Output "Running silent installer: $installerPath"
    }
    else {
        Write-Output "Launching installer: $installerPath"
    }
    $installerProcess = Start-Process -FilePath $installerPath -ArgumentList $installerArguments -Wait -PassThru
    if ($installerProcess.ExitCode -ne 0) {
        throw "Drift installer failed with exit code $($installerProcess.ExitCode)."
    }

    Write-Output 'Drift installer completed successfully.'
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
