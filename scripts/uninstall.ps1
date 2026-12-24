<#
.SYNOPSIS
  Removes what install.ps1 added. Your settings and pinned folders (%APPDATA%\Rusty Files) are kept
  unless -RemoveSettings is given. The index service is removed only from an elevated prompt.
#>
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\Rusty Files'),
    [switch]$RemoveSettings,
    [string]$ClassesRoot = 'HKCU:\Software\Classes',
    [string]$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run',
    [string]$ExplorerKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced',
    [string]$StartMenuDir = (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs')
)
$ErrorActionPreference = 'Stop'

# Folder and Win+E handling back to Windows first, so nothing points at a missing program.
if (Test-Path -LiteralPath $ExplorerKey) {
    $previous = (Get-Item -LiteralPath $ExplorerKey).GetValue('RustyFilesPreviousDisabledHotkeys')
    if ($null -ne $previous) {
        if ($previous) { Set-ItemProperty -LiteralPath $ExplorerKey -Name 'DisabledHotkeys' -Value $previous }
        else { Remove-ItemProperty -LiteralPath $ExplorerKey -Name 'DisabledHotkeys' -ErrorAction SilentlyContinue }
        Remove-ItemProperty -LiteralPath $ExplorerKey -Name 'RustyFilesPreviousDisabledHotkeys'
        Write-Host 'Win+E goes back to File Explorer once Explorer restarts (sign out and in)'
    }
}
foreach ($class in 'Directory', 'Drive') {
    $shellKey = Join-Path $ClassesRoot "$class\shell"
    if (-not (Test-Path -LiteralPath $shellKey)) { continue }
    $key = Get-Item -LiteralPath $shellKey
    if ($key.GetValue('') -eq 'rustyfiles') {
        $previous = $key.GetValue('RustyFilesPrevious')
        if ($previous) { Set-ItemProperty -LiteralPath $shellKey -Name '(default)' -Value $previous }
        else { Clear-ItemProperty -LiteralPath $shellKey -Name '(default)' }
    }
    Remove-ItemProperty -LiteralPath $shellKey -Name 'RustyFilesPrevious' -ErrorAction SilentlyContinue
    Remove-ItemProperty -LiteralPath $shellKey -Name 'RustyFilesAddedAutostart' -ErrorAction SilentlyContinue
    $verb = Join-Path $shellKey 'rustyfiles'
    if (Test-Path -LiteralPath $verb) { Remove-Item -LiteralPath $verb -Recurse -Force }
}
$launcher = Join-Path $ClassesRoot 'CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}'
if (Test-Path -LiteralPath $launcher) { Remove-Item -LiteralPath $launcher -Recurse -Force }

if (Test-Path -LiteralPath $RunKey) {
    Remove-ItemProperty -LiteralPath $RunKey -Name 'RustyFiles' -ErrorAction SilentlyContinue
}
$link = Join-Path $StartMenuDir 'Rusty Files.lnk'
if (Test-Path -LiteralPath $link) { Remove-Item -LiteralPath $link -Force }

$exe = Join-Path $InstallDir 'rusty-files.exe'
if (Test-Path -LiteralPath $exe) { Remove-Item -LiteralPath $exe -Force }
if ((Test-Path -LiteralPath $InstallDir) -and -not (Get-ChildItem -LiteralPath $InstallDir -Force)) {
    Remove-Item -LiteralPath $InstallDir -Force
}

if (Get-Service -Name 'BoltIndex' -ErrorAction SilentlyContinue) {
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    if ($admin) {
        Stop-Service -Name 'BoltIndex' -ErrorAction SilentlyContinue
        sc.exe delete BoltIndex | Out-Null
        $serviceExe = Join-Path $env:ProgramFiles 'Rusty Files\bolt-service.exe'
        if (Test-Path -LiteralPath $serviceExe) { Remove-Item -LiteralPath $serviceExe -Force }
        Write-Host 'Index service removed'
    } else {
        Write-Warning 'The index service is still installed: run uninstall.ps1 from an elevated PowerShell to remove it.'
    }
}

if ($RemoveSettings) {
    $config = Join-Path $env:APPDATA 'Rusty Files'
    if (Test-Path -LiteralPath $config) { Remove-Item -LiteralPath $config -Recurse -Force }
}
Write-Host 'Rusty Files uninstalled'
