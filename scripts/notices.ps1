param($Packages, [string]$Bundle)

# Include build dependencies as well. Some crates keep the terms for embedded
# fonts, color profiles, and borrowed code next to those files.
$extra = @{
    epaint_default_fonts = 'fonts/*.txt'
    'hayro-cmap' = 'assets/LICENSE.txt'
    'hayro-interpret' = 'assets/LICENSE_FOXIT'
    'hayro-jpeg2000' = 'assets/LICENSE.txt'
    krilla = 'icc/LICENSE'
    'regex-syntax' = 'src/unicode_tables/LICENSE-UNICODE'
    rustybuzz = 'scripts/ms-use/COPYING'
    'tracing-core' = 'src/spin/LICENSE'
    ureq = 'src/chunked/LICENSE-*'
}
$index = [Text.StringBuilder]::new()
$bodies = [Collections.Specialized.OrderedDictionary]::new([StringComparer]::Ordinal)
foreach ($pkg in ($Packages | Where-Object source | Sort-Object name,version)) {
    $name = "$($pkg.name) $($pkg.version)"
    $root = Split-Path -Parent $pkg.manifest_path
    $url = "https://crates.io/crates/$($pkg.name)/$($pkg.version)"
    if ($pkg.source.StartsWith('git+')) { $url = $pkg.source.Substring(4) }
    [void]$index.AppendLine("$name  $($pkg.license)  $url")
    $files = @(Get-ChildItem -LiteralPath $root -File | Where-Object Name -Match '^(COPYING|LICEN[CS]E|NOTICE|AUTHORS|COPYRIGHT|UNLICENSE|THIRD[_-]PARTY|PATENTS|FTL|OFL)')
    if ($extra.ContainsKey($pkg.name)) {
        $files += Get-ChildItem -Path (Join-Path $root $extra[$pkg.name]) -File
    }
    foreach ($file in $files) {
        $body = [IO.File]::ReadAllText($file.FullName).Replace("`r`n","`n").Trim()
        $label = "$name / $($file.FullName.Substring($root.Length + 1))"
        $bodies[$body] += "$label`n"
    }
}
$text = [Text.StringBuilder]::new("Lowerleaf | Rust dependencies and licenses`n`n")
[void]$text.AppendLine($index.ToString())
foreach ($entry in $bodies.GetEnumerator()) {
    [void]$text.AppendLine("------------------------------------------------------------")
    [void]$text.AppendLine($entry.Value)
    [void]$text.AppendLine($entry.Key).AppendLine()
}
[IO.File]::WriteAllText((Join-Path $Bundle 'THIRD-PARTY.txt'), $text.ToString())
$stdlib = Join-Path (rustc --print sysroot) 'share/doc/rust/COPYRIGHT-library.html'
if (Test-Path -LiteralPath $stdlib) {
    Copy-Item -LiteralPath $stdlib -Destination (Join-Path $Bundle 'COPYRIGHT-rust.html')
}
