[CmdletBinding(DefaultParameterSetName = 'Default')]
param(
  [Parameter(ParameterSetName = 'Frontend')][switch]$Frontend,
  [Parameter(ParameterSetName = 'Backend')][switch]$Backend,
  [Parameter(ParameterSetName = 'Full')][switch]$Full,
  [Parameter(ParameterSetName = 'Changed')][switch]$Changed,
  [Parameter(ParameterSetName = 'Changed')][ValidatePattern('^(HEAD|[a-fA-F0-9]{7,40})$')][string]$Since = 'HEAD',
  [Parameter(ParameterSetName = 'Backend')][ValidatePattern('^[a-zA-Z0-9_-]+$')][string[]]$Package,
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
$manifest = Join-Path $root 'src-tauri/Cargo.toml'
$rustScope = @('--workspace')
if ($Package -or ($Changed -and $Backend)) {
  $metadata = cargo metadata --manifest-path $manifest --no-deps --format-version 1 --locked
  if ($LASTEXITCODE) { throw 'Cannot determine Cargo packages' }
  $members = ($metadata | ConvertFrom-Json).packages
  if ($Package) {
    foreach ($name in $Package) {
      if ($name -cnotin $members.name) { throw "Unknown workspace package: $name" }
    }
  } else {
    # Never narrow a change that includes a path outside the known package roots.
    $owners = foreach ($path in $paths) {
      $fullPath = [IO.Path]::GetFullPath((Join-Path $root $path))
      $owner = $members | Where-Object {
        $fullPath.StartsWith((Split-Path $_.manifest_path) + [IO.Path]::DirectorySeparatorChar)
      } | Sort-Object { $_.manifest_path.Length } -Descending | Select-Object -First 1
      if ($owner) { $owner.name }
    }
    if (@($owners).Count -eq $paths.Count) { $Package = @($owners | Sort-Object -Unique) }
  }
  if ($Package) {
    $rustScope = foreach ($name in $Package) { '-p'; $name }
    Write-Host "Rust packages: $($Package -join ', ')"
  }
}
if ($Test -or $FrontendTest -or $Package) {
  Push-Location $root
  try {
    if (Test-Path -LiteralPath 'scripts/check-workspace.ts') {
      Invoke-Check 'Workspace dependencies' $true { bun scripts/check-workspace.ts }
    }
    if ($Package -and !$Test) {
      Invoke-Check 'Rust check' $true { cargo check --manifest-path $manifest @rustScope --locked }
      Invoke-Check 'Rust formatting' $true { cargo fmt --manifest-path $manifest @rustScope --check }
      Invoke-Check 'Clippy' $true { cargo clippy --manifest-path $manifest @rustScope --all-targets --locked -- -D warnings }
      Invoke-Check 'Rust tests' $true { cargo test --manifest-path $manifest @rustScope --locked }
    } elseif ($Test -and $Backend) {
      Invoke-Check "Rust filter: $Test" $true {
        cargo test --manifest-path $manifest @rustScope --locked $Test | Tee-Object -Variable lines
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
  Invoke-Check 'Workspace dependencies' $true { bun scripts/check-workspace.ts }
  Invoke-Check 'TypeScript' (!$Backend) { bunx tsc --noEmit }
  Invoke-Check 'Frontend tests' (!$Backend) { bun test }
  Invoke-Check 'Rust check' (!$Frontend) { cargo check --manifest-path src-tauri/Cargo.toml --workspace --locked }
  Invoke-Check 'Frontend build' $Full { bun run build }
  Invoke-Check 'Rust formatting' (!$Frontend) { cargo fmt --all --check }
  Invoke-Check 'Clippy' (!$Frontend) { cargo clippy --workspace --all-targets --locked -- -D warnings }
  Invoke-Check 'Rust tests' (!$Frontend) { cargo test --workspace --locked }
} finally {
  Pop-Location
}

$results['Live recording and hardware qualification (opt-in)'] = 'SKIP'
foreach ($name in $results.Keys) {
  Write-Host "$($results[$name])  $name"
}
if ($results.Values -contains 'FAIL') { exit 1 }
