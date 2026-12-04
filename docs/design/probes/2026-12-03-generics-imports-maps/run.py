"""Ask each model to read each version, once per repetition.

Through OpenRouter: one message (the prompt with the version filled in), no
system prompt, no tools.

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

HERE = pathlib.Path(__file__).resolve().parent
PROMPT = (HERE / "prompt.txt").read_text(encoding="utf-8")
REPLIES = HERE / "replies.jsonl"
# What each version fills in: how a package's name is qualified, and the
# function that gives a map or set with one more entry.
VERSIONS = {
    "A": {"pkg": "review.", "insert": "insert"},
    "B": {"pkg": "review::", "insert": "insert"},
    "C": {"pkg": "review.", "insert": "with"},
}


def message(version: str) -> str:
    code = (HERE / "variants" / f"{version}.txt").read_text(encoding="utf-8").strip()
    return PROMPT.format(code=code, **VERSIONS[version])


def ask(model: str, version: str, rep: int, attempt: int) -> dict:
    body = {
        "model": model,
        "max_tokens": 16000,
        "usage": {"include": True},
        "messages": [{"role": "user", "content": message(version)}],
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
    return {"model": model, "resolved": resolved, "version": version, "rep": rep,
            "attempt": attempt, "reply": reply, "cost_usd": cost, "error": error}


def done() -> dict:
    seen = {}
    if REPLIES.exists():
        for line in REPLIES.read_text(encoding="utf-8").splitlines():
            r = json.loads(line)
            key = (r["model"], r["version"], r["rep"])
            seen[key] = max(seen.get(key, (0, False)), (r["attempt"], bool(r["reply"].strip())))
    return seen


def main() -> None:
    models, reps = sys.argv[1].split(","), int(sys.argv[2])
    seen = done()
    jobs = []
    for model in models:
        for version in VERSIONS:
            for rep in range(1, reps + 1):
                attempts, answered = seen.get((model, version, rep), (0, False))
                if not answered and attempts < 2:
                    jobs.append((model, version, rep, attempts + 1))
    print(f"{len(jobs)} runs to ask")
    with concurrent.futures.ThreadPoolExecutor(8) as pool, open(REPLIES, "a", encoding="utf-8", newline="\n") as out:
        for record in pool.map(lambda job: ask(*job), jobs):
            out.write(json.dumps(record, ensure_ascii=False) + "\n")
            out.flush()
            print(record["model"], record["version"], record["rep"], record["attempt"],
                  record["cost_usd"], record["error"] or "")


if __name__ == "__main__":
    main()
