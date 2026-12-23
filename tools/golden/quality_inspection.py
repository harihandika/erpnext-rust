"""Golden test Quality Inspection: `parse_reading` ERPNext asli dan rumus penerimaan (`frappe.safe_eval`).

Rumus dievaluasi dengan `eval` tanpa builtins dan global yang sama dengan `safe_eval` Frappe (int, float, long,
round). Hasil: "true", "false", "name:<nama>" (NameError), atau "error".

Pemakaian: python -I tools/golden/quality_inspection.py <folder erpnext/erpnext> <file keluaran> [jumlah] [seed]
"""

import json
import os
import random
import sys
from math import isfinite

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import load_functions  # noqa: E402

erpnext_dir, out = sys.argv[1], sys.argv[2]
count = int(sys.argv[3]) if len(sys.argv) > 3 else 1500
rng = random.Random(int(sys.argv[4]) if len(sys.argv) > 4 else 7)

namespace = {"isfinite": isfinite}
load_functions(
    os.path.join(erpnext_dir, "stock/doctype/quality_inspection/quality_inspection.py"),
    ["parse_reading"],
    namespace,
)
parse_reading = namespace["parse_reading"]

SEPARATORS = [(".", ","), (",", "."), (".", " "), (",", " "), (".", "'"), (".", ", "), (".", "")]
PIECES = ["0", "1", "5", "12", "123", "000", "1234", ",", ".", " ", "'", ", ", "-", "+", "e", "_", "inf", "nan", "x"]


def reading_case():
    decimal, comma = rng.choice(SEPARATORS)
    value = "".join(rng.choice(PIECES) for _ in range(rng.randint(1, 5)))
    if rng.random() < 0.4:
        groups = [str(rng.randint(1, 999))] + [f"{rng.randint(0, 999):03}" for _ in range(rng.randint(0, 3))]
        value = rng.choice(["", "-", " "]) + (comma or "").join(groups)
        if rng.random() < 0.5:
            value += decimal + str(rng.randint(0, 99))
    return [value, decimal, comma, parse_reading(value, decimal, comma)]


NAMES = ["reading_1", "reading_2", "reading_3", "mean", "reading_value", "min_value", "abs"]
NUMBERS = ["0", "1", "2", "2.5", "10", "-3", "0.1", "100", "7.25", "1e2"]
STRINGS = ["'A'", '"B"', "'ok'", "''", "'10'", "'2.5'"]


def atom(depth):
    pick = rng.random()
    if pick < 0.35:
        return rng.choice(NAMES)
    if pick < 0.6:
        return rng.choice(NUMBERS)
    if pick < 0.7:
        return rng.choice(STRINGS)
    if pick < 0.74:
        return rng.choice(["True", "False", "None"])
    if depth > 2:
        return rng.choice(NUMBERS)
    if pick < 0.82:
        return "(" + expression(depth + 1) + ")"
    if pick < 0.90:
        function = rng.choice(["float", "int", "round", "long"])
        args = expression(depth + 1)
        if function == "round" and rng.random() < 0.5:
            args += f", {rng.randint(0, 3)}"
        return f"{function}({args})"
    if pick < 0.93:
        return "-" + atom(depth + 1)
    if pick < 0.96:
        return "(" + ", ".join(atom(depth + 1) for _ in range(rng.randint(2, 3))) + ")"
    return "[" + ", ".join(atom(depth + 1) for _ in range(rng.randint(1, 3))) + "]"


def expression(depth=0):
    pick = rng.random()
    if depth > 2 or pick < 0.25:
        return atom(depth)
    left, right = atom(depth + 1), atom(depth + 1)
    if pick < 0.45:
        op = rng.choice(["+", "-", "*", "/", "//", "%", "**"])
        if op == "**":
            right = rng.choice(["0", "1", "2", "-1"])
        if op == "*" and (left[0] in "'\"([" or right[0] in "'\"(["):
            op = "+"
        return f"{left} {op} {right}"
    if pick < 0.70:
        op = rng.choice(["<", "<=", ">", ">=", "==", "!="])
        if rng.random() < 0.3:
            return f"{left} {op} {right} {rng.choice(['<', '<=', '>'])} {atom(depth + 1)}"
        return f"{left} {op} {right}"
    if pick < 0.76:
        return f"{left} {rng.choice(['in', 'not in'])} {rng.choice(['(1, 2.5, 10)', '(\"A\", \"ok\")', '\"AB ok 10\"', '[0, \"B\"]'])}"
    if pick < 0.90:
        return f"{expression(depth + 1)} {rng.choice(['and', 'or'])} {expression(depth + 1)}"
    if pick < 0.95:
        return f"not {expression(depth + 1)}"
    if pick < 0.98:
        return f"{left} if {expression(depth + 1)} else {right}"
    return rng.choice([f"{left} >", f"{left} {right}", f"({left}", f"{left} = {right}", ""])


def evaluate(formula, data):
    scope = {"__builtins__": {}, "int": int, "float": float, "long": int, "round": round}
    try:
        return "true" if eval(compile(formula, "<safe_eval>", "eval"), scope, dict(data)) else "false"
    except NameError as e:
        return "name:" + e.args[0].split()[1].strip("'")
    except Exception:
        return "error"


def formula_case():
    formula = expression()
    if rng.random() < 0.7:
        data = {f"reading_{i}": rng.choice([0.0, 1.0, 2.5, 10.0, -3.0, 7.25, 100.0]) for i in range(1, 4)}
        data["mean"] = rng.choice([0.0, 1.5, 2.5, 50.0])
    else:
        data = {"reading_value": rng.choice(["A", "B", "ok", "10", "2.5", "", None, "x"])}
    return [formula, data, evaluate(formula, data)]


result = {
    "readings": [reading_case() for _ in range(count // 2)],
    "formulas": [formula_case() for _ in range(count)],
}
with open(out, "w", encoding="utf-8", newline="\n") as f:
    json.dump(result, f, ensure_ascii=False, separators=(",", ":"))
    f.write("\n")
print(len(result["readings"]), "readings", len(result["formulas"]), "formulas")
from collections import Counter

print(Counter(r[2].split(":")[0] for r in result["formulas"]))
