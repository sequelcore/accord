# Do concurrent cold checks duplicate solver work?

**Registered before execution.** Exploratory Windows experiment for
[#286](https://github.com/sequelcore/accord/issues/286). Compare release
builds of `64a92fb` and `78063f2` under the same user profile. All clients
and their descendants share a Windows job restricted to three logical
processors. No other test suite runs during a batch.

## Method

- Use one, four and eight clients. Start with one suspended process per
  separate input directory, attach each to the job, check its affinity,
  then release the clients together. Time from the first resume. Each
  client receives the same relative path.
- Run twelve paired rounds in alternating revision order. Use fresh ledgers
  for identical, distinct, mixed and primed inputs, plus an identical-input
  control with isolated ledgers. The old compiler reads a local ledger.
  Directory junctions share that ledger across copies. The newer compiler
  uses `ACCORD_LEDGER_DIR`.
- Mix in a planted refutation. Compare every receipt with a single-client
  reference for the same source after removing only `reused` markers.
  Compare the two revisions too. Reject any false proof, unexplained
  difference or failure to prime.
- Collect wall time, individual completion times, job user and kernel CPU
  and peak job memory. Windows reports the highest combined committed
  memory charge, not peak resident memory. Count duplicate queries and
  acquisition delays separately in instrumented builds. A duplicate is
  another exchange of the same SMT script with the same solver. Time
  acquiring a slot includes scans and local waits.
- Report median, interquartile range and worst observation by workload.
  Treat a reduction as worth pursuing only if median CPU improves by at
  least 10% in both four- and eight-client identical cold batches and
  worst completion time regresses by at most 10% in both. Distinct inputs
  and separate ledgers distinguish contention from shared evidence.
  Do not generalize to uncapped computers or other systems.

[Job objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)
include child processes by default. The
[extended limit information](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_extended_limit_information)
provides the memory counter. The
[accounting information](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information)
includes exited processes.

## Reproduce on Windows

Use 64-bit Python 3.11 or later, the pinned Rust toolchain, Git and
`tar`. Set `ACCORD_Z3` and `ACCORD_CVC5` to the two pinned solver
executables. Use an unused temporary directory on a volume that supports
directory junctions. From this directory, with no other tests running,
run the following commands in a dedicated PowerShell session.

```powershell
$work = Join-Path $env:TEMP "accord-scheduler-$([guid]::NewGuid())"
$env:CARGO_BUILD_JOBS = 3
[System.Diagnostics.Process]::GetCurrentProcess().ProcessorAffinity = [IntPtr]7
python -B measure.py prepare $work
python -B measure.py smoke $work
python -B measure.py measure $work
python -B measure.py report $work
```

Stop on any failure. The smoke run covers every workload and checks the
instrumentation. It contributes no timings to the measurement. The harness
starts every client suspended, checks its job and processor mask, then
resumes it. The job limit also applies to the solvers. The compiler gets
its usual solver budget within that mask.

The `measurement` directory holds the hashes of the tools and inputs,
normalized reference receipt hashes and a row per batch in `results.jsonl`.
The report pairs rows by the round number. A delta is the newer revision
minus the older one. A positive time difference means a slower run.
The acquisition counter sums all the workers' waits. It can exceed the
elapsed time. The trace is a single diagnostic pass, so it cannot measure
the variability in duplicate work.

## Windows result

On Windows 11 build 26300, a Ryzen 5 5600X with 12 logical processors,
Rust 1.93.1, Z3 5.4.1 and cvc5 1.5.0, the shared-ledger result met the
registered thresholds. Only three processors were available to the job.
Every measured client matched its reference, including the refutations.
All 390 batches used mask 7. The smoke run and reference checks are
separate.

The older build is `64a92fb` and the newer one is `78063f2`. CPU is the median
combined user and kernel time of the job. Elapsed is the median time to
the last completion. Worst is the longest such time. All times are in
milliseconds. The percentage compares the two CPU medians.

| Workload | Clients | Old CPU | New CPU | Change | Old elapsed | New elapsed | Old worst | New worst |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| identical | 1 | 453.1 | 351.6 | -22.4% | 268.3 | 220.7 | 338.4 | 367.6 |
| identical | 4 | 1671.9 | 757.8 | -54.7% | 645.7 | 302.2 | 894.5 | 345.0 |
| identical | 8 | 3117.2 | 1343.8 | -56.9% | 1171.0 | 492.0 | 1346.0 | 559.0 |
| distinct | 1 | 437.5 | 359.4 | -17.9% | 287.9 | 219.4 | 358.7 | 286.8 |
| distinct | 4 | 1640.6 | 1484.4 | -9.5% | 625.4 | 542.5 | 826.3 | 626.4 |
| distinct | 8 | 3210.9 | 3023.4 | -5.8% | 1191.8 | 1104.4 | 1593.2 | 1483.3 |
| mixed | 1 | 156.3 | 171.9 | 10.0% | 167.4 | 144.0 | 218.0 | 161.0 |
| mixed | 4 | 1179.7 | 992.2 | -15.9% | 460.6 | 367.9 | 514.2 | 467.0 |
| mixed | 8 | 2539.1 | 1804.7 | -28.9% | 944.6 | 674.5 | 1229.6 | 752.6 |
| primed | 1 | 93.8 | 109.4 | 16.7% | 116.9 | 99.2 | 132.8 | 125.3 |
| primed | 4 | 453.1 | 507.8 | 12.1% | 184.4 | 189.9 | 223.9 | 203.0 |
| primed | 8 | 906.3 | 1007.8 | 11.2% | 334.2 | 364.5 | 459.3 | 491.0 |
| isolated | 1 | 367.2 | 335.9 | -8.5% | 255.8 | 214.9 | 321.2 | 241.5 |
| isolated | 4 | 1671.9 | 1476.6 | -11.7% | 615.9 | 534.6 | 728.6 | 559.6 |
| isolated | 8 | 3234.4 | 3101.6 | -4.1% | 1194.6 | 1114.0 | 1428.3 | 1363.5 |

At four clients the median paired CPU difference was −875 ms, with the
middle half from −957 to −852 ms. At eight it was −1797 ms, with the
middle half from −1953 to −1699 ms. In the separate diagnostic pass,
duplicate queries fell from 58 to zero and from 132 to zero. The newer
build made 20 exchanges in each batch, the cost of one client. With
separate ledgers it repeated 60 and 140 exchanges, just as the older
build did. This points to sharing completed work as a large part of the
saving. Across the twelve timed rounds the newer build reused one
obligation for 36 of 48 clients at four and 84 of 96 clients at eight.
Median peak committed memory at eight clients fell from 699 to 169 MiB.
The comparison spans multiple changes and cannot isolate the scheduler's
contribution.

Priming removed every exchange in the trace but raised median CPU at all
three sizes. Measure the cost of opening and validating the ledger next.
These workloads give no reason to enlarge the queue or add another
cross-process scheduling mechanism before a broader replication.

Run `python -B measure.py report .` to compute paired differences, quartiles,
worst observations, memory, reuse counts and the trace from the
[recorded batches](measurement/results.jsonl). The [tool and input hashes](measurement/builds.json)
and [normalized receipt hashes](measurement/references.json) identify this run.
The report initially expected a numeric round number. It now checks all
twelve stored labels in order. No batch was removed or rerun for the fix.
