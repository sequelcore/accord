#!/usr/bin/env bash
# Stage 15.4's check against cc-safety-net: the cases of its behavioral contract
# that concern the port's scope, each given as a Claude Code PreToolUse call to
# the executable `accord build --target native` writes from
# conformance/programs/safety-net. The port must allow or deny as upstream
# expects, except in the cases conformance/programs/safety-net/upstream-failures
# lists; a listed case that matches upstream is an error too, so the list can't
# go stale. Only allow or deny is compared, not the rule or the reason.
#
# Usage: scripts/check-safety-net.sh <empty folder> [cc-safety-net repository]
# It needs git, a Rust toolchain, Bun, clang for an LLVM version native code is
# tested with (on the PATH, or named by ACCORD_CLANG), network access for the
# clone unless a local repository is given, and the solvers (ACCORD_Z3 and
# ACCORD_CVC5). The run's output is kept in the folder.
set -euo pipefail

work="${1:?usage: scripts/check-safety-net.sh <empty folder> [cc-safety-net repository]}"
repository="${2:-https://github.com/kenryu42/claude-code-safety-net}"
commit=a4abd5c9fdb14b36a56c967250b56d4872ca37f1
# The cases the filter below selects at that commit.
count=485
root="$(cd "$(dirname "$0")/.." && pwd)"
failures="$root/conformance/programs/safety-net/upstream-failures"

if [ -e "$work" ] && [ -n "$(ls -A "$work")" ]; then
  echo "$work: not empty" >&2
  exit 2
fi
mkdir -p "$work"
work="$(cd "$work" && pwd)"
repo="$work/cc-safety-net"
command -v bun > /dev/null || { echo "bun: not on the PATH" >&2; exit 2; }
git -c core.autocrlf=false clone --quiet --no-checkout "$repository" "$repo"
git -C "$repo" -c core.autocrlf=false checkout --quiet "$commit"

(cd "$root" && cargo build --release --quiet)
accord="${CARGO_TARGET_DIR:-$root/target}/release/accord"
"$accord" build "$root/conformance/programs/safety-net" --target native --out "$work/native"
guard="$work/native/safety-net"
if [ -f "$guard.exe" ]; then guard="$guard.exe"; fi

# The runner sits outside the clone and runs from the work folder, so the clone
# doesn't configure Bun. It imports only the cases and the test helper that
# builds upstream's default policy; no upstream dependency is installed.
cat > "$work/run.ts" <<'EOF'
import { writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [repo, guard, work] = process.argv.slice(2).map((path) => resolve(path));
const load = (path: string) => import(pathToFileURL(resolve(repo, path)).href);
const { behavioralContractCases } = await load('tests/gate/behavioral-contract-cases.ts');
const { policySnapshot } = await load('tests/helpers/policy.ts');

// The guard decides from text alone, so these folders needn't exist. Fixed
// names keep the outcomes the same wherever the work folder is: a workspace
// outside the home and temp folders, and two repositories under /tmp.
const home = '/home/guard-user';
const cases = behavioralContractCases({
  cwd: '/srv/guard/workspace',
  home,
  tempRepos: ['/tmp/guard-a', '/tmp/guard-b'],
});

const plain = (value: unknown) =>
  JSON.stringify(value, (_, item) =>
    item instanceof Map || item instanceof Set ? [...item] : item,
  );
const defaultPolicy = plain(policySnapshot({ version: 1, rules: [] }));

// Scope A: POSIX cases at the default level, with the default policy and no
// added environment, that upstream allows or blocks with a git, rm, analysis
// or shell rule. Every such allow case stays: allowing never depends on a
// family the port leaves out.
const selected = cases.filter(
  ({ options, expected }: any) =>
    options.shell === 'posix' &&
    !options.strict &&
    !options.paranoidRm &&
    !options.paranoidInterpreters &&
    !options.worktreeMode &&
    options.allowTmpdirVar &&
    options.envAssignments.size === 0 &&
    plain(options.policySnapshot) === defaultPolicy &&
    (expected.kind === 'allow' || /^(git|rm|analysis|shell)\./.test(expected.ruleId)),
);

const env: Record<string, string> = { HOME: home, TMPDIR: '/tmp', PATH: process.env.PATH ?? '' };
if (process.env.SystemRoot) env.SystemRoot = process.env.SystemRoot;

function decide(command: string, cwd: string): 'allow' | 'block' {
  const input = JSON.stringify({
    hook_event_name: 'PreToolUse',
    tool_name: 'Bash',
    tool_input: { command },
    cwd,
  });
  const run = Bun.spawnSync([guard], { cwd: work, env, stdin: Buffer.from(input), timeout: 10_000 });
  const output = run.stdout.toString();
  if (run.exitCode === 0 && output === '') return 'allow';
  if (run.exitCode === 0) {
    const answer = JSON.parse(output).hookSpecificOutput;
    if (answer?.hookEventName === 'PreToolUse' && answer.permissionDecision === 'deny') {
      return 'block';
    }
  }
  // A crash, a timeout or an unknown answer is neither outcome, so no entry in
  // upstream-failures covers it.
  throw new Error(`exit ${run.exitCode}: ${output}${run.stderr.toString()}`);
}

const ran: string[] = [];
const failed: string[] = [];
const details: string[] = [];
for (const { name, command, options, expected } of selected) {
  const label = name.replaceAll('\t', '\\t').replaceAll('\r', '\\r').replaceAll('\n', '\\n');
  let actual: 'allow' | 'block';
  try {
    actual = decide(command, options.cwd);
  } catch (error) {
    console.error(`${label}\n  ${JSON.stringify(command)}\n  ${error}`);
    process.exit(2);
  }
  ran.push(label);
  if (actual !== expected.kind) {
    failed.push(label);
    details.push(`${label}\n  expected ${expected.kind}, got ${actual}: ${JSON.stringify(command)}`);
  }
}

const lines = (rows: string[]) => rows.map((row) => `${row}\n`).join('');
writeFileSync(resolve(work, 'cases.ran'), lines(ran));
writeFileSync(resolve(work, 'cases.failed'), lines(failed));
writeFileSync(resolve(work, 'cases.log'), lines(details));
EOF
(cd "$work" && bun run.ts "$repo" "$guard" "$work")

export LC_ALL=C
ran="$(wc -l < "$work/cases.ran")"
if [ "$ran" -ne "$count" ] || [ -n "$(sort "$work/cases.ran" | uniq -d)" ]; then
  echo "expected $count cases with distinct names, ran $ran" >&2
  exit 1
fi
sort "$work/cases.failed" > "$work/failed"
{ grep -vE '^(#|$)' "$failures" || true; } | cut -f1 | sort > "$work/expected"
unexpected="$(comm -23 "$work/failed" "$work/expected")"
stale="$(comm -13 "$work/failed" "$work/expected")"
if [ -n "$unexpected" ]; then
  echo "differ from upstream, though upstream-failures doesn't list them:" >&2
  echo "$unexpected" >&2
fi
if [ -n "$stale" ]; then
  echo "listed in upstream-failures, though they didn't differ:" >&2
  echo "$stale" >&2
fi
echo "$((ran)) cases, $(($(wc -l < "$work/failed"))) differ from upstream (details in $work/cases.log)"
[ -z "$unexpected" ] && [ -z "$stale" ]
