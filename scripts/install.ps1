<#
.SYNOPSIS
  Installs Rusty Files for the current user. Nothing here needs administrator rights except -Service.

.DESCRIPTION
  Copies rusty-files.exe to a per-user folder and adds a Start menu shortcut.
  Optional switches:
    -StartWithWindows     start hidden in the tray at sign-in, so opening it is instant
    -DefaultFileManager   open folders (and Win+E) in Rusty Files instead of File Explorer
    -Service              install the index service (run this script from an elevated prompt)
  Everything is undone by uninstall.ps1. explorer.exe itself is not touched: the desktop,
  taskbar and the file dialogs inside other apps stay Windows' own.

  The -ClassesRoot, -RunKey, -ExplorerKey and -StartMenuDir parameters exist so the script can be tested
  against scratch locations.
#>
[CmdletBinding()]
param(
    # Empty: the program beside this script (a downloaded release), else the build output of a source checkout.
    [string]$Source = '',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\Rusty Files'),
    [switch]$StartWithWindows,
    [switch]$DefaultFileManager,
    [switch]$Service,
    [string]$ServiceSource = (Join-Path $env:USERPROFILE '.bolt-target\release\bolt-service.exe'),
    [string]$ClassesRoot = 'HKCU:\Software\Classes',
    [string]$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run',
    [string]$ExplorerKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced',
    [string]$StartMenuDir = (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs')
)
$ErrorActionPreference = 'Stop'

if (-not $Source) {
    $beside = Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'rusty-files.exe'
    $Source = if (Test-Path -LiteralPath $beside -PathType Leaf) { $beside }
              else { Join-Path $env:USERPROFILE '.bolt-target\release\rusty-files.exe' }
}

if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) {
    throw "'$Source' does not exist. Keep install.ps1 beside rusty-files.exe, or build first (cargo build --release -p bolt-app)."
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$exe = Join-Path $InstallDir 'rusty-files.exe'
# A running copy of the installed app locks its file; close it (and only it) before replacing it.
$running = @(Get-Process -Name 'rusty-files' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
if ($running.Count -gt 0) {
    $running | Stop-Process -Force
    $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
    Write-Host "Closed the running copy so it can be updated"
}
Copy-Item -LiteralPath $Source -Destination $exe -Force
Write-Host "Installed $exe"

New-Item -ItemType Directory -Force -Path $StartMenuDir | Out-Null
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut((Join-Path $StartMenuDir 'Rusty Files.lnk'))
$link.TargetPath = $exe
$link.WorkingDirectory = $InstallDir
$link.Description = 'Rusty Files'
$link.Save()
Write-Host 'Added the Start menu shortcut'

if ($StartWithWindows) {
    if (-not (Test-Path -LiteralPath $RunKey)) { New-Item -Path $RunKey | Out-Null }
    Set-ItemProperty -LiteralPath $RunKey -Name 'RustyFiles' -Value "`"$exe`" --tray"
    Write-Host 'Will start in the tray at sign-in'
}

if ($DefaultFileManager) {
    # Folders and drives opened from other apps: add our own verb and make it the default,
    # remembering the previous default so uninstall can put it back.
    foreach ($class in 'Directory', 'Drive') {
        $shellKey = Join-Path $ClassesRoot "$class\shell"
        New-Item -Force -Path (Join-Path $shellKey 'rustyfiles\command') | Out-Null
        $previous = (Get-Item -LiteralPath $shellKey).GetValue('')
        if ($previous -ne 'rustyfiles') {
            Set-ItemProperty -LiteralPath $shellKey -Name 'RustyFilesPrevious' -Value ([string]$previous)
        }
        Set-ItemProperty -LiteralPath (Join-Path $shellKey 'rustyfiles') -Name '(default)' -Value 'Open in Rusty Files'
        Set-ItemProperty -LiteralPath (Join-Path $shellKey 'rustyfiles\command') -Name '(default)' -Value "`"$exe`" `"%1`""
        Set-ItemProperty -LiteralPath $shellKey -Name '(default)' -Value 'rustyfiles'
    }
    # Win+E and "open a new window": a per-user override of the shell's launcher class.
    $launcher = Join-Path $ClassesRoot 'CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command'
    New-Item -Force -Path $launcher | Out-Null
    Set-ItemProperty -LiteralPath $launcher -Name '(default)' -Value "`"$exe`""
    Set-ItemProperty -LiteralPath $launcher -Name 'DelegateExecute' -Value ''
    # Recent Windows builds ignore that override for the Win+E key itself, so Explorer is also
    # told not to claim Win+E (it reads this when it starts) and the resident app takes the key.
    if (-not (Test-Path -LiteralPath $ExplorerKey)) { New-Item -Path $ExplorerKey | Out-Null }
    $disabled = [string](Get-Item -LiteralPath $ExplorerKey).GetValue('DisabledHotkeys')
    if ($disabled -notmatch 'E') {
        Set-ItemProperty -LiteralPath $ExplorerKey -Name 'RustyFilesPreviousDisabledHotkeys' -Value $disabled
        Set-ItemProperty -LiteralPath $ExplorerKey -Name 'DisabledHotkeys' -Value ($disabled + 'E')
    }
    # Win+E only works while the app is running, so it starts hidden at sign-in.
    if (-not (Test-Path -LiteralPath $RunKey)) { New-Item -Path $RunKey | Out-Null }
    if ($null -eq (Get-Item -LiteralPath $RunKey).GetValue('RustyFiles')) {
        Set-ItemProperty -LiteralPath $RunKey -Name 'RustyFiles' -Value "`"$exe`" --tray"
        Set-ItemProperty -LiteralPath (Join-Path $ClassesRoot 'Directory\shell') -Name 'RustyFilesAddedAutostart' -Value '1'
    }
    Write-Host 'Folders now open in Rusty Files. Win+E follows once Explorer restarts (sign out and in). Undo with uninstall.ps1'
}

if ($Service) {
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) { throw '-Service needs an elevated PowerShell (Run as administrator).' }
    if (-not (Test-Path -LiteralPath $ServiceSource -PathType Leaf)) { throw "'$ServiceSource' does not exist." }
    # The service runs as SYSTEM, so its file must live where ordinary users cannot replace it.
    $serviceDir = Join-Path $env:ProgramFiles 'Rusty Files'
    New-Item -ItemType Directory -Force -Path $serviceDir | Out-Null
    $serviceExe = Join-Path $serviceDir 'bolt-service.exe'
    if (Get-Service -Name 'BoltIndex' -ErrorAction SilentlyContinue) {
        Stop-Service -Name 'BoltIndex' -ErrorAction SilentlyContinue
    } else {
        New-Service -Name 'BoltIndex' -BinaryPathName "`"$serviceExe`"" -DisplayName 'Rusty Files Index' `
            -Description 'Reads the NTFS file table so Rusty Files can search instantly. Read-only.' `
            -StartupType Automatic | Out-Null
    }
    Copy-Item -LiteralPath $ServiceSource -Destination $serviceExe -Force
    Start-Service -Name 'BoltIndex'
    Write-Host 'Index service installed and started'
}
