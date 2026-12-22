param([string]$EngineDirectory, [string]$LocalNotes)

$ErrorActionPreference = 'Stop'
if ($LocalNotes) { $LocalNotes = (Get-Item -LiteralPath $LocalNotes).FullName }
$project = Split-Path -Parent $PSScriptRoot
$stage = $null
Push-Location -LiteralPath $project
try {
    cargo build --workspace --locked --release
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }
    $meta = cargo metadata --offline --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read package metadata' }
    $typst = Join-Path $meta.target_directory 'release/lowerleaf-typst.exe'
    $dist = Join-Path $project 'dist'
    $version = ($meta.packages | Where-Object name -eq 'lowerleaf').version
    if ($LocalNotes) {
        if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Local builds use x.y.z version numbers' }
        $local = Join-Path $dist $version
        if (Test-Path -LiteralPath $local) { throw "Build already exists: $local" }
    }
    # A retry (especially without -EngineDirectory) must never ship files from an older build.
    $name = "Lowerleaf-$version-windows-x64"
    $stage = (New-Item -ItemType Directory -Path (Join-Path $dist ([System.IO.Path]::GetRandomFileName()))).FullName
    $bundle = Join-Path $stage $name
    $bin = Join-Path $bundle 'engine/bin'
    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $meta.target_directory 'release/lowerleaf.exe') -Destination (Join-Path $bundle 'Lowerleaf.exe') -Force
    Copy-Item -LiteralPath 'LICENSE','assets/fontdone/Attribution.txt' -Destination $bundle
    Copy-Item -LiteralPath 'THIRD_PARTY.md' -Destination (Join-Path $bundle 'CREDITS.md')
    & (Join-Path $PSScriptRoot 'notices.ps1') -Packages $meta.packages -Bundle $bundle
    Copy-Item -LiteralPath $typst -Destination $bin -Force
    Copy-Item -LiteralPath 'assets/LICENSE-typst.txt','assets/NOTICE-typst.txt' -Destination (Join-Path $bundle 'engine') -Force
    if ($EngineDirectory) {
        $pdf = Join-Path (Resolve-Path -LiteralPath $EngineDirectory).Path 'pdf'
        $dest = Join-Path $bundle 'engine/pdf'
        $lookup = Join-Path $dest 'lookup'
        New-Item -ItemType Directory -Path $lookup -Force | Out-Null
        foreach ($tool in 'llbibtex','llluahbtex','llpdftex','llpdftoppm','llpreview','llsync','llxdvipdfmx','llxetex') {
            Copy-Item -LiteralPath (Join-Path $pdf "$tool.exe") -Destination $dest
        }
        Copy-Item -LiteralPath (Join-Path $pdf 'lookup/kpsewhich.exe') -Destination $lookup
        Get-ChildItem -LiteralPath $pdf -File | Where-Object Name -Match '^((COPYING3?|LICENSE|NOTICE)-[\w.-]+\.(txt|html)|README\.ijg)$' |
            Copy-Item -Destination $dest
    }
    if ($LocalNotes) {
        Copy-Item -LiteralPath $LocalNotes -Destination (Join-Path $bundle 'README.md')
        [IO.Directory]::Move($bundle, $local)
        Write-Output $local
        return
    }
    Compress-Archive -LiteralPath $bundle -DestinationPath "$bundle.zip"
    $archive = Join-Path $dist "$name.zip"
    Move-Item -LiteralPath "$bundle.zip" -Destination $archive -Force
    Write-Output $archive
} finally {
    Pop-Location
    if ($stage -and (Test-Path -LiteralPath $stage)) {
        $path = (Resolve-Path -LiteralPath $stage).Path
        if ((Split-Path -Parent $path) -eq (Resolve-Path -LiteralPath $dist).Path) {
            Remove-Item -LiteralPath $path -Recurse -Force
        }
    }
}
