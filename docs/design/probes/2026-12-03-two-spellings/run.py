"""Ask each model to write each E3 task in each spelling, once per repetition.

Through OpenRouter: one message (the prompt, the reference page and the task
page, both in the run's spelling), no system prompt, no tools, no checker.

    OPENROUTER_API_KEY=... python run.py <model>[,<model>...] <repetitions>

Replies are appended to replies.jsonl beside this file. A run already there
with a non-empty reply is skipped, so an interrupted run resumes; an empty
reply is asked once more, and its first attempt is kept in the file.
"""

import concurrent.futures
import json
import os
import pathlib
import sys
import urllib.request

import spell

HERE = pathlib.Path(__file__).resolve().parent
E3 = HERE.parents[1] / "e3-agents-writing"
sys.path.insert(0, str(E3))
from e3 import TASKS, task_page  # noqa: E402

PROMPT = (HERE / "prompt.txt").read_text(encoding="utf-8")
REFERENCE = (E3 / "reference" / "accord.md").read_text(encoding="utf-8")
REPLIES = HERE / "replies.jsonl"


def message(task: dict, form: str) -> str:
    return PROMPT.format(reference=spell.page(REFERENCE, form).strip(), task=spell.page(task_page(task, "accord"), form).strip())


def ask(model: str, task: dict, form: str, rep: int, attempt: int) -> dict:
    body = {
        "model": model,
        "max_tokens": 16000,
        "usage": {"include": True},
        "messages": [{"role": "user", "content": message(task, form)}],
    }
    request = urllib.request.Request(
        "https://openrouter.ai/api/v1/chat/completions",
        data=json.dumps(body).encode(),
        headers={"Authorization": f"Bearer {os.environ['OPENROUTER_API_KEY']}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=600) as response:
            data = json.load(response)
        reply = data["choices"][0]["message"].get("content") or ""
        resolved, cost, error = data.get("model") or model, data.get("usage", {}).get("cost"), None
    except Exception as e:  # recorded, so the run is asked again on resume
        reply, resolved, cost, error = "", model, None, f"{type(e).__name__}: {e}"
    return {"model": model, "resolved": resolved, "task": task["id"], "form": form, "rep": rep,
            "attempt": attempt, "reply": reply, "cost_usd": cost, "error": error}


def done() -> dict:
    seen = {}
    if REPLIES.exists():
        for line in REPLIES.read_text(encoding="utf-8").splitlines():
            r = json.loads(line)
            key = (r["model"], r["task"], r["form"], r["rep"])
            seen[key] = max(seen.get(key, (0, False)), (r["attempt"], bool(r["reply"].strip())))
    return seen


def main() -> None:
    models, reps = sys.argv[1].split(","), int(sys.argv[2])
    seen = done()
    jobs = []
    for model in models:
        for task in TASKS:
            for form in spell.FORMS:
                for rep in range(1, reps + 1):
                    attempts, answered = seen.get((model, task["id"], form, rep), (0, False))
                    if not answered and attempts < 2:
                        jobs.append((model, task, form, rep, attempts + 1))
    print(f"{len(jobs)} runs to ask")
    with concurrent.futures.ThreadPoolExecutor(8) as pool, open(REPLIES, "a", encoding="utf-8", newline="\n") as out:
        for record in pool.map(lambda job: ask(*job), jobs):
            out.write(json.dumps(record, ensure_ascii=False) + "\n")
            out.flush()
            print(record["model"], record["task"], record["form"], record["rep"], record["attempt"],
                  record["cost_usd"], record["error"] or "")


if __name__ == "__main__":
    main()
