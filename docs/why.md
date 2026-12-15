# Why Accord?

A customer paid $5 and asks for $2 back. You want to refund the
requested amount, up to what the customer paid.

You give a coding agent two rules. The refund can't exceed the payment,
and it can't exceed the request. Both inputs are nonnegative whole
numbers of cents. A function that always returns zero satisfies both rules.

Accord can prove that. You still owe the customer $2.

## What a proof can tell you

Accord can also find an [open case](concepts.md#what-the-compiler-checks).
For a payment and a
request of one cent each, the rules allow the function to return either
zero or one cent. Which did you mean?

Add a rule requiring the refund to equal either the payment or the
request. Now only the smaller amount satisfies all three rules.

You can write the purpose of the function in plain language with
[`intent`](contracts.md#clauses). You decide whether the rules capture
that purpose. The compiler checks the code against the rules and
[reports any it couldn't prove](receipt.md).

## Why build a language?

We built [Tesota](https://github.com/sequelcore/tesota) to check the
work of coding agents. We used
[Midspiral's LemmaScript](https://github.com/midspiral/LemmaScript) to
prove properties of TypeScript functions. One of the first rules we
ported to Accord decides [when a proof counts as a success](../conformance/cases/proof-outcome.accord).
A checker can exit successfully after verifying zero properties.
Tesota has to catch that.

We wanted the compiler to understand the contract well enough to help
us review changes to the rules themselves. Suppose an agent gets the
zero refund to pass by removing the third rule. Because contracts are
part of the language, [`accord diff`](diff.md) can compare the two
versions and tell you the guarantee got weaker.

By the time a check fails in continuous integration, an agent may have
written several more functions that rely on the mistake. We're working
to make verification fast enough to guide the agent's next edit.

[Write the refund contract](learn.md) and see how a change can pass both
examples and still break the contract.
