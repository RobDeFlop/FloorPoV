[CmdletBinding(DefaultParameterSetName = 'Default')]
param(
  [Parameter(ParameterSetName = 'Frontend')][switch]$Frontend,
  [Parameter(ParameterSetName = 'Backend')][switch]$Backend,
  [Parameter(ParameterSetName = 'Full')][switch]$Full,
  [Parameter(ParameterSetName = 'Changed')][switch]$Changed,
  [Parameter(ParameterSetName = 'Changed')][ValidatePattern('^(HEAD|[a-fA-F0-9]{7,40})$')][string]$Since = 'HEAD',
  [Parameter(ParameterSetName = 'Backend')][ValidatePattern('^[a-zA-Z0-9_:]+$')][string]$Test,
  [Parameter(ParameterSetName = 'Frontend')][ValidatePattern('^(src|scripts)/[\w./-]+\.test\.ts$')][string]$FrontendTest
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
  if ($Changed) {
    $paths = @(git diff --name-only --no-renames $Since --)
    if ($LASTEXITCODE) { throw 'Cannot determine changed files' }
    $paths += @(git ls-files --others --exclude-standard)
    if ($LASTEXITCODE) { throw 'Cannot determine new files' }
    # Unknown, empty and mixed scopes always get the full gate.
    $Frontend = $paths.Count -gt 0 -and !($paths -notmatch '^(src/|tests/)')
    $Backend = $paths.Count -gt 0 -and !($paths -notmatch '^(src-tauri/|crates/)')
    $Full = !$Frontend -and !$Backend
  }
  if ($Test -and !$Backend) { throw 'Use -Backend with -Test' }
  if ($FrontendTest -and !$Frontend) { throw 'Use -Frontend with -FrontendTest' }
  Invoke-Check 'Source limits' $true { & "$PSScriptRoot/check-limits.ps1" }
  Invoke-Check 'TypeScript' (!$Backend) { bunx tsc --noEmit }
  Invoke-Check "Frontend tests $FrontendTest" (!$Backend) {
    if (!$FrontendTest) { bun test; return }
    if ($FrontendTest.Contains('..') -or !(Test-Path -LiteralPath $FrontendTest -PathType Leaf)) {
      throw 'Expected an existing test file under src/ or scripts/'
    }
    $report = [IO.Path]::GetTempFileName()
    try {
      bun test "./$FrontendTest" --reporter=junit "--reporter-outfile=$report"
      if ($LASTEXITCODE) { throw 'Frontend test failed' }
      $suite = ([xml][IO.File]::ReadAllText($report)).testsuites
      if ([int]$suite.tests -le [int]$suite.skipped) { throw 'No frontend test ran' }
    } finally { Remove-Item -LiteralPath $report }
  }
  Invoke-Check 'Rust check' (!$Frontend) {
    cargo check --manifest-path src-tauri/Cargo.toml --workspace --locked
  }
  Invoke-Check 'Frontend build' $Full { bun run build }
  Set-Location src-tauri
  Invoke-Check 'Rust formatting' (!$Frontend) { cargo fmt --check }
  Invoke-Check 'Clippy' (!$Frontend) { cargo clippy --all-targets --locked -- -D warnings }
  Invoke-Check "Rust tests $Test" (!$Frontend) {
    if (!$Test) { cargo test --locked; return }
    cargo test --locked $Test | Tee-Object -Variable output
    if ($LASTEXITCODE) { throw 'Rust test failed' }
    if (!($output -match '^test result: ok\. [1-9]')) { throw 'No Rust test ran' }
  }
} finally {
  Pop-Location
}

$results['Live recording and hardware qualification (opt-in)'] = 'SKIP'
foreach ($name in $results.Keys) {
  Write-Host "$($results[$name])  $name"
}
if ($results.Values -contains 'FAIL') { exit 1 }
