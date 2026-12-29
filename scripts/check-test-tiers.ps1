# Fails unless the "Test tiers" table in docs/development.md has one row for every Cargo test target of the workspace and
# every #[ignore] test, no row for anything else, and a tier and a criterion on every row. It proves that the inventory is
# covered; it never authorises moving a test or gate to another tier (docs/development.md, "Test tiers"). CI runs it in the
# `test-rest` job; run it locally the same way:
#   pwsh -NoProfile -File scripts/check-test-tiers.ps1
# -Doc names another file holding the table (used to check this script against a changed copy).
param([string]$Doc = 'docs/development.md')
$ErrorActionPreference = 'Stop'

# Rows of the table whose first cell is a code span. Keys with a colon name Cargo targets or ignored tests.
$lines = Get-Content -LiteralPath $Doc
$start = [array]::IndexOf($lines, ($lines | Where-Object { $_ -match '^## Test tiers\s*$' } | Select-Object -First 1))
if ($start -lt 0) { throw "no '## Test tiers' section in $Doc" }
$rows = [ordered]@{}
$problems = New-Object System.Collections.Generic.List[string]
for ($i = $start + 1; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match '^## ') { break }
    if ($lines[$i] -notmatch '^\|\s*`([^`]+)`\s*\|(.*)\|\s*$') { continue }
    $key = $Matches[1]
    $cells = @($Matches[2] -split '\|' | ForEach-Object { $_.Trim() })
    if ($rows.Contains($key)) { $problems.Add("row '$key' appears twice"); continue }
    # cells: tier, trigger, command, criteria carried, note
    if ($cells.Count -lt 4) { $problems.Add("row '$key' has fewer than 5 columns"); continue }
    if ($cells[0] -notmatch '^(PR|NIGHTLY|ACC|INFO)\b') { $problems.Add("row '$key' has no tier (PR, NIGHTLY, ACC or INFO)") }
    if ($cells[2] -eq '') { $problems.Add("row '$key' has no command") }
    if ($cells[3] -in @('', '-', [string][char]0x2014)) { $problems.Add("row '$key' names no criterion (write 'none (no tests)' for a target without tests)") }
    $rows[$key] = $cells[0]
}

# Cargo targets that cargo test runs, and the names of their ignored tests.
$json = cargo metadata --no-deps --locked --format-version 1
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed with exit code $LASTEXITCODE" }
$metadata = $json | ConvertFrom-Json
$targets = [ordered]@{}   # key -> executable stem
$names = @{}   # package id -> name
$docRoots = @{}   # doc test key -> package directory, relative to the workspace
foreach ($package in $metadata.packages) {
    $names[$package.id] = $package.name
    foreach ($target in $package.targets) {
        if (-not $target.test) { continue }
        $stem = $target.name.Replace('-', '_')
        if ($target.kind -contains 'lib') {
            $targets["$($package.name):lib"] = $stem
            if ($target.doctest) {
                $targets["$($package.name):doc"] = $stem
                $root = [System.IO.Path]::GetRelativePath($metadata.workspace_root, (Split-Path $package.manifest_path))
                $docRoots["$($package.name):doc"] = "$($root.Replace('\', '/'))/" -replace '^\./$'
            }
        } elseif ($target.kind -contains 'bin') {
            $targets["$($package.name):bin/$($target.name)"] = $stem
        } elseif ($target.kind -contains 'test') {
            $targets["$($package.name):test/$($target.name)"] = $stem
        }
    }
}
$code = New-Object System.Collections.Generic.List[string]
$targets.Keys | ForEach-Object { $code.Add($_) }
$ignored = New-Object System.Collections.Generic.List[string]
# Each ignored test is attributed to the binary that listed it: the binaries come from cargo's JSON messages and are run one by
# one, as Listing in run-tests.ps1 does. (The order of cargo's stderr and stdout under 2>&1 differs on the CI runner.)
$messages = cargo test --workspace --locked --no-run --message-format=json
if ($LASTEXITCODE -ne 0) { throw "cargo test --no-run failed with exit code $LASTEXITCODE" }
foreach ($message in $messages) {
    if (-not $message.StartsWith('{')) { continue }
    $m = $message | ConvertFrom-Json
    if ($m.reason -ne 'compiler-artifact' -or -not $m.profile.test -or -not $m.executable) { continue }
    $kind = if ($m.target.kind -contains 'test') { "test/$($m.target.name)" } elseif ($m.target.kind -contains 'bin') { "bin/$($m.target.name)" } elseif ($m.target.kind -contains 'lib') { 'lib' }
    $current = "$($names[$m.package_id]):$kind"
    if (-not $targets.Contains($current)) { throw "cannot tell which Cargo target runs '$($m.executable)'" }
    $lines = & $m.executable '--list' '--ignored'
    if ($LASTEXITCODE -ne 0) { throw "$($m.executable) --list failed with exit code $LASTEXITCODE" }
    foreach ($line in $lines) { if ($line -match '^(\S.*): test$') { $ignored.Add("$current::$($Matches[1])") } }
}
# Doc tests have no binary to run: cargo lists them, and each name starts with its source file, which tells the package.
# (`-p` per package would build the dependencies again with that package's features.)
$lines = cargo test --workspace --locked --doc -- --list --ignored
if ($LASTEXITCODE -ne 0) { throw "cargo test --doc --list failed with exit code $LASTEXITCODE" }
foreach ($line in $lines) {
    if ($line -notmatch '^(\S.*): test$') { continue }
    $test = $Matches[1]
    $found = @($docRoots.Keys | Where-Object { $test.Replace('\', '/').StartsWith($docRoots[$_]) })
    if ($found.Count -ne 1) { throw "cannot tell which package runs '$line'" }
    $ignored.Add("$($found[0])::$test")
}
$ignored | ForEach-Object { $code.Add($_) }

foreach ($key in $code) {
    if (-not $rows.Contains($key)) { $problems.Add("no row for '$key'") }
}
foreach ($key in $rows.Keys) {
    if ($key.Contains(':') -and -not $code.Contains($key)) { $problems.Add("row '$key' matches no Cargo target or ignored test") }
}
foreach ($key in $ignored) {
    if ($rows.Contains($key) -and $rows[$key] -notmatch '^NIGHTLY\b') { $problems.Add("ignored test '$key' is not in the NIGHTLY tier") }
}
if ($problems.Count -gt 0) {
    $problems | ForEach-Object { "test tiers: $_" }
    throw "$($problems.Count) problem(s) in the Test tiers table of $Doc"
}
"test tiers: $($targets.Count) Cargo targets and $($ignored.Count) ignored tests are covered by the table"
