#Requires -Version 7.4
[CmdletBinding(DefaultParameterSetName = 'SelfTest')]
param(
    [Parameter(Mandatory, ParameterSetName = 'SelfTest')][switch]$SelfTest,
    [Parameter(Mandatory, ParameterSetName = 'Freeze')][switch]$Freeze,
    [Parameter(Mandatory, ParameterSetName = 'Guarded')][switch]$Guarded,
    [Parameter(Mandatory, ParameterSetName = 'Run')][switch]$Run,
    [Parameter(Mandatory, ParameterSetName = 'Freeze')][string]$BuildProvenance,
    [Parameter(Mandatory, ParameterSetName = 'Freeze')][ValidatePattern('^[0-9a-f]{40}$')][string]$ReviewedSha,
    [Parameter(Mandatory, ParameterSetName = 'Freeze')]
    [Parameter(Mandatory, ParameterSetName = 'Guarded')]
    [Parameter(Mandatory, ParameterSetName = 'Run')][string]$EvidenceRoot,
    [Parameter(Mandatory, ParameterSetName = 'Guarded')]
    [Parameter(Mandatory, ParameterSetName = 'Run')][ValidatePattern('^[0-9a-f]{32}$')][string]$RunId,
    [Parameter(Mandatory, ParameterSetName = 'Guarded')]
    [Parameter(Mandatory, ParameterSetName = 'Run')][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$PlanSha256
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'oracle.ps1')
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$frequency = [Diagnostics.Stopwatch]::Frequency
$scenarioPath = Join-Path $PSScriptRoot 'scenario.json'
$scenario = Get-Content -LiteralPath $scenarioPath -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable
$projectRoot = (Get-Item -LiteralPath $PSScriptRoot).Parent.Parent.FullName
$notificationPaths = @('src/changing.rs', 'src/stable.rs')

function Write-NewText($Path, [string]$Text) {
    $file = [IO.FileStream]::new($Path, 'CreateNew', 'Write', 'Read')
    try { $file.Write($utf8.GetBytes($Text)) } finally { $file.Dispose() }
}

function Write-NewJson($Path, $Value) {
    Write-NewText $Path (ConvertTo-Json -InputObject $Value -Depth 40)
}

function Assert-PlainDirectory($Path) {
    $dir = [IO.DirectoryInfo]::new($Path)
    while ($null -ne $dir) {
        if (-not $dir.Exists -or $dir.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
            throw "Expected an existing plain directory at '$($dir.FullName)'"
        }
        $dir = $dir.Parent
    }
}

function New-PlainDirectory($Path) {
    Assert-PlainDirectory ([IO.Path]::GetDirectoryName($Path))
    if (Test-Path -LiteralPath $Path) { throw "Refused to reuse directory '$Path'" }
    $null = [IO.Directory]::CreateDirectory($Path)
    Assert-PlainDirectory $Path
}

function Get-Sha($Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash }

function Get-TextSha([string]$Text) { [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($utf8.GetBytes($Text))) }

function Get-Tick { [Diagnostics.Stopwatch]::GetTimestamp() }

function Get-Stamp {
    $tick = Get-Tick
    $utc = [DateTimeOffset]::UtcNow
    return @{tick = $tick; utc = $utc.ToString('o'); unix_ns = ($utc.UtcTicks - [DateTimeOffset]::UnixEpoch.UtcTicks) * [long]100}
}

function Get-RemainingMs([long]$Deadline) {
    $remaining = [math]::Floor(($Deadline - (Get-Tick)) * 1000.0 / $frequency)
    if ($remaining -le 0) { throw [TimeoutException]::new('Observation deadline reached') }
    return [int]$remaining
}

function Read-Json($Path) { Get-Content -LiteralPath $Path -Encoding utf8 -Raw | ConvertFrom-Json -AsHashtable }

function Get-Sources {
    $files = @('scenario.json', 'oracle.ps1', 'run-scenario.ps1', 'README.md', 'self-test.ps1',
        'resource-guard.ps1', 'resource-guard.cs', 'resource-guard-self-test.ps1')
    $sources = [ordered]@{}
    foreach ($name in $files) { $sources[$name] = Get-Sha (Join-Path $PSScriptRoot $name) }
    $example = 'crates/provemap-engine/examples/index_diagnostics_snapshot.rs'
    $sources[$example] = Get-Sha (Join-Path $projectRoot $example)
    return $sources
}

function Assert-Build($Build) {
    foreach ($key in 'base', 'candidate', 'snapshot') {
        $item = $Build[$key]
        if ($null -eq $item -or $item.commit -cnotmatch '^[0-9a-f]{40}$' -or
            -not [IO.Path]::IsPathFullyQualified($item.exe) -or $item.command.Length -eq 0 -or
            $item.sha256 -notmatch '^[0-9a-f]{64}$' -or (Get-Sha $item.exe) -ne $item.sha256) {
            throw "Missing or changed build provenance for $key"
        }
    }
    if ($Build.base.commit -cne '6b90a69164919708ab19fa61fb7a12e66469fed3' -or
        $Build.candidate.commit -cne $Build.snapshot.commit -or
        $Build.tools.cargo.Length -eq 0 -or $Build.tools.rustc.Length -eq 0 -or
        $Build.tools.git.Length -eq 0 -or $Build.tools.pwsh.Length -eq 0) {
        throw 'Missing tool versions or unexpected base/candidate build commits'
    }
}

function Get-StateFiles {
    if ($scenario.schema -ne 1 -or $scenario.files.Count -ne 3 -or
        -not $scenario.files.Contains('Cargo.toml') -or -not $scenario.files.Contains('src/lib.rs') -or
        -not $scenario.files.Contains('src/stable.rs') -or $scenario.edits.Count -ne 6 -or
        ($scenario.edits.operation -join ',') -cne 'new,edit,replace-save,delete,append,revert' -or
        (($scenario.edits.path | Select-Object -First 4) -cne 'src/changing.rs').Count -ne 0 -or
        (($scenario.edits.path | Select-Object -Last 2) -cne 'src/stable.rs').Count -ne 0) {
        throw 'Unexpected preflight fixture paths or operations'
    }
    $files = @{}
    foreach ($p in $scenario.files.Keys) { $files[$p] = $scenario.files[$p] }
    $states = [Collections.Generic.List[object]]::new()
    $states.Add(@{files = $files.Clone(); present = $scenario.initial_present})
    foreach ($edit in $scenario.edits) {
        $path = $edit.path
        switch -CaseSensitive ($edit.operation) {
            'new' { $files[$path] = $edit.text }
            'edit' { $files[$path] = $edit.text }
            'replace-save' { $files[$path] = $edit.text }
            'delete' { $files.Remove($path) }
            'append' { $files[$path] = $files[$path] + $edit.text }
            'revert' { $files[$path] = $scenario.files[$path] }
            default { throw 'Unknown fixture operation' }
        }
        $states.Add(@{files = $files.Clone(); present = $edit.present})
    }
    return $states.ToArray()
}

function Get-InputHashes($Files) {
    $hashes = [ordered]@{}
    foreach ($p in $Files.Keys | Sort-Object -CaseSensitive) { $hashes[$p] = Get-TextSha $Files[$p] }
    return $hashes
}

function Assert-Tree($Tree, $Files) {
    Assert-PlainDirectory $Tree
    $entries = @(Get-ChildItem -LiteralPath $Tree -Force -Recurse)
    foreach ($entry in $entries) {
        $rel = [IO.Path]::GetRelativePath($Tree, $entry.FullName).Replace('\', '/')
        if ($entry.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
            ($entry.PSIsContainer -and $rel -cne 'src') -or
            (-not $entry.PSIsContainer -and -not $Files.Contains($rel))) {
            throw "Unexpected fixture entry '$rel'"
        }
    }
    foreach ($relative in $Files.Keys) {
        if ((Get-Sha (Join-Path $Tree $relative)) -ne (Get-TextSha $Files[$relative])) {
            throw "Unexpected fixture bytes in '$relative'"
        }
    }
}

function Save-Edit($Edit) {
    $path = Join-Path $tree $Edit.path
    $mode = switch -CaseSensitive ($Edit.operation) {
        'new' { 'CreateNew' }
        'delete' { [IO.File]::Delete($path); break }
        'replace-save' {
            $tmp = Join-Path $scratch 'staged-replacement'
            Write-NewText $tmp $Edit.text
            [IO.File]::Replace($tmp, $path, [NullString]::Value)
            break
        }
        'append' { 'Append' }
        'edit' { 'Truncate' }
        'revert' { 'Truncate' }
    }
    if ($mode) {
        $text = if ($Edit.operation -ceq 'revert') { $scenario.files[$Edit.path] } else { $Edit.text }
        $stream = [IO.FileStream]::new($path, $mode, 'Write', 'Read')
        try { $stream.Write($utf8.GetBytes($text)) } finally { $stream.Dispose() }
    }
    return Get-Stamp
}

function New-State($Name) {
    $dir = Join-Path $scratch $Name
    New-PlainDirectory $dir
    foreach ($part in 'profile', 'home', 'local') { New-PlainDirectory (Join-Path $dir $part) }
    return $dir
}

function Start-Child($Executable, [string[]]$Arguments, $State, $LogStem, [bool]$Trace = $false) {
    $start = [Diagnostics.ProcessStartInfo]::new($Executable)
    $start.WorkingDirectory = $tree
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardInputEncoding = $utf8
    $start.StandardOutputEncoding = $utf8
    foreach ($arg in $Arguments) { $start.ArgumentList.Add($arg) }
    $start.Environment['USERPROFILE'] = Join-Path $State 'profile'
    $start.Environment['HOME'] = $start.Environment['USERPROFILE']
    $start.Environment['APPDATA'] = Join-Path $State 'local'
    $start.Environment['LOCALAPPDATA'] = $start.Environment['APPDATA']
    $start.Environment['PROVEMAP_HOME'] = Join-Path $State 'home'
    $start.Environment['PROVEMAP_STAGE1_SYNTHETIC'] = $RunId
    $null = $start.Environment.Remove('PROVEMAP_INDEX_DIAGNOSTICS')
    $null = $start.Environment.Remove('PROVEMAP_INDEX_DIAGNOSTICS_PATHS')
    if ($Trace) { $start.Environment['PROVEMAP_INDEX_DIAGNOSTICS'] = '1' }
    if ($Trace -and $Arguments[0] -ceq 'serve') {
        $start.Environment['PROVEMAP_INDEX_DIAGNOSTICS_PATHS'] = ConvertTo-Json -InputObject $notificationPaths -Compress
    }
    $stem = Join-Path $EvidenceRoot $LogStem
    $errPath = "$stem.stderr.log"
    $err = [IO.FileStream]::new($errPath, 'CreateNew', 'Write', 'ReadWrite', 1, $true)
    try {
        $process = [Diagnostics.Process]::Start($start)
    } catch {
        $err.Dispose()
        throw
    }
    $child = @{
        process = $process; stderr = $err; stderr_path = $errPath; stem = $stem
        err_copy = $process.StandardError.BaseStream.CopyToAsync($err); next = 0; stopped = $false
    }
    $children.Add($child)
    Write-NewJson "$stem.command.json" @{
        executable = $Executable; arguments = $Arguments; working_directory = $tree; state = $State
        pid = $process.Id; trace = $Trace; started = Get-Stamp
    }
    return $child
}

function Stop-Child($Child, [bool]$Graceful) {
    if ($Child.stopped) { return }
    $process = $Child.process
    $wasRunning = -not $process.HasExited
    $forced = $false
    if ($Graceful -and -not $process.HasExited) {
        $process.StandardInput.Close()
        $null = $process.WaitForExit(5000)
    }
    if (-not $process.HasExited) {
        $forced = $true
        $process.Kill($true)
    }
    if (-not $process.WaitForExit(5000)) { throw "Owned child $($process.Id) has not exited" }
    try {
        if (-not $Child.err_copy.Wait(5000)) { throw 'Stderr copy did not finish' }
    } finally { $Child.stderr.Dispose() }
    $Child.stopped = $true
    $Child.cleanup = @{pid = $process.Id; direct_exit = $process.ExitCode; forced = $forced; running_before_stop = $wasRunning}
    Write-NewJson "$($Child.stem).exit.json" $Child.cleanup
    $process.Dispose()
}

function Run-Child($Executable, $Arguments, $State, $LogStem, [long]$Deadline, [bool]$Trace = $false, [bool]$PlainText = $false) {
    $null = Get-RemainingMs $Deadline
    $child = Start-Child $Executable $Arguments $State $LogStem $Trace
    $outPath = "$($child.stem).stdout.log"
    $out = [IO.FileStream]::new($outPath, 'CreateNew', 'Write', 'Read')
    try {
        $child.process.StandardInput.Close()
        $copy = $child.process.StandardOutput.BaseStream.CopyToAsync($out)
        if (-not $child.process.WaitForExit((Get-RemainingMs $Deadline)) -or
            -not $copy.Wait((Get-RemainingMs $Deadline))) { throw [TimeoutException]::new("Process deadline reached for $LogStem") }
        $done = Get-Stamp
        $exit = $child.process.ExitCode
    } finally {
        try { Stop-Child $child $false } finally { $out.Dispose() }
    }
    if ($exit -ne 0) { throw "Process exit $exit for $LogStem" }
    if ((Get-Item -LiteralPath $outPath).Length -gt 256KB) { throw "Output exceeded 256 KiB for $LogStem" }
    $value = if ($PlainText) { [IO.File]::ReadAllText($outPath, $utf8).Replace("`r`n", "`n") } else { Read-Json $outPath }
    return @{value = $value; stamp = $done; evidence = [IO.Path]::GetFileName($outPath)}
}

function Send-Rpc($Child, $Message, [long]$Deadline) {
    $wire = ConvertTo-Json -InputObject $Message -Depth 20 -Compress
    [IO.File]::AppendAllText("$($Child.stem).requests.jsonl", "$wire`n", $utf8)
    if (-not $Child.process.StandardInput.WriteLineAsync($wire).Wait((Get-RemainingMs $Deadline)) -or
        -not $Child.process.StandardInput.FlushAsync().Wait((Get-RemainingMs $Deadline))) {
        throw [TimeoutException]::new('MCP request write exceeded its deadline')
    }
}

function Invoke-Rpc($Child, $Method, $Parameters, [long]$Deadline) {
    $Child.next += 1
    $requestId = $Child.next
    Send-Rpc $Child @{jsonrpc = '2.0'; id = $requestId; method = $Method; params = $Parameters} $Deadline
    while ($true) {
        if ($null -eq $Child.reader) { $Child.reader = $Child.process.StandardOutput.ReadLineAsync() }
        if (-not $Child.reader.Wait((Get-RemainingMs $Deadline))) { throw [TimeoutException]::new('MCP reply exceeded its deadline') }
        $stamp = Get-Stamp
        $line = $Child.reader.GetAwaiter().GetResult()
        $Child.reader = $null
        if ($null -eq $line) { throw 'MCP stream closed' }
        [IO.File]::AppendAllText("$($Child.stem).replies.jsonl", "$line`n", $utf8)
        $response = ConvertFrom-Json -InputObject $line -AsHashtable
        [IO.File]::AppendAllText("$($Child.stem).reply-times.jsonl",
            (ConvertTo-Json -InputObject @{id = $response.id; stamp = $stamp} -Compress) + "`n", $utf8)
        if ($response.id -ne $requestId) { continue }
        if ($response.error) { throw "MCP request $requestId returned a protocol error" }
        return @{result = $response.result; stamp = $stamp; request_id = $requestId}
    }
}

function Read-Trace($Child) {
    $stream = [IO.FileStream]::new($Child.stderr_path, 'Open', 'Read', 'ReadWrite')
    $reader = [IO.StreamReader]::new($stream, $utf8)
    try { $trace = $reader.ReadToEnd() } finally { $reader.Dispose() }
    foreach ($line in $trace -split "`n" | Select-Object -SkipLast 1) {
        $prefix = 'provemap-index-diagnostic '
        if ($line.StartsWith($prefix, [StringComparison]::Ordinal)) {
            $event = ConvertFrom-Json $line.Substring($prefix.Length) -AsHashtable
            if ($event.schema -eq 1 -and $event.pid -eq $Child.process.Id) { $event }
        }
    }
}

function Invoke-Snapshot($StateName, $Changed, $LogStem, [long]$Deadline) {
    Run-Child $build.snapshot.exe @($RunId, $StateName, $Changed) (Join-Path $scratch $StateName) $LogStem $Deadline
}

function Test-SaveState($Incremental, $Previous) {
    return $Incremental.db_epoch -ceq $Previous.db_epoch -and $Incremental.graph_version -gt $Previous.graph_version
}

function Get-McpSnapshot($Trace, $Request) {
    $call = @($Trace | Where-Object { $_.event -ceq 'mcp_call' -and $_.data.result.request_id -eq $Request.request_id })
    if ($call.Count -ne 1) { return $null }
    $query = @($Trace | Where-Object { $_.event -ceq 'mcp_query' -and $_.data.parent_id -eq $call[0].data.id })
    if ($query.Count -ne 1) { return $null }
    $identity = $query[0].data.result
    if (-not (Test-SameSnapshot $identity $identity) -or $identity.graph_version -ne $Request.version -or
        $identity.reached -ne $true -or $null -eq $identity.unconfirmed_paths -or $identity.unconfirmed_paths -ne 0) { return $null }
    return $identity
}

function Get-ObservedNotification($Trace, $Step) {
    if (-not $Step.t4_graph) { return $null }
    $commits = @($Trace | Where-Object {
        $_.event -ceq 'commit' -and (Test-SameSnapshot $_.data $Step.t4_graph)
    })
    if ($commits.Count -ne 1) { return $null }
    $attempts = @($Trace | Where-Object { $_.event -ceq 'attempt' -and $_.data.id -eq $commits[0].data.attempt_id })
    if ($attempts.Count -ne 1 -or $null -eq $attempts[0].data.parent_id) { return $null }
    $batches = @($Trace | Where-Object {
        $_.event -ceq 'watch_batch' -and $_.data.id -eq $attempts[0].data.parent_id
    })
    if ($batches.Count -ne 1) { return $null }
    $batch = $batches[0].data.result
    $index = [array]::IndexOf($notificationPaths, $Step.path)
    $targets = @($batch.targets | Where-Object target_index -EQ $index)
    if ($index -lt 0 -or $targets.Count -ne 1) { return $null }
    $target = $targets[0]
    $first = $target.first_notification_unix_ns
    if ($target.matched_notifications -lt 1 -or $batch.loss_notifications -ne 0 -or
        $null -eq $first -or $first -lt $Step.save_started.unix_ns -or
        $target.last_notification_unix_ns -gt $Step.t4.unix_ns -or $target.last_notification_unix_ns -lt $first) {
        return $null
    }
    return @{
        unix_ns = $first; batch_id = $batches[0].data.id; target_index = $index; matched_notifications = $target.matched_notifications
        before_save_complete = $first -lt $Step.t0.unix_ns
    }
}

function Get-Outcome($Failure, [bool]$CurrentObserved, [bool]$GuardValid) {
    if (-not $GuardValid) { return 'invalid_load' }
    if ($Failure -is [TimeoutException]) {
        if ($CurrentObserved) { return 'failed' }
        return 'timed_out'
    }
    if ($null -ne $Failure) { return 'failed' }
    return 'observed'
}

if ($SelfTest) {
    . (Join-Path $PSScriptRoot 'self-test.ps1')
    return
}

if (-not $IsWindows -or -not [IO.Path]::IsPathFullyQualified($EvidenceRoot)) {
    throw 'Use an absolute evidence directory on Windows'
}

$states = Get-StateFiles
if ($Freeze) {
    $build = Read-Json $BuildProvenance
    Assert-Build $build
    $head = git -C $projectRoot rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -cne $ReviewedSha -or $build.candidate.commit -cne $ReviewedSha) {
        throw 'Reviewed revision, checkout and candidate binaries must match'
    }
    $dirty = git -C $projectRoot status --porcelain --untracked-files=normal
    if ($LASTEXITCODE -ne 0 -or $dirty) { throw 'Freeze requires the reviewed clean checkout' }
    $RunId = [Guid]::NewGuid().ToString('N')
    $plan = [ordered]@{
        schema = 1; run_id = $RunId; reviewed_commit = $ReviewedSha; build = $build; adapter = Get-Sources; clock_frequency = $frequency
        platform = [Runtime.InteropServices.RuntimeInformation]::OSDescription
        architecture = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
        powershell = $PSVersionTable.PSVersion.ToString(); settings = 'isolated empty homes, product defaults'
        step_seconds = 120; poll_ms = 250; notification_paths = $notificationPaths; configuration = $scenario
        states = @(foreach ($state in $states) { Get-InputHashes $state.files })
    }
    New-PlainDirectory $EvidenceRoot
    $path = Join-Path $EvidenceRoot 'plan.json'
    Write-NewJson $path $plan
    ConvertTo-Json -InputObject @{run_id = $RunId; plan_sha256 = Get-Sha $path} -Compress
    return
}

$planPath = Join-Path $EvidenceRoot 'plan.json'
Assert-PlainDirectory $EvidenceRoot
if ((Get-Sha $planPath) -ne $PlanSha256) { throw 'Frozen plan has changed' }
$plan = Read-Json $planPath
$build = $plan.build
Assert-Build $build
if ($plan.run_id -cne $RunId -or $plan.schema -ne 1 -or $plan.reviewed_commit -cne $build.candidate.commit -or
    $plan.clock_frequency -ne $frequency -or
    $plan.platform -cne [Runtime.InteropServices.RuntimeInformation]::OSDescription -or
    $plan.architecture -cne [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString() -or
    $plan.powershell -cne $PSVersionTable.PSVersion.ToString() -or
    (ConvertTo-Json -InputObject (Get-Sources) -Compress) -cne (ConvertTo-Json -InputObject $plan.adapter -Compress)) {
    throw 'Frozen run identity, platform or adapter has changed'
}
. (Join-Path $PSScriptRoot 'resource-guard.ps1')
if ($Guarded) {
    $resourcePath = Join-Path $EvidenceRoot 'resource.jsonl'
    $observationsPath = Join-Path $EvidenceRoot 'observations.json'
    $resultPath = Join-Path $EvidenceRoot 'result.json'
    foreach ($path in $resourcePath, $observationsPath, $resultPath) {
        if (Test-Path -LiteralPath $path) { throw 'Use a fresh plan and evidence directory for each attempt' }
    }
    $resource = $null
    $observations = $null
    $guardError = $null
    $loadInvalid = $false
    try {
        $reported = Invoke-IndexDiagnosticGuard -FilePath ([Environment]::ProcessPath) -ArgumentList @(
            '-NoProfile', '-File', $PSCommandPath, '-Run', '-EvidenceRoot', $EvidenceRoot, '-RunId', $RunId, '-PlanSha256', $PlanSha256
        ) -WorkingDirectory $projectRoot -StdoutPath (Join-Path $EvidenceRoot 'driver.stdout.log') `
            -StderrPath (Join-Path $EvidenceRoot 'driver.stderr.log') -ResourcePath $resourcePath
        $records = @(Get-Content -LiteralPath $resourcePath -Encoding utf8 | ForEach-Object { ConvertFrom-Json $_ -AsHashtable })
        $loadInvalid = @($records | Where-Object { $_.kind -ceq 'load' -and $_.overloaded -eq $true }).Count -gt 0
        $last = $records[-1]
        if ($last.kind -cne 'result' -or $last.status -cne $reported.status -or $last.exit_code -ne $reported.exit_code) {
            throw 'Guard has no matching final on-disk result'
        }
        $resource = $last
        if (Test-Path -LiteralPath $observationsPath) {
            $observations = Read-Json $observationsPath
            if ($observations.run_id -cne $RunId -or $observations.plan_sha256 -ne $PlanSha256) {
                throw 'Driver observations belong to a different attempt'
            }
        }
    } catch {
        $guardError = $_.Exception.Message
    }
    $status = if ($loadInvalid -or $resource.status -ceq 'invalid_load') { 'invalid_load' }
        elseif ($guardError -or -not $resource) { 'guard_error' }
        elseif ($resource.status -ceq 'valid' -and $resource.exit_code -eq 0 -and $observations.status -ceq 'observed') { 'observed' }
        elseif ($resource.status -ceq 'valid') { 'failed' }
        else { $resource.status }
    $merged = @()
    $planned = @('initial') + @($scenario.edits | ForEach-Object operation)
    for ($i = 0; $i -lt $planned.Count; $i++) {
        $raw = if ($observations.steps) { $observations.steps[$i] } else { $null }
        $label = $i.ToString('00')
        if (-not $raw) {
            $receipt = Join-Path $EvidenceRoot "$label-result.json"
            if (Test-Path -LiteralPath $receipt) {
                try { $raw = Read-Json $receipt } catch { $guardError = "Unreadable partial step $label" }
            }
        }
        if ($raw) {
            $step = [ordered]@{}
            foreach ($key in $raw.Keys) { $step[$key] = $raw[$key] }
        } else {
            $step = @{step = $i; operation = $planned[$i]; status = 'not_attempted'; t0 = $null; t1 = $null; t2 = $null; t3 = $null; t4 = $null}
            $startPath = Join-Path $EvidenceRoot "$label-save-start.json"
            $savePath = Join-Path $EvidenceRoot "$label-save.json"
            if (Test-Path -LiteralPath $startPath) { $step.status = 'incomplete' }
            if (Test-Path -LiteralPath $savePath) {
                try { $step.t0 = (Read-Json $savePath).t0 } catch { $guardError = "Unreadable partial save $label" }
            }
        }
        $step.observation_status = $step.status
        if ($status -ceq 'invalid_load' -and $step.status -cne 'not_attempted') { $step.status = 'invalid_load' }
        $step.resource_valid = $resource.status -ceq 'valid' -and $status -cne 'invalid_load' -and -not $guardError
        $merged += $step
    }
    Write-NewJson $resultPath @{
        schema = 1; run_id = $RunId; plan_sha256 = $PlanSha256; status = $status; resource = $resource
        guard_error = $guardError; observation_failure = $observations.failure; steps = $merged
    }
    Get-Content -LiteralPath $resultPath -Raw
    if ($status -cne 'observed') { exit 1 }
    return
}
Assert-IndexDiagnosticGuardedProcess

$scratch = Join-Path ([IO.Path]::GetTempPath()) "provemap-index-diagnostics-$RunId"
$tree = Join-Path $scratch 'tree'
$children = [Collections.Generic.List[object]]::new()
$steps = [Collections.Generic.List[object]]::new()
$server = $null
$overallFailure = $null

try {
    New-PlainDirectory $scratch
    Write-NewText (Join-Path $scratch 'created') 'provemap-stage1-synthetic-v1'
    New-PlainDirectory $tree
    New-PlainDirectory (Join-Path $tree 'src')
    foreach ($relative in $states[0].files.Keys) { Write-NewText (Join-Path $tree $relative) $states[0].files[$relative] }
    Assert-Tree $tree $states[0].files
    $state = New-State 'candidate-incremental'
    $server = Start-Child $build.candidate.exe @('serve', '--root', $tree) $state 'candidate-serve' $true
    $deadline = (Get-Tick) + 120 * $frequency
    $hello = Invoke-Rpc $server 'initialize' @{
        protocolVersion = '2025-11-25'; capabilities = @{}; clientInfo = @{name = 'stage1-index-diagnostics'; version = '1'}
    } $deadline
    if (-not $hello.result.protocolVersion) { throw 'MCP did not accept initialization' }
    Send-Rpc $server @{jsonrpc = '2.0'; method = 'notifications/initialized'} $deadline
    $ready = @(Read-Trace $server | Where-Object event -CEQ 'watch_ready')
    while ($ready.Count -eq 0) {
        if ($server.process.HasExited) { throw 'MCP server exited before watch registration' }
        $null = Get-RemainingMs $deadline
        Start-Sleep -Milliseconds 250
        $ready = @(Read-Trace $server | Where-Object event -CEQ 'watch_ready')
    }
    Write-NewJson (Join-Path $EvidenceRoot 'watch-ready.json') $ready[0]
    $initial = Invoke-Snapshot 'candidate-incremental' '-' '00-incremental' $deadline
    $problems = @(Test-Snapshot $initial.value $scenario $states[0].files $states[0].present)
    if ($problems.Count -gt 0) { throw "Initial synthetic oracle failed: $($problems -join ', ')" }
    $previous = $initial.value

    for ($i = 0; $i -le $scenario.edits.Count; $i++) {
        $label = $i.ToString('00')
        $item = [ordered]@{
            step = $i; t0 = $null; t1 = $null; t2 = $null; t3 = $null; t4 = $null; issues = @()
            t2_status = 'unobservable'; incremental_vs_candidate_full = $null; candidate_full_vs_base_full = $null
            incremental_vs_base_full = $null
        }
        $steps.Add($item)
        $current = $states[$i]
        $changed = '-'
        $incremental = $initial.value
        $item.operation = 'initial'
        $item.status = if ($i -eq 0) { 'observed' } else { 'not_attempted' }
        if ($i -gt 0) {
            $edit = $scenario.edits[$i - 1]
            $changed = $edit.path
            $item.operation = $edit.operation
            $item.path = $changed
            try {
                Assert-Tree $tree $states[$i - 1].files
                $item.save_started = Get-Stamp
                Write-NewJson (Join-Path $EvidenceRoot "$label-save-start.json") @{save_started = $item.save_started; path = $changed}
                $item.t0 = Save-Edit $edit
                $deadline = $item.t0.tick + 120 * $frequency
                Write-NewJson (Join-Path $EvidenceRoot "$label-save.json") @{t0 = $item.t0; path = $changed}
                Assert-Tree $tree $current.files
            } catch {
                $item.status = 'failed'
                $item.error = $_.Exception.Message
                Write-NewJson (Join-Path $EvidenceRoot "$label-result.json") $item
                throw
            }
            $incremental = $null
            $confirmed = $null
            $hadCurrent = $false
            $hadUnboundMcp = $false
            $candidateMcp = [Collections.Generic.List[object]]::new()
            $matched = @{}
            $poll = 0
            try {
                do {
                    $poll++
                    foreach ($name in $edit.observe) {
                        $reply = Invoke-Rpc $server 'tools/call' @{name = 'explore'; arguments = @{
                            query = $name; view = 'users'; fresh_paths = @($changed); wait_ms = 0
                        }} $deadline
                        $content = @($reply.result.content)
                        if ($reply.result.isError -or $content.Count -ne 1 -or $content[0].type -cne 'text') { continue }
                        $text = $content[0].text
                        if ($text -cmatch '^explore [^\n]+  graph (\d+), current\n') {
                            $version = [long]$Matches[1]
                            if (Test-DefinitionAnswer $text $name $scenario.targets[$name] ($current.present -ccontains $name) $version) {
                                $candidateMcp.Add(@{name = $name; version = $version; stamp = $reply.stamp; request_id = $reply.request_id})
                            }
                        }
                    }
                    $trace = @(Read-Trace $server)
                    foreach ($reply in $candidateMcp) {
                        $identity = Get-McpSnapshot $trace $reply
                        if ($null -eq $identity) {
                            $hadUnboundMcp = $true
                            continue
                        }
                        if (-not (Test-SaveState $identity $previous)) { continue }
                        $key = "$($identity.db_epoch)/$($identity.graph_version)"
                        if (-not $matched.ContainsKey($key)) { $matched[$key] = @{} }
                        $pair = $matched[$key]
                        $earlier = $pair[$reply.name]
                        if ($null -eq $earlier -or $reply.stamp.tick -lt $earlier.stamp.tick) { $pair[$reply.name] = $reply }
                        if ($pair.Count -eq $edit.observe.Count) {
                            $last = $pair.Values | Sort-Object { $_.stamp.tick } | Select-Object -Last 1
                            if ($last.stamp.tick -le $deadline -and ($null -eq $item.t3 -or $last.stamp.tick -lt $item.t3.tick)) {
                                $item.t3 = $last.stamp
                                $item.mcp_observations = @($edit.observe | ForEach-Object { $pair[$_] })
                                $item.t3_graph = @{db_epoch = $identity.db_epoch; graph_version = $identity.graph_version}
                            }
                        }
                    }
                    $record = Invoke-Snapshot 'candidate-incremental' $changed "$label-poll-$poll" $deadline
                    $incremental = $record.value
                    if (Test-SaveState $incremental $previous) {
                        $hadCurrent = $hadCurrent -or ($incremental.completion.index_state -ceq 'ready' -and @($incremental.pending).Count -eq 0)
                        $item.issues = @(Test-Snapshot $incremental $scenario $current.files $current.present)
                        if ($null -eq $item.t4 -and $item.issues.Count -eq 0 -and $record.stamp.tick -le $deadline) {
                            $confirmed = $record.value
                            $item.t4 = $record.stamp
                            $item.t4_evidence = $record.evidence
                            $item.t4_graph = @{db_epoch = $incremental.db_epoch; graph_version = $incremental.graph_version}
                        }
                        if ($item.t4 -and $item.issues.Count -gt 0) {
                            $item.later_failure_evidence = $record.evidence
                            throw 'Snapshot no longer met the oracle after the first matching read'
                        }
                    }
                    if ($null -eq $item.t3 -or $null -eq $item.t4) {
                        Start-Sleep -Milliseconds ([math]::Min(250, (Get-RemainingMs $deadline)))
                    }
                } while ($null -eq $item.t3 -or $null -eq $item.t4)
                $item.status = 'observed'
            } catch {
                $item.status = Get-Outcome $_.Exception $hadCurrent $true
                $item.error = $_.Exception.Message
            }
            if ($confirmed) {
                $incremental = $confirmed
                $item.incremental_comparison_input = 'confirmed_t4'
            } else {
                $item.incremental_comparison_input = if ($incremental) { 'last_uncertified_snapshot' } else { 'unavailable' }
            }
            $item.t1 = Get-ObservedNotification @(Read-Trace $server) $item
            $item.t1_status = if ($item.t1) { 'observed' }
                elseif ($ready[0].data.selector_status -cne 'configured' -or $ready[0].data.target_count -ne $notificationPaths.Count) { 'unsupported' }
                else { 'unobservable' }
            $item.t3_status = if ($item.t3) { 'observed' } elseif ($hadUnboundMcp) { 'unobservable' } else { $item.status }
            $item.t4_status = if ($item.t4) { 'observed' } else { $item.status }
            foreach ($point in 't3', 't4') {
                $item["$point`_after_save_ms"] = if ($item[$point]) { ($item[$point].tick - $item.t0.tick) * 1000.0 / $frequency } else { $null }
            }
        }

        $full = @{}
        foreach ($lane in 'candidate', 'base') {
            $name = "$lane-full-$label"
            try {
                $state = New-State $name
                $limit = (Get-Tick) + 120 * $frequency
                $index = Run-Child $build[$lane].exe @('index', '--full', '--root', $tree) $state "$name-index" $limit ($lane -eq 'candidate')
                $snap = Invoke-Snapshot $name $changed "$name-snapshot" $limit
                $full[$lane] = $snap.value
                $issues = @(Test-Snapshot $snap.value $scenario $current.files $current.present)
                if (-not (Test-SameSnapshot $index.value $snap.value) -or $index.value.index_state -cne 'ready' -or
                    $index.value.pending.count -ne 0 -or $index.value.skipped.count -ne 0) { $issues += 'CLI status disagrees with pinned ready snapshot' }
                if ($lane -ceq 'base') {
                    foreach ($query in @($scenario.targets.Keys) + $scenario.caller.name) {
                        $view = if ($query -ceq $scenario.caller.name) { 'uses' } else { 'users' }
                        $answer = Run-Child $build.base.exe @('explore', $query, '--view', $view, '--root', $tree) `
                            $state "$name-answer-$query" $limit $false $true
                        if ($answer.value -cne $snap.value.snapshot.answers[$query].text) {
                            $issues += "base executable answer differs from the pinned reader for $query"
                        }
                    }
                }
                $item["$lane`_full"] = @{status = if ($issues.Count -eq 0) { 'observed' } else { 'failed' }; issues = $issues}
            } catch {
                $item["$lane`_full"] = @{status = Get-Outcome $_.Exception $false $true; error = $_.Exception.Message}
            }
        }
        if ($null -ne $incremental -and $null -ne $full.candidate) {
            $item.incremental_vs_candidate_full = @(Compare-Snapshot $incremental $full.candidate $scenario)
        }
        if ($null -ne $full.candidate -and $null -ne $full.base) {
            $item.candidate_full_vs_base_full = @(Compare-Snapshot $full.candidate $full.base $scenario)
        }
        if ($null -ne $incremental -and $null -ne $full.base) {
            $item.incremental_vs_base_full = @(Compare-Snapshot $incremental $full.base $scenario)
        }
        if ($null -ne $incremental -and $incremental.db_epoch -ceq $previous.db_epoch -and
            $incremental.graph_version -ge $previous.graph_version) { $previous = $incremental }
        Assert-Tree $tree $current.files
        Write-NewJson (Join-Path $EvidenceRoot "$label-result.json") $item
    }
} catch {
    $overallFailure = $_.Exception.Message
} finally {
    foreach ($child in $children) {
        try { Stop-Child $child ($child -eq $server) } catch { $overallFailure = $_.Exception.Message }
    }
    if ($server -and (-not $server.cleanup.running_before_stop -or $server.cleanup.forced -or $server.cleanup.direct_exit -ne 0)) {
        $overallFailure = @($overallFailure, 'MCP server did not exit cleanly after serving') | Where-Object { $_ } | Join-String -Separator ' | '
    }
}

$planned = @('initial') + @($scenario.edits | ForEach-Object operation)
for ($i = $steps.Count; $i -lt $planned.Count; $i++) {
    $steps.Add(@{step = $i; operation = $planned[$i]; status = 'not_attempted'; t0 = $null; t1 = $null; t2 = $null; t3 = $null; t4 = $null})
}
$broken = @($steps | Where-Object { $_.status -ne 'observed' -or $_.candidate_full.status -ne 'observed' -or
    $_.base_full.status -ne 'observed' -or $_.issues.Count -gt 0 -or $null -eq $_.incremental_vs_candidate_full -or
    $null -eq $_.candidate_full_vs_base_full -or $null -eq $_.incremental_vs_base_full -or
    $_.incremental_vs_candidate_full.Count -gt 0 -or $_.candidate_full_vs_base_full.Count -gt 0 -or
    $_.incremental_vs_base_full.Count -gt 0 }).Count -gt 0
Write-NewJson (Join-Path $EvidenceRoot 'observations.json') @{
    schema = 1; run_id = $RunId; plan_sha256 = $PlanSha256; steps = $steps; failure = $overallFailure
    scratch = $scratch; elapsed_clock_frequency = $frequency
    status = if ($overallFailure -or $broken) { 'failed' } else { 'observed' }
}
if ($overallFailure -or $broken) { exit 1 }
