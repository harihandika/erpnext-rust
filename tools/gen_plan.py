"""Generate the structured work plan (docs/rencana-kerja) and tasks.csv.

Usage: python -I tools/gen_plan.py   (run from the erpnext-rust folder)

Inputs: data/erpnext_survey.json, data/plan_meta.json (from gen_docs.py), data/task_sources.json
(from collect_tasks.py).
"""
import csv
import json
import os
from collections import Counter, defaultdict

S = json.load(open("data/erpnext_survey.json", encoding="utf-8"))
META = json.load(open("data/plan_meta.json", encoding="utf-8"))
SRC = json.load(open("data/task_sources.json", encoding="utf-8"))
OUT = os.path.join("docs", "rencana-kerja")
os.makedirs(OUT, exist_ok=True)

dts = S["doctypes"]
mods = S["modules"]
DT_CRATE = META["doctype_crate"]
FASE = {c["name"]: c["fase"] for c in META["crates"]}
CRATE_DEPS = {c["name"]: c["deps"] for c in META["crates"]}
MODMETA = META["modules"]
DTI = SRC["doctype_info"]

CODE = {
    "Setup": "SET", "Accounts": "ACC", "Stock": "STK", "Selling": "SEL", "Buying": "BUY",
    "Manufacturing": "MFG", "Projects": "PRJ", "CRM": "CRM", "Assets": "AST", "Subcontracting": "SUB",
    "Support": "SUP", "Maintenance": "MNT", "Quality Management": "QMS", "Regional": "REG",
    "ERPNext Integrations": "INT", "Telephony": "TEL", "Communication": "COM", "Bulk Transaction": "BLK",
    "EDI": "EDI", "Portal": "PRT", "Utilities": "UTL",
}

WP = {
    "01": "Model dan skema",
    "02": "Master data",
    "03": "Settings",
    "04": "Logika inti (engine)",
    "05": "Dokumen transaksi",
    "06": "Pemetaan antar dokumen",
    "07": "Laporan",
    "08": "Job terjadwal dan event",
    "09": "Endpoint API",
    "10": "UI (bergantung keputusan frontend)",
    "11": "Uji integrasi dan penerimaan modul",
}

DOD = {
    "01": "Struct Rust dibangkitkan dari JSON DocType (termasuk child table); tabel kompatibel dengan skema `tab<DocType>`; round-trip baca/tulis lulus.",
    "02": "Validasi, naming, default, dan permission sama dengan Python; hook controller diport; tes Python DocType ini diport dan lulus.",
    "03": "Nilai default dan validasi sama dengan Python; dibaca lewat API settings `frappe_core`.",
    "04": "Fungsi publik diport dengan unit test; untuk perhitungan uang/stok ada golden test yang dibandingkan dengan output Python.",
    "05": "Siklus Draft -> Submit -> Cancel -> Amend berjalan; posting GL/stok (bila ada) identik dengan Python pada data uji (differential test); status dokumen sumber ikut ter-update; tes Python diport dan lulus.",
    "06": "Pemetaan berbasis metadata (dokumen generik), tanpa dependensi crate ke modul sumber; hasil sama dengan `get_mapped_doc` Python untuk data uji.",
    "07": "Filter, kolom, dan total sama dengan laporan Python pada data uji yang sama.",
    "08": "Terdaftar di scheduler/event bus `frappe_core`; idempoten bila diulang; dicatat di log job.",
    "09": "Kontrak request/response terdokumentasi; permission dicek; tes API lulus.",
    "10": "Form/list berfungsi setara dengan JS lama sesuai keputusan frontend.",
    "11": "Alur bisnis utama modul berjalan ujung ke ujung di Rust dan hasilnya cocok dengan ERPNext Python.",
}

POINTS = {"S": 1, "M": 3, "L": 8, "XL": 20}


def size_of(loc):
    if loc <= 150:
        return "S"
    if loc <= 600:
        return "M"
    if loc <= 1500:
        return "L"
    return "XL"


tasks = []
counters = Counter()


def add(code, wp, modul, crate, judul, sumber, ukuran, deps, catatan=""):
    counters[(code, wp)] += 1
    tid = f"{code}-{wp}-{counters[(code, wp)]:03d}"
    tasks.append({
        "id": tid, "fase": FASE[crate], "modul": modul, "crate": crate, "paket": f"{code}-{wp}",
        "paket_nama": WP.get(wp, wp), "tugas": judul, "sumber": sumber, "ukuran": ukuran,
        "poin": POINTS[ukuran], "bergantung_pada": ", ".join(deps), "catatan": catatan,
        "kriteria_selesai": DOD.get(wp, ""),
    })
    return tid


