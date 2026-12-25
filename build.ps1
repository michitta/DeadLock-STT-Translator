param(
    [switch]$Package,
    [switch]$Offline,
    [string]$Python = 'python',
    [string]$Dist = (Join-Path $PSScriptRoot 'dist')
)

$ErrorActionPreference = 'Stop'
$project = Join-Path $PSScriptRoot 'VC3'
$output = Join-Path $project 'bin'
$target = if ($env:CARGO_TARGET_DIR) {
    [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR, (Get-Location).Path)
} else {
    Join-Path $project 'target'
}
if ((Test-Path -LiteralPath "$output\Pair") -or (Test-Path -LiteralPath "$PSScriptRoot\Pair")) {
    throw 'Build in a source checkout, not a live installation.'
}
$arguments = @('build', '--manifest-path', "$project\Cargo.toml", '--target-dir', $target, '--release', '--locked')
if ($Offline) { $arguments += '--offline' }
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
$separator = [char]31
$flags = if ($oldFlags) { $oldFlags -split $separator } else { $env:RUSTFLAGS -split '\s+' | Where-Object { $_ } }
$remap = @(
    "--remap-path-prefix=$env:USERPROFILE=/user",
    "--remap-path-prefix=$PSScriptRoot=/deadlock-voice",
    "--remap-path-prefix=$target=/build"
)
if ($env:CARGO_HOME) { $remap += "--remap-path-prefix=$env:CARGO_HOME=/cargo" }
try {
    $env:CARGO_ENCODED_RUSTFLAGS = (@($flags) + $remap) -join $separator
    & cargo @arguments
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed.' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
}

[void][IO.Directory]::CreateDirectory("$output\GPU")
Copy-Item -LiteralPath "$target\release\Calls.exe" -Destination "$output\Calls.exe" -Force
Copy-Item -LiteralPath "$target\release\SpeechGpu.exe" -Destination "$output\GPU\SpeechGpu.exe" -Force
if (!$Package) { return }

$options = @('-B', '-X', 'utf8', "$PSScriptRoot\tools\package.py", '--stub', "$target\release\DeadlockVoice-Setup.exe", '--dist', $Dist)
if ($Offline) { $options += '--offline' }
& $Python @options
if ($LASTEXITCODE -ne 0) { throw 'Packaging failed.' }
