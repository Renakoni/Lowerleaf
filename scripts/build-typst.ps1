$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $project
try {
    cargo build --locked --release --package lowerleaf-typst | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'Typst engine build failed' }
    $meta = cargo metadata --no-deps --locked --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read workspace metadata' }
    Write-Output (Join-Path $meta.target_directory 'release/lowerleaf-typst.exe')
} finally { Pop-Location }
