[CmdletBinding()]
param([string]$Version = '0.1.10')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid version' }
$root = Split-Path -Parent $PSScriptRoot
$manifest = [IO.File]::ReadAllText((Join-Path $root 'ui/Cargo.toml'))
if ($manifest -notmatch ('(?m)^version = "' + [regex]::Escape($Version) + '"\r?$')) { throw 'Version does not match manifest' }
$base = "locMCP-$Version-windows-x64"
$releases = Join-Path $root 'releases'
$zip = Join-Path $releases "$base.zip"
$sum = "$zip.sha256"
if ((Test-Path -LiteralPath $zip) -or (Test-Path -LiteralPath $sum)) { throw 'Release already exists; refusing overwrite' }
$work = Join-Path $releases ('.package-' + [guid]::NewGuid().ToString('N'))
$stage = Join-Path $work $base
$test = Join-Path $work 'verified'
$archive = Join-Path $work "$base.zip"
$utf8 = [Text.UTF8Encoding]::new($false)
try {
    New-Item -ItemType Directory -Path $stage,$test,(Join-Path $stage 'workspace'),(Join-Path $stage 'Logs'),(Join-Path $stage 'docs') -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $root 'ui/target/release/locmcp.exe') -Destination $stage
    $readme = [IO.File]::ReadAllText((Join-Path $root 'docs/PORTABLE.md'))
    $readme = $readme.Replace('](TUNNEL.md)', '](docs/TUNNEL.md)')
    [IO.File]::WriteAllText((Join-Path $stage 'README.md'), $readme, $utf8)
    Copy-Item -LiteralPath (Join-Path $root 'docs/TUNNEL.md') -Destination (Join-Path $stage 'docs')

    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination $stage
    $notices = [IO.File]::ReadAllText((Join-Path $root 'THIRD_PARTY_NOTICES.md'))
    $notices = $notices.Replace('](vendor/tunnel-client/', '](tunnel-client/')
    $notices = [regex]::Replace($notices, '\]\(((?:ui/)?Cargo\.(?:lock|toml)|deny\.toml)\)', '](https://github.com/hekogs/locMCP/blob/main/$1)')
    [IO.File]::WriteAllText((Join-Path $stage 'THIRD_PARTY_NOTICES.md'), $notices, $utf8)

    $pins = [IO.File]::ReadAllText((Join-Path $root 'ui/src/bundle.rs'))
    $matches = [regex]::Matches($pins,'\(\s*"([^"]+)",\s*"([a-f0-9]{64})",?\s*\)')
    if ($matches.Count -ne 7) { throw 'Expected seven pinned tunnel bundle members' }
    $bundle = Join-Path $stage 'tunnel-client/v0.0.23'
    New-Item -ItemType Directory -Path $bundle -Force | Out-Null
    foreach ($m in $matches) {
        $name = $m.Groups[1].Value
        if ($name -ne [IO.Path]::GetFileName($name)) { throw 'Unexpected bundle path' }
        $src = Join-Path $root "ui/target/release/tunnel-client/v0.0.23/$name"
        if ((Get-FileHash -LiteralPath $src -Algorithm SHA256).Hash.ToLowerInvariant() -ne $m.Groups[2].Value) { throw "Invalid bundle digest: $name" }
        Copy-Item -LiteralPath $src -Destination $bundle
    }
    $files = @(Get-ChildItem -LiteralPath $stage -File -Recurse | Sort-Object FullName)
    $lines = @($files | ForEach-Object {
        $rel = $_.FullName.Substring($stage.Length + 1).Replace('\','/')
        "$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant())  $rel"
    })
    [IO.File]::WriteAllLines((Join-Path $stage 'SHA256SUMS.txt'), [string[]]$lines, $utf8)
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage,$archive,[IO.Compression.CompressionLevel]::Optimal,$true)
    [IO.Compression.ZipFile]::ExtractToDirectory($archive,$test)
    $out = Join-Path $test $base
    if (-not (Test-Path -LiteralPath (Join-Path $out 'workspace') -PathType Container)) { throw 'Missing portable workspace' }
    if (@(Get-ChildItem -LiteralPath (Join-Path $out 'workspace') -Force).Count -ne 0) { throw 'Workspace is not empty' }
    if (-not (Test-Path -LiteralPath (Join-Path $out 'Logs') -PathType Container)) { throw 'Missing Logs directory' }
    if (@(Get-ChildItem -LiteralPath (Join-Path $out 'Logs') -Force).Count -ne 0) { throw 'Logs must be empty' }
    if (@(Get-ChildItem -LiteralPath $out -File -Recurse -Force).Count -ne ($files.Count+1)) { throw 'Unexpected archive file count' }
    foreach ($line in $lines) {
        $parts = $line -split '  ',2
        if ((Get-FileHash -LiteralPath (Join-Path $out $parts[1]) -Algorithm SHA256).Hash.ToLowerInvariant() -ne $parts[0]) { throw "Archive member checksum mismatch: $($parts[1])" }
    }
    $exe = [IO.File]::ReadAllBytes((Join-Path $out 'locmcp.exe'))
    $pe = [BitConverter]::ToInt32($exe,60)
    if ([BitConverter]::ToUInt32($exe,$pe) -ne 0x4550 -or [BitConverter]::ToUInt16($exe,$pe+4) -ne 0x8664) { throw 'Not a Windows x64 PE executable' }
    $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText((Join-Path $work "$base.zip.sha256"),"$hash  $base.zip`n",$utf8)
    [IO.File]::Move($archive,$zip)
    [IO.File]::Move((Join-Path $work "$base.zip.sha256"),$sum)
    "Verified archive: $zip"
    "SHA256: $hash"
    "Bytes: $((Get-Item -LiteralPath $zip).Length)"
    "Verified files: $($files.Count + 1); workspace empty; PE x64; pinned tunnel bundle intact."
} finally {
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
