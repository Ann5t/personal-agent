[CmdletBinding()]
param(
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\PersonalAgent'),
    [switch]$Rollback,
    [switch]$NoShortcut
)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($Destination)
[IO.Directory]::CreateDirectory($root) | Out-Null
$current = Join-Path $root 'PersonalAgent.exe'
$previous = Join-Path $root 'PersonalAgent.previous.exe'
$marker = Join-Path $root '.pa-installed'
$source = if ($Rollback) { $previous } else { Join-Path $PSScriptRoot 'PersonalAgent.exe' }
if (-not [IO.File]::Exists($source)) { throw 'Missing installer payload or previous build.' }
if (([IO.File]::Exists($current) -or [IO.File]::Exists($previous)) -and
    -not [IO.File]::Exists($marker)) { throw 'Unmanaged target. Choose a new destination.' }
if (Get-Process -Name PersonalAgent -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $current }) {
    throw 'Close Personal Agent before replacing it.'
}
$stage = Join-Path $root ([Guid]::NewGuid().ToString('N') + '.tmp')
try {
    [IO.File]::Copy($source,$stage)
    $expected = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
    if ((Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ne $expected) { throw 'Copy verification failed.' }
    if ([IO.File]::Exists($current)) {
        if ((Get-FileHash -LiteralPath $current -Algorithm SHA256).Hash -ne $expected) {
            [IO.File]::Replace($stage,$current,$previous)
        }
    } else {
        [IO.File]::Move($stage,$current)
    }
    [IO.File]::WriteAllText($marker,$expected)
} finally {
    if ([IO.File]::Exists($stage)) { [IO.File]::Delete($stage) }
}
if (-not $NoShortcut) {
    $menu = [Environment]::GetFolderPath('Programs')
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut((Join-Path $menu 'Personal Agent.lnk'))
    if ($link.TargetPath -and $link.TargetPath -ne $current) { throw 'Existing shortcut belongs to another installation.' }
    $link.TargetPath = $current
    $link.WorkingDirectory = $root
    $link.Save()
}
Write-Output $current
