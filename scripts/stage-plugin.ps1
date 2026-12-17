# Stage an already built release without installing or configuring a host.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$source = Join-Path $repo 'target/release/provemap.exe'
$bin = Join-Path $repo 'plugin/bin'
if (!(Test-Path -LiteralPath $source -PathType Leaf)) {
    throw 'Run cargo build --locked --release -p provemap first.'
}
if (!(Test-Path -LiteralPath $bin)) {
    New-Item -ItemType Directory -Path $bin | Out-Null
}
if ((Get-Item -LiteralPath $bin).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'Refusing a linked plugin directory.'
}
[IO.File]::Copy($source, (Join-Path $bin 'provemap.exe'), $false)
