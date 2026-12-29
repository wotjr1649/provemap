# Runs one half of the pull-request test run, or proves that the two halves together are the whole run. CI runs the halves as
# the parallel jobs `test-heavy` and `test-rest` (spec B11: the clock is wall time, so jobs that run side by side count once).
#   pwsh -NoProfile -File scripts/run-tests.ps1 -Part heavy|rest   run one half (cargo test, then the 60-second report)
#   pwsh -NoProfile -File scripts/run-tests.ps1 -Verify            list the tests of both halves and of the whole run and compare
# $heavy names the integration-test targets of the heavy half: the engine's seeded, matrix and differential tests. The halves
# need not finish together. The rest half is every other test target, the unit tests of the library and the binaries, and the
# doc tests, computed from `cargo metadata`, so a new test target runs in the rest half and cannot be left out. A name here
# that is no test target fails.
param(
    [ValidateSet('heavy', 'rest')][string]$Part,
    [switch]$Verify
)
$ErrorActionPreference = 'Stop'
if ($Verify -eq [bool]$Part) { throw 'give exactly one of -Part heavy|rest and -Verify' }

$heavy = 'conformance_mixed_seeded', 'conformance_mixed_tier1_seeded', 'conformance_matrix', 'conformance_matrix_tier1', 'conformance_matrix_mixed', 'differential', 'conformance_seeded'

$json = cargo metadata --no-deps --locked --format-version 1
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed with exit code $LASTEXITCODE" }
$tests = @(($json | ConvertFrom-Json).packages.targets | Where-Object { $_.kind -contains 'test' } | ForEach-Object { $_.name } | Sort-Object -Unique)
foreach ($name in $heavy) {
    if ($tests -notcontains $name) { throw "'$name' is no integration-test target of the workspace" }
}
$rest = @($tests | Where-Object { $heavy -notcontains $_ })

# The cargo argument lists of a half. `--doc` cannot be combined with other target selectors, so it is its own command.
function Commands([string]$half) {
    $base = 'test', '--workspace', '--locked'
    $commands = New-Object System.Collections.Generic.List[string[]]
    if ($half -eq 'heavy') {
        $commands.Add([string[]]($base + ($heavy | ForEach-Object { '--test'; $_ })))
    } else {
        $commands.Add([string[]]($base + '--lib' + '--bins' + ($rest | ForEach-Object { '--test'; $_ })))
        $commands.Add([string[]]($base + '--doc'))
    }
    , $commands
}

if ($Part) {
    $log = Join-Path ([System.IO.Path]::GetTempPath()) "cargo-test-$Part.log"
    Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
    foreach ($command in (Commands $Part)) {
        "cargo $($command -join ' ')"
        cargo @command | Tee-Object -FilePath $log -Append
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    # A test that runs over 60 seconds prints a line (libtest). It is reported, not failed (docs/development.md, "Test tiers").
    $slow = @(Select-String -LiteralPath $log -Pattern 'test (.+?) has been running for over 60 seconds' |
            ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -Unique)
    if ($slow.Count -gt 0) { "::warning::pull-request-tier test(s) ran over 60 seconds: $($slow -join ', ')" }
    exit 0
}

# Every test as "<binary>::<name>" (unit tests as "unit/<binary>::<name>", doc tests as "doc/<package>::<name>"). The binaries come from
# cargo's JSON messages and are run one by one with --list, so a test is attributed to the binary that listed it. (Reading the text of
# `cargo test -- --list` with 2>&1 attributes by the order of "Running" lines on stderr and test names on stdout, which differ on
# the CI runner: PR #67 run 50081400915 put the names of one binary under the next.)
function Listing([string[]]$command) {
    $out = New-Object System.Collections.Generic.List[string]
    if ($command -contains '--doc') {
        # no binaries to attribute: every line is a doc test of the workspace
        $lines = cargo @command '--' '--list'
        if ($LASTEXITCODE -ne 0) { throw "cargo $($command -join ' ') -- --list failed with exit code $LASTEXITCODE" }
        foreach ($line in $lines) { if ($line -match '^(\S.*): test$') { $out.Add("doc::$($Matches[1])") } }
        return , $out
    }
    $messages = cargo @command '--no-run' '--message-format=json'
    if ($LASTEXITCODE -ne 0) { throw "cargo $($command -join ' ') --no-run failed with exit code $LASTEXITCODE" }
    foreach ($message in $messages) {
        if (-not $message.StartsWith('{')) { continue }
        $m = $message | ConvertFrom-Json
        if ($m.reason -ne 'compiler-artifact' -or -not $m.profile.test -or -not $m.executable) { continue }
        $binary = if ($m.target.kind -contains 'test') { $m.target.name } else { "unit/$($m.target.name)" }
        $lines = & $m.executable '--list'
        if ($LASTEXITCODE -ne 0) { throw "$($m.executable) --list failed with exit code $LASTEXITCODE" }
        foreach ($line in $lines) { if ($line -match '^(\S.*): test$') { $out.Add("$binary::$($Matches[1])") } }
    }
    , $out
}
$whole = Listing (@('test', '--workspace', '--locked'))
$halves = New-Object System.Collections.Generic.List[string]
foreach ($half in 'heavy', 'rest') {
    foreach ($command in (Commands $half)) { $halves.AddRange([string[]](Listing $command)) }
}
$problems = New-Object System.Collections.Generic.List[string]
$duplicated = @($halves | Group-Object | Where-Object { $_.Count -gt 1 } | ForEach-Object { $_.Name })
$duplicated | ForEach-Object { $problems.Add("runs in both halves or twice: $_") }
$wholeSet = @($whole | Sort-Object -Unique)
Compare-Object $wholeSet @($halves | Sort-Object -Unique) | ForEach-Object {
    $problems.Add($(if ($_.SideIndicator -eq '<=') { "left out of both halves: $($_.InputObject)" } else { "run by a half but not by the whole run: $($_.InputObject)" }))
}
if ($problems.Count -gt 0) {
    $problems | ForEach-Object { "test split: $_" }
    throw "$($problems.Count) problem(s) in the test split"
}
"test split: the two halves list $($halves.Count) tests, each once, and the whole run lists $($wholeSet.Count) (heavy: $($heavy -join ', '))"
