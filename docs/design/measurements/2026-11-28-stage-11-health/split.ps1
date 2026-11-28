# Runs `accord check <target> --json` once and prints its wall time and the
# processor time Accord itself used, apart from the solvers it starts: what is
# left of the wall time is spent waiting on Z3 and cvc5.
#
# Usage: powershell -File split.ps1 <accord> <target folder or file>
param([string]$Accord, [string]$Target)
$ledger = if (Test-Path $Target -PathType Container) { Join-Path $Target ".accord" } else { Join-Path (Split-Path $Target) ".accord" }
Remove-Item -Recurse -Force $ledger -ErrorAction SilentlyContinue
$out = [System.IO.Path]::GetTempFileName()
$watch = [System.Diagnostics.Stopwatch]::StartNew()
$p = Start-Process -FilePath $Accord -ArgumentList "check", "`"$Target`"", "--json" -NoNewWindow -PassThru -RedirectStandardOutput $out
$handle = $p.Handle  # keeps the process's times readable after it exits
$p.WaitForExit()
$watch.Stop()
Remove-Item $out
"{0}: wall {1:N1} s, accord's own processor time {2:N1} s (user {3:N1} s), exit {4}" -f $Target, $watch.Elapsed.TotalSeconds, $p.TotalProcessorTime.TotalSeconds, $p.UserProcessorTime.TotalSeconds, $p.ExitCode
