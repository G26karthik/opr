# Builds the portable Windows zip: the executable and the licence files, in one folder.
#   pwsh packaging/windows/make-zip.ps1 -Binary target\x86_64-pc-windows-msvc\release\opr.exe -Version 0.1.0 -Arch x64 -OutDir dist
param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch,
    [Parameter(Mandatory)][string]$OutDir
)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$stage = Join-Path ([IO.Path]::GetTempPath()) "opr-zip-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $stage | Out-Null
Copy-Item -LiteralPath $Binary -Destination (Join-Path $stage 'opr.exe')
Copy-Item -LiteralPath (Join-Path $root 'LICENSE-MIT'), (Join-Path $root 'LICENSE-APACHE'), (Join-Path $root 'THIRD-PARTY-LICENSES.md') -Destination $stage
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$zip = Join-Path (Resolve-Path $OutDir) "OPR-$Version-windows-$Arch.zip"
# Compress-Archive has no setting for the smallest file. PowerShell 7 knows SmallestSize, 5.1 does not.
Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [IO.Compression.CompressionLevel]::SmallestSize, $false)
Remove-Item -LiteralPath $stage -Recurse -Force
Write-Output $zip
