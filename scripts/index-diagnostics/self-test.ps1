# Canned parser inputs and a local temporary file to test executable sharing rules.

function Assert-Oracle([bool]$Expected, $Case) {
    if (-not $Expected) { throw "Oracle self-test failed: $Case" }
}

$states = Get-StateFiles
Assert-Oracle ($states.Count -eq 7) 'six edits plus initial state'
Assert-Oracle ((Get-TextSha $states[0].files['src/stable.rs']) -ceq (Get-TextSha $states[6].files['src/stable.rs'])) 'exact revert'
Assert-Oracle (-not $states[4].files.Contains('src/changing.rs')) 'deletion'

$case = $states[1]
$caller = $scenario.caller
$callerPath = '"src/lib.rs"'
$dump = [Collections.Generic.List[string]]::new()
foreach ($path in $case.files.Keys) { $dump.Add("file`t`"$path`"`tnull`t`"utf8`"`t`"ok`"`t[]`t`"rust`"") }
$callerNameRange = Get-NameRange $case.files[$caller.path] $caller.line $caller.name
$callerItemStart = $case.files[$caller.path].IndexOf('pub fn sample_caller', [StringComparison]::Ordinal)
$callerItemEnd = $case.files[$caller.path].Length - 1
$dump.Add("symbol`t$callerPath`t`"fn`"`t`"sample_caller`"`t0`t`"sample_caller`"`t$callerNameRange`t$callerItemStart..$callerItemEnd")
$answers = @{}
$rows = [Collections.Generic.List[string]]::new()
foreach ($name in $scenario.targets.Keys) {
    $target = $scenario.targets[$name]
    $path = "`"$($target.path)`""
    $definition = "$path`t`"fn`"`t`"$name`"`t0`t`"$name`""
    $edgeStart = Get-NameRange $case.files[$caller.path] $target.caller_line $name
    $dump.Add("site`t$callerPath`t$edgeStart`t`"call`"`t`"$name`"")
    $head = "explore $name view=users  graph 2, current`n"
    if ($case.present -ccontains $name) {
        $defStart = Get-NameRange $case.files[$target.path] $target.line $name
        $dump.Add("symbol`t$definition`t$defStart")
        $dump.Add("edge`t$callerPath`t$edgeStart`t`"call`"`t`"calls`"`t`"resolved`"`tnull`t`"rust.path`"`tnull`t[[$path,`"fn`",`"$name`",0]]")
        $answers[$name] = @{outcome = 'Answered'; text = "$head$name  fn  $($target.path):$($target.line)`ncomplete by name`n"}
        $rows.Add("  $name  $($target.caller_line)  exact  ->$($target.path):$($target.line)")
    } else {
        $dump.Add("edge`t$callerPath`t$edgeStart`t`"call`"`t`"calls`"`t`"unresolved`"`t`"no_such_target`"`t`"rust.path`"`tnull`t[]")
        $answers[$name] = @{outcome = 'Answered'; text = "${head}no definition of $name; lines that contain it:`n"}
        $rows.Add("  $name  $($target.caller_line)  text, target not found  ->-")
    }
}
$answers[$caller.name] = @{outcome = 'Answered'; text = "explore sample_caller view=uses  graph 2, current`nsample_caller  fn  src/lib.rs:4`nsrc/lib.rs`n$($rows -join "`n")`n"}
$sample = @{
    schema = 1; db_epoch = 'epoch-a'; graph_version = 2; discovery_pending = $false; pending = @(); fresh_skipped = @()
    completion = @{
        index_state = 'ready'; full_sweep_seen = $true; discovery_pending = $false; queued = @(); failed_inputs = @{}
        rehash_owed = $null; retryable_parses = @()
    }
    snapshot = @{
        dump = $dump -join "`n"; answers = $answers; skipped = @(); startup = $false; tracked_unknown = $false
        status = @{
            index_state = 'ready'; files = 4; languages = @(@{language = 'rust'; files = 4; tier = 2}); parse_status = @{}
            partitions = @{rust = 2}
            edge_counts = @{resolved = 2; candidate = 0; unresolved = 3}
        }
    }
}

Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present).Count -eq 0) 'complete valid evidence'
$wrongEpoch = @{db_epoch = 'epoch-b'; graph_version = 2}
$wrongVersion = @{db_epoch = 'epoch-a'; graph_version = 3}
Assert-Oracle (-not (Test-SameSnapshot $sample $wrongEpoch)) 'reject mixed epoch'
Assert-Oracle (-not (Test-SameSnapshot $sample $wrongVersion)) 'reject mixed version'
Assert-Oracle ((Get-Outcome $null $true $false) -ceq 'invalid_load') 'reject load invalidation'
Assert-Oracle ((Get-Outcome ([TimeoutException]::new()) $false $true) -ceq 'timed_out') 'unobserved timeout'
Assert-Oracle ((Get-Outcome ([TimeoutException]::new()) $true $true) -ceq 'failed') 'wrong completed snapshot at deadline'
Assert-Oracle ((Get-AggregateOutcome 'observed' $true) -ceq 'partial') 'complete observations with incomplete attribution'
Assert-Oracle ((Get-AggregateOutcome 'failed' $true) -ceq 'failed') 'partial attribution keeps answer failure'

$status = $sample.snapshot.status
$missingStatus = 'pinned status is missing or disagrees with fixture files, parse state or edge counts'
$sample.snapshot.status = @{}
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains $missingStatus) 'reject empty pinned status'
$sample.snapshot.status = $status
$status.files = 3
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains $missingStatus) 'reject wrong pinned file count'
$status.files = 4
$status.parse_status = @{parse_error = 1}
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains $missingStatus) 'reject pinned parse error'
$status.parse_status = @{}
$status.index_state = 'building'
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains $missingStatus) 'reject conflicting pinned readiness'
$status.index_state = 'ready'
$status.tracked_files = 'unknown tracked files'
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains $missingStatus) 'reject warning in pinned status'
$status.Remove('tracked_files')
$status.edge_counts.resolved = 3
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains $missingStatus) 'reject wrong pinned edge count'
$status.edge_counts.resolved = 2

