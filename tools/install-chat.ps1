[CmdletBinding()]
param(
    [string]$Destination,
    [switch]$Uninstall,
    [switch]$NoShortcut
)
$ErrorActionPreference = 'Stop'

$version = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'preview-version')).Trim()
if ($version -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+-preview\.[0-9]+$') { throw 'Invalid preview version.' }
if (!$PSBoundParameters.ContainsKey('Destination')) {
    $Destination = Join-Path $env:LOCALAPPDATA "Programs\PersonalAgentPreview-$version"
}
$root = [IO.Path]::GetFullPath($Destination)
if (!$Uninstall) { [IO.Directory]::CreateDirectory($root) | Out-Null }
$current = Join-Path $root 'PersonalAgent.exe'

$marker = Join-Path $root '.pa-installed'
$docs = @('LICENSE','COPYING','THIRD-PARTY.txt')
$owned = @([IO.Path]::GetFileName($current)) + $docs
$known = @{}
foreach ($path in (@($root,$marker) + @($owned | ForEach-Object { Join-Path $root $_ }))) {
    if ((Test-Path -LiteralPath $path) -and
        ((Get-Item -Force -LiteralPath $path).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Choose a regular preview installation directory.'
    }
}
$title = "Personal Agent Preview $version"
if (Test-Path -LiteralPath $marker) {
    $lines = [IO.File]::ReadAllLines($marker)
    if ($lines[0] -cne $title) {
        throw 'Different or unknown preview. Use the default path or choose an empty directory with -Destination.'
    }
    foreach ($line in ($lines | Select-Object -Skip 1)) {
        if ($line -notmatch '^([A-Fa-f0-9]{64})  (.+)$') {throw 'Invalid installation record.'}
        $name = $Matches[2]
        if ($owned -notcontains $name -or $known.ContainsKey($name)) {throw 'Unexpected installation record.'}
        $known[$name] = $Matches[1]
    }
}
if ($Uninstall -and !$known.ContainsKey('PersonalAgent.exe')) {throw 'No managed preview installed.'}
foreach ($name in $owned) {
    $path = Join-Path $root $name
    if (Test-Path -LiteralPath $path) {
        if (!$known.ContainsKey($name) -or !(Test-Path -LiteralPath $path -PathType Leaf) -or
            (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $known[$name]) {
            throw "Unmanaged or changed file: $name"
        }
    }
}
if (Get-Process -Name PersonalAgent -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $current }) {
    throw 'Close Personal Agent before replacing it.'
}
if (!$NoShortcut) {
    $menu = [Environment]::GetFolderPath('Programs')
    $shortcut = Join-Path $menu "$title.lnk"
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($shortcut)
    if ([IO.File]::Exists($shortcut) -and $link.TargetPath -ne $current) {throw 'Shortcut belongs to another installation.'}
}
if ($Uninstall) {
    if (!$NoShortcut -and [IO.File]::Exists($shortcut)) { [IO.File]::Delete($shortcut) }
    foreach ($name in $known.Keys) { [IO.File]::Delete((Join-Path $root $name)) }
    [IO.File]::Delete($marker)
    if ([IO.Directory]::GetFileSystemEntries($root).Length -eq 0) { [IO.Directory]::Delete($root) }
    Write-Output 'Preview removed. Pairings and drafts retained.'
    return
}
$source = Join-Path $PSScriptRoot 'PersonalAgent.exe'
if (![IO.File]::Exists($source)) { throw 'Missing installer payload.' }
$stage = Join-Path $root ([Guid]::NewGuid().ToString('N') + '.tmp')
try {
    [IO.File]::Copy($source,$stage)
    $expected = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
    if ((Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ne $expected) { throw 'Copy verification failed.' }
    if ([IO.File]::Exists($current)) {
        if ((Get-FileHash -LiteralPath $current -Algorithm SHA256).Hash -ne $expected) {
            [IO.File]::Replace($stage,$current,[NullString]::Value)
        }
    } else {
        [IO.File]::Move($stage,$current)
    }
    foreach ($name in $docs) {
        $notice = Join-Path $PSScriptRoot $name
        if ([IO.File]::Exists($notice)) {[IO.File]::Copy($notice,(Join-Path $root $name),$true)}
    }
    $records = foreach ($name in $owned) {
        $path = Join-Path $root $name
        if ([IO.File]::Exists($path)) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash + '  ' + $name }
    }
    [IO.File]::WriteAllLines($marker,[string[]](@($title) + $records))
} finally {
    if ([IO.File]::Exists($stage)) { [IO.File]::Delete($stage) }
}
if (!$NoShortcut) {
    $link.TargetPath = $current
    $link.WorkingDirectory = $root
    $link.Save()
}
Write-Output $current
