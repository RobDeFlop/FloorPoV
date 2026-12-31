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

$root = Join-Path $PSScriptRoot '..'
if ($Changed) {
  $paths = @(git -C $root diff --name-only --no-renames $Since --)
  if ($LASTEXITCODE) { throw 'Cannot determine changed files' }
  $paths += @(git -C $root ls-files --others --exclude-standard)
  if ($LASTEXITCODE) { throw 'Cannot determine new files' }
  $Frontend = $paths.Count -gt 0 -and !($paths -notmatch '^(src/|tests/)')
  $Backend = $paths.Count -gt 0 -and !($paths -notmatch '^(src-tauri/|crates/)')
  $Full = !$Frontend -and !$Backend
}

Invoke-Check 'Source budget' $true { bun "$PSScriptRoot/source-budget.ts" }
if ($Test -or $FrontendTest) {
  Push-Location $root
  try {
    if (Test-Path -LiteralPath 'scripts/check-workspace.ts') {
      Invoke-Check 'Workspace dependencies' $true { bun scripts/check-workspace.ts }
    }
    if ($Test -and $Backend) {
      Invoke-Check "Rust filter: $Test" $true {
        cargo test --manifest-path src-tauri/Cargo.toml --workspace --locked $Test | Tee-Object -Variable lines
        if ($LASTEXITCODE) { throw 'Rust test failed' }
        if (!($lines -match '^test result: ok\. [1-9]')) { throw 'Filter ran no Rust tests' }
      }
    } elseif ($FrontendTest -and $Frontend) {
      Invoke-Check "Frontend file: $FrontendTest" $true {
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
    } else { throw 'Select -Backend with -Test or -Frontend with -FrontendTest' }
  } finally { Pop-Location }
  $results['Unfiltered checks'] = 'SKIP'
  foreach ($item in $results.Keys) { Write-Host "$($results[$item])  $item" }
  if ($results.Values -contains 'FAIL') { exit 1 }
  exit 0
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
  Invoke-Check 'TypeScript' (!$Backend) { bunx tsc --noEmit }
  Invoke-Check 'Frontend tests' (!$Backend) { bun test }
  Invoke-Check 'Rust check' (!$Frontend) { cargo check --manifest-path src-tauri/Cargo.toml --workspace --locked }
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
