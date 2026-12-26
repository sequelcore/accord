# A verified command guard

The guard is a hook that reads a coding agent's shell command before it runs
and blocks destructive Git and `rm` commands. It is a port of those rules from
[cc-safety-net](https://github.com/kenryu42/claude-code-safety-net) (MIT, see
[its notice](../conformance/programs/safety-net/NOTICE)) at commit `a4abd5c9`,
written in Accord and built [natively](native.md).

It catches mistakes. It is not a sandbox: a script file, another language's
interpreter or a tool outside the rules can still delete data.

## Input and answer

Claude Code sends each `Bash` call to the hook on standard input:

```json
{
  "hook_event_name": "PreToolUse",
  "tool_name": "Bash",
  "tool_input": { "command": "git push --force origin main" },
  "cwd": "/srv/project"
}
```

To allow a call, the guard prints nothing and exits 0. To deny it, the guard
exits 0 and prints a decision:

```json
{
  "hookSpecificOutput": {
    "hookEventName": "PreToolUse",
    "permissionDecision": "deny",
    "permissionDecisionReason": "..."
  }
}
```

## What is proved

These are contracts on the decision functions. They apply to the parsed command
the functions receive, not to the shell text it came from.

| Part | Contract |
| --- | --- |
| Git and `rm` rules | A command that a rule describes, such as a forced push, gets a blocking verdict. `--force-with-lease` doesn't excuse `--force`. |
| Delete targets | On path segments, deleting the root, the home folder or the working folder, a path holding `..`, or a path outside the working and temp folders is never allowed. |
| Combined verdict | If any command in a line is blocked, the line isn't allowed. A later safe command doesn't override it. |
| Nested commands | Analysis of `sh -c`, `sudo` and similar ends, and nesting beyond the depth limit is blocked. |
| Hook answer | A blocked or malformed input is never answered with silence, and the deny text and exit code follow from the verdict. |

One claim is deliberately narrower than it sounds. That a block found at any
depth of nesting blocks the whole line is not fully proved: a failing example
covers the deeper levels.

## What is tested

The proofs start from a parsed command. These steps turn text into that command
and are covered by examples and by upstream's cases, not by proof:

- POSIX shell tokenizing, quoting and heredocs.
- Reading a word as a path, such as `~` or `$HOME`.
- JSON parsing and string escaping.
- Reading standard input and writing standard output.

So "a forced push is blocked however it is quoted or wrapped" is not a proved
claim. It holds for the syntax and wrappers the tests cover.

`scripts/check-safety-net.sh <empty folder>` builds the native guard, sends it
the cases of upstream's behavioral contract that are in scope, and compares
allow or deny with what upstream expects. It doesn't compare the rule or the
reason. The cases in scope are POSIX cases at upstream's default level and
policy that upstream allows, or blocks with a Git, `rm`, analysis or shell rule.
Each accepted difference is listed in
[upstream-failures](../conformance/programs/safety-net/upstream-failures).

## Fail closed

The guard denies what it can't read:

- Input that isn't valid JSON.
- A command it can't parse.
- Nesting beyond its depth limit.

If it can't write the deny decision, it exits 2, which Claude Code treats as a
block.

A hook that crashes or exits with another code would let the call run. Register
the hook with `"onFailure": "block"`, which needs Claude Code 2.1.295 or later;
see [Claude Code's hook reference](https://code.claude.com/docs/en/hooks).

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "/path/to/safety-net",
            "onFailure": "block"
          }
        ]
      }
    ]
  }
}
```

## Differences from upstream

The guard fixes two commands that upstream `a4abd5c9` allows. Everything after
`--` names a path, so neither word below is an option:

```text
git clean -f -- -n        removes the untracked file -n; it is not a dry run
git checkout -- . -b      discards changes under .; it creates no branch
```

It also leaves out parts of upstream:

- It doesn't relax Git rules in a temp-root repository or a linked worktree, so
  it blocks some local discards that upstream allows.
- It doesn't follow symbolic links. `rm` targets are judged as written, so a
  link inside the working folder that points outside it isn't detected.
- It has no rules for secrets, PowerShell, `find`, `xargs`, interpreters or
  custom policy.
