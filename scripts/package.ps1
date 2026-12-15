param([string]$EngineArchive)

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $project
try {
    cargo build --locked --release
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }
    $meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    $cache = Join-Path $meta.target_directory 'lowerleaf-package'
    New-Item -ItemType Directory -Path $cache -Force | Out-Null
    $name = 'rtex-x86_64-pc-windows-msvc.zip'
    if (-not $EngineArchive) {
        $EngineArchive = Join-Path $cache $name
        if (-not (Test-Path -LiteralPath $EngineArchive)) {
            Invoke-WebRequest "https://github.com/HenryXiaoYang/realtime-tex/releases/download/v0.0.11/$name" -OutFile $EngineArchive
        }
    }
    $expected = 'FA6EC4ED3B97AE0DC912F7DC9D6E5CC25471B2231098A3480CF726A877444431'
    if ((Get-FileHash -LiteralPath $EngineArchive).Hash -ne $expected) { throw 'rtex SHA-256 mismatch' }
    Expand-Archive -LiteralPath $EngineArchive -DestinationPath $cache -Force
    $engine = Join-Path $cache 'rtex-0.0.11-x86_64-pc-windows-msvc'
    $dist = Join-Path $project 'dist'
    $version = ($meta.packages | Where-Object name -eq 'lowerleaf').version
    $bundle = Join-Path $dist "Lowerleaf-$version-windows-x64"
    $bin = Join-Path $bundle 'engine/bin'
    $share = Join-Path $bundle 'engine/share/rtex/tex'
    New-Item -ItemType Directory -Path $bin,$share -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $meta.target_directory 'release/lowerleaf.exe') -Destination (Join-Path $bundle 'Lowerleaf.exe') -Force
    Copy-Item -LiteralPath (Join-Path $project 'assets/LICENSE-stet-fonts.txt') -Destination $bundle -Force
    Copy-Item -LiteralPath (Join-Path $project 'assets/LICENSE-lopdf.txt') -Destination $bundle -Force
    Copy-Item -LiteralPath (Join-Path $project 'assets/LICENSE-encoding_rs.txt') -Destination $bundle -Force
    Copy-Item -LiteralPath (Join-Path $project 'assets/fontdone') -Destination $bundle -Recurse -Force
    Copy-Item -LiteralPath (Join-Path $engine 'bin/rtex.exe') -Destination $bin -Force
    Get-ChildItem -LiteralPath (Join-Path $engine 'share/rtex/tex') | Copy-Item -Destination $share -Recurse -Force
    Copy-Item -LiteralPath (Join-Path $engine 'LICENSE') -Destination (Join-Path $bundle 'engine/LICENSE') -Force
    Compress-Archive -LiteralPath $bundle -DestinationPath "$bundle.zip" -Force
    Write-Output "$bundle.zip"
} finally { Pop-Location }