$control = $answers.control_target.text
$answers.control_target.text = $control.Replace('src/stable.rs:1', 'src/changing.rs:1')
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains 'wrong definition or completeness in answer for control_target') 'reject changed unrelated control'
$answers.control_target.text = "$control`nchanged since indexed: src/stable.rs`n"
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains 'wrong definition or completeness in answer for control_target') 'reject current answer with warning'
$answers.control_target.text = $control

$originalDump = $sample.snapshot.dump
$sample.snapshot.dump = $originalDump.Replace('"src/changing.rs","fn","added_target",0', '"src/stable.rs","fn","control_target",0')
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains 'wrong relation status, reason or target set for added_target') 'reject wrong exact target'
$sample.snapshot.dump = $originalDump.Replace('[["src/changing.rs","fn","added_target",0]]', '[]')
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains 'wrong relation status, reason or target set for added_target') 'reject missing positive target'
$sample.snapshot.dump = $originalDump.Replace('"no_such_target"', '"external"')
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains 'wrong relation status, reason or target set for edited_target') 'reject wrong negative reason'
$sample.snapshot.dump = $originalDump
$sample.pending = @('src/changing.rs')
Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present) -ccontains 'snapshot pending, incomplete or skipped') 'reject pending snapshot'
$sample.pending = @()

