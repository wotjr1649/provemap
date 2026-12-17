# Runs one half of the pull-request test run, or proves that the two halves together are the whole run. CI runs the halves as
# the parallel jobs `test-heavy` and `test-rest` (spec B11: the clock is wall time, so jobs that run side by side count once).
#   pwsh -NoProfile -File scripts/run-tests.ps1 -Part heavy|rest   run one half (cargo test, then the 60-second rule)
#   pwsh -NoProfile -File scripts/run-tests.ps1 -Verify            list the tests of both halves and of the whole run and compare
# $heavy names the integration-test targets of the heavy half, chosen by their CI times so that the halves finish together; the
# rest half is every other test target, the unit tests of the library and the binaries, and the doc tests, computed from
# `cargo metadata`, so a new test target runs in the rest half and cannot be left out. A name here that is no test target fails.
param(
    [ValidateSet('heavy', 'rest')][string]$Part,
    [switch]$Verify
)
$ErrorActionPreference = 'Stop'
if ($Verify -eq [bool]$Part) { throw 'give exactly one of -Part heavy|rest and -Verify' }

$heavy = 'conformance_mixed_seeded', 'conformance_matrix', 'differential', 'conformance_seeded'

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
    # A test that runs over 60 seconds prints a warning (libtest); in the pull-request tier that fails the job.
    if (Select-String -LiteralPath $log -Pattern 'has been running for over 60 seconds' -Quiet) {
        throw 'a pull-request-tier test ran over 60 seconds (docs/development.md, "Test tiers")'
    }
    exit 0
}

# Every test as "<binary>::<name>" (unit tests as "unit/<binary>::<name>", doc tests as "doc/<package>::<name>"), listed the way check-test-tiers.ps1 lists the ignored ones.
function Listing([string[]]$command) {
    $lines = cargo @command '--' '--list' 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) { throw "cargo $($command -join ' ') -- --list failed with exit code $LASTEXITCODE" }
    $current = $null
    $out = New-Object System.Collections.Generic.List[string]
    foreach ($line in $lines) {
        if ($line -match '^\s+Running (unittests )?(\S+) \(.*[\\/]([^\\/]+?)-[0-9a-f]{16}\.exe\)') {
            $current = "$(if ($Matches[1]) { 'unit/' })$($Matches[3])"
        } elseif ($line -match '^\s+Doc-tests (\S+)') {
            $current = "doc/$($Matches[1])"
        } elseif ($line -match '^(\S.*): test$') {
            if (-not $current) { throw "test '$($Matches[1])' listed before any test binary" }
            $out.Add("$current::$($Matches[1])")
        }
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
