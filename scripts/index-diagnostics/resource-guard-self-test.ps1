[CmdletBinding(DefaultParameterSetName = 'Test')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Test')][string]$EvidenceDirectory,
    [Parameter(Mandatory, ParameterSetName = 'Arithmetic')][switch]$ArithmeticOnly,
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
        Assert-Equal ([Console]::In.Read()) -1 'Descendant stdin'
        [Console]::WriteLine('descendant stdout')
        [Console]::Error.WriteLine('descendant stderr')
        exit 42
    }

    [Console]::WriteLine('root stdout')
    [Console]::Error.WriteLine('root stderr')
    Assert-Equal ([Console]::In.Read()) -1 'Root stdin'
    $info = [Diagnostics.ProcessStartInfo]::new([Environment]::ProcessPath)
    $info.CreateNoWindow = $true
    $info.UseShellExecute = $false
    # Redirect stdin so .NET explicitly supplies the inherited stdout and stderr handles
    # to the no-window process via STARTF_USESTDHANDLES.
    $info.RedirectStandardInput = $true
    foreach ($arg in @('-NoProfile', '-File', $PSCommandPath, '-Descendant')) {
        $info.ArgumentList.Add($arg)
    }
    $process = [Diagnostics.Process]::Start($info)
    try {
        $process.StandardInput.Close()
        $process.WaitForExit()
        Assert-Equal $process.ExitCode 42 'Descendant exit'
    } finally {
        $process.Dispose()
    }
    return
}

$before = @(0L, 100L) * 4
$atLimit = @(75L, 200L) * 4
$aboveLimit = @(74L, 200L) * 4
$busy = @(20L, 200L) * 4
Assert-Equal (Get-IndexDiagnosticLoad $before $atLimit 0).overloaded $false '25% boundary'
Assert-Equal (Get-IndexDiagnosticLoad $before $aboveLimit 0).overloaded $true '26% boundary'
Assert-Equal (Get-IndexDiagnosticLoad $before $busy 240).other_cpu_percent 20 'Job CPU subtraction'
$overAccounted = Get-IndexDiagnosticLoad $before $busy 330
Assert-Equal $overAccounted.diagnostic_other_cpu_percent 0 'Nonnegative diagnostic CPU load'
Assert-Equal $overAccounted.sample_trusted $false 'Job CPU above sampled busy time'
$idleOvershoot = Get-IndexDiagnosticLoad $before @(101L, 200L, 66L, 200L, 66L, 200L, 67L, 200L) 0
Assert-Equal $idleOvershoot.cpus[0].idle_overshoot_100ns 1 'Retained per-CPU idle overshoot'
Assert-Equal $idleOvershoot.cpus[0].diagnostic_busy_100ns 0 'Nonnegative per-CPU diagnostic busy time'
Assert-Equal $idleOvershoot.diagnostic_other_cpu_percent 25.25 'Idle overshoot cannot mask another CPU'
Assert-Equal $idleOvershoot.sample_trusted $false 'Idle overshoot cannot qualify a sample'
Assert-Equal $idleOvershoot.other_cpu_percent $null 'Untrusted CPU load cannot be reported as observed'
Assert-Equal (Get-IndexDiagnosticLoad $before $before 0).sample_trusted $false 'Nonadvancing CPU counters'
Assert-Equal (Get-IndexDiagnosticLoad $before $busy -1).sample_trusted $false 'Backwards Job CPU accounting'
'Load calculations passed.'
if ($ArithmeticOnly) { return }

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
