# Canned parser inputs. This test starts no child, writes no fixture, and opens no graph.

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
    snapshot = @{dump = $dump -join "`n"; answers = $answers; skipped = @(); startup = $false; tracked_unknown = $false; status = @{}}
}

Assert-Oracle (@(Test-Snapshot $sample $scenario $case.files $case.present).Count -eq 0) 'complete valid evidence'
$wrongEpoch = @{db_epoch = 'epoch-b'; graph_version = 2}
$wrongVersion = @{db_epoch = 'epoch-a'; graph_version = 3}
Assert-Oracle (-not (Test-SameSnapshot $sample $wrongEpoch)) 'reject mixed epoch'
Assert-Oracle (-not (Test-SameSnapshot $sample $wrongVersion)) 'reject mixed version'
Assert-Oracle ((Get-Outcome $null $true $false) -ceq 'invalid_load') 'reject load invalidation'
Assert-Oracle ((Get-Outcome ([TimeoutException]::new()) $false $true) -ceq 'timed_out') 'unobserved timeout'
Assert-Oracle ((Get-Outcome ([TimeoutException]::new()) $true $true) -ceq 'failed') 'wrong completed snapshot at deadline'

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
    save_started = @{unix_ns = 100}; t0 = @{unix_ns = 120}; t4 = @{unix_ns = 200}; path = 'src/changing.rs'
}
$trace = @(
    @{event = 'watch_batch'; data = @{id = 4; result = @{
        targets = @(@{target_index = 0; first_notification_unix_ns = 115; last_notification_unix_ns = 129; matched_notifications = 2})
        loss_notifications = 0
    }}},
    @{event = 'attempt'; data = @{id = 5; parent_id = 4}},
    @{event = 'commit'; data = @{attempt_id = 5; db_epoch = 'epoch-a'; graph_version = 2}}
)
Assert-Oracle ((Get-ObservedNotification $trace $step).before_save_complete) 'preserve callback before close'
$trace[0].data.result.loss_notifications = 1
Assert-Oracle ($null -eq (Get-ObservedNotification $trace $step)) 'reject loss-contaminated notification'
$mcpTrace = @(
    @{event = 'mcp_call'; data = @{id = 8; result = @{request_id = 7}}},
    @{event = 'mcp_query'; data = @{parent_id = 8; result = @{db_epoch = 'epoch-a'; graph_version = 2; reached = $true; unconfirmed_paths = 0}}}
)
Assert-Oracle ((Get-McpSnapshot $mcpTrace @{request_id = 7; version = 2}).db_epoch -ceq 'epoch-a') 'read request-bound epoch'
Assert-Oracle ($null -eq (Get-McpSnapshot $mcpTrace @{request_id = 9; version = 2})) 'reject unrelated request'
Assert-Oracle ($null -eq (Get-McpSnapshot $mcpTrace @{request_id = 7; version = 3})) 'reject wrong reply version'
$mcpTrace[1].data.result.unconfirmed_paths = 1
Assert-Oracle ($null -eq (Get-McpSnapshot $mcpTrace @{request_id = 7; version = 2})) 'reject unconfirmed changed path'
'Offline synthetic oracle self-test passed.'
