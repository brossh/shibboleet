# Runs the checks of the library one after another on the isolated test program.
# Do not touch the mouse meanwhile. AutoIt3_x64.exe is taken from -autoit.
param([string[]]$tests, [string]$autoit = "$PSScriptRoot\..\..\..\target\install\AutoIt3_x64.exe")
if (-not $tests) { $tests = (Get-ChildItem "$PSScriptRoot\*.au3" -Exclude Fixture.au3).BaseName }
$failed = 0
foreach ($test in $tests) {
    $out = [IO.Path]::GetTempFileName()
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $run = Start-Process $autoit -ArgumentList '/ErrorStdOut', "`"$PSScriptRoot\$test.au3`"" -Wait -PassThru -NoNewWindow -RedirectStandardOutput $out
    $text = Get-Content $out
    Remove-Item $out
    '{0} {1}: {2} checks, {3:n0} s' -f ($run.ExitCode ? 'FAIL' : 'PASS'), $test, ($text -match '^OK ').Count, $watch.Elapsed.TotalSeconds
    if ($run.ExitCode) { $failed++; $text | Select-Object -Last 90 | ForEach-Object { "    $_" } }
}
exit $failed
