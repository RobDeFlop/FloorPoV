# Synthetic Windows workload only. No desktop, game or loopback audio is opened.
param(
  [ValidateSet('quick', 'pulls', 'encounter', 'transitions', 'last-black', 'all', 'clocked-app',
               'prototype', 'prototype-edges', 'prototype-long', 'prototype-load', 'prototype-faults')]
  [string]$Scenario = 'quick',
  [switch]$Clocked,
  [string]$CandidatePath,
  [string]$CandidateSha256
)
$ErrorActionPreference = 'Stop'

$useClock = $Clocked -or $Scenario -like 'prototype*' -or $Scenario -eq 'clocked-app'
if ($Scenario -eq 'clocked-app' -and ($CandidatePath -or $CandidateSha256)) {
  throw 'The command check uses the installed trial FFmpeg. Run scripts/fetch-ffmpeg.ps1 -Clocked.'
}
if ($useClock) {
  $pin = Get-Content (Join-Path $PSScriptRoot '../build/ffmpeg-clocked.json') -Raw | ConvertFrom-Json
  $expected = $pin.platforms.'win-x64'.binarySha256
  if ($CandidatePath -or $CandidateSha256) {
    if (!$CandidatePath -or $CandidateSha256 -ne $expected) { throw 'Clocked recording requires the pinned trial build.' }
    $ffmpeg = (Resolve-Path -LiteralPath $CandidatePath).ProviderPath
  } else {
    $ffmpeg = Join-Path $env:LOCALAPPDATA 'FloorPoV/recording-trial/ffmpeg.exe'
  }
  Write-Host 'Recorder: clocked'
} elseif ($CandidatePath -or $CandidateSha256) {
  if (!$CandidatePath -or $CandidateSha256 -notmatch '^[0-9a-f]{64}$') {
    throw 'Supply both the path to the candidate ffmpeg.exe and its expected SHA-256.'
  }
  $ffmpeg = (Resolve-Path -LiteralPath $CandidatePath).ProviderPath
  $expected = $CandidateSha256
} else {
  $ffmpeg = Join-Path $PSScriptRoot '../src-tauri/bin/ffmpeg.exe'
  $pin = Get-Content (Join-Path $PSScriptRoot '../build/ffmpeg.json') -Raw | ConvertFrom-Json
  $expected = $pin.platforms.'win-x64'.binarySha256
}
if ((Get-FileHash -LiteralPath $ffmpeg -Algorithm SHA256).Hash -ne $expected) {
  throw 'FFmpeg checksum mismatch. Check the candidate or run bun run prepare:ffmpeg for the pinned build.'
}
Write-Host "FFmpeg SHA-256: $expected"

function Measure-RecorderGpu([Diagnostics.Process]$Recorder) {
  # The renderer runs in a separate PowerShell process. Count only the recorder
  # and its FFmpeg children, not the renderer or other apps on the adapter.
  $totals = @{ copy = 0.0; '3d' = 0.0; videoencode = 0.0 }
  $counts = @{ copy = 0; '3d' = 0; videoencode = 0 }
  while (!$Recorder.HasExited) {
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($Recorder.Id) AND Name='ffmpeg.exe'" | ForEach-Object ProcessId)
    if (!$children.Count) { Start-Sleep -Milliseconds 250; continue }
    $ids = $children + $Recorder.Id
    $sample = Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction SilentlyContinue
    if (!$sample) { Write-Warning 'GPU counters unavailable'; break }
    $values = @{}
    foreach ($counter in $sample.CounterSamples) {
      if ($counter.InstanceName -match '^pid_(\d+)_.*_engtype_(copy|3d|videoencode)$' -and
          $ids -contains [int]$Matches[1] -and $counter.Status -in 0,1) {
        $values[$Matches[2]] += $counter.CookedValue
      }
    }
    foreach ($key in $values.Keys) {
      $totals[$key] += $values[$key]
      $counts[$key]++
    }
  }
  foreach ($key in $totals.Keys) {
    if ($counts[$key]) {
      Write-Host ('gpu_engine={0} mean_pct={1:F3} samples={2}' -f $key, ($totals[$key] / $counts[$key]), $counts[$key])
    } else { Write-Warning "No $key samples" }
  }
}

