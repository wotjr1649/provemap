# The fixture is the authority for expected definitions and relations. Dumps and answers are evidence.

function Test-AnswerHeader($Text, $Name, $View, $Version) {
    $lines = $Text -split "`n"
    if ($lines[0] -cne "explore $Name view=$View  graph $Version, current") { return $false }
    return @($lines -cmatch '^(changed since indexed:|not read \(|fresh paths skipped:|cut:|omitted |NOT complete|not answered for )').Count -eq 0
}

function Test-DefinitionAnswer($Text, $Name, $Target, [bool]$Present, $Version) {
    if (-not (Test-AnswerHeader $Text $Name 'users' $Version)) { return $false }
    $lines = $Text -split "`n"
    $namePattern = [regex]::Escape($Name)
    $subjects = @($lines -cmatch "^$namePattern  ")
    if ($Present) {
        return $subjects.Count -eq 1 -and $subjects[0] -ceq "$Name  fn  $($Target.path):$($Target.line)" -and
            $lines -ccontains 'complete by name'
    }
    return $subjects.Count -eq 0 -and $lines -cnotcontains 'complete by name' -and
        @($lines -cmatch "^no (indexed definition of|definition of) $namePattern(?:[ ;]|$)").Count -gt 0
}

function Test-SameSnapshot($Left, $Right) {
    return $null -ne $Left -and $null -ne $Right -and $Left.db_epoch -is [string] -and $Left.db_epoch.Length -gt 0 -and
        $Left.db_epoch -ceq $Right.db_epoch -and $Left.graph_version -gt 0 -and $Left.graph_version -eq $Right.graph_version
}

function Get-NameRange($Content, $Line, $Name) {
    $lines = $Content -split "`n"
    $column = $lines[$Line - 1].IndexOf($Name, [StringComparison]::Ordinal)
    if ($column -lt 0) { throw "Name '$Name' is absent from fixture line $Line" }
    $offset = $column
    for ($i = 0; $i -lt $Line - 1; $i++) { $offset += $lines[$i].Length + 1 }
    return "$offset..$($offset + $Name.Length)"
}

