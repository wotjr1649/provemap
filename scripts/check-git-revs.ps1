# Fails unless every git source cargo resolves is one of the three grammar repositories at the commit recorded in
# docs/changes/0001-poc/plan.md ("Dependency pins"). CI runs it; run it locally the same way:
#   pwsh -NoProfile -File scripts/check-git-revs.ps1
$ErrorActionPreference = 'Stop'
$commits = [ordered]@{
    'https://github.com/wotjr1649/tree-sitter-mssql'      = '7e3202b53790e41c3d46a8a7643cd1f809f3afb8'
    'https://github.com/wotjr1649/tree-sitter-rust'       = '49ba3e8e70765bf6cc5e12db5bd4cbd5708bd1e6'
    'https://github.com/wotjr1649/tree-sitter-typescript' = 'c37edc69610d304fb2a11005ca9c4e52ad1f4863'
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