$load = $null
Push-Location (Join-Path $PSScriptRoot '../src-tauri')
try {
  $binary = cargo test --locked -p FloorPoV --lib --no-run --message-format=json-render-diagnostics |
    ForEach-Object { ConvertFrom-Json $_ } | Where-Object { $_.executable -and $_.profile.test } |
    ForEach-Object executable
  if ($LASTEXITCODE -ne 0 -or @($binary).Count -ne 1) { throw 'Cannot find the Rust test executable' }
  $cases = @{
    quick = @('controlled_window_minimize_and_restore', 'controlled_window_motion_and_overlay',
              'controlled_window_software_black_first_then_restore', 'qualification_sync',
              'qualification_close_and_reopen')
    'last-black' = @('qualification_stop_minimized_baseline', 'qualification_stop_minimized_software',
                     'qualification_stop_minimized_direct', 'qualification_stop_minimized')
    'clocked-app' = @('clocked_app_commands')
    prototype = @('clocked_baseline', 'clocked_software', 'clocked_direct', 'clocked_direct2x')
    'prototype-edges' = @('clocked_reordered_frames', 'clocked_immediate', 'clocked_immediate_cpu',
                          'clocked_immediate_direct', 'clocked_immediate_2x', 'clocked_switching',
                          'clocked_switching_cpu', 'clocked_switching_direct', 'clocked_switching_2x',
                          'clocked_repeated', 'clocked_repeated_cpu', 'clocked_repeated_direct',
                          'clocked_repeated_2x')
    'prototype-long' = @('clocked_long')
    'prototype-faults' = @('clocked_missing_audio', 'clocked_disconnect', 'clocked_aac_crash',
                           'clocked_video_crash', 'clocked_process_crash')
    'prototype-load' = @('clocked_immediate_cpu', 'clocked_immediate_direct', 'clocked_immediate',
                         'clocked_immediate_2x', 'clocked_repeated_cpu', 'clocked_repeated_direct',
                         'clocked_repeated', 'clocked_repeated_2x')
    pulls = @('qualification_pulls')
    encounter = @('qualification_encounter')
    transitions = @('qualification_transitions')
  }
  $cases.all = $cases.quick + $cases.transitions + $cases.encounter + $cases.pulls + $cases.'last-black'
  $tests = & $binary --list --ignored
  $failed = @()
  if ($Scenario -eq 'prototype-load') {
    # Keep the competing synthetic encodes outside the recorder job and cap both outputs.
    $argsLoad = '-nostdin -v error -nostats -progress pipe:1 -re -f lavfi -i testsrc2=s=1920x1080:r=60 ' +
                '-t 180 -map 0:v -c:v h264_nvenc -preset p3 -f null - ' +
                '-t 180 -map 0:v -c:v libx264 -preset veryfast -threads 4 -f null -'
    $info = [Diagnostics.ProcessStartInfo]::new($ffmpeg, $argsLoad)
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    $load = [Diagnostics.Process]::Start($info)
    $progress = $load.StandardOutput.ReadToEndAsync()
    Start-Sleep -Seconds 2
  }
  foreach ($case in $cases[$Scenario]) {
    if ($load -and $load.HasExited) { throw 'Synthetic load stopped early' }
    $matched = @($tests | Where-Object { $_.EndsWith("::${case}: test") })
    if ($matched.Count -ne 1) { throw "Missing or ambiguous test: $case" }
    $name = $matched[0] -replace ': test$', ''
    $start = [Diagnostics.ProcessStartInfo]::new($binary, "--exact $name --ignored --nocapture --test-threads=1")
    $start.UseShellExecute = $false
    $start.EnvironmentVariables['FLOORPOV_TEST_FFMPEG'] = $ffmpeg
    if ($useClock) {
      $start.EnvironmentVariables['FLOORPOV_RECORDER'] = 'clocked'
      $start.EnvironmentVariables['FLOORPOV_TEST_CLOCKED'] = '1'
    } else {
      $start.EnvironmentVariables.Remove('FLOORPOV_RECORDER')
      $start.EnvironmentVariables.Remove('FLOORPOV_TEST_CLOCKED')
    }
    $start.WorkingDirectory = $PWD.Path
    $run = [Diagnostics.Process]::Start($start)
    try {
      try { Measure-RecorderGpu $run } catch { Write-Warning "GPU sampling unavailable: $_" }
      $run.WaitForExit()
      if ($run.ExitCode -ne 0) {
        if ($Scenario -ne 'last-black' -and $Scenario -notlike 'prototype*') {
          throw "$case failed (exit $($run.ExitCode))"
        }
        $failed += $case
      }
    } finally { $run.Dispose() }
  }
  if ($load) {
    if ($load.HasExited) { throw 'Synthetic load stopped early' }
    $load.Kill()
    $load.WaitForExit()
    $frames = [regex]::Matches($progress.Result, '(?m)^frame=(\d+)')
    if (!$frames.Count) { throw 'No synthetic load samples' }
    $count = [int]$frames[$frames.Count - 1].Groups[1].Value
    if ($count -lt 30 * $elapsed.Elapsed.TotalSeconds) { throw 'No sustained synthetic load' }
    Write-Host "Competing 1080p encodes: frames=$count seconds=$($elapsed.Elapsed.TotalSeconds)"
  }
  if ($failed.Count) { throw "Recording qualification failed: $($failed -join ', ')" }
} finally {
  Pop-Location
  if ($load) {
    if (!$load.HasExited) { $load.Kill(); $load.WaitForExit() }
    $load.Dispose()
  }
}
