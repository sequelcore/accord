"""Score the replies in replies.jsonl, or check the scorer with --self-test.

    python score.py --self-test
    python score.py

Needs ACCORD_E3_ACCORD set to an `accord` binary, and the solvers in
ACCORD_Z3 and ACCORD_CVC5, as E3 does.

Each reply's last code block is its file (the whole reply when it has none).
Anything its spelling doesn't have rejects it, as that spelling's parser
would; otherwise it is read back into current Accord and judged by Accord's
own checker and E3's hidden examples.
"""

import csv
import json
import random
import re
import sys
import tempfile
from pathlib import Path

import spell

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "e3-agents-writing"))
from e3 import TASKS, accord_receipt, check_accord, hidden_accord  # noqa: E402

ALTERNATIVES = ("familiar", "symbolic")
FRONT_END_GAIN = 0.10
SUCCESS_LOSS = 0.05


def code_of(reply: str) -> str:
    blocks = re.findall(r"```[^\n]*\n(.*?)```", reply, flags=re.S)
    return (blocks[-1] if blocks else reply).strip() + "\n"


def judge(reply: str, task: dict, form: str) -> dict:
    code = code_of(reply)
    found = spell.foreign(code, form)
    if found:
        return {"front_end": False, "accepted": False, "hidden_passed": 0, "hidden_total": len(task["examples"]),
                "success": False, "failure": "foreign spelling", "detail": " ".join(sorted(set(found)))}
    with tempfile.TemporaryDirectory(prefix="two-spellings-") as tmp:
        path = Path(tmp) / "answer.accord"
        path.write_text(spell.to_current(code, form), encoding="utf-8", newline="\n")
        receipt, raw = accord_receipt(path)
        if receipt is None or receipt.get("status") == "unavailable":
            raise SystemExit(f"the checker could not run: {raw[:500]}")
        if receipt["status"] == "rejected":
            message = next((d["message"] for d in receipt["diagnostics"] if d["severity"] == "error"), "")
            return {"front_end": False, "accepted": False, "hidden_passed": 0,
                    "hidden_total": len(task["examples"]), "success": False, "failure": "rejected", "detail": message}
        accepted = check_accord(path, task)["accepted"]
        passed = hidden_accord(path, task)
    success = accepted and all(passed)
    return {"front_end": True, "accepted": accepted, "hidden_passed": sum(passed), "hidden_total": len(passed),
            "success": success,
            "failure": "" if success else "not accepted" if not accepted else "hidden example", "detail": ""}


def self_test() -> None:
    solutions = HERE.parents[1] / "e3-agents-writing" / "solutions" / "accord"
    failures = []
    for task in TASKS:
        source = (solutions / (task["id"].split("-", 1)[1] + ".accord")).read_text(encoding="utf-8")
        for form in spell.FORMS:
            verdict = judge("Here it is.\n```accord\n" + spell.to_form(source, form) + "```\n", task, form)
            if not verdict["success"]:
                failures.append(f"{task['id']} {form}: {verdict['failure']} {verdict['detail']}")
    clamp = (solutions / "clamp.accord").read_text(encoding="utf-8")
    for form, wrong in (("familiar", clamp), ("symbolic", clamp), ("current", spell.to_form(clamp, "symbolic"))):
        verdict = judge("```\n" + wrong + "```", TASKS[0], form)
        if verdict["front_end"]:
            failures.append(f"clamp in another spelling was accepted as {form}")
    if failures:
        raise SystemExit("FAIL:\n" + "\n".join(failures))
    print(f"PASS: {len(TASKS)} reference solutions succeed in each of {len(spell.FORMS)} spellings; "
          "a solution in another spelling is rejected by each")


def interval(pairs: list[tuple[int, int]], seed: int = 3) -> tuple[float, float]:
    """A 95% paired bootstrap interval for the alternative's rate minus current's."""
    rng = random.Random(seed)
    diffs = sorted(sum(a - b for a, b in (rng.choice(pairs) for _ in pairs)) / len(pairs) for _ in range(10000))
    return diffs[249], diffs[9749]


def latest() -> list[dict]:
    """Each run's last attempt, without the runs OpenRouter refused for payment: they never reached the model."""
    runs = {}
    for line in (HERE / "replies.jsonl").read_text(encoding="utf-8").splitlines():
        r = json.loads(line)
        key = (r["model"], r["task"], r["form"], r["rep"])
        if key not in runs or r["attempt"] > runs[key]["attempt"]:
            runs[key] = r
    refused = {k for k, r in runs.items() if "402" in (r.get("error") or "")}
    print(f"excluded, refused for payment: {len(refused)} runs", flush=True)
    return [r for k, r in runs.items() if k not in refused]


def score() -> None:
    tasks = {t["id"]: t for t in TASKS}
    rows = []
    for r in sorted(latest(), key=lambda r: (r["model"], r["task"], r["form"], r["rep"])):
        verdict = judge(r["reply"], tasks[r["task"]], r["form"]) if r["reply"].strip() else {
            "front_end": False, "accepted": False, "hidden_passed": 0, "hidden_total": len(tasks[r["task"]]["examples"]),
            "success": False, "failure": "empty reply", "detail": r.get("error") or ""}
        rows.append({"model": r["model"], "resolved": r["resolved"], "task": r["task"], "form": r["form"],
                     "rep": r["rep"], "attempt": r["attempt"], **verdict})
        print(r["model"], r["task"], r["form"], r["rep"], verdict["failure"] or "success", flush=True)
    with open(HERE / "answers.csv", "w", encoding="utf-8", newline="") as out:
        writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)

    def rate(form: str, measure: str, model: str | None = None) -> str:
        cells = [r[measure] for r in rows if r["form"] == form and (model is None or r["model"] == model)]
        return f"{sum(cells)}/{len(cells)}"

    print("\nform: front end accepted, verified success")
    for form in spell.FORMS:
        print(f"  {form}: {rate(form, 'front_end')}, {rate(form, 'success')}")
    for model in sorted({r["model"] for r in rows}):
        print(f"  {model}: " + "; ".join(f"{f} {rate(f, 'front_end', model)}, {rate(f, 'success', model)}" for f in spell.FORMS))
    keyed = {(r["model"], r["task"], r["rep"], r["form"]): r for r in rows}
    for form in ALTERNATIVES:
        result = {}
        for measure in ("front_end", "success"):
            pairs = [(int(keyed[(m, t, p, form)][measure]), int(keyed[(m, t, p, "current")][measure]))
                     for (m, t, p, f) in keyed if f == "current" and (m, t, p, form) in keyed]
            diff = sum(a - b for a, b in pairs) / len(pairs)
            low, high = interval(pairs)
            result[measure] = diff
            print(f"{form} - current, {measure}: {diff:+.3f} [{low:+.3f}, {high:+.3f}] over {len(pairs)} pairs")
        adopt = result["front_end"] >= FRONT_END_GAIN and result["success"] >= -SUCCESS_LOSS
        print(f"  decision: {'adopt' if adopt else 'keep current'} the {form} spelling")
    for kind in ("foreign spelling", "rejected", "not accepted", "hidden example", "empty reply"):
        print(f"failures, {kind}: " + ", ".join(f"{f} {sum(r['failure'] == kind and r['form'] == f for r in rows)}" for f in spell.FORMS))


if __name__ == "__main__":
    self_test() if sys.argv[1:] == ["--self-test"] else score()
