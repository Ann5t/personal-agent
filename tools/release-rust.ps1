#Requires -Version 7.4
# Run cargo with stable paths in file!() and panic locations, even under a
# home directory with spaces. Only the target build receives these flags.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Target,
    [string[]]$ExtraFlags = @(),
    [string[]]$Selection = @('--bin', 'personal-agent')
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$cache = $env:CARGO_HOME ?? (Join-Path $HOME '.cargo')
$output = $env:CARGO_TARGET_DIR ?? (Join-Path $root 'target')
$saved = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $flags = $ExtraFlags + @(
        "--remap-path-prefix=$root=/source",
        "--remap-path-prefix=$([IO.Path]::GetFullPath($cache))=/cargo",
        "--remap-path-prefix=$([IO.Path]::GetFullPath($output))=/build"
    )
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --locked --release --target $Target @Selection
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $saved
}