# ------------------------------------------------------------------ fase 0: frappe_core
FRM_WP = {
    "01": "Fondasi proyek",
    "02": "Metadata dan model",
    "03": "Database dan persistensi",
    "04": "Siklus dokumen",
    "05": "Permission dan pengguna",
    "06": "API",
    "07": "Job, scheduler, realtime",
    "08": "Laporan, cetak, email",
    "09": "Fitur kolaborasi dan utilitas",
    "10": "DocType bawaan Frappe",
    "11": "Pengujian dan migrasi",
}
FRM = [
    ("01", "Workspace Cargo, CI (fmt, clippy, test), konvensi error dan logging", "M", []),
    ("01", "Konfigurasi site/tenant (satu site = satu database), secrets, environment", "M", ["FRM-01-001"]),
    ("01", "Keputusan arsitektur tertulis: strategi migrasi, codegen vs runtime, frontend (lihat README)", "S", []),
    ("02", "Parser JSON DocType: field, tipe, opsi, permission, flag (istable, issingle, is_tree, is_submittable)", "M", ["FRM-01-001"]),
    ("02", "Codegen struct Rust + child table dari JSON DocType (build script)", "L", ["FRM-02-001"]),
    ("02", "Tipe field: Data, Link, Dynamic Link, Select, Currency, Float, Int, Check, Date, Datetime, Text, JSON, Table, Attach", "M", ["FRM-02-001"]),
    ("02", "Custom Field dan Property Setter (perubahan DocType saat runtime)", "L", ["FRM-02-002", "FRM-03-001"]),
    ("02", "Aritmetika uang dan presisi: port flt(), cint(), aturan precision per field/mata uang (rust_decimal)", "M", []),
    ("03", "Lapisan database (sqlx) untuk MariaDB dan PostgreSQL, transaksi, pool koneksi", "L", ["FRM-01-001"]),
    ("03", "Pembuatan/sinkronisasi tabel tab<DocType> dan kolom standar (name, owner, creation, modified, docstatus, idx, parent*)", "L", ["FRM-02-002", "FRM-03-001"]),
    ("03", "Query builder generik: get_all, get_value, get_list dengan filter, urutan, paging", "M", ["FRM-03-001"]),
    ("03", "Single DocType (settings) dan cache nilai", "S", ["FRM-03-002"]),
    ("03", "Nested set untuk DocType pohon (lft/rgt, rebuild, pindah node)", "M", ["FRM-03-002"]),
    ("03", "Locking baris dan penanganan konkurensi (for update, retry deadlock)", "M", ["FRM-03-001"]),
    ("04", "Trait DocController dengan hook validate, before_save, on_update, on_submit, on_cancel, on_trash, dll.", "M", ["FRM-02-002"]),
    ("04", "Pipeline insert/save/submit/cancel/amend/delete dalam satu transaksi DB", "L", ["FRM-04-001", "FRM-03-002"]),
    ("04", "Validasi generik: mandatory, Link ada, Select valid, fetch_from, allow_on_submit, unique", "M", ["FRM-04-002"]),
    ("04", "Naming: naming series (tabSeries), autoname field/hash/format, amend NAMA-1", "M", ["FRM-04-002", "FRM-03-006"]),
    ("04", "Event bus doc_events (hook lintas modul) dan registri hook per app", "M", ["FRM-04-001"]),
    ("05", "User, Role, sesi login, token API, password hashing", "L", ["FRM-03-002"]),
    ("05", "Role permission per DocType (read/write/create/submit/cancel/amend/report/export/print/share)", "M", ["FRM-05-001", "FRM-02-001"]),
    ("05", "User Permission (pembatasan record) dan filter permission_query_conditions/has_permission", "L", ["FRM-05-002", "FRM-03-003"]),
    ("05", "Permission level per field (permlevel) dan share dokumen", "M", ["FRM-05-002"]),
    ("06", "Server HTTP (axum): /api/resource/<DocType> CRUD generik", "M", ["FRM-04-002", "FRM-05-002"]),
    ("06", "/api/method/<path>: registri fungsi whitelist dengan tipe argumen", "M", ["FRM-06-001"]),
    ("06", "Query pencarian Link field (search_link) dan registri query kustom", "M", ["FRM-06-002"]),
    ("06", "Kompatibilitas API desk Frappe (frappe.client, frappe.desk.*) bila memilih UI lama", "XL", ["FRM-06-002"]),
    ("07", "Antrian job latar belakang persisten (enqueue, retry, timeout, antrian short/long)", "L", ["FRM-03-001"]),
    ("07", "Scheduler cron (all, hourly, daily, weekly, monthly, versi _long, cron kustom)", "M", ["FRM-07-001"]),
    ("07", "Realtime (WebSocket) untuk notifikasi dan progress", "M", ["FRM-06-001"]),
    ("08", "Kerangka laporan: Script Report, Query Report, Report Builder; filter dan ekspor", "L", ["FRM-06-002", "FRM-03-003"]),
    ("08", "Print Format (template HTML) dan render PDF, Letter Head, Print Heading", "L", ["FRM-06-001"]),
    ("08", "Email keluar/masuk, Email Template, Notification, Email Account", "L", ["FRM-07-001"]),
    ("09", "Version (riwayat perubahan field), Comment, Activity log", "M", ["FRM-04-002"]),
    ("09", "Assignment (ToDo), Tag, Auto Repeat (dokumen berulang)", "M", ["FRM-04-002", "FRM-07-002"]),
    ("09", "File attachment dan penyimpanan file", "M", ["FRM-06-001"]),
    ("09", "Data Import/Export (CSV/Excel) generik per DocType", "L", ["FRM-04-002"]),
    ("09", "Rename dokumen dan pembaruan semua Link yang merujuk", "M", ["FRM-04-002"]),
    ("09", "Terjemahan dan format angka/tanggal/mata uang per pengguna", "M", []),
    ("10", "DocType bawaan: Currency, Country, Language, Gender, Salutation", "S", ["FRM-04-002"]),
    ("10", "DocType bawaan: Address, Contact, Dynamic Link (relasi ke Customer/Supplier/Lead)", "M", ["FRM-04-002"]),
    ("10", "DocType bawaan: UTM Campaign/Source/Medium, Module Def, Error Log, Event", "S", ["FRM-04-002"]),
    ("10", "Boot, startup, domains, dan konfigurasi app (port erpnext/startup, domains, config, hooks.py)", "M", ["FRM-04-005"]),
    ("11", "Harness differential test: jalankan skenario yang sama di ERPNext Python dan Rust, bandingkan GL/SLE/total", "L", ["FRM-03-002"]),
    ("11", "Data uji dan fixture standar (Company, Item, Customer, Supplier) untuk semua modul", "M", ["FRM-11-001"]),
    ("11", "Migrasi data dari database ERPNext yang ada (bila memilih skema baru) atau verifikasi kompatibilitas skema", "L", ["FRM-03-002"]),
]
frm_counter = Counter()
for wp, judul, size, deps in FRM:
    frm_counter[wp] += 1
    tid = f"FRM-{wp}-{frm_counter[wp]:03d}"
    tasks.append({
        "id": tid, "fase": 0, "modul": "Frappe Framework", "crate": "frappe_core", "paket": f"FRM-{wp}",
        "paket_nama": FRM_WP[wp], "tugas": judul, "sumber": "Frappe Framework (lihat docs/00-frappe-framework.md)",
        "ukuran": size, "poin": POINTS[size], "bergantung_pada": ", ".join(deps), "catatan": "",
        "kriteria_selesai": "Fitur berjalan dengan tes otomatis; dipakai minimal oleh modul pilot Quality Management.",
    })
