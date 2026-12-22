# Fails unless every git source cargo resolves is one of the five grammar repositories at the commit in $commits below.
# The pins are recorded in docs/language-support.md and the 2026-12-17 grammar upgrade entry of
# archive/pre-0003:docs/changes/0002-multilang/status.md (D-040); the 0001 plan's "Dependency pins" table keeps the earlier SHAs as history.
# CI runs it; run it locally the same way:
#   pwsh -NoProfile -File scripts/check-git-revs.ps1
$ErrorActionPreference = 'Stop'
$commits = [ordered]@{
    'https://github.com/wotjr1649/tree-sitter-java'       = 'e4705f1491030829f80bd0792acbe31a2e0d0c2f'
    'https://github.com/wotjr1649/tree-sitter-javascript' = '63a6eb56334b0f7a9045426e49986db1708a21b6'
    'https://github.com/wotjr1649/tree-sitter-mssql'      = '2b9b2c787df238d47512e99ceda101e310968fc0'
    'https://github.com/wotjr1649/tree-sitter-rust'       = 'ae52483e9462d2f1f8e689650cf6191f3ce5df85'
    'https://github.com/wotjr1649/tree-sitter-typescript' = 'ac33dd86a7d3b390d7e29ddd25bf22e8724e5604'
}
# Dependency entries carry the requested rev; resolved packages add the commit they resolved to after '#'.
$expected = @($commits.GetEnumerator() | ForEach-Object {
        "git+$($_.Key)?rev=$($_.Value)"
        "git+$($_.Key)?rev=$($_.Value)#$($_.Value)"
    } | Sort-Object -CaseSensitive)
$metadata = cargo metadata --format-version 1 --locked
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed with exit code $LASTEXITCODE" }
$actual = @([regex]::Matches(($metadata -join ''), '"source":"(git\+[^"]+)"') |
        ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique -CaseSensitive)
$actual | ForEach-Object { "git source: $_" }
if (Compare-Object $expected $actual -CaseSensitive) {
    throw 'git sources differ from the recorded grammar commits'
}
'git sources match the recorded grammar commits'
