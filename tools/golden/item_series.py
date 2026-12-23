"""Golden test `erp_stock_core::item_series` terhadap `ItemSeries` ERPNext asli.

Pemakaian: python -I tools/golden/item_series.py <folder erpnext/erpnext> <folder doctype erp_stock_core> <file keluaran> [jumlah] [seed]
"""

import json
import os
import random
import re
import sys
from difflib import get_close_matches

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from frappe_stub import Dict, load_functions  # noqa: E402

erpnext_dir, doctype_dir, out = sys.argv[1], sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 600
rng = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 11)

DATA_FIELDTYPES = (
    "Currency|Int|Long Int|Float|Percent|Check|Small Text|Long Text|Code|Text Editor|Markdown Editor|HTML Editor|Date|"
    "Datetime|Time|Text|Data|Link|Dynamic Link|Password|Select|Rating|Read Only|Attach|Attach Image|Signature|Color|"
    "Barcode|Geolocation|Duration|Icon|Phone|Autocomplete|JSON"
).split("|")


class Meta:
    def __init__(self, path):
        with open(path, encoding="utf-8") as f:
            self.doc = json.load(f)
        self.name = self.doc["name"]
        self.fields = [f["fieldname"] for f in self.doc["fields"]]

    def has_field(self, fieldname):
        return fieldname in self.fields

    def get_valid_columns(self):
        default = ["name", "owner", "creation", "modified", "modified_by", "docstatus", "idx"]
        return default + [f["fieldname"] for f in self.doc["fields"] if f["fieldtype"] in DATA_FIELDTYPES]


metas = {
    "Serial No": Meta(os.path.join(doctype_dir, "serial_no.json")),
    "Batch": Meta(os.path.join(doctype_dir, "batch.json")),
}


class NamingSeries:
    def __init__(self, series):
        self.series = series
        if "#" not in self.series:
            self.series += ".#####"


variables = ["FY", "TFY", "ABBR", "MM", "DD", "YY", "YYYY", "JJJ", "WW"]
ns = {
    "re": re,
    "get_close_matches": get_close_matches,
    "_": lambda s: s,
    "bold": lambda s: f"<strong>{s}</strong>",
    "frappe": Dict(get_meta=lambda dt: metas[dt]),
    "default_fields": ("doctype", "name", "owner", "creation", "modified", "modified_by", "docstatus", "idx"),
    "NamingSeries": NamingSeries,
    "has_custom_parser": lambda part: part in variables,
}
load_functions(os.path.join(erpnext_dir, "stock", "doctype", "item", "item_series.py"),
               ["DATE_PARTS", "ALLOWED_CHARACTER", "FIELD_PART", "FIELD_ALIASES", "ItemSeries"], ns)

TOKENS = ["SN-", "BATCH", "-", "/", " ", "#", "##", "#####", "{item}", "{item_code}", "{itme}", "{batch_id}",
          "{serial_no}", "{nama}", "{", "}", "YYYY", "MM", "DD", "FY", "ABBR", "X", "a1", "!", "%", "é", "_", "{ item }",
          "{x}{y}", "AB##", "##CD", "timestamp", "{posting_date}", "{supplier}", "{item_nme}"]


def series():
    parts = [rng.choice(TOKENS) for _ in range(rng.randrange(1, 5))]
    seps = [rng.choice([".", ".", ".", ""]) for _ in parts]
    text = "".join(p + s for p, s in zip(parts, seps))
    return text.strip() or "SN-"


cases = []
for _ in range(count):
    target, sample = rng.choice([("Serial No", "SN-"), ("Batch", "BATCH-")])
    text = series()
    item = Dict(serial_no_series=text)
    checker = ns["ItemSeries"](item, "serial_no_series", target, sample)
    checker.check_characters()
    checker.check_number_parts()
    checker.check_field_parts()
    if not checker.problems:
        checker.check_prefix()
    cases.append({"doctype": target, "sample_prefix": sample, "series": text, "problems": checker.problems})

with open(out, "w", encoding="utf-8") as f:
    json.dump(cases, f, ensure_ascii=False, indent=0)
print(len(cases), "kasus ->", out)
