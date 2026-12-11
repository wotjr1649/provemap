# Fails unless the "Test tiers" table in docs/development.md has one row for every Cargo test target of the workspace and
# every #[ignore] test, no row for anything else, and a tier and a criterion on every row. It proves that the inventory is
# covered; it never authorises moving a test or gate to another tier (docs/development.md, "Test tiers"). CI runs it in the
# `test` job; run it locally the same way:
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
$targets = [ordered]@{}   # key -> executable stem
foreach ($package in ($json | ConvertFrom-Json).packages) {
    foreach ($target in $package.targets) {
        if (-not $target.test) { continue }
        $stem = $target.name.Replace('-', '_')
        if ($target.kind -contains 'lib') {
            $targets["$($package.name):lib"] = $stem
            if ($target.doctest) { $targets["$($package.name):doc"] = $stem }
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
# cargo prints the "Running <binary>" lines on stderr and the test names on stdout: read both, in order.
$listing = cargo test --workspace --locked -- --list --ignored 2>&1 | ForEach-Object { "$_" }
if ($LASTEXITCODE -ne 0) { throw "cargo test --list failed with exit code $LASTEXITCODE" }
$current = $null
foreach ($line in $listing) {
    if ($line -match '^\s+Running (unittests )?(\S+) \(.*[\\/]([^\\/]+?)-[0-9a-f]{16}\.exe\)') {
        $unit = [bool]$Matches[1]; $path = $Matches[2]; $stem = $Matches[3]
        $kind = if (-not $unit) { 'test' } elseif ($path -match 'lib\.rs$') { 'lib' } else { 'bin' }
        $found = @($targets.Keys | Where-Object { $targets[$_] -eq $stem -and $_ -match ":$kind(/|$)" })
        if ($found.Count -ne 1) { throw "cannot tell which Cargo target runs '$line'" }
        $current = $found[0]
    } elseif ($line -match '^\s+Doc-tests (\S+)') {
        $found = @($targets.Keys | Where-Object { $targets[$_] -eq $Matches[1] -and $_ -match ':doc$' })
        if ($found.Count -ne 1) { throw "cannot tell which package runs '$line'" }
        $current = $found[0]
    } elseif ($line -match '^(\S.*): test$') {
        if (-not $current) { throw "test '$($Matches[1])' listed before any test binary" }
        $ignored.Add("$current::$($Matches[1])")
    }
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
