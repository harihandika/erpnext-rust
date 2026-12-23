"""Golden test `erp_transactions::selling_controller::{calculate_commission, calculate_contribution}`: dokumen
penjualan acak dijalankan oleh method asli `SellingController` (`calculate_commission`, `calculate_contribution`,
`validate_sales_team`) tanpa bench, lalu hasilnya (termasuk pesan error) dibandingkan dengan Rust.

Yang ditiru: presisi field, `round_floats_in`, `meta.get_field`, master Sales Person dan Sales Partner.

Pemakaian:
    python -I -B tools/golden/selling_commission.py <frappe/frappe> <erpnext/erpnext> <keluaran.json> [jumlah] [seed]
"""

import ast
import json
import math
import os
import random
import sys
from decimal import ROUND_HALF_UP, Decimal

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

frappe_dir, erpnext_dir, out_path = sys.argv[1:4]
COUNT = int(sys.argv[4]) if len(sys.argv) > 4 else 400
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 2026

PARTNERS = {"Mitra A": 5.0, "Mitra B": 7.5, "Mitra C": 0.0}
# nama: (aktif, tarif komisi)
PERSONS = {"Andi": (1, 2.0), "Budi": (1, 3.5), "Citra": (1, 0.0), "Dewi": (1, 12.25), "Eko": (0, 1.0)}
CURRENCY_FIELDS = {"amount_eligible_for_commission", "total_commission", "allocated_amount", "incentives",
                   "base_net_amount"}

env = Dict(currency_precision=2, rounding="Banker's Rounding (legacy)")


def precision_of(field):
    return env.currency_precision if field in CURRENCY_FIELDS else 3


class Thrown(Exception):
    pass


def throw(msg, *args, **kwargs):
    raise Thrown(str(msg))


class Row(Dict):
    def precision(self, field, parentfield=None):
        return precision_of(field)


def get_all(doctype, filters=None, fields=None, **kwargs):
    names = filters["name"][1]
    return [Row(name=n, enabled=PERSONS[n][0], commission_rate=PERSONS[n][1]) for n in PERSONS if n in names]


frappe = Dict(
    throw=throw,
    _dict=Dict,
    db=Dict(get_all=get_all),
    bold=lambda x: f"<strong>{x}</strong>",
    get_cached_value=lambda doctype, name, field: PARTNERS.get(name),
    get_system_settings=lambda key: env.rounding if key == "rounding_method" else None,
)
ns = {"frappe": frappe, "math": math, "Decimal": Decimal, "ROUND_HALF_UP": ROUND_HALF_UP,
      "_": lambda msg, *a, **k: msg, "throw": throw}
load_functions(
    os.path.join(frappe_dir, "utils", "data.py"),
    ["flt", "cint", "cstr", "rounded", "_bankers_rounding_legacy", "_round_away_from_zero", "_bankers_rounding"],
    ns,
)

METHODS = ["calculate_commission", "calculate_contribution", "validate_sales_team"]
path = os.path.join(erpnext_dir, "controllers", "selling_controller.py")
with open(path, encoding="utf-8") as f:
    tree = ast.parse(f.read(), filename=path)
cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "SellingController")
methods = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name in METHODS]
missing = set(METHODS) - {m.name for m in methods}
if missing:
    raise SystemExit(f"tidak ditemukan di SellingController: {sorted(missing)}")
module = ast.Module(
    body=[ast.ImportFrom("__future__", [ast.alias("annotations")], 0),
          ast.ClassDef("Methods", [], [], methods, [], type_params=[])],
    type_ignores=[],
)
exec(compile(ast.fix_missing_locations(module), path, "exec"), ns)


class Meta:
    def get_field(self, field):
        return True

    def get_translated_label(self, field):
        return "Commission Rate"


class Doc(Row, ns["Methods"]):
    meta = Meta()

    @property
    def items(self):  # `dict.items` menutupi atribut tabel `items`
        return self["items"]

    def get_inherited_sales_persons(self):  # tanpa dokumen sumber di kasus ini
        return set()

    def get_doc_before_save(self):
        return self.__dict__.get("previous")

    def has_value_changed(self, field):
        return self.get_doc_before_save().get(field) != self.get(field)

    def round_floats_in(self, doc, fieldnames=None):
        for field in fieldnames or ["allocated_percentage", "allocated_amount", "commission_rate", "incentives"]:
            doc[field] = ns["flt"](doc.get(field), precision_of(field))


