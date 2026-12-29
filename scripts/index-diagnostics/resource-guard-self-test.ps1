[CmdletBinding(DefaultParameterSetName = 'Test')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Test')][string]$EvidenceDirectory,
    [Parameter(Mandatory, ParameterSetName = 'Child')][switch]$Child,
    [Parameter(Mandatory, ParameterSetName = 'Descendant')][switch]$Descendant
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding

function Assert-Equal($Actual, $Expected, [string]$Check) {
    if ($Actual -cne $Expected) { throw "$Check expected '$Expected', got '$Actual'." }
}

. (Join-Path $PSScriptRoot 'resource-guard.ps1')

if ($Child -or $Descendant) {
    Assert-IndexDiagnosticGuardedProcess
    if ($Descendant) {
        Start-Sleep -Milliseconds 450
        [Console]::WriteLine('descendant stdout')
        [Console]::Error.WriteLine('descendant stderr')
        return
    }

    [Console]::WriteLine('root stdout')
    [Console]::Error.WriteLine('root stderr')
    Assert-Equal ([Console]::In.Read()) -1 'Root stdin'
    $info = [Diagnostics.ProcessStartInfo]::new([Environment]::ProcessPath)
    $info.CreateNoWindow = $true
    $info.UseShellExecute = $false
    foreach ($arg in @('-NoProfile', '-File', $PSCommandPath, '-Descendant')) {
        $info.ArgumentList.Add($arg)
    }
    [Diagnostics.Process]::Start($info).Dispose()
    return
}

$before = @(0L, 100L) * 4
$atLimit = @(75L, 200L) * 4
$aboveLimit = @(74L, 200L) * 4
$busy = @(20L, 200L) * 4
Assert-Equal (Get-IndexDiagnosticLoad $before $atLimit 0).overloaded $false '25% boundary'
Assert-Equal (Get-IndexDiagnosticLoad $before $aboveLimit 0).overloaded $true '26% boundary'
Assert-Equal (Get-IndexDiagnosticLoad $before $busy 240).other_cpu_percent 20 'Job CPU subtraction'
Assert-Equal (Get-IndexDiagnosticLoad $before $busy 330).other_cpu_percent 0 'Counter rounding below zero'
$rejected = $false
try { Get-IndexDiagnosticLoad $before $before 0 | Out-Null } catch { $rejected = $true }
Assert-Equal $rejected $true 'Nonadvancing CPU counters'
'Load calculations passed.'

if (-not [IO.Path]::IsPathFullyQualified($EvidenceDirectory)) { throw 'Expected an absolute evidence directory.' }
$arguments = @{
    FilePath = [Environment]::ProcessPath
    ArgumentList = @('-NoProfile', '-File', $PSCommandPath, '-Child')
    WorkingDirectory = $EvidenceDirectory
    StdoutPath = Join-Path $EvidenceDirectory 'child stdout.log'
    StderrPath = Join-Path $EvidenceDirectory 'child stderr.log'
    ResourcePath = Join-Path $EvidenceDirectory 'resource.jsonl'
}
$result = Invoke-IndexDiagnosticGuard @arguments
'Guard result ' + ($result | ConvertTo-Json -Compress)
Assert-Equal $result.status 'valid' 'Guard status'
Assert-Equal $result.exit_code 0 'Child exit'
if ($result.peak_job_commit_bytes -le 0 -or $result.peak_job_commit_bytes -gt 12GB) {
    throw 'Peak job commit must be positive and within the configured cap.'
}
$stdout = (Get-Content -LiteralPath $arguments.StdoutPath) -join ','
$stderr = (Get-Content -LiteralPath $arguments.StderrPath) -join ','
Assert-Equal $stdout 'root stdout,descendant stdout' 'Redirected stdout'
Assert-Equal $stderr 'root stderr,descendant stderr' 'Redirected stderr'
$records = Get-Content -LiteralPath $arguments.ResourcePath | ForEach-Object { ConvertFrom-Json -InputObject $_ }
$phases = ($records | Where-Object kind -eq 'load' | ForEach-Object phase) -join ','
Assert-Equal $phases 'preflight,end' 'Short-run final sample'
$memorySamples = @($records | Where-Object { $_.kind -eq 'load' -and $_.available_physical_bytes -gt 0 })
Assert-Equal $memorySamples.Count 2 'Preflight and end physical-memory readings'
Assert-Equal $records[-1].kind 'result' 'Final evidence record'
$rejected = $false
try { Invoke-IndexDiagnosticGuard @arguments | Out-Null } catch { $rejected = $true }
Assert-Equal $rejected $true 'Existing evidence cannot be overwritten'
'Windows job and stream self-test passed.'
