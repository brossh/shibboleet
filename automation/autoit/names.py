"""Writes docs/AUTOMATION-NAMES.md, every name the interface gives to its controls, and
automation/autoit/FUNCTIONS.md, every function of the library with its comment.

Run it from the project folder after adding controls or functions: python automation/autoit/names.py
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "crates/gui/src"
NAME = re.compile(r'"([a-z][a-z0-9_]*(?:\.(?:[a-z0-9_]|\{[^}"]*\})+)+)"')
CALL = re.compile(r"automation::(?:named|field|check|button|combo|mark|text|resize|slider|columns)\(|\.anchor\(")


def code(path):
    text = path.read_text(encoding="utf-8")
    # Tests come last in every file.
    test = re.search(r"#\[cfg\(test\)\]\s*(?:pub(?:\(crate\))? )?mod \w+ \{", text)
    return text[: test.start()] if test else text


def shown(name):
    name = re.sub(r"\{[^}]*:x\}", "KEY", name)
    return re.sub(r"\{(\w*)[^}]*\}", lambda m: m[1].upper() or "N", name)


files = {
    p: code(p)
    for p in sorted(SOURCE.rglob("*.rs"))
    if "tests" not in p.stem and "/core/" not in p.as_posix() and p.stem not in ("i18n", "core_texts", "automation")
}
# A first word counts as a scope when some name with it is given to a control directly.
scopes = set()
for text in files.values():
    for call in CALL.finditer(text):
        for name in NAME.findall(text[call.end() : call.end() + 400].split(";")[0]):
            scopes.add(name.split(".")[0])

lines = [
    "# Names of the controls",
    "",
    "Made by `automation/autoit/names.py`, do not edit by hand. The rules are in",
    "[AUTOMATION.md](AUTOMATION.md). `KEY` is a key of this run of the program, `N` and",
    "other capitals stand for a number or a word. Inside a file window or a terminal the",
    "name follows `session.S.files.P.` or `session.S.terminal.P.`; a service of the login",
    "page follows `login.service.KEY.KIND.`, and SSH there follows `login.ssh.`.",
    "",
]
total = 0
for path, text in files.items():
    names = {
        shown(n) for n in NAME.findall(text)
        if n.split(".")[0] in scopes and not re.search(r"\.(txt|json|db|exe|dll|com|org|md|log|vssh|conf|rdp|ppk|pub|csv|zip|local)$", n)
    }
    if not names:
        continue
    total += len(names)
    lines += [f"## {path.relative_to(SOURCE).as_posix()}", ""] + [f"- `{n}`" for n in sorted(names)] + [""]
(ROOT / "docs/AUTOMATION-NAMES.md").write_text("\n".join(lines), encoding="utf-8", newline="\n")
print(total, "names")

# The library: in the order in which Shiba.au3 lists its files.
library = ROOT / "automation/autoit"
out = [
    "# Functions of Shiba.au3",
    "",
    "Made by `automation/autoit/names.py` from the comments in the folder `shiba`, do not edit",
    "by hand. The guide with examples is in [README.md](README.md). `@error` says why a function",
    "failed; `_Shiba_ErrorText` puts it into words.",
    "",
]
functions = 0
for name in re.findall(r'#include "shiba\\(\w+\.au3)"', (library / "Shiba.au3").read_text(encoding="utf-8")):
    source = (library / "shiba" / name).read_text(encoding="utf-8")
    about = re.match(r"#include-once\n((?:;.*\n)*)", source)
    out += [f"## {name[:-4]}", "", " ".join(line[1:].strip() for line in about[1].splitlines()), ""]
    for comment, signature in re.findall(r"(?m)((?:^;.*\n)*)^Func (_Shiba_\w+\(.*\))", source):
        said = " ".join(line[1:].strip() for line in comment.splitlines())
        out.append(f"- `{signature.replace('Const ByRef ', '').replace('ByRef ', '')}`" + (f": {said}" if said else ""))
        functions += 1
    out.append("")
(library / "FUNCTIONS.md").write_text("\n".join(out), encoding="utf-8", newline="\n")
print(functions, "functions")