FRM_DONE = "FRM-04-002"  # pipeline dokumen: prasyarat minimal setiap modul

# ------------------------------------------------------------------ helpers per module
ENGINE_CRATE_OVERRIDE = {
    "erpnext/accounts/general_ledger.py": "erp_accounts_core",
    "erpnext/accounts/utils.py": "erp_accounts_core",
    "erpnext/accounts/party.py": "erp_party",
    "erpnext/accounts/doctype/pricing_rule/utils.py": "erp_transactions",
    "erpnext/stock/get_item_details.py": "erp_transactions",
    "erpnext/stock/stock_ledger.py": "erp_stock_core",
    "erpnext/stock/valuation.py": "erp_stock_core",
    "erpnext/stock/utils.py": "erp_stock_core",
}


def engine_crate(e, default):
    f = e["file"]
    if f in ENGINE_CRATE_OVERRIDE:
        return ENGINE_CRATE_OVERRIDE[f]
    if f.startswith("erpnext/stock/services/"):
        return "erp_stock_core"
    # file inside a DocType folder follows that DocType's crate
    parts = f.split("/")
    if "doctype" in parts:
        folder = parts[parts.index("doctype") + 1]
        for name in dts:
            if name.replace(" ", "_").replace("-", "_").lower() == folder:
                return DT_CRATE.get(name, default)
    return default


def dt_type(v):
    if v["submittable"]:
        return "Transaksi"
    if v["single"]:
        return "Settings"
    return "Master (pohon)" if v["tree"] else "Master"


module_wp_ids = defaultdict(lambda: defaultdict(list))  # code -> wp -> [task ids]

# ------------------------------------------------------------------ shared transactions (controllers)
TRX_DESC = {
    "accounts_controller.py": "AccountsController: mata uang, kurs, pihak, jadwal pembayaran, uang muka, pembulatan",
    "stock_controller.py": "StockController: posting SLE, GL perpetual inventory, serial/batch, Quality Inspection",
    "selling_controller.py": "SellingController: validasi penjualan, harga di bawah valuasi, Sales Team",
    "buying_controller.py": "BuyingController: validasi pembelian, landed cost, valuasi item masuk, aset dari pembelian",
    "subcontracting_controller.py": "SubcontractingController: bahan dikirim/diterima subkontraktor",
    "subcontracting_inward_controller.py": "Subkontrak masuk (bahan dari pelanggan)",
    "taxes_and_totals.py": "Hitung baris, diskon, pajak berantai, pembulatan, grand total (juga dipakai frontend)",
    "sales_and_purchase_return.py": "Retur penjualan/pembelian, credit/debit note",
    "status_updater.py": "StatusUpdater berbasis konfigurasi: per_billed, per_delivered, per_received",
    "queries.py": "Query pencarian Link field (item, customer, batch, akun, dll.)",
    "transaction_base.py": "TransactionBase: validasi UOM, tanggal, dan dasar semua transaksi",
}
TRX_CRATE_OVERRIDE = {"subcontracting_controller.py": "erp_subcontracting",
                      "subcontracting_inward_controller.py": "erp_subcontracting"}
