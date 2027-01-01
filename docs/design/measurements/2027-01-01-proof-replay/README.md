# Does a certificate prove the postcondition Accord actually asked about?

Exploratory check registered on 2027-01-01, based on `a0b5a4d`, before the
first replay. [Issue 231](https://github.com/sequelcore/accord/issues/231)
asks whether a separate checker can bind a solver's evidence to a particular
postcondition. The [earlier survey](../2026-12-30-tier3-cpc-experiment/README.md)
found very poor coverage on Windows. This trial asks a narrower question
and checks what can go wrong even when a proof checker exits successfully.

## Decision rule

Use three inputs. [Adding one](next.accord) must establish strict increase
on its stated domain, [returning the argument](fault.accord) must fail, and
[Boolean list equality](../../../../conformance/cases/list-equal.accord)
must hold. Use the solvers in [the installation script](../../../../scripts/install-solvers.sh).
Only a complete proof of false checked against the exact original assertions
counts. A proof for a different query, even another true theorem, must miss.

Reject the design if it accepts any corruption, extra assumption, include,
trust step, truncated or oversized input, a missing checker, a timeout, a
solver disagreement or a proof for the faulty function. Record unsupported
cases as misses. Retain the existing verification path throughout.

Time five rounds per input, rotating fresh processes for Z3, cvc5, safe
cvc5 proof generation and independent checking where possible. Include
process start and output. Record the size of the proof and medians, with a
30 s limit per tool, at most 1 MiB per certificate and no network during
the run. Record aborted attempts and their causes. A trial on two true
postconditions can reject a design. It cannot establish general coverage
or justify accepting remote proofs. The broader [CI decision
rule](../../verified-ci-architecture.md#experiment) still applies.

## Result

Ethos confirmed all five proofs of strict increase and all five proofs of
Boolean list equality. Both solvers found the faulty postcondition false on
all five attempts. No control was accepted. Keep this as a local experiment.
A checker can reject a bad argument for the given query, but the two proofs
say little about the rest of the language.

| Input | Z3 | cvc5 | cvc5 with proof | Check | CPC bytes | Z3 proof bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Increase](next.smt2) | 107.99 | 109.36 | 125.84 | 49.80 | 2,606 | 952 |
| [Fault](fault.smt2) | 120.65 | 105.19 | 117.38 | — | — | — |
| [Equality](list-equal.smt2) | 95.74 | 99.52 | 117.44 | 38.72 | 406 | 253 |

Times are median milliseconds across [five rounds](rounds.tsv). The third
column of times includes solving. Checking includes preparing the reference,
screening the candidate and starting Ethos. CPC sizes include cvc5's answer
and enclosing list. Z3 sizes exclude the answer. Z3's proof terms were
available but did not go through an independent checker.

The experiment ran in an Ubuntu 26.04 x86-64 container with two CPUs, 3 GiB
of memory and networking disabled. The Linux solvers ran from a read-only
Windows host mount. Ethos ran from the image. Startup and file access make
these times unsuitable for predicting a CI speedup. Generating the proof and
checking it together took longer than solving again with either solver.

The unmodified compiler reported `incomplete` for `next`, `failed` for
`fault` and `verified` for `list-equal`. Checking the strict inequality
does not close the gap between a function that increases and one that adds
exactly one. The equality postcondition restates the body. Its proof needs
little reasoning about sequences.

### What the checker rejected

[replay.py](replay.py) hashes the entire captured query, then keeps the
commands through `check-sat` as the reference. Only the requests for a
model value and the reason for an unknown answer are omitted. The original
receipt's postcondition key matched that digest for every input.

- An unrelated true theorem and the faulty function have different keys.
  Even after replacing the key with the faulty query's key, Ethos rejected
  the proof. It also rejected a nonexistent premise and a new assumption
  of false.
- The input filter rejected a file include, a reset, two adjacent commands,
  a trust step, an unknown rule, truncation, an empty proof and a proof over
  1 MiB. Relabelling the proof for the unrelated theorem failed here too,
  because the declarations differ.
- A missing checker and a forced timeout both missed. Injected disagreements
  and unknown or absent answers failed the final decision even when the
  checker was assumed to have succeeded. The faulty query produced
  `sat`, so the checker never ran on that output.

Two earlier attempts failed. With an `.eo` suffix Ethos read the candidate
as a signature. With `.cpc` the proof redeclared symbols already bound by
`--reference`, so matching assumptions failed. The reader now checks the
declarations against the query and passes each symbol to Ethos just once.

After the first successful replay, we added the unknown-rule and relabelled
equality controls. An unknown rule reached Ethos, which refused it. We then
restricted the reader to the 14 rules observed in the two genuine proofs.
The table reports the full rerun with these changes.

### What remains trusted

The [CPC documentation](https://cvc5.github.io/docs/cvc5-1.5.0/proofs/output_cpc.html)
warns that unsupported rules can appear as trust steps and that a successful
process can report an incomplete proof. We require both solvers to return
`unsat`, a checked derivation of false, exit zero, exactly `correct` on
standard output and no diagnostic. Neither proof needed a trust step.

We still rely on Accord's translator, the local query and its key, the
reader, [Ethos](https://github.com/cvc5/ethos/blob/74756fb0c4a8be42e0867c4fb718c012172d5507/user_manual.md)
and the supplied CPC signatures, including the expert rules. Ethos runs
separately from cvc5 but both use the same calculus. The reader covers a
small flat format. It buffers local tool output before enforcing the proof
size limit. Never use it to accept files from another machine.

A useful next test is to compare the same queries with the
[Lean checker Logos](https://github.com/cvc5/logos) and measure how often
a checking rule is missing on real mutations and byte operations. This run
did not test Logos or establish that a checked proof validates the original
Accord source.

## Reproduce

From the repository root, put the compiler at the measured revision in a
fresh directory. The commands use Bash, a Rust toolchain with the project's
pinned version, and Python 3. Use the solver paths printed by the installer
for this platform.

```sh
trial="$PWD/docs/design/measurements/2027-01-01-proof-replay"
work=$(mktemp -d)
mkdir "$work/src" "$work/capture"
git archive a0b5a4ddc488c0fc1538eb10d338e0ef8350ce2b | tar -x -C "$work/src"
cd "$work/src"
bash scripts/install-solvers.sh "$work/solvers" | tee "$work/tools"
export ACCORD_Z3="$(sed -n 's/^ACCORD_Z3=//p' "$work/tools")"
export ACCORD_CVC5="$(sed -n 's/^ACCORD_CVC5=//p' "$work/tools")"
export ACCORD_CAPTURE="$work/capture" ACCORD_LEDGER=0
cp "$trial"/*.accord "$ACCORD_CAPTURE"
cargo build --release --locked --bin accord
for name in next fault list-equal; do
    input="$ACCORD_CAPTURE/$name.accord"
    if test "$name" = list-equal; then input=conformance/cases/list-equal.accord; fi
    target/release/accord check "$input" --json > "$work/$name.json" || echo "exit $?"
done
cat "$trial/capture.rs" >> crates/accord/src/solver.rs
cargo test --locked -p accord --lib capture_proof_inputs
for name in next fault list-equal; do
    cmp "$ACCORD_CAPTURE/$name.smt2" "$trial/$name.smt2" || exit 1
    python3 - "$work/$name.json" "$trial/$name.smt2" <<'PY'
import hashlib, json, pathlib, sys
receipt, script = map(pathlib.Path, sys.argv[1:])
obligations = json.loads(receipt.read_bytes())["definitions"][0]["obligations"]
keys = [o["key"] for o in obligations if o["kind"] == "postcondition"]
if keys != [hashlib.sha256(script.read_bytes()).hexdigest()]:
    raise SystemExit("postcondition key mismatch")
PY
    test "$?" = 0 || exit 1
done
```

On Linux x86-64, use Z3 5.4.1 and cvc5 1.5.0 from the installer. Build
[the Ethos revision pinned by cvc5](https://github.com/cvc5/cvc5/blob/cvc5-1.5.0/contrib/get-ethos-checker)
with a C++ compiler, CMake, Ninja and the GMP development headers. Use
the signatures from the same cvc5 release. The command below runs offline
once the archives and tools are present.

```sh
cd "$work"
curl -fLsS https://github.com/cvc5/ethos/archive/74756fb0c4a8be42e0867c4fb718c012172d5507.tar.gz -o ethos.tgz
curl -fLsS https://github.com/cvc5/cvc5/archive/refs/tags/cvc5-1.5.0.tar.gz -o cvc.tgz
sha256sum -c - <<'SUMS' || exit 1
9ff5152284bee1a9900e1de1c896d1ea77ce191e2e2b525aa84fc3e8d665f1bd  ethos.tgz
3a3b2de68c7600acafa5cb11af441f0055c6d338c97ac1266a48fd4e7da9b57f  cvc.tgz
SUMS
mkdir ethos cvc
tar -xzf ethos.tgz -C ethos --strip-components=1
tar -xzf cvc.tgz -C cvc --strip-components=1 cvc5-cvc5-1.5.0/proofs
cmake -S ethos -B build-ethos -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build-ethos -j2 --target ethos
export PATH="$work/build-ethos/src:$(dirname "$ACCORD_Z3"):$(dirname "$ACCORD_CVC5"):$PATH"
python3 "$trial/replay.py" "$work/cvc/proofs/eo/cpc"
```
