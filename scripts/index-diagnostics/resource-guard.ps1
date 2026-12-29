# Development-only guard for the synthetic index scenario and the guard's own self-test.
# The caller must supervise the PowerShell host with tether.
function Import-IndexDiagnosticResourceJob {
    if (-not ('Provemap.IndexDiagnostics.ResourceJob' -as [type])) {
        Add-Type -Path (Join-Path $PSScriptRoot 'resource-guard.cs') -ErrorAction Stop
    }
}

function Assert-IndexDiagnosticGuardedProcess {
    Import-IndexDiagnosticResourceJob
    [Provemap.IndexDiagnostics.ResourceJob]::AssertCurrentProcess()
}

function Get-IndexDiagnosticLoad {
    param([long[]]$Before, [long[]]$After, [long]$JobCpuTime100ns)

    [long]$capacity = 0
    [long]$idle = 0
    [long]$busy = 0
    $canEstimate = $true
    $overshoot = $false
    $cpus = @(for ($i = 0; $i -lt 8; $i += 2) {
        $elapsed = $After[$i + 1] - $Before[$i + 1]
        $idleDelta = $After[$i] - $Before[$i]
        $extraIdle = [Math]::Max(0L, $idleDelta - $elapsed)
        $busyDelta = $null
        if ($elapsed -le 0 -or $idleDelta -lt 0) {
            $canEstimate = $false
        } else {
            # PERF_100NSEC_TIMER_INV expresses busy time as elapsed minus idle.
            # Limit diagnostic idle to this CPU's capacity before summing across cores.
            $busyDelta = [Math]::Max(0L, $elapsed - $idleDelta)
            $busy += $busyDelta
            if ($extraIdle -gt 0) { $overshoot = $true }
        }
        $capacity += $elapsed
        $idle += $idleDelta
        [ordered]@{
            cpu = 6 + ($i -shr 1)
            elapsed_100ns = $elapsed
            idle_100ns = $idleDelta
            idle_overshoot_100ns = $extraIdle
            diagnostic_busy_100ns = $busyDelta
        }
    })
    $canEstimate = $canEstimate -and $JobCpuTime100ns -ge 0 -and $JobCpuTime100ns -le $capacity
    # Different Windows accounting clocks can disagree near their granularity. The
    # inverse timer publishes no error bound for this comparison with Job CPU time.
    $trusted = $canEstimate -and -not $overshoot -and $JobCpuTime100ns -le $busy
    $other = if ($canEstimate) { [Math]::Max(0L, $busy - $JobCpuTime100ns) } else { $null }
    $percent = if ($canEstimate) { 100.0 * $other / $capacity } else { $null }
    return [ordered]@{
        cpus = $cpus
        capacity_100ns = $capacity
        idle_100ns = $idle
        job_cpu_100ns = $JobCpuTime100ns
        sample_trusted = $trusted
        diagnostic_other_cpu_percent = $percent
        other_cpu_percent = if ($trusted) { $percent } else { $null }
        overloaded = if ($trusted) { 4 * $other -gt $capacity } else { $null }
    }
}

function Write-IndexDiagnosticResourceRecord {
    param([IO.StreamWriter]$Writer, [System.Collections.IDictionary]$Record)
    $Writer.WriteLine(($Record | ConvertTo-Json -Compress -Depth 5))
    $Writer.Flush()
}

function Read-IndexDiagnosticCpuSample {
    param($Job, [Diagnostics.Stopwatch]$Clock)
    return @{
        counters = $Job.ReadCpuIdle()
        elapsed_ticks = $Clock.ElapsedTicks
        utc = [DateTimeOffset]::UtcNow.ToString('o')
    }
}

function New-IndexDiagnosticLoadRecord {
    param($Before, $After, [long]$JobCpuTime100ns, [string]$Phase)
    $load = Get-IndexDiagnosticLoad $Before.counters $After.counters $JobCpuTime100ns
    $load.kind = 'load'
    $load.phase = $Phase
    $load.from_utc = $Before.utc
    $load.to_utc = $After.utc
    $load.from_monotonic_ticks = $Before.elapsed_ticks
    $load.to_monotonic_ticks = $After.elapsed_ticks
    return $load
}

