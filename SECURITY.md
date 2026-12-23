# Security policy

Accord has no published release yet. Fixes land on `main`, and only `main`
is supported.

## Report a vulnerability

Report it privately through GitHub:
[report a vulnerability](https://github.com/sequelcore/accord/security/advisories/new).
Don't open a public issue with exploit details, credentials or private code.

Include:

- the commit, your system and the solver versions;
- the smallest program that shows the problem, without private code;
- the command you ran, what happened and what you expected.

The maintainers reproduce the report and coordinate the fix and its
disclosure with you. There is no response-time commitment and no bug bounty.

## What to report privately

- Checking or building a program causes an effect the program chose, such as
  writing a file or starting a command. A check runs a program's examples,
  and examples can't have effects.
- A running program goes beyond the effects it declares, except through
  `process`.
- A program is written so that it checks as `proved` when it isn't, in a way a
  reviewer wouldn't notice.

A wrong answer with no attacker involved, such as a false `proved` in ordinary
code or a generated module that behaves differently from its source, is a
serious bug but not a secret: open a public issue. If you aren't sure, report
it privately.

## Known limits

- **A ledger from someone else.** `accord check` reuses the outcomes stored in
  `.accord/` and can't tell who wrote them. Delete that folder before you
  check code you didn't write. Accord then checks everything again.
- **A program's declared effects.** `accord run` executes a program with your
  user's permissions, and one that declares
  [`process`](docs/effects.md#effects) can start others. Run only programs you
  trust.
- **Trusted components.** A [receipt](docs/receipt.md) lists what Accord trusts
  instead of proving. Report defects in Z3, cvc5 or clang to their projects.
