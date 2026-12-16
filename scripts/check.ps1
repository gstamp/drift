param([switch]$Quick)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    cargo fmt --all --check
    if ($LASTEXITCODE -ne 0) { throw 'Formatting check failed.' }
    & (Join-Path $PSScriptRoot 'check-architecture.ps1')
    if (-not $Quick) {
        cargo clippy --locked --all-targets
        if ($LASTEXITCODE -ne 0) { throw 'Clippy failed.' }
        cargo test --locked
        if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
        cargo test --locked -p gpui-pre-windows file_drag::tests
        if ($LASTEXITCODE -ne 0) { throw 'Windows file drag tests failed.' }
    }
} finally {
    Pop-Location
}