$step = @{
    t4_graph = @{db_epoch = 'epoch-a'; graph_version = 2}
    save_started = @{unix_ns = 100}; t0 = @{unix_ns = 120}; t4 = @{unix_ns = 200}; path = 'src/changing.rs'; operation = 'edit'
}
$readyData = @{selector_status = 'configured'; target_count = 2}
$target = @{target_index = 0; first_notification_unix_ns = 115; last_notification_unix_ns = 129; matched_notifications = 2; matched_removals = 0}
$batch = @{
    targets = @($target); loss_notifications = 0; selector_status = 'configured'; root_watched = $true
    periodic = $false; outcome = 'ok'; trigger = 'paths'; submitted_paths = 1
}
$attempt = @{outcome = 'ok'; requested_force_hash = $false; requested_sweep = $false}
$trace = @{reason = $null; events = @(
    @{event = 'watch_ready'; data = $readyData},
    @{event = 'watch_batch'; data = @{id = 4; result = $batch}},
    @{event = 'attempt'; data = @{id = 5; parent_id = 4; result = $attempt}},
    @{event = 'commit'; data = @{attempt_id = 5; db_epoch = 'epoch-a'; graph_version = 2}}
)}
Assert-Oracle ((Get-NotificationWitness $trace $step).value.before_save_complete) 'preserve callback before close'
$batch.loss_notifications = 1
Assert-Oracle ((Get-NotificationWitness $trace $step).reason -ceq 'watch_notification_loss') 'reject loss-contaminated notification'
$batch.loss_notifications = 0
$batch.periodic = $true
Assert-Oracle ((Get-NotificationWitness $trace $step).reason -ceq 'watch_fallback_or_unconfirmed_trigger') 'separate periodic fallback'
$batch.periodic = $false
$batch.trigger = 'watch_sweep'
$attempt.requested_sweep = $true
Assert-Oracle ((Get-NotificationWitness $trace $step).reason -ceq 'watch_fallback_or_unconfirmed_trigger') 'reject unqualified sweep'
$step.operation = 'delete'
$target.matched_removals = 1
Assert-Oracle ((Get-NotificationWitness $trace $step).status -ceq 'observed') 'allow witnessed deletion that needs a sweep'
$batch.selector_status = 'invalid'
Assert-Oracle ((Get-NotificationWitness $trace $step).status -ceq 'unsupported') 'reject batch selector mismatch'
$batch.selector_status = 'configured'
$readyData.target_count = 1
Assert-Oracle ((Get-NotificationWitness $trace $step).reason -ceq 'watch_selector_unavailable_or_mismatched') 'reject stale selector'
$readyData.target_count = 2
$target.matched_notifications = 0
Assert-Oracle ((Get-NotificationWitness $trace $step).reason -ceq 'no_notification_for_selected_path') 'retain reason for missing path event'
$target.matched_notifications = 1
$target.first_notification_unix_ns = 99
Assert-Oracle ((Get-NotificationWitness $trace $step).reason -ceq 'notification_outside_current_save_window') 'reject stale path event'

$traceSuffix = "`n"
$terminal = 'provemap-index-diagnostic {"schema":1,"pid":7,"event":"trace_end","data":{"dropped_records":0}}'
Assert-Oracle ($null -eq (Convert-Trace ($terminal + $traceSuffix) 7).reason) 'require clean trace end'
Assert-Oracle ((Convert-Trace $terminal 7).reason -ceq 'truncated_trace') 'detect truncated trace'
Assert-Oracle ((Convert-Trace '' 7).reason -ceq 'missing_or_conflicting_trace_end') 'detect missing terminal trace'
Assert-Oracle ((Convert-Trace ($terminal.Replace(':0', ':1') + $traceSuffix) 7).reason -ceq 'incomplete_trace_delivery') 'detect dropped trace'
Assert-Oracle ((Convert-Trace ("provemap-index-diagnostic {`n$terminal`n") 7).reason -ceq 'malformed_trace') 'detect malformed trace'
Assert-Oracle ((Get-McpEarliestStatus $null) -ceq 'verified_in_recorded_requests') 'qualify earliest completion among recorded requests'
Assert-Oracle ((Get-McpEarliestStatus 'incomplete_trace_delivery') -ceq 'unverified_incomplete_trace') 'qualify witnessed completion when earlier replies may be unbound'
$mcpTrace = @(
    @{event = 'mcp_call'; data = @{id = 8; result = @{request_id = 7}}},
    @{event = 'mcp_query'; data = @{parent_id = 8; result = @{db_epoch = 'epoch-a'; graph_version = 2; reached = $true; unconfirmed_paths = 0}}}
)
Assert-Oracle ((Get-McpSnapshot $mcpTrace @{request_id = 7; version = 2}).db_epoch -ceq 'epoch-a') 'read request-bound epoch'
Assert-Oracle ($null -eq (Get-McpSnapshot $mcpTrace @{request_id = 9; version = 2})) 'reject unrelated request'
Assert-Oracle ($null -eq (Get-McpSnapshot $mcpTrace @{request_id = 7; version = 3})) 'reject wrong reply version'
$mcpTrace[1].data.result.unconfirmed_paths = 1
Assert-Oracle ($null -eq (Get-McpSnapshot $mcpTrace @{request_id = 7; version = 2})) 'reject unconfirmed changed path'

