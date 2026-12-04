"""The three spellings this probe compares, and the conversions between them.

    python spell.py --self-test

Each form differs from Accord's current spelling in one respect, applied to
code only, never to text literals or comments:

  current    fn name(a: T) -> R      and, or, not, implies
  familiar   function name(a: T): R  and, or, not, implies
  symbolic   fn name(a: T) -> R      &&, ||, !, ==>

`to_form` writes current Accord in a form, `foreign` lists what a form
doesn't have, and `to_current` reads a form back into current Accord so
Accord's own checker can judge it. The conversion is token for token, so a
program means in every form what its current spelling means.
"""

import re
import sys
from pathlib import Path

FORMS = ("current", "familiar", "symbolic")
# Code, a text literal or a comment; only code is rewritten.
PIECES = re.compile(r'("(?:\\.|[^"\\])*"|//[^\n]*)')
FOREIGN = {
    "current": [],
    "familiar": [r"\bfn\b", r"->"],
    "symbolic": [r"\band\b", r"\bor\b", r"\bnot\b", r"\bimplies\b"],
}


def _code(text: str, rewrite) -> str:
    parts = PIECES.split(text)
    return "".join(part if i % 2 else rewrite(part) for i, part in enumerate(parts))


def _familiar(code: str) -> str:
    code = re.sub(r"\bfn\b", "function", code)
    return re.sub(r"\)\s*->\s*", "): ", code)


def _symbolic(code: str) -> str:
    code = re.sub(r"\bimplies\b", "==>", code)
    code = re.sub(r"\band\b", "&&", code)
    code = re.sub(r"\bor\b", "||", code)
    return re.sub(r"\bnot\b\s*", "!", code)


def _signature_colons(code: str) -> str:
    """`function f(...): R` back to `fn f(...) -> R`, matching the parameter list's parentheses."""
    out, i = [], 0
    for match in re.finditer(r"\bfunction\b", code):
        if match.start() < i:
            continue
        out.append(code[i:match.start()] + "fn")
        j = code.find("(", match.end())
        if j < 0:
            i = match.end()
            continue
        depth, k = 0, j
        while k < len(code):
            depth += {"(": 1, ")": -1}.get(code[k], 0)
            if depth == 0:
                break
            k += 1
        colon = re.match(r"\s*:\s*", code[k + 1:])
        if colon:
            out.append(code[match.end():k + 1] + " -> ")
            i = k + 1 + colon.end()
        else:
            out.append(code[match.end():k + 1])
            i = k + 1
    return "".join(out) + code[i:]


def to_form(text: str, form: str) -> str:
    if form == "current":
        return text
    return _code(text, _familiar if form == "familiar" else _symbolic)


def page(markdown: str, form: str) -> str:
    """A Markdown page in a form: fenced blocks and inline code are rewritten, prose isn't."""
    def fenced(m: re.Match) -> str:
        return m.group(1) + to_form(m.group(2), form) + m.group(3)

    parts = re.split(r"(```[^\n]*\n.*?```)", markdown, flags=re.S)
    out = []
    for i, part in enumerate(parts):
        if i % 2:
            out.append(re.sub(r"(```[^\n]*\n)(.*?)(```)", fenced, part, flags=re.S))
        else:
            out.append(re.sub(r"`([^`\n]+)`", lambda m: "`" + to_form(m.group(1), form) + "`", part))
    return "".join(out)


def foreign(text: str, form: str) -> list[str]:
    """What the text uses that its form doesn't have, outside literals and comments."""
    code = "".join(p for i, p in enumerate(PIECES.split(text)) if i % 2 == 0)
    return [m.group(0) for pattern in FOREIGN[form] for m in re.finditer(pattern, code)]


def to_current(text: str, form: str) -> str:
    if form == "current":
        return text
    if form == "familiar":
        return _code(text, _signature_colons)

    def back(code: str) -> str:
        code = code.replace("==>", "implies").replace("&&", "and").replace("||", "or")
        return re.sub(r"!(?!=)\s*", "not ", code)

    return _code(text, back)


def self_test() -> None:
    """Every E3 reference solution survives a round trip through each form and uses nothing foreign to it."""
    solutions = Path(__file__).resolve().parents[2] / "e3-agents-writing" / "solutions" / "accord"
    failures, count = [], 0
    for path in sorted(solutions.glob("*.accord")):
        source = path.read_text(encoding="utf-8")
        for form in FORMS:
            written = to_form(source, form)
            if foreign(written, form):
                failures.append(f"{path.name} {form}: foreign {foreign(written, form)}")
            if to_current(written, form) != source:
                failures.append(f"{path.name} {form}: round trip differs")
            count += 1
    literal = 'fn f(a: Bool) -> Text\n    // a and b\n{\n    if a { "x and not y" } else { "z" }\n}\n'
    if to_form(literal, "symbolic") != literal or foreign(literal, "symbolic"):
        failures.append("a literal or comment was rewritten")
    if failures:
        raise SystemExit("FAIL:\n" + "\n".join(failures))
    print(f"PASS: {count} round trips, none foreign to its form; literals and comments untouched")


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
    else:
        raise SystemExit(__doc__)
