# The nightly gate of docs/development.md ("Review and merge"): prints CLEAR or BLOCKED with the reason and the run URL;
# exit 0 or 1. Run it immediately before a merge command:
#   pwsh -NoProfile -File scripts/nightly-gate.ps1
# An outstanding failure is the most recent completed nightly run on main whose conclusion is not success, when no
# successful nightly run on main created after it ran at a different head commit (a pass on unchanged inputs does not clear
# it). It is also BLOCKED when no completed run exists on main, or the latest is older than 72 hours.
# -RunsJson reads the runs from a file (a JSON array of objects with databaseId, conclusion, headSha, createdAt and url)
# (used to check this script); -Now fixes the clock for the same purpose.
param([string]$RunsJson, [DateTimeOffset]$Now = [DateTimeOffset]::UtcNow, [int]$StaleHours = 72)
$ErrorActionPreference = 'Stop'

function Block([string]$reason, $run) {
    $url = if ($run) { " ($($run.url))" } else { '' }
    "BLOCKED: $reason$url"
    exit 1
}
function Created($run) {
    $v = $run.createdAt
    if ($v -is [datetime]) { return [DateTimeOffset]$v.ToUniversalTime() }
    [DateTimeOffset]::Parse([string]$v, [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AssumeUniversal)
}

if ($RunsJson) {
    $text = Get-Content -Raw -LiteralPath $RunsJson
} else {
    # The whole completed history on main, page by page: an old failure must stay visible however many runs followed it.
    # No branch or status filter in the query: GitHub caps filtered lists at 1,000 results; the selection is done here.
    $jq = '.workflow_runs[] | select(.head_branch == "main" and .status == "completed") | {databaseId: .id, conclusion: .conclusion, headSha: .head_sha, createdAt: .created_at, url: .html_url}'
    $lines = gh api 'repos/{owner}/{repo}/actions/workflows/nightly.yml/runs?per_page=100' --paginate --jq $jq
    if ($LASTEXITCODE -ne 0) { Block 'cannot read the nightly runs with gh' $null }
    $text = "[$(@($lines | Where-Object { $_ }) -join ',')]"
}
$runs = @($text | ConvertFrom-Json | Sort-Object { Created $_ } -Descending)
if ($runs.Count -eq 0) { Block 'no completed nightly run on main' $null }
$latest = $runs[0]
if (($Now - (Created $latest)).TotalHours -gt $StaleHours) { Block "the latest nightly run on main is older than $StaleHours hours" $latest }
$failed = $runs | Where-Object { $_.conclusion -ne 'success' } | Select-Object -First 1
if ($failed) {
    $cleared = $runs | Where-Object {
        $_.conclusion -eq 'success' -and (Created $_) -gt (Created $failed) -and $_.headSha -ne $failed.headSha
    } | Select-Object -First 1
    if (-not $cleared) {
        Block "nightly run $($failed.databaseId) ended '$($failed.conclusion)' at $($failed.headSha) and no successful run at another head followed it" $failed
    }
}
"CLEAR: latest nightly run on main $($latest.databaseId) ended '$($latest.conclusion)' ($($latest.url))"