foreach ($badPath in '\\server\share\dummy.exe', '\\?\UNC\server\share\dummy.exe', '\\.\C:\dummy.exe', 'C:\dir\..\dummy.exe', 'C:\a.txt:stream') {
    $rejected = $false
    try { $null = Get-LocalPathParts $badPath } catch { $rejected = $true }
    Assert-Oracle $rejected 'reject unsafe syntax without opening the path'
}
$long = Get-LocalPathParts ('\\?\C:\' + ('a' * 220) + '\' + ('b' * 90))
Assert-Oracle ($long.prefix -ceq '\\?\' -and $long.parts.Count -eq 2) 'preserve local extended path'
$rejected = $false
try { Assert-PlainAttributes ([IO.FileAttributes]::Directory -bor [IO.FileAttributes]::ReparsePoint) $true } catch { $rejected = $true }
Assert-Oracle $rejected 'reject reparse directory attributes before checking descendants'

$testRoot = Join-Path ([IO.Path]::GetTempPath()) "provemap-pin-self-test-$([Guid]::NewGuid().ToString('N'))"
New-PlainDirectory $testRoot
$dummy = Join-Path $testRoot 'dummy.exe'
$replacement = Join-Path $testRoot 'replacement.exe'
$planDummy = Join-Path $testRoot 'plan.json'
$planReplacement = Join-Path $testRoot 'plan-replacement.json'
$pin = $null
$planPin = $null
try {
    Write-NewText $dummy 'fixture bytes'
    Write-NewText $replacement 'different bytes'
    $pin = Open-VerifiedFile $dummy (Get-TextSha 'fixture bytes')
    Assert-Oracle (([IO.File]::ReadAllText($dummy)) -ceq 'fixture bytes') 'allow a second reader while pinned'
    $writeDenied = $false
    try { [IO.File]::Open($dummy, 'Open', 'Write', 'ReadWrite').Dispose() } catch { $writeDenied = $true }
    Assert-Oracle $writeDenied 'deny writes while pinned'
    $replaceDenied = $false
    try { [IO.File]::Replace($replacement, $dummy, [NullString]::Value) } catch { $replaceDenied = $true }
    Assert-Oracle $replaceDenied 'deny atomic replacement while pinned'
    Assert-Oracle (([IO.File]::ReadAllText($dummy)) -ceq 'fixture bytes') 'retain the approved bytes'

    $approvedPlan = '{"scenario":"approved"}'
    Write-NewText $planDummy $approvedPlan
    Write-NewText $planReplacement '{"scenario":"replacement"}'
    $planPin = Open-VerifiedFile $planDummy (Get-TextSha $approvedPlan)
    Assert-Oracle ($planPin.Position -eq $planPin.Length) 'verification consumed the plan stream'
    $replaceDenied = $false
    try { [IO.File]::Replace($planReplacement, $planDummy, [NullString]::Value) } catch { $replaceDenied = $true }
    Assert-Oracle $replaceDenied 'deny plan replacement between verification and parsing'
    Assert-Oracle ((Read-StreamJson $planPin).scenario -ceq 'approved') 'parse the verified bytes after rewinding'
    Assert-Oracle ($planPin.CanRead -and (Get-StreamSha $planPin) -eq (Get-TextSha $approvedPlan)) 'keep the same plan handle open after parsing'
    $planPin.Dispose()
    $planPin = $null
    [IO.File]::Replace($planReplacement, $planDummy, [NullString]::Value)
    Assert-Oracle ((Read-Json $planDummy).scenario -ceq 'replacement') 'release the file lock when the plan handle closes'
} finally {
    if ($planPin) { $planPin.Dispose() }
    if ($pin) { $pin.Dispose() }
    [IO.File]::Delete($planReplacement)
    [IO.File]::Delete($planDummy)
    [IO.File]::Delete($replacement)
    [IO.File]::Delete($dummy)
    [IO.Directory]::Delete($testRoot)
}
'Offline synthetic oracle self-test passed.'
