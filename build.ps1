$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

$cargoPath = if ($env:CARGO) {
  $env:CARGO
} else {
  $cargo = Get-Command cargo -ErrorAction SilentlyContinue
  if ($cargo) { $cargo.Source } else { $null }
}

if (-not $cargoPath) {
  Write-Host "cargo was not found. Install Rust stable MSVC, reopen PowerShell, then rerun this script." -ForegroundColor Red
  exit 1
}

$cargoDir = Split-Path -Parent $cargoPath
$rustcPath = Join-Path $cargoDir "rustc.exe"
$oldPath = $env:PATH
$oldRustc = $env:RUSTC
$oldRustFlags = $env:RUSTFLAGS

if (Test-Path -LiteralPath $rustcPath) {
  $env:RUSTC = $rustcPath
  $env:PATH = "$cargoDir;$env:PATH"
}

$remapPairs = @(
  @{ From = $root; To = "." },
  @{ From = $env:USERPROFILE; To = "USERPROFILE" },
  @{ From = $env:CARGO_HOME; To = "CARGO_HOME" },
  @{ From = $env:RUSTUP_HOME; To = "RUSTUP_HOME" }
) | Where-Object {
  $_.From -and (Test-Path -LiteralPath $_.From) -and ($_.From -notmatch "\s")
}

$remapFlags = $remapPairs |
  Sort-Object -Property From -Unique |
  ForEach-Object { "--remap-path-prefix=$($_.From)=$($_.To)" }

$rustFlagParts = @()
if ($oldRustFlags) {
  $rustFlagParts += $oldRustFlags
}
$rustFlagParts += $remapFlags
$env:RUSTFLAGS = $rustFlagParts -join " "

$buildExit = 0
try {
  & $cargoPath build --release
  $buildExit = $LASTEXITCODE
} finally {
  $env:RUSTFLAGS = $oldRustFlags
  $env:RUSTC = $oldRustc
  $env:PATH = $oldPath
}

if ($buildExit -ne 0) {
  Write-Host "Build failed with exit code $buildExit." -ForegroundColor Red
  exit $buildExit
}

$exe = Join-Path $root "target\release\llamaStudio.exe"
if (-not (Test-Path $exe)) {
  Write-Host "Build finished, but output exe was not found." -ForegroundColor Yellow
  exit 1
}

$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$out = Join-Path $dist "llamaStudio.exe"
Copy-Item -Force -LiteralPath $exe -Destination $out
Write-Host "Build complete: $out" -ForegroundColor Green