trx_ids = {}
for e in sorted((e for e in SRC["engines"] if e["owner"] == "controllers"), key=lambda e: -e["loc"]):
    fn = os.path.basename(e["file"])
    crate = TRX_CRATE_OVERRIDE.get(fn, "erp_transactions")
    deps = [FRM_DONE, "FRM-02-005"]
    if fn in ("selling_controller.py", "buying_controller.py"):
        deps += [trx_ids.get("stock_controller.py", "TRX-04-?")]
    judul = f"Port `{fn}`: {TRX_DESC.get(fn, 'logika transaksi bersama')}"
    tid = add("TRX", "04", "Mesin transaksi bersama", crate, judul, e["file"], size_of(e["loc"]), deps,
              f"{e['loc']} baris Python")
    trx_ids[fn] = tid
    module_wp_ids["TRX"]["04"].append(tid)
# fix forward references (selling/buying depend on stock controller)
for t in tasks:
    if t["bergantung_pada"] and "TRX-04-?" in t["bergantung_pada"]:
        t["bergantung_pada"] = t["bergantung_pada"].replace("TRX-04-?", trx_ids["stock_controller.py"])
TRX_FILES = {"erpnext/stock/get_item_details.py", "erpnext/accounts/doctype/pricing_rule/utils.py"}
for a_file, judul_extra in (("erpnext/stock/get_item_details.py", "get_item_details: default item, harga, UOM, gudang, pajak per baris"),
                            ("erpnext/accounts/doctype/pricing_rule/utils.py", "Pricing Rule dan Promotional Scheme")):
    e = next((x for x in SRC["engines"] if x["file"] == a_file), None)
    if e:
        tid = add("TRX", "04", "Mesin transaksi bersama", "erp_transactions", f"Port `{os.path.basename(a_file)}`: {judul_extra}",
                  a_file, size_of(e["loc"]), [trx_ids.get("accounts_controller.py", FRM_DONE)], f"{e['loc']} baris Python")
        module_wp_ids["TRX"]["04"].append(tid)
for j in (x for x in SRC["jobs"] if x["owner"] == "controllers"):
    tid = add("TRX", "08", "Mesin transaksi bersama", "erp_transactions", f"Job {j['freq']}: `{j['handler']}`",
              "erpnext/hooks.py", "S", ["FRM-07-002"])
    module_wp_ids["TRX"]["08"].append(tid)
api_by_file = defaultdict(list)
for a in SRC["apis"]:
    api_by_file[(a["owner"], a["file"])].append(a["func"])
for (owner, f), funcs in sorted(api_by_file.items()):
    if owner != "controllers":
        continue
    crate = TRX_CRATE_OVERRIDE.get(os.path.basename(f), "erp_transactions")
    tid = add("TRX", "09", "Mesin transaksi bersama", crate, f"Endpoint API di `{os.path.basename(f)}` ({len(funcs)})", f,
              size_of(len(funcs) * 25), ["FRM-06-002"], ", ".join(sorted(funcs)))
    module_wp_ids["TRX"]["09"].append(tid)
for mp in (m for m in SRC["mappings"] if m["owner"] == "controllers"):
    crate = TRX_CRATE_OVERRIDE.get(os.path.basename(mp["file"]), "erp_transactions")
    tid = add("TRX", "06", "Mesin transaksi bersama", crate, f"`{mp['func']}` ({os.path.basename(mp['file'])})",
              mp["file"], "S", [trx_ids[os.path.basename(mp["file"])]],
              "Pemetaan bagian dari controller; DocType sumber/tujuan ditentukan saat runtime")
    module_wp_ids["TRX"]["06"].append(tid)
tid = add("TRX", "11", "Mesin transaksi bersama", "erp_transactions",
          "Golden test taxes_and_totals dan pricing: skenario diskon, pajak inklusif, multi-mata uang, pembulatan",
          "erpnext/controllers/tests", "L",
          [trx_ids[f] for f in ("taxes_and_totals.py", "accounts_controller.py", "stock_controller.py")]
          + [t["id"] for t in tasks if t["tugas"].startswith("Port `utils.py`: Pricing Rule")])
module_wp_ids["TRX"]["11"].append(tid)

# ------------------------------------------------------------------ modules
reports_by = defaultdict(list)
for r in SRC["reports"]:
    reports_by[r["owner"]].append(r)
maps_by = defaultdict(list)
for m in SRC["mappings"]:
    maps_by[m["owner"]].append(m)
jobs_by = defaultdict(list)
for j in SRC["jobs"]:
    jobs_by[j["owner"]].append(j)
events_by = defaultdict(list)
for d in SRC["doc_events"]:
    events_by[d["owner"]].append(d)
engines_by = defaultdict(list)
for e in SRC["engines"]:
    engines_by[e["owner"]].append(e)


def dt_owner_module(name):
    return dts[name]["module"] if name in dts else None