function Test-Snapshot($Record, $Scenario, $Files, $Present) {
    $failures = [Collections.Generic.List[string]]::new()
    if ($Record.schema -ne 1 -or -not (Test-SameSnapshot $Record $Record)) {
        return 'missing or unknown snapshot identity'
    }
    $snapshot = $Record.snapshot
    $health = $Record.completion
    if ($health.index_state -cne 'ready' -or $health.full_sweep_seen -ne $true -or
        $Record.discovery_pending -ne $false -or $health.discovery_pending -ne $false -or
        @($health.queued).Count -gt 0 -or $health.failed_inputs.Count -gt 0 -or
        $null -ne $health.rehash_owed -or @($health.retryable_parses).Count -gt 0 -or
        @($Record.pending).Count -gt 0 -or @($Record.fresh_skipped).Count -gt 0 -or
        @($snapshot.skipped).Count -gt 0 -or $snapshot.startup -ne $false -or $snapshot.tracked_unknown -ne $false) {
        $failures.Add('snapshot pending, incomplete or skipped')
    }
    $symbols = [Collections.Generic.List[object]]::new()
    $sites = [Collections.Generic.List[object]]::new()
    $edges = [Collections.Generic.List[object]]::new()
    $indexedFiles = [Collections.Generic.List[string]]::new()
    $counts = @{resolved = 0; candidate = 0; unresolved = 0}
    foreach ($line in $snapshot.dump -split "`n") {
        $columns = $line -csplit "`t"
        switch -CaseSensitive ($columns[0]) {
            'file' {
                $indexedFiles.Add((ConvertFrom-Json -InputObject $columns[1]))
                if ($columns[4] -cne '"ok"' -or $columns[-1] -cne '"rust"') {
                    $failures.Add('fixture file has unexpected parse state or language')
                }
            }
            'symbol' { $symbols.Add($columns) }
            'site' { $sites.Add($columns) }
            'edge' {
                $edges.Add($columns)
                $edgeState = ConvertFrom-Json -InputObject $columns[5]
                if ($counts.ContainsKey($edgeState)) { $counts[$edgeState]++ }
                else { $failures.Add('unknown edge state in the canonical dump') }
            }
        }
    }
    $status = $snapshot.status
    $languages = @($status.languages)
    if ($status -isnot [Collections.IDictionary] -or $status.index_state -cne 'ready' -or
        $status.files -ne $Files.Count -or $indexedFiles.Count -ne $Files.Count -or
        @($Files.Keys | Where-Object { $indexedFiles -cnotcontains $_ }).Count -gt 0 -or
        $languages.Count -ne 1 -or $languages[0].language -cne 'rust' -or $languages[0].files -ne $Files.Count -or
        $languages[0].tier -ne 2 -or $status.partitions.rust -ne 2 -or
        $status.parse_status -isnot [Collections.IDictionary] -or $status.parse_status.Count -ne 0 -or
        $status.Contains('tracked_files') -or $status.edge_counts -isnot [Collections.IDictionary] -or
        $status.edge_counts.resolved -ne $counts.resolved -or $status.edge_counts.candidate -ne $counts.candidate -or
        $status.edge_counts.unresolved -ne $counts.unresolved) {
        $failures.Add('pinned status is missing or disagrees with fixture files, parse state or edge counts')
    }
    $caller = $Scenario.caller
    $callerPath = ConvertTo-Json -InputObject $caller.path -Compress
    $callerName = ConvertTo-Json -InputObject $caller.name -Compress
    $callerRange = Get-NameRange $Files[$caller.path] $caller.line $caller.name
    $callerSymbols = @($symbols | Where-Object { $_[5] -ceq $callerName })
    $callerSpan = @()
    if ($callerSymbols.Count -eq 1 -and $callerSymbols[0][1] -ceq $callerPath -and
        $callerSymbols[0][2] -ceq '"fn"' -and $callerSymbols[0][6] -ceq $callerRange -and
        $callerSymbols[0][7] -cmatch '^(\d+)\.\.(\d+)$') {
        $callerSpan = @([long]$Matches[1], [long]$Matches[2])
    } else {
        $failures.Add('caller has no unique exact symbol and item span')
    }
    $uses = $snapshot.answers[$caller.name]
    if ($uses.outcome -cne 'Answered' -or -not (Test-AnswerHeader $uses.text $caller.name 'uses' $Record.graph_version)) {
        $failures.Add('caller answer is incomplete or has warnings')
    }
    $usesLines = $uses.text -split "`n"
    $callerSubject = "$($caller.name)  fn  $($caller.path):$($caller.line)"
    if (@($usesLines -cmatch "^$([regex]::Escape($caller.name))  ").Count -ne 1 -or
        $usesLines -cnotcontains $callerSubject) {
        $failures.Add('caller answer has no unique exact subject')
    }
    $fileSection = $null
    $callerRows = @(
        foreach ($line in $usesLines) {
            if ($line -cmatch '^[^\s]+\.[a-z]+$') { $fileSection = $line }
            if ($fileSection -ceq $caller.path -and $line.StartsWith('  ', [StringComparison]::Ordinal)) { $line }
        }
    )
    foreach ($name in $Scenario.targets.Keys) {
        $target = $Scenario.targets[$name]
        $hasDefinition = $Present -ccontains $name
        $jsonName = ConvertTo-Json -InputObject $name -Compress
        $nameSymbols = @($symbols | Where-Object { $_[5] -ceq $jsonName })
        $expectedKey = $null
        if ($hasDefinition) {
            $path = ConvertTo-Json -InputObject $target.path -Compress
            $range = Get-NameRange $Files[$target.path] $target.line $name
            if ($nameSymbols.Count -eq 1 -and $nameSymbols[0][1] -ceq $path -and
                $nameSymbols[0][2] -ceq '"fn"' -and $nameSymbols[0][6] -ceq $range) {
                $symbol = $nameSymbols[0]
                $expectedKey = "[$($symbol[1]),$($symbol[2]),$($symbol[3]),$($symbol[4])]"
            } else {
                $failures.Add("missing, duplicate or wrong exact definition for $name")
            }
        } elseif ($nameSymbols.Count -gt 0) {
            $failures.Add("unexpected definition for $name")
        }

        $callRange = Get-NameRange $Files[$caller.path] $target.caller_line $name
        $callSpan = @($callRange -split '\.\.' | ForEach-Object { [long]$_ })
        $callSite = @($sites | Where-Object { $_[1] -ceq $callerPath -and $_[2] -ceq $callRange -and $_[4] -ceq $jsonName })
        $edge = @($edges | Where-Object { $_[1] -ceq $callerPath -and $_[2] -ceq $callRange -and $_[4] -ceq '"calls"' })
        $expected = if ($hasDefinition) { $Scenario.present } else { $Scenario.missing }
        $edgeStatus = ConvertTo-Json -InputObject $expected.status -Compress
        $edgeReason = ConvertTo-Json -InputObject $expected.reason -Compress
        $edgeTargets = if ($hasDefinition) { "[$expectedKey]" } else { '[]' }
        if ($callerSpan.Count -ne 2 -or $callSpan[0] -lt $callerSpan[0] -or $callSpan[1] -gt $callerSpan[1] -or
            $callSite.Count -ne 1 -or $edge.Count -ne 1 -or $edge[0][3] -cne $callSite[0][3] -or
            $edge[0][5] -cne $edgeStatus -or $edge[0][6] -cne $edgeReason -or
            ($hasDefinition -and $null -eq $expectedKey) -or $edge[0][9] -cne $edgeTargets) {
            $failures.Add("wrong relation status, reason or target set for $name")
        }

        $spoken = $snapshot.answers[$name]
        # Old names remain in the caller, so the public view answers from text even without a definition.
        if ($spoken.outcome -cne 'Answered' -or
            -not (Test-DefinitionAnswer $spoken.text $name $target $hasDefinition $Record.graph_version)) {
            $failures.Add("wrong definition or completeness in answer for $name")
        }
        $prefix = "  $name  $($target.caller_line)  "
        $row = @($callerRows | Where-Object { $_.StartsWith($prefix, [StringComparison]::Ordinal) })
        $claim = if ($hasDefinition) { "exact  ->$($target.path):$($target.line)" } else { 'text, target not found  ->-' }
        if ($row.Count -ne 1 -or -not ($row[0] -ceq "$prefix$claim" -or
                $row[0].StartsWith("$prefix$claim  ", [StringComparison]::Ordinal))) {
            $failures.Add("wrong caller answer relation for $name")
        }
    }
    return $failures.ToArray()
}