function Stop-IndexDiagnosticJob {
    param($Job)
    [uint32]$active = 0
    $null = $Job.CpuTime([ref]$active)
    if ($active -eq 0) { return }
    $Job.Stop()
    $stopping = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 50
        $null = $Job.CpuTime([ref]$active)
    } while ($active -ne 0 -and $stopping.Elapsed.TotalSeconds -lt 5)
    if ($active -ne 0) { throw 'The job has not drained after termination.' }
}

function Invoke-IndexDiagnosticGuard {
    param(
        [Parameter(Mandatory)][string]$FilePath,
        [Parameter(Mandatory)][string[]]$ArgumentList,
        [Parameter(Mandatory)][string]$WorkingDirectory,
        [Parameter(Mandatory)][string]$StdoutPath,
        [Parameter(Mandatory)][string]$StderrPath,
        [Parameter(Mandatory)][string]$ResourcePath
    )

    $ErrorActionPreference = 'Stop'
    foreach ($path in @($FilePath, $WorkingDirectory, $StdoutPath, $StderrPath, $ResourcePath)) {
        if (-not [IO.Path]::IsPathFullyQualified($path)) {
            throw 'All guard paths must be fully qualified Windows paths.'
        }
    }
    if ([IO.Path]::GetFullPath($FilePath) -ine [Environment]::ProcessPath -or
        $ArgumentList.Length -lt 3 -or $ArgumentList[0] -cne '-NoProfile' -or $ArgumentList[1] -cne '-File' -or
        -not [IO.Path]::IsPathFullyQualified($ArgumentList[2])) {
        throw 'Expected this PowerShell executable and -NoProfile -File with an absolute scenario script.'
    }
    $script = [IO.Path]::GetFullPath($ArgumentList[2])
    $mode = if ($ArgumentList.Length -gt 3) { $ArgumentList[3] } else { '' }
    $scenario = $script -ieq (Join-Path $PSScriptRoot 'run-scenario.ps1') -and $mode -ceq '-Run'
    $selfTest = $script -ieq (Join-Path $PSScriptRoot 'resource-guard-self-test.ps1') -and
        $mode -ceq '-Child' -and $ArgumentList.Length -eq 4
    if (-not ($scenario -or $selfTest)) {
        throw 'Expected the repo-local synthetic scenario Run mode or resource guard Child mode.'
    }

    $fileStream = [IO.File]::Open($ResourcePath, 'CreateNew', 'Write', 'Read')
    try {
        $writer = [IO.StreamWriter]::new($fileStream)
        $job = $null
        $phase = 'preflight'
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $result = [ordered]@{
            kind = 'result'
            status = 'guard_error'
            exit_code = $null
            peak_job_commit_bytes = $null
        }
        try {
            Write-IndexDiagnosticResourceRecord $writer ([ordered]@{
                kind = 'start'
                schema = 'index-diagnostic-resource-2'
                started_utc = [DateTimeOffset]::UtcNow.ToString('o')
                logical_cpus = @(6, 7, 8, 9)
                job_commit_limit_bytes = 12GB
                min_available_physical_bytes_before_launch = 4GB
                other_cpu_limit_percent = 25
                preflight_seconds = 5
                periodic_seconds = 30
                cpu_source = 'PDH Processor Information raw idle time; subtract Win32 Job total user and kernel time'
                cpu_formula = 'PERF_100NSEC_TIMER_INV: https://learn.microsoft.com/en-us/windows/win32/wmisdk/monitoring-performance-data'
                cpu_scope = 'aggregate capacity across four logical CPUs'
                cpu_sample_policy = 'untrusted if counter time does not advance, idle is outside elapsed time, or Job CPU is outside sampled busy time'
                cadence_clock = 'Stopwatch monotonic elapsed time'
                monotonic_frequency_hz = [Diagnostics.Stopwatch]::Frequency
                physical_memory_source = 'GlobalMemoryStatusEx.ullAvailPhys'
                peak_job_commit_source = 'QueryInformationJobObject ExtendedLimitInformation.PeakJobMemoryUsed'
            })
            Import-IndexDiagnosticResourceJob
            $job = [Provemap.IndexDiagnostics.ResourceJob]::new()
            $before = Read-IndexDiagnosticCpuSample $job $clock
            Start-Sleep -Seconds 5
            $after = Read-IndexDiagnosticCpuSample $job $clock
            $load = New-IndexDiagnosticLoadRecord $before $after 0 $phase
            if ($load.overloaded) { $result.status = 'invalid_load' }
            try {
                $load.available_physical_bytes = [Provemap.IndexDiagnostics.ResourceJob]::FreePhysicalBytes()
            } finally {
                Write-IndexDiagnosticResourceRecord $writer $load
            }
            if (-not $load.sample_trusted) { throw 'The preflight CPU sample cannot establish outside load.' }
            if ($load.overloaded) {
                $result.status = 'invalid_load'
            } elseif ($load.available_physical_bytes -lt 4GB) {
                $result.status = 'insufficient_memory'
            } else {
                $phase = 'launch'
                $job.CreateSuspended($FilePath, $ArgumentList, $WorkingDirectory, $StdoutPath, $StderrPath)
                # Check again with the process still suspended so it cannot run on a bad start.
                $free = [Provemap.IndexDiagnostics.ResourceJob]::FreePhysicalBytes()
                Write-IndexDiagnosticResourceRecord $writer ([ordered]@{
                    kind = 'before_resume'
                    available_physical_bytes = $free
                })
                if ($free -lt 4GB) {
                    $result.status = 'insufficient_memory'
                } else {
                    $periodTicks = 30 * [Diagnostics.Stopwatch]::Frequency
                    $before = Read-IndexDiagnosticCpuSample $job $clock
                    [uint32]$active = 0
                    $cpuBefore = $job.CpuTime([ref]$active)
                    $job.Start()
                    $rootExited = $false
                    while ($true) {
                        if ($rootExited) {
                            Start-Sleep -Milliseconds 20
                        } else {
                            $rootExited = $job.RootExited(100)
                        }
                        $cpuAfter = $job.CpuTime([ref]$active)
                        if ($active -ne 0 -and $clock.ElapsedTicks - $before.elapsed_ticks -lt $periodTicks) { continue }
                        $phase = if ($active -eq 0) { 'end' } else { 'periodic' }
                        # Count only the job CPU bracketed inside the selected CPU samples.
                        $after = Read-IndexDiagnosticCpuSample $job $clock
                        $cpuNext = $job.CpuTime([ref]$active)
                        $load = New-IndexDiagnosticLoadRecord $before $after ($cpuAfter - $cpuBefore) $phase
                        if ($load.overloaded) { $result.status = 'invalid_load' }
                        try {
                            $load.available_physical_bytes = [Provemap.IndexDiagnostics.ResourceJob]::FreePhysicalBytes()
                        } finally {
                            Write-IndexDiagnosticResourceRecord $writer $load
                        }
                        if (-not $load.sample_trusted) { throw 'The CPU sample cannot establish outside load.' }
                        $before = $after
                        $cpuBefore = $cpuNext
                        if ($phase -eq 'end') { break }
                        if ($load.overloaded) {
                            Stop-IndexDiagnosticJob $job
                        }
                    }
                    $result.peak_job_commit_bytes = $job.PeakCommitBytes()
                    $result.exit_code = $job.ExitCode()
                    if ($result.status -ne 'invalid_load') {
                        $result.status = if ($result.exit_code -eq 0) { 'valid' } else { 'child_failed' }
                    }
                }
            }
        } catch {
            $result.error = $_.Exception.GetBaseException().Message
            if ($phase -in @('periodic', 'end')) { $result.failure_sample_phase = $phase }
            if ($null -ne $job -and $job.HasProcess) {
                try {
                    Stop-IndexDiagnosticJob $job
                    $result.peak_job_commit_bytes = $job.PeakCommitBytes()
                    $result.exit_code = $job.ExitCode()
                } catch {
                    $result.cleanup_error = $_.Exception.GetBaseException().Message
                }
            }
        } finally {
            if ($null -ne $job) { $job.Dispose() }
            $result.finished_utc = [DateTimeOffset]::UtcNow.ToString('o')
            Write-IndexDiagnosticResourceRecord $writer $result
            $writer.Dispose()
        }
        return $result
    } finally {
        $fileStream.Dispose()
    }
}
