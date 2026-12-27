# Installs, updates and uninstalls AudioFlow inside a work folder and checks
# every step. It uses the /TEST option of the installer: the real AudioFlow of
# this computer, its settings, shortcuts and registry entries are not touched.
#
#   .\test-install.ps1 -Package <folder with the program> -Work <empty folder> -Setup <setup.exe>
param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Work,
    [Parameter(Mandatory)][string]$Setup
)
$ErrorActionPreference = 'Stop'
$reg = 'HKCU:\Software\AudioFlow-test'
# Written on every run so that two tests never share anything.
$root = Join-Path $Work ([guid]::NewGuid().ToString('N'))
$dest = Join-Path $root 'program'
$failed = 0

function Test-That([string]$what, [bool]$ok) {
    if ($ok) { Write-Host "ok     $what" }
    else { Write-Host "FAILED $what"; $script:failed++ }
}
function Invoke-Setup([string]$options) {
    # /D must come last and without quotes, even with spaces.
    $p = Start-Process $Setup -ArgumentList "/S $options /TEST=`"$root`" /D=$dest" -Wait -PassThru
    Test-That "the installer ends without errors ($options)" ($p.ExitCode -eq 0)
}
function Invoke-Uninstall([string]$options) {
    Start-Process (Join-Path $dest 'uninstall.exe') -ArgumentList "/S $options /TEST=`"$root`"" -Wait
    # The uninstaller copies itself to a temporary folder and goes on there.
    for ($i = 0; $i -lt 100 -and (Test-Path (Join-Path $dest 'uninstall.exe')); $i++) { Start-Sleep -Milliseconds 200 }
    for ($i = 0; $i -lt 100 -and (Test-Path "$reg\Uninstall"); $i++) { Start-Sleep -Milliseconds 200 }
    Start-Sleep -Milliseconds 500
}
function Get-Hash([string]$path) { (Get-FileHash $path -Algorithm SHA256).Hash }

if (Test-Path $reg) { Remove-Item $reg -Recurse }
New-Item -ItemType Directory -Force $root | Out-Null
try {
    # Settings, sounds and a file of somebody else, as after using the program.
    $config = Join-Path $root 'roaming\AudioFlow\AudioFlow\config\config.json'
    $sound = Join-Path $root 'roaming\AudioFlow\AudioFlow\sounds\bell.wav'
    $log = Join-Path $root 'local\AudioFlow\AudioFlow\data\logs\audioflow.log'
    $other = Join-Path $root 'roaming\Other\keep.txt'
    foreach ($f in $config, $sound, $log, $other) {
        New-Item -ItemType Directory -Force (Split-Path $f) | Out-Null
        Set-Content -Path $f -Value "test $(Split-Path $f -Leaf)" -Encoding ASCII
    }
    $before = Get-Hash $config

    Invoke-Setup ''
    $exe = Join-Path $dest 'audioflow.exe'
    Test-That 'the program is the one of the package' ((Get-Hash $exe) -eq (Get-Hash (Join-Path $Package 'audioflow.exe')))
    Test-That 'it is not a portable copy' (-not (Get-ChildItem $dest -Recurse -Filter 'portable.txt'))
    Test-That 'the documents are there' (Test-Path (Join-Path $dest 'docs\README.md'))
    Test-That 'there is a Start menu entry' (Test-Path (Join-Path $root 'menu\AudioFlow.lnk'))
    Test-That 'no desktop shortcut unless asked' (-not (Test-Path (Join-Path $root 'desktop\AudioFlow.lnk')))
    Test-That 'it does not start with Windows' (-not (Test-Path "$reg\Run"))
    $entry = Get-ItemProperty "$reg\Uninstall"
    $version = (Get-Item $exe).VersionInfo.ProductVersion
    Test-That "Windows shows version $version" ($entry.DisplayVersion -eq $version)
    Test-That 'the entry says where it is' ($entry.InstallLocation -eq $dest)

    # Update over an older program, with a file of the user next to it.
    Set-Content -Path $exe -Value 'older' -Encoding ASCII
    Set-Content -Path (Join-Path $dest 'docs\old.md') -Value 'old' -Encoding ASCII
    $mine = Join-Path $dest 'my notes.txt'
    Set-Content -Path $mine -Value 'mine' -Encoding ASCII
    Invoke-Setup ''
    Test-That 'the update replaces the program' ((Get-Hash $exe) -eq (Get-Hash (Join-Path $Package 'audioflow.exe')))
    Test-That 'the update removes documents that no longer exist' (-not (Test-Path (Join-Path $dest 'docs\old.md')))
    Test-That 'the update keeps the settings' ((Get-Hash $config) -eq $before)

    # Started with Windows from AudioFlow itself.
    New-Item "$reg\Run" -Force | Out-Null
    Set-ItemProperty "$reg\Run" -Name AudioFlow -Value "`"$exe`" --minimized"
    Set-ItemProperty "$reg\Run" -Name Other -Value 'other.exe'
    Invoke-Uninstall ''
    Test-That 'uninstalling removes the program' (-not (Test-Path $exe))
    Test-That 'uninstalling keeps files that are not its own' (Test-Path $mine)
    Test-That 'uninstalling removes the Start menu entry' (-not (Test-Path (Join-Path $root 'menu\AudioFlow.lnk')))
    Test-That 'uninstalling removes the Windows entry' (-not (Test-Path "$reg\Uninstall"))
    $run = Get-ItemProperty "$reg\Run"
    Test-That 'uninstalling stops the start with Windows' ($null -eq $run.AudioFlow)
    Test-That 'and leaves the other programs alone' ($run.Other -eq 'other.exe')
    Test-That 'uninstalling keeps settings, sounds and logs' ((Test-Path $config) -and (Test-Path $sound) -and (Test-Path $log))

    Invoke-Setup ''
    Test-That 'installing again finds the same settings' ((Get-Hash $config) -eq $before)
    Invoke-Uninstall '/PURGE'
    Test-That 'on request, settings, sounds and logs go too' (-not ((Test-Path $config) -or (Test-Path $sound) -or (Test-Path $log)))
    Test-That 'and nothing else does' (Test-Path $other)
} finally {
    if (Test-Path $reg) { Remove-Item $reg -Recurse }
}
if ($failed) { Write-Host "$failed checks failed (see $root)"; exit 1 }
Remove-Item $root -Recurse -Force
Write-Host 'All checks passed.'
