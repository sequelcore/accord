# Why Accord?

A coding agent gets a failing test to pass. Did it fix the bug or
change what the test accepts?

We built [Tesota](https://github.com/sequelcore/tesota) to check the
work of coding agents. Fernanda Graciolli at [Midspiral](https://midspiral.com/)
helped us distinguish between checking the steps an agent took and
checking the result it produced.

We used [LemmaScript](https://github.com/midspiral/LemmaScript) to prove
properties of Tesota's TypeScript functions. One of the first
[rules we brought to Accord](../conformance/cases/proof-outcome.accord)
came from Tesota itself. A checker can exit successfully without
verifying a single property. Tesota must never count that as a pass.

## Why a language?

We wanted to review a change to a guarantee as closely as a change to
the code. In Accord, the inputs a function accepts and the results it
promises are part of its definition. That gives the compiler enough
information for [`accord diff`](diff.md) to compare two versions and
show when a function accepts fewer inputs or promises less for the
same input.

We still have to decide whether the contract says what we meant.
A proof can tell us that the code follows every rule we wrote. It can
miss a [rule we left out](learn.md).

By the time continuous integration reports a failure, the agent may
have written several more functions that rely on the mistake. We're
working to make verification fast enough to guide the agent's next edit.