function Compare-Snapshot($Left, $Right, $Scenario) {
    if ($Left.snapshot.dump -cne $Right.snapshot.dump) { 'canonical graph differs' }
    foreach ($field in 'completion', 'pending', 'fresh_skipped', 'discovery_pending') {
        if ((ConvertTo-Json -InputObject $Left[$field] -Depth 30 -Compress) -cne
            (ConvertTo-Json -InputObject $Right[$field] -Depth 30 -Compress)) { "snapshot $field differs" }
    }
    foreach ($field in 'status', 'skipped', 'startup', 'tracked_unknown') {
        if ((ConvertTo-Json -InputObject $Left.snapshot[$field] -Depth 30 -Compress) -cne
            (ConvertTo-Json -InputObject $Right.snapshot[$field] -Depth 30 -Compress)) { "snapshot $field differs" }
    }
    foreach ($name in @($Scenario.targets.Keys) + $Scenario.caller.name) {
        $leftAnswer = $Left.snapshot.answers[$name]
        $rightAnswer = $Right.snapshot.answers[$name]
        $version = '(?m)^(explore [^\n]+  graph )\d+(, )'
        if ($leftAnswer.outcome -cne $rightAnswer.outcome -or
            ($leftAnswer.text -creplace $version, '$1$2') -cne ($rightAnswer.text -creplace $version, '$1$2')) {
            "answer for $name differs"
        }
    }
}
