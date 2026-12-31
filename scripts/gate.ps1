[CmdletBinding(DefaultParameterSetName = 'Default')]
param(
  [Parameter(ParameterSetName = 'Frontend')][switch]$Frontend,
  [Parameter(ParameterSetName = 'Backend')][switch]$Backend,
  [Parameter(ParameterSetName = 'Full')][switch]$Full
)

$ErrorActionPreference = 'Stop'
$results = [ordered]@{}

function Invoke-Check([string]$Name, [bool]$Enabled, [scriptblock]$Command) {
  if (!$Enabled) {
    $results[$Name] = 'SKIP'
    return
  }
  Write-Host "Running $Name"
  try {
    & $Command
    $results[$Name] = if ($LASTEXITCODE -eq 0) { 'PASS' } else { 'FAIL' }
  } catch {
    Write-Warning $_.Exception.Message
    $results[$Name] = 'FAIL'
  }
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
  Invoke-Check 'Source limits' $true { & "$PSScriptRoot/check-limits.ps1" }
  Invoke-Check 'TypeScript' (!$Backend) { bunx tsc --noEmit }
  Invoke-Check 'Frontend tests' (!$Backend) { bun test }
  Invoke-Check 'Rust check' (!$Frontend) {
    cargo check --manifest-path src-tauri/Cargo.toml --workspace --locked
  }
  Invoke-Check 'Frontend build' $Full { bun run build }
  Set-Location src-tauri
  Invoke-Check 'Rust formatting' (!$Frontend) { cargo fmt --check }
  Invoke-Check 'Clippy' (!$Frontend) { cargo clippy --all-targets --locked -- -D warnings }
  Invoke-Check 'Rust tests' (!$Frontend) { cargo test --locked }
} finally {
  Pop-Location
}

$results['Live recording and hardware qualification (opt-in)'] = 'SKIP'
foreach ($name in $results.Keys) {
  Write-Host "$($results[$name])  $name"
}
if ($results.Values -contains 'FAIL') { exit 1 }
