# Write a contract

A customer asks for a refund. You can return up to the amount they paid.
If they ask for less, return exactly what they requested.

## Describe the inputs

Use whole cents. Both amounts must be nonnegative. A `requires` clause
makes that a condition callers must meet.

## Specify the result

The first two guarantees put a ceiling on the refund. Together they
still allow a refund of zero on every request. The third guarantee
requires the function to return one of the two amounts. Only the smaller
one can satisfy all three.

```accord
fn refund(paid: i32, requested: i32) -> i32
    requires paid >= 0 and requested >= 0
    ensures result <= paid
    ensures result <= requested
    ensures result == paid or result == requested
{
    if requested <= paid { requested } else { paid }
}

example refund(paid: 500, requested: 200) == 200
example refund(paid: 500, requested: 800) == 500
```

Save this as `refund.accord` and run `accord check refund.accord`, or
open the example in the playground. Check that all three guarantees
are proved and both examples pass.

## Find a missing case

Change the branch condition to `requested < 500`. Both examples use
a payment of 500, so both still pass. The contract also covers other
payments. Inspect the two counterexamples. In one, the refund exceeds
the payment. In the other, it exceeds the request. Restore
`requested <= paid` and check again.

Next, [run a program with arguments](run.md#count-seats) or
[see what happens when a helper promises too little](receipt.md#when-an-example-passes-but-the-proof-is-incomplete).