def money(rng, high=100000):
    return round(rng.uniform(0, high), rng.choice([0, 2, 2, 3, 4]))


def split(rng, count):
    """Persentase tim: kadang pas 100, kadang tidak."""
    if count == 1:
        return [rng.choice([100, 100, 100, 99])]
    if count == 2:
        first = rng.choice([50, 60, 33.333, 70.5, round(rng.uniform(1, 99), 3)])
        return [first, rng.choice([round(100 - first, 3), round(100 - first, 3), round(99 - first, 3)])]
    first = rng.choice([33.33, 40, 25])
    second = rng.choice([33.33, 40, 25])
    return [first, second, round(100 - first - second, rng.choice([2, 3]))]


def make_case(rng):
    partner = rng.choice([None, "Mitra A", "Mitra B", "Mitra C"])
    names = rng.sample(["Andi", "Budi", "Citra", "Dewi"], rng.randint(0, 3))
    if names and rng.random() < 0.05:
        names[0] = "Eko"
    team = []
    for i, (name, pct) in enumerate(zip(names, split(rng, len(names)) if names else []), 1):
        team.append({"idx": i, "name": f"st{i}", "sales_person": name, "allocated_percentage": pct,
                     "commission_rate": rng.choice([None, 1.5, 4])})
    doc = {
        "sales_partner": partner,
        "commission_rate": rng.choice([None, None, 0, 2.5, 10, 33.3335, 101]),
        "items": [
            {"base_net_amount": money(rng), "grant_commission": rng.choice([0, 1, 1])}
            for _ in range(rng.randint(1, 5))
        ],
        "sales_team": team,
    }
    previous = None
    if rng.random() < 0.3:
        previous = {
            "sales_partner": rng.choice([partner, "Mitra A", "Mitra B"]),
            "commission_rate": rng.choice([doc["commission_rate"], 2.5, 9]),
            "sales_team": [
                {"name": row["name"], "sales_person": rng.choice([row["sales_person"], "Andi"]),
                 "commission_rate": rng.choice([0.5, 6])}
                for row in team if rng.random() < 0.6
            ],
        }
    return {
        "precision": rng.choice([0, 2, 2, 3]),
        "rounding": rng.choice(["Banker's Rounding (legacy)", "Banker's Rounding", "Commercial Rounding"]),
        "doc": doc,
        "previous": previous,
    }


def run(case):
    env.currency_precision = case["precision"]
    env.rounding = case["rounding"]
    values = case["doc"]
    doc = Doc(values)
    doc["items"] = [Row(r) for r in values["items"]]
    doc["sales_team"] = [Row(r) for r in values["sales_team"]]
    previous = case["previous"]
    if previous:
        previous = Row(previous, sales_team=[Row(r) for r in previous["sales_team"]])
    doc.__dict__["previous"] = previous
    try:
        doc.calculate_commission()
        doc.calculate_contribution()
    except Thrown as e:
        return {"error": str(e)}
    keys = ("commission_rate", "amount_eligible_for_commission", "total_commission")
    team_keys = ("allocated_percentage", "allocated_amount", "commission_rate", "incentives")
    return {**{k: doc.get(k) for k in keys}, "sales_team": [{k: r.get(k) for k in team_keys} for r in doc.sales_team]}


def main():
    rng = random.Random(SEED)
    cases = []
    while len(cases) < COUNT:
        case = make_case(rng)
        case["result"] = run(json.loads(json.dumps(case)))
        cases.append(case)
    errors = sum("error" in c["result"] for c in cases)
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump({"seed": SEED, "partners": PARTNERS, "persons": PERSONS, "cases": cases}, f, indent=None,
                  separators=(",", ":"), sort_keys=True)
        f.write("\n")
    print(f"{len(cases)} kasus ditulis ke {out_path} ({errors} di antaranya error)")


main()