for modul in sorted(MODMETA, key=lambda m: MODMETA[m]["no"]):
    code = CODE[modul]
    mm = MODMETA[modul]
    default = mm["default_crate"]
    mine = {k: v for k, v in dts.items() if v["module"] == modul}
    ids = module_wp_ids[code]

    # 01 model per crate
    by_crate = defaultdict(list)
    for k in mine:
        by_crate[DT_CRATE[k]].append(k)
    model_of = {}
    for crate in sorted(by_crate, key=lambda c: FASE[c]):
        names = sorted(by_crate[crate])
        n_fields = sum(dts[k]["fields"] for k in names)
        tid = add(code, "01", modul, crate, f"Model {len(names)} DocType ({sum(1 for k in names if dts[k]['istable'])} child table) untuk `{crate}`",
                  f"erpnext/{mm['folder']}/doctype/*/*.json", size_of(n_fields), ["FRM-02-002", "FRM-03-002"],
                  f"{n_fields} field")
        model_of[crate] = tid
        ids["01"].append(tid)

    # 02 masters, 03 settings
    for k in sorted(k for k, v in mine.items() if not v["istable"] and not v["submittable"]):
        v = mine[k]
        wp = "03" if v["single"] else "02"
        info = DTI.get(k, {})
        crate = DT_CRATE[k]
        kids = [t for t in v["tables"] if t in dts and dts[t]["istable"]]
        note = f"{v['py_loc']} baris controller, {info.get('test_loc', 0)} baris tes"
        if kids:
            note += f"; child: {', '.join(kids)}"
        deps = [model_of[crate], FRM_DONE]
        if v["tree"]:
            deps.append("FRM-03-005")
        tid = add(code, wp, modul, crate, f"{dt_type(v)}: {k}", info.get("path", ""),
                  size_of(v["py_loc"] + info.get("test_loc", 0) // 3), deps, note)
        ids[wp].append(tid)

    # 04 engines (non-DocType Python); small files grouped. Files ported in the TRX plan are skipped.
    small = defaultdict(list)
    for e in sorted(engines_by.get(modul, []), key=lambda e: -e["loc"]):
        if e["file"] in TRX_FILES:
            continue
        crate = engine_crate(e, default)
        if e["loc"] < 80:
            small[crate].append(e)
            continue
        deps = [model_of.get(crate, next(iter(model_of.values())))]
        if crate in ("erp_accounts", "erp_stock", "erp_selling", "erp_buying", "erp_manufacturing",
                     "erp_assets", "erp_subcontracting", "erp_projects"):
            deps.append(trx_ids["accounts_controller.py"])
        tid = add(code, "04", modul, crate, f"Port `{e['file'].split('erpnext/', 1)[1]}`", e["file"], size_of(e["loc"]),
                  deps, f"{e['loc']} baris Python")
        ids["04"].append(tid)
    for crate, es in small.items():
        tid = add(code, "04", modul, crate, f"Port {len(es)} file utilitas kecil", ", ".join(e["file"] for e in es),
                  size_of(sum(e["loc"] for e in es)), [model_of.get(crate, next(iter(model_of.values())))],
                  f"{sum(e['loc'] for e in es)} baris Python")
        ids["04"].append(tid)

    # 05 transactions
    for k in sorted(k for k, v in mine.items() if v["submittable"]):
        v = mine[k]
        info = DTI.get(k, {})
        crate = DT_CRATE[k]
        flags = []
        if info.get("posts_gl"):
            flags.append("posting GL")
        if info.get("posts_stock"):
            flags.append("posting stok")
        if info.get("uses_status_updater"):
            flags.append("update status dokumen sumber")
        deps = [model_of[crate], FRM_DONE]
        eng_same_crate = [t["id"] for t in tasks if t["paket"] == f"{code}-04" and t["crate"] == crate]
        deps += eng_same_crate[:2]
        # ledger documents in the *_core crates (fase 1) sit below the transaction engine and do not use it
        if (info.get("posts_gl") or info.get("posts_stock")) and FASE[crate] >= FASE["erp_transactions"]:
            deps.append(trx_ids["stock_controller.py"] if info.get("posts_stock") else trx_ids["accounts_controller.py"])
        kids = [t for t in v["tables"] if t in dts and dts[t]["istable"]]
        note = f"{v['py_loc']} baris controller, {info.get('test_loc', 0)} baris tes"
        if flags:
            note += "; " + ", ".join(flags)
        if kids:
            note += f"; child: {', '.join(kids)}"
        tid = add(code, "05", modul, crate, f"Transaksi: {k}", info.get("path", ""),
                  size_of(v["py_loc"] + info.get("test_loc", 0) // 3), deps, note)
        ids["05"].append(tid)

    # 06 mappings
    for mp in sorted(maps_by.get(modul, []), key=lambda m: (m["source"] or "", m["func"])):
        tgt = mp["target"]
        src = mp["source"]
        crate = DT_CRATE.get(tgt) or DT_CRATE.get(src) or default
        if src in DT_CRATE and FASE[DT_CRATE[src]] > FASE[crate]:
            crate = DT_CRATE[src]
        tid = add(code, "06", modul, crate, f"`{mp['func']}`: {src or '?'} -> {tgt or '?'}", mp["file"], "S",
                  ["FRM-04-002"],
                  "Crate ditentukan oleh DocType tujuan" + ("" if tgt else "; DocType tujuan tidak terbaca otomatis, cek kodenya"))
        tasks[-1]["_needs"] = [x for x in (src, tgt) if x]
        ids["06"].append(tid)

    # 07 reports
    for r in sorted(reports_by.get(modul, []), key=lambda r: r["name"]):
        crate = DT_CRATE.get(r["ref_doctype"], default) if r["ref_doctype"] else default
        if FASE[crate] < FASE[default]:
            crate = default
        tid = add(code, "07", modul, crate, f"Laporan ({r['type']}): {r['name']}", r["path"],
                  size_of(r["py_loc"] + r["test_loc"] // 3), ["FRM-08-001"],
                  f"{r['py_loc']} baris Python, {r['js_loc']} baris JS filter"
                  + (f"; DocType acuan: {r['ref_doctype']}" if r["ref_doctype"] else ""))
        tasks[-1]["_needs"] = [r["ref_doctype"]] if r["ref_doctype"] else []
        ids["07"].append(tid)

    # 08 jobs + doc_events
    for j in jobs_by.get(modul, []):
        tid = add(code, "08", modul, default, f"Job {j['freq']}: `{j['handler']}`", "erpnext/hooks.py", "S", ["FRM-07-002"])
        ids["08"].append(tid)
    for d in events_by.get(modul, []):
        tid = add(code, "08", modul, default, f"Event `{d['doctype']}`.{d['event']} -> `{d['handler']}`", "erpnext/hooks.py",
                  "S", ["FRM-04-005"])
        ids["08"].append(tid)

    # 09 APIs grouped per file
    mapping_funcs = {(m["file"], m["func"]) for m in maps_by.get(modul, [])}
    for (owner, f), funcs in sorted(api_by_file.items()):
        if owner != modul:
            continue
        funcs = [x for x in funcs if (f, x) not in mapping_funcs]
        if not funcs:
            continue
        crate = engine_crate({"file": f}, default)
        tid = add(code, "09", modul, crate, f"Endpoint API di `{f.split('erpnext/', 1)[1]}` ({len(funcs)})", f,
                  size_of(len(funcs) * 25), ["FRM-06-002"], ", ".join(sorted(funcs)))
        ids["09"].append(tid)

    # 10 UI
    for k in sorted(k for k, v in mine.items() if not v["istable"] and DTI.get(k, {}).get("js_loc", 0) > 0):
        info = DTI[k]
        tid = add(code, "10", modul, DT_CRATE[k], f"UI form/list: {k}", info["path"], size_of(info["js_loc"]),
                  ["FRM-01-003"], f"{info['js_loc']} baris JS")
        ids["10"].append(tid)

    # 11 integration/acceptance
    deps = [t for wp in ("05", "06") for t in ids[wp][:3]] or ids["02"][:3]
    mod_tasks = [t for t in tasks if t["modul"] == modul]
    top_crate = max((t["crate"] for t in mod_tasks), key=lambda c: FASE[c])
    tid = add(code, "11", modul, top_crate, f"Uji alur ujung ke ujung modul {modul} (differential test vs ERPNext Python)",
              mm["doc"], "M" if len(mine) < 30 else "L", deps + ["FRM-11-001"])
    ids["11"].append(tid)

# second pass: mappings and reports depend on the tasks that implement their DocTypes
dt_task = {}
for t in tasks:
    for prefix in ("Master: ", "Master (pohon): ", "Settings: ", "Transaksi: "):
        if t["tugas"].startswith(prefix):
            dt_task[t["tugas"][len(prefix):]] = t
by_id = {t["id"]: t for t in tasks}
for t in tasks:
    for name in t.pop("_needs", []):
        dep = dt_task.get(name)
        if dep and dep["id"] != t["id"] and dep["fase"] <= t["fase"]:
            cur = [x for x in t["bergantung_pada"].split(", ") if x]
            if dep["id"] not in cur:
                cur.append(dep["id"])
            t["bergantung_pada"] = ", ".join(cur)

# status per task, kept by hand in docs/rencana-kerja/status.json
STATUS_PATH = os.path.join(OUT, "status.json")
STATUS = json.load(open(STATUS_PATH, encoding="utf-8")) if os.path.exists(STATUS_PATH) else {}
unknown_status = sorted(set(STATUS) - {t["id"] for t in tasks})
if unknown_status:
    raise SystemExit(f"status.json memuat ID yang tidak ada: {unknown_status}")
for t in tasks:
    st = STATUS.get(t["id"], {})
    t["status"] = st.get("status", "belum")
    t["status_tanggal"] = st.get("tanggal", "")
    t["status_catatan"] = st.get("catatan", "")

# ------------------------------------------------------------------ write CSV
FIELDS = ["id", "status", "fase", "modul", "crate", "paket", "paket_nama", "tugas", "ukuran", "poin",
          "bergantung_pada", "sumber", "catatan", "kriteria_selesai", "status_tanggal", "status_catatan"]
with open(os.path.join(OUT, "tasks.csv"), "w", encoding="utf-8-sig", newline="") as f:
    w = csv.DictWriter(f, fieldnames=FIELDS, extrasaction="ignore")
    w.writeheader()
    for t in sorted(tasks, key=lambda t: (t["fase"], t["id"])):
        w.writerow(t)
with open(os.path.join("data", "tasks.json"), "w", encoding="utf-8") as f:
    json.dump(tasks, f, indent=1, ensure_ascii=False)

# ------------------------------------------------------------------ write markdown


def md_escape(s):
    return str(s).replace("|", "\\|").replace("\n", " ")


STATUS_ICON = {"selesai": "selesai", "dikerjakan": "dikerjakan", "menunggu keputusan": "menunggu", "belum": "-"}


def table(rows, with_crate=True):
    out = ["| ID | Status | Tugas | Ukuran | Fase | " + ("Crate | " if with_crate else "") + "Bergantung pada | Catatan |",
           "|---|---|---|---|---|" + ("---|" if with_crate else "") + "---|---|"]
    for t in rows:
        note = t["status_catatan"] or t["catatan"]
        if len(note) > 160:
            note = note[:157] + "..."
        out.append(f"| {t['id']} | {STATUS_ICON.get(t['status'], t['status'])} | {md_escape(t['tugas'])} | {t['ukuran']} | {t['fase']} | "
                   + (f"`{t['crate']}` | " if with_crate else "")
                   + f"{md_escape(t['bergantung_pada']) or '-'} | {md_escape(note) or '-'} |")
    return "\n".join(out)


def write_group(fn, title, intro, rows, wp_names, dod_map):
    lines = [f"# {title}", "", intro, ""]
    pts = sum(t["poin"] for t in rows)
    done = [t for t in rows if t["status"] == "selesai"]
    lines.append(f"**Jumlah tugas:** {len(rows)}  ")
    lines.append(f"**Selesai:** {len(done)} tugas, {sum(t['poin'] for t in done)} dari {pts} poin  ")
    lines.append(f"**Total poin relatif:** {pts}  ")
    sizes = Counter(t["ukuran"] for t in rows)
    lines.append("**Sebaran ukuran:** " + ", ".join(f"{s} {sizes[s]}" for s in ("S", "M", "L", "XL") if sizes[s]))
    lines.append("")
    lines.append("| Paket | Nama | Tugas | Poin |")
    lines.append("|---|---|---|---|")
    by_wp = defaultdict(list)
    for t in rows:
        by_wp[t["paket"]].append(t)
    for p in sorted(by_wp):
        lines.append(f"| {p} | {by_wp[p][0]['paket_nama']} | {len(by_wp[p])} | {sum(t['poin'] for t in by_wp[p])} |")
    lines.append("")
    for p in sorted(by_wp):
        wp = p.split("-")[1]
        lines.append(f"## {p} {by_wp[p][0]['paket_nama']}")
        lines.append("")
        dod = dod_map.get(wp)
        if dod:
            lines.append(f"**Kriteria selesai:** {dod}")
            lines.append("")
        lines.append(table(by_wp[p]))
        lines.append("")
    with open(os.path.join(OUT, fn), "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


file_index = []
frm_rows = [t for t in tasks if t["modul"] == "Frappe Framework"]
write_group("00-frappe-core.md", "00. Frappe Framework (`frappe_core`)",
            "Pengganti framework Frappe. Semua modul ERP bergantung pada paket ini, jadi dikerjakan di fase 0. "
            "Latar belakang ada di [../00-frappe-framework.md](../00-frappe-framework.md).",
            frm_rows, FRM_WP, {})
file_index.append(("00", "Frappe Framework", "00-frappe-core.md", frm_rows))
trx_rows = [t for t in tasks if t["modul"] == "Mesin transaksi bersama"]
write_group("01-transaksi-bersama.md", "01. Mesin transaksi bersama (`erp_transactions`)",
            "Port `erpnext/controllers` dan fungsi transaksi lintas modul. Latar belakang ada di "
            "[../01-mesin-transaksi-bersama.md](../01-mesin-transaksi-bersama.md).",
            trx_rows, WP, DOD)
file_index.append(("01", "Mesin transaksi bersama", "01-transaksi-bersama.md", trx_rows))
for modul in sorted(MODMETA, key=lambda m: MODMETA[m]["no"]):
    mm = MODMETA[modul]
    rows = [t for t in tasks if t["modul"] == modul]
    fn = f"M{mm['no']:02d}-{modul.lower().replace(' ', '-')}.md"
    crates = sorted({t["crate"] for t in rows}, key=lambda c: (FASE[c], c))
    deps = sorted({d for c in crates for d in CRATE_DEPS[c]} - set(crates), key=lambda c: (FASE[c], c))
    intro = (f"Analisis modul: [../modules/{os.path.basename(mm['doc'])}](../modules/{os.path.basename(mm['doc'])}).  \n"
             f"Crate: {', '.join(f'`{c}` (fase {FASE[c]})' for c in crates)}.  \n"
             f"Butuh crate lain selesai lebih dulu: {', '.join(f'`{c}`' for c in deps) or '-'}.")
    write_group(fn, f"M{mm['no']:02d}. {modul}", intro, rows, WP, DOD)
    file_index.append((f"M{mm['no']:02d}", modul, fn, rows))

# README of the plan
lines = ["# Rencana kerja rewrite ERPNext ke Rust", "",
         "Rencana ini dibangkitkan dari kode ERPNext (`tools/collect_tasks.py` lalu `tools/gen_plan.py`). "
         "Setiap DocType, laporan, fungsi pemetaan, job terjadwal, dan file logika inti menjadi tugas sendiri.", "",
         "## Struktur", "",
         "```", "Fase (0-5)", "└── Modul (00 Frappe, 01 transaksi bersama, M01-M21)",
         "    └── Paket kerja (mis. ACC-05 Dokumen transaksi)", "        └── Tugas (mis. ACC-05-012 Transaksi: Sales Invoice)", "```", "",
         "- **ID tugas:** `<kode modul>-<paket>-<nomor>`. Kode modul ada di tabel di bawah.",
         "- **Fase** mengikuti crate tempat tugas itu berada, bukan modul asalnya. Contohnya Customer ada di modul Selling, tapi masuk crate `erp_party` di fase 2.",
         "- **Ukuran** berdasarkan jumlah baris Python yang harus diport (controller ditambah sepertiga baris tes): "
         "S sampai 150 baris, M sampai 600, L sampai 1.500, XL di atasnya. Poin relatif: S=1, M=3, L=8, XL=20. "
         "Poin hanya untuk membandingkan besar pekerjaan, bukan estimasi jam.",
         "- **Bergantung pada** berisi ID tugas yang harus selesai lebih dulu.",
         "- **Kriteria selesai** ada per paket kerja di setiap file, dan per tugas di CSV.", "",
         "## Paket kerja standar per modul", "", "| Paket | Nama | Kriteria selesai |", "|---|---|---|"]
for k, v in WP.items():
    lines.append(f"| {k} | {v} | {DOD[k]} |")
lines += ["", "## Ringkasan per fase", "", "| Fase | Crate | Tugas | Selesai | Poin | Poin selesai |", "|---|---|---|---|---|---|"]
for fz in range(0, 6):
    rows = [t for t in tasks if t["fase"] == fz]
    crates = sorted({t["crate"] for t in rows})
    done = [t for t in rows if t["status"] == "selesai"]
    lines.append(f"| {fz} | {', '.join(f'`{c}`' for c in crates)} | {len(rows)} | {len(done)} | "
                 f"{sum(t['poin'] for t in rows)} | {sum(t['poin'] for t in done)} |")
all_done = [t for t in tasks if t["status"] == "selesai"]
lines.append(f"| **Total** | | **{len(tasks)}** | **{len(all_done)}** | **{sum(t['poin'] for t in tasks)}** | "
             f"**{sum(t['poin'] for t in all_done)}** |")
lines += ["", "## Progres", "",
          "Status tugas dicatat di [`status.json`](status.json) (nilai: `selesai`, `dikerjakan`, `menunggu keputusan`), "
          "lalu jalankan `python -I tools\\gen_plan.py` untuk memperbarui tabel dan CSV.", "",
          "| ID | Status | Tanggal | Tugas | Catatan |", "|---|---|---|---|---|"]
for t in sorted((t for t in tasks if t["status"] != "belum"), key=lambda t: t["id"]):
    lines.append(f"| {t['id']} | {t['status']} | {t['status_tanggal']} | {md_escape(t['tugas'])} | {md_escape(t['status_catatan'])} |")
lines += ["", "## Daftar file", "",
          "| No | Modul | Kode | Tugas | Poin | XL | Transaksi | Laporan |", "|---|---|---|---|---|---|---|---|"]
for no, name, fn, rows in file_index:
    code = "FRM" if no == "00" else ("TRX" if no == "01" else CODE[name])
    is_mod = code not in ("FRM", "TRX")
    n_trx = sum(1 for t in rows if t['paket'].endswith('-05')) if is_mod else "-"
    n_rep = sum(1 for t in rows if t['paket'].endswith('-07')) if is_mod else "-"
    lines.append(f"| {no} | [{name}]({fn}) | {code} | {len(rows)} | {sum(t['poin'] for t in rows)} | "
                 f"{sum(1 for t in rows if t['ukuran'] == 'XL')} | {n_trx} | {n_rep} |")
lines += ["", "## Memakai CSV", "",
          "[`tasks.csv`](tasks.csv) berisi semua tugas dengan kolom yang sama (UTF-8, bisa dibuka di Excel atau Google Sheets, "
          "atau diimpor ke GitHub Projects/Jira). Data yang sama ada di `data/tasks.json`.", "",
          "## Membangkitkan ulang", "",
          "Dari folder `erpnext-rust`:", "",
          "```powershell",
          "python -I tools\\analyze_erpnext.py ..\\erpnext data\\erpnext_survey.json",
          "python -I tools\\gen_docs.py data\\erpnext_survey.json .",
          "python -I tools\\collect_tasks.py ..\\erpnext data\\erpnext_survey.json data\\task_sources.json",
          "python -I tools\\gen_plan.py",
          "```", ""]
with open(os.path.join(OUT, "README.md"), "w", encoding="utf-8") as f:
    f.write("\n".join(lines))

print("tasks", len(tasks), "points", sum(t["poin"] for t in tasks))
print(Counter(t["fase"] for t in tasks))
