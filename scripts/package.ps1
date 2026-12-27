# Builds the release, the portable ZIP, the installer and their checksums in
# target\packages, and tries the installer in a separate folder.
#
#   .\scripts\package.ps1            everything
#   .\scripts\package.ps1 -NoSetup   without the installer (NSIS is not needed)
param([switch]$NoSetup)
# Not 'Stop': cargo writes its progress to stderr, and Windows PowerShell 5.1
# would take it for a failure. The exit codes are checked instead.
$ErrorActionPreference = 'Continue'
Set-StrictMode -Version 2
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

function Stop-IfFailed([string]$what) {
    if ($LASTEXITCODE -ne 0) { Write-Host "$what failed ($LASTEXITCODE)"; exit 1 }
}

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$target = 'x86_64-pc-windows-msvc'
$base = "audioflow-$version-windows-x64"
$out = Join-Path $root 'target\packages'
$stage = Join-Path $root "target\stage\$base"
foreach ($folder in $out, $stage) {
    if (Test-Path $folder) { Remove-Item $folder -Recurse -Force }
    New-Item -ItemType Directory -Force $folder | Out-Null
}

# The program must not contain the folders or the user of whoever builds it.
# The last rule that fits wins in rustc: from the general to the particular.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$paths = @(
    @($env:USERPROFILE, '/home'),
    @($cargoHome, '/cargo'),
    @($root, '/audioflow'),
    @((Join-Path $root 'target'), '/target')
)
$rust = @($paths | ForEach-Object { "--remap-path-prefix=$($_[0])=$($_[1])" })
$rust += '-Clink-arg=/PDBALTPATH:%_PDB%'
$rust += '-Clink-arg=/Brepro'   # no date inside the program
$env:CARGO_ENCODED_RUSTFLAGS = $rust -join [char]0x1f
$env:CC_SHELL_ESCAPED_FLAGS = '1'
$env:CFLAGS_x86_64_pc_windows_msvc = ($paths | ForEach-Object { "'/d1trimfile:$($_[0])\'" }) -join ' '
cargo build --locked --release --target $target -p audioflow-app
Stop-IfFailed 'The build'
Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:CC_SHELL_ESCAPED_FLAGS, Env:CFLAGS_x86_64_pc_windows_msvc

Copy-Item "target\$target\release\audioflow.exe" $stage
$documents = 'README.md', 'README.es.md', 'CHANGELOG.md', 'PRIVACY.md', 'TROUBLESHOOTING.md',
    'THIRD_PARTY_NOTICES.md', 'LICENSE-MIT', 'LICENSE-APACHE', 'installer\portable.txt'
Copy-Item $documents $stage
if (-not $?) { Write-Host 'A document is missing'; exit 1 }

# ZIP with fixed order and dates: the same files give the same ZIP.
Add-Type -AssemblyName System.IO.Compression
$zipFile = [IO.File]::Create((Join-Path $out "$base-portable.zip"))
$zip = New-Object IO.Compression.ZipArchive($zipFile, [IO.Compression.ZipArchiveMode]::Create)
$names = [string[]]@(Get-ChildItem $stage -File | ForEach-Object { $_.Name })
[Array]::Sort($names, [StringComparer]::Ordinal)
foreach ($name in $names) {
    $entry = $zip.CreateEntry("$base/$name", [IO.Compression.CompressionLevel]::Optimal)
    $entry.LastWriteTime = New-Object DateTimeOffset(1980, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
    $to = $entry.Open()
    $data = [IO.File]::ReadAllBytes((Join-Path $stage $name))
    $to.Write($data, 0, $data.Length)
    $to.Dispose()
}
$zip.Dispose()
$zipFile.Dispose()

$built = @("AudioFlow $version", (rustc --version), (cargo --version))
if (-not $NoSetup) {
    $nsis = @("${env:ProgramFiles(x86)}\NSIS\makensis.exe", "$env:ProgramFiles\NSIS\makensis.exe") |
        Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $nsis) {
        $found = Get-Command makensis.exe -ErrorAction SilentlyContinue
        if (-not $found) { Write-Host 'NSIS 3 is missing. Install it, or use -NoSetup.'; exit 1 }
        $nsis = $found.Source
    }
    $setup = Join-Path $out "$base-setup.exe"
    & $nsis /V3 /WX /INPUTCHARSET UTF8 "/DVERSION=$version" "/DSTAGE=$stage" "/DOUTFILE=$setup" installer\audioflow.nsi
    Stop-IfFailed 'The installer'
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File installer\test-install.ps1 `
        -Package $stage -Work (Join-Path $root 'target\installer-test') -Setup $setup
    Stop-IfFailed 'The test of the installer'
    $built += "NSIS $(& $nsis /VERSION)"
}

# Without BOM and with LF, so that sha256sum can read them.
$utf8 = New-Object Text.UTF8Encoding($false)
$sums = Get-ChildItem $out -File | Sort-Object Name | ForEach-Object {
    "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower())  $($_.Name)`n"
}
[IO.File]::WriteAllText((Join-Path $out 'SHA256SUMS.txt'), ($sums -join ''), $utf8)
[IO.File]::WriteAllText((Join-Path $out 'BUILT_WITH.txt'), (($built -join "`n") + "`n"), $utf8)
Get-ChildItem $out -File | ForEach-Object { '{0,12:N0}  {1}' -f $_.Length, $_.Name }
