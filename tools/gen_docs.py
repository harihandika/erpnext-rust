"""Generate the erpnext-rust planning folder from the ERPNext survey JSON.

Usage: python -I gen_docs.py <survey_json> <out_dir>
"""
import json
import os
import shutil
import sys
from collections import defaultdict

survey_path, out = sys.argv[1], sys.argv[2]
S = json.load(open(survey_path, encoding="utf-8"))
mods = S["modules"]
dts = S["doctypes"]
SRC = r"C:\Users\danar\Project\2026\erpnext"

# ---------------------------------------------------------------- crate plan
# (crate, layer, depends_on)
CRATES = [
    ("frappe_meta", 0, []),
    ("frappe_core", 0, ["frappe_meta"]),
    ("frappe_http", 0, ["frappe_core"]),
    ("erp_setup", 1, ["frappe_core"]),
    ("erp_accounts_core", 2, ["frappe_core", "erp_setup"]),
    ("erp_stock_core", 2, ["frappe_core", "erp_setup", "erp_accounts_core"]),
    ("erp_party", 3, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core"]),
    ("erp_transactions", 3, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core", "erp_party"]),
    ("erp_crm", 3, ["frappe_core", "erp_setup"]),
    ("erp_accounts", 4, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core", "erp_transactions", "erp_party"]),
    ("erp_stock", 4, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core", "erp_transactions", "erp_party"]),
    ("erp_selling", 4, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core", "erp_transactions", "erp_crm", "erp_party"]),
    ("erp_buying", 4, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core", "erp_transactions", "erp_party"]),
    ("erp_projects", 4, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_party"]),
    ("erp_manufacturing", 5, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core", "erp_transactions", "erp_stock"]),
    ("erp_assets", 5, ["frappe_core", "erp_setup", "erp_accounts_core", "erp_stock_core", "erp_transactions"]),
    ("erp_subcontracting", 6, ["frappe_core", "erp_setup", "erp_stock_core", "erp_transactions", "erp_stock", "erp_buying", "erp_manufacturing"]),
    ("erp_support", 3, ["frappe_core", "erp_setup"]),
    ("erp_maintenance", 3, ["frappe_core", "erp_setup", "erp_stock_core"]),
    ("erp_quality", 2, ["frappe_core"]),
    ("erp_regional", 5, ["frappe_core", "erp_accounts_core", "erp_transactions", "erp_accounts"]),
    ("erp_integrations", 5, ["frappe_core", "erp_accounts"]),
    ("erp_telephony", 4, ["frappe_core", "erp_crm"]),
    ("erp_communication", 2, ["frappe_core", "erp_setup"]),
    ("erp_edi", 1, ["frappe_core"]),
    ("erp_bulk_transaction", 1, ["frappe_core"]),
    ("erp_portal", 3, ["frappe_core", "erp_stock_core"]),
    ("erp_utilities", 1, ["frappe_core"]),
    ("erpnext_server", 3, ["frappe_core", "frappe_http", "erp_quality"]),
]
CRATE_DEPS = {c: d for c, _, d in CRATES}
CRATE_LAYER = {}


def _layer(c):
    if c not in CRATE_LAYER:
        CRATE_LAYER[c] = 1 + max((_layer(d) for d in CRATE_DEPS[c]), default=-1)
    return CRATE_LAYER[c]


CRATES = [(c, _layer(c), d) for c, _, d in CRATES]
PARTY = {"Customer", "Supplier"}

ACC_LEDGER = {"GL Entry", "Payment Ledger Entry", "Account Closing Balance", "Advance Payment Ledger Entry"}
STOCK_LEDGER = {"Stock Ledger Entry", "Serial and Batch Bundle", "Stock Closing Entry", "Repost Item Valuation"}


def crate_for(dt_name):
    d = dts[dt_name]
    m = d["module"]
    if dt_name in PARTY:
        return "erp_party"
    if m == "Accounts":
        if dt_name in ACC_LEDGER or not d["submittable"]:
            return "erp_accounts_core" if not d["single"] or dt_name == "Accounts Settings" else "erp_accounts"
        return "erp_accounts"
    if m == "Stock":
        if dt_name in STOCK_LEDGER or not d["submittable"]:
            return "erp_stock_core" if not d["single"] or dt_name == "Stock Settings" else "erp_stock"
        return "erp_stock"
    return MOD_INFO[m]["crate"]


# ---------------------------------------------------------------- module knowledge
MOD_INFO = {
    "Setup": dict(
        crate="erp_setup", no=1,
        tujuan="Fondasi semua modul: perusahaan (Company), karyawan dasar, struktur organisasi, dan master pengelompokan "
               "(Customer Group, Supplier Group, Item Group, Territory, Sales Person) yang berbentuk pohon. Juga UOM, Brand, "
               "Holiday List, kurs mata uang, aturan otorisasi, Email Digest, dan setup wizard.",
        alur=["Setup wizard membuat Company, lalu Company membuat akun default, cost center, dan gudang default.",
              "Master pengelompokan (tree) dipakai sebagai default dan filter oleh Selling, Buying, Stock.",
              "Transaction Deletion Record menghapus semua transaksi satu Company (operasi besar dan berisiko)."],
        file_inti=["setup/doctype/company/company.py", "setup/setup_wizard/", "setup/utils.py", "setup/install.py"],
        catatan_rust=["Pohon (nested set: lft/rgt) dipakai 8 DocType di sini. Buat satu implementasi nested-set di frappe_core.",
                      "Company punya efek samping besar saat insert (membuat akun dan gudang). Jadikan service eksplisit, bukan hook tersembunyi."],
        kompleksitas="Sedang",
    ),
    "Accounts": dict(
        crate="erp_accounts_core + erp_accounts", no=2,
        tujuan="Akuntansi dan keuangan: bagan akun, buku besar (GL Entry), buku piutang/hutang (Payment Ledger Entry), "
               "faktur penjualan dan pembelian, Payment Entry, Journal Entry, bank dan rekonsiliasi, pajak (template, "
               "withholding), POS, langganan, budget, penutupan periode, dan laporan keuangan.",
        alur=["Dokumen yang di-submit memanggil make_gl_entries(), yang memposting GL Entry dan Payment Ledger Entry.",
              "Sales Invoice/Purchase Invoice bisa sekaligus memposting stok (update_stock), sehingga Accounts juga memanggil Stock.",
              "Payment Entry/Journal Entry merekonsiliasi faktur lewat Payment Ledger Entry (alokasi, unreconcile).",
              "Period Closing Voucher dan Account Closing Balance menutup periode akuntansi.",
              "Repost Accounting Ledger dan Repost Payment Ledger membangun ulang ledger untuk dokumen backdated."],
        file_inti=["accounts/general_ledger.py", "accounts/utils.py", "accounts/party.py",
                   "accounts/deferred_revenue.py", "accounts/doctype/pricing_rule/utils.py",
                   "accounts/report/financial_statements.py", "accounts/doctype/payment_entry/payment_entry.py"],
        catatan_rust=["Pakai decimal (rust_decimal), jangan f64. Aturan pembulatan harus meniru flt()/precision Frappe persis per field dan mata uang, kalau tidak hasil GL tidak akan cocok.",
                      "GL Entry dan Payment Ledger Entry bersifat append-only. Pembatalan dilakukan dengan entri pembalik (is_cancelled), bukan delete.",
                      "Pisahkan jadi dua crate: erp_accounts_core (master + ledger, dipakai Stock/Assets) dan erp_accounts (dokumen seperti invoice dan payment), agar tidak terjadi siklus dengan Stock.",
                      "Accounting Dimension menambah kolom dinamis ke banyak DocType saat runtime. Ini butuh dukungan custom field di frappe_core."],
        kompleksitas="Sangat tinggi",
    ),
    "Stock": dict(
        crate="erp_stock_core + erp_stock", no=3,
        tujuan="Persediaan: master Item, gudang (pohon), harga, batch dan serial, Stock Ledger Entry, Bin (saldo per gudang), "
               "penilaian persediaan (FIFO, Moving Average, LIFO), serta dokumen Material Request, Purchase Receipt, Delivery "
               "Note, Stock Entry, Stock Reconciliation, Pick List, Landed Cost Voucher, Quality Inspection, Stock Reservation, Shipment.",
        alur=["Dokumen stok memanggil make_sl_entries(), yang memposting Stock Ledger Entry dan meng-update Bin.",
              "Stock Ledger Entry backdated memicu Repost Item Valuation, yang menghitung ulang valuasi setelah tanggal itu (pekerjaan latar belakang panjang).",
              "Perpetual inventory: dokumen stok juga memposting GL Entry lewat StockController (Stock -> Accounts).",
              "get_item_details() menghitung default item, harga, UOM, dan pajak untuk setiap baris transaksi."],
        file_inti=["stock/stock_ledger.py", "stock/valuation.py", "stock/services/serial_batch_bundle_service.py",
                   "stock/services/stock_ledger_service.py", "stock/services/base_stock_gl_composer.py",
                   "stock/get_item_details.py", "stock/utils.py", "controllers/stock_controller.py",
                   "stock/doctype/stock_entry/stock_entry.py"],
        catatan_rust=["stock_ledger.py (3.144 baris) adalah inti tersulit: valuasi berantai, reposting, dan locking Bin. Port pertama kali dengan golden test dari tes Python.",
                      "Antrian valuasi FIFO/LIFO disimpan sebagai JSON di setiap SLE. Pertahankan format itu bila Rust dan Python berbagi database.",
                      "Stock Entry punya banyak 'purpose' yang milik Manufacturing (Manufacture, Material Transfer for Manufacture). Di Rust, buat trait/hook supaya erp_stock tidak bergantung pada erp_manufacturing.",
                      "Konkurensi: update Bin dan SLE harus serial per (item, warehouse). Rencanakan locking baris atau antrian per kunci."],
        kompleksitas="Sangat tinggi",
    ),
    "Selling": dict(
        crate="erp_selling", no=4,
        tujuan="Penjualan: Customer, Quotation, Sales Order, Product Bundle, Proforma Invoice, Installation Note, Selling Settings, dan laporan penjualan.",
        alur=["Lead/Opportunity (CRM) -> Quotation -> Sales Order -> Delivery Note (Stock) / Sales Invoice (Accounts).",
              "Fungsi make_*() di sales_order.py memetakan dokumen ke dokumen berikutnya (get_mapped_doc).",
              "Status Sales Order (per_delivered, per_billed) di-update balik oleh Delivery Note dan Sales Invoice lewat status_updater."],
        file_inti=["selling/doctype/sales_order/sales_order.py", "selling/doctype/customer/customer.py",
                   "controllers/selling_controller.py", "controllers/taxes_and_totals.py"],
        catatan_rust=["Update status balik lintas modul membuat siklus dependensi. Di Rust, jadikan berbasis data (nama DocType + field target) atau event bus, bukan panggilan langsung antar crate.",
                      "Letakkan fungsi pemetaan 'make_X' di crate tujuan (mis. make_delivery_note di erp_stock) agar arah dependensi tetap satu arah.",
                      "Customer dipindah ke crate erp_party karena Accounts dan Stock juga memakai logikanya."],
        kompleksitas="Tinggi",
    ),
    "Buying": dict(
        crate="erp_buying", no=5,
        tujuan="Pembelian: Supplier, Request for Quotation, Supplier Quotation, Purchase Order, Supplier Scorecard, Buying Settings.",
        alur=["Material Request (Stock) -> RFQ -> Supplier Quotation -> Purchase Order -> Purchase Receipt (Stock) -> Purchase Invoice (Accounts).",
              "Purchase Order bisa berupa subcontracting dan memicu Subcontracting Order.",
              "Supplier Scorecard dihitung berkala lewat variabel berbasis query."],
        file_inti=["buying/doctype/purchase_order/purchase_order.py", "controllers/buying_controller.py",
                   "buying/doctype/supplier_scorecard/supplier_scorecard.py", "buying/utils.py"],
        catatan_rust=["BuyingController (1.901 baris) berbagi banyak logika dengan SellingController lewat AccountsController. Satukan di erp_transactions.",
                      "Supplier Scorecard Variable menjalankan query dinamis. Di Rust ini perlu daftar fungsi terdaftar, bukan SQL bebas.",
                      "Supplier dipindah ke crate erp_party karena Accounts dan Stock juga memakai logikanya."],
        kompleksitas="Sedang-tinggi",
    ),
    "Manufacturing": dict(
        crate="erp_manufacturing", no=6,
        tujuan="Produksi: BOM, Work Order, Job Card, Production Plan, Routing, Operation, Workstation, BOM Creator, Blanket Order, "
               "Master Production Schedule, Sales Forecast, Plant Floor, Downtime Entry.",
        alur=["Sales Order / Material Request -> Production Plan -> Work Order + Material Request.",
              "Work Order -> Stock Entry (Material Transfer for Manufacture, Manufacture) dan Job Card per operasi.",
              "BOM Update Tool/Log mengganti BOM dan memperbarui biaya secara massal di latar belakang."],
        file_inti=["manufacturing/doctype/bom/bom.py", "manufacturing/doctype/work_order/work_order.py",
                   "manufacturing/doctype/job_card/job_card.py", "manufacturing/doctype/production_plan/production_plan.py"],
        catatan_rust=["Sangat bergantung pada Stock (65 import). Bangun setelah erp_stock stabil.",
                      "Explode BOM bertingkat bersifat rekursif dan bisa besar. Pakai iterasi dengan deteksi siklus.",
                      "Job Card punya logika waktu (time logs, kapasitas workstation) yang cocok dimodelkan sebagai tipe domain terpisah."],
        kompleksitas="Tinggi",
    ),
    "Projects": dict(
        crate="erp_projects", no=7,
        tujuan="Proyek: Project, Task (pohon), Timesheet, Activity Type/Cost, Project Template, Project Update.",
        alur=["Project Template -> Project + Task.",
              "Timesheet -> Sales Invoice (penagihan jam kerja); biaya proyek dikumpulkan dari Timesheet, Purchase Invoice, Expense.",
              "Persentase progres proyek dihitung dari Task."],
        file_inti=["projects/doctype/project/project.py", "projects/doctype/timesheet/timesheet.py", "projects/doctype/task/task.py"],
        catatan_rust=["Ketergantungan rendah. Kandidat baik untuk modul kedua setelah pilot.",
                      "Project dirujuk oleh banyak dokumen lain (Stock 10 link, Accounts 27 link) sebagai dimensi. Field 'project' perlu tersedia sebagai referensi lemah (string ID)."],
        kompleksitas="Sedang",
    ),
    "CRM": dict(
        crate="erp_crm", no=8,
        tujuan="Manajemen pelanggan prospek: Lead, Opportunity, Prospect, Campaign, Email Campaign, Contract, Appointment, Competitor.",
        alur=["Lead -> Opportunity -> Quotation (Selling) -> Customer.",
              "Email Campaign mengirim email terjadwal; Appointment memakai jadwal slot."],
        file_inti=["crm/doctype/lead/lead.py", "crm/doctype/opportunity/opportunity.py", "crm/utils.py"],
        catatan_rust=["Banyak bergantung pada Contact/Address dan Email dari Frappe. Butuh modul email dan kontak di frappe_core.",
                      "Logika relatif sederhana; cocok setelah Setup."],
        kompleksitas="Rendah-sedang",
    ),
    "Assets": dict(
        crate="erp_assets", no=9,
        tujuan="Aset tetap: Asset, Asset Category, jadwal penyusutan, perpindahan, perbaikan, kapitalisasi, penyesuaian nilai, pemeliharaan aset, Location (pohon).",
        alur=["Purchase Receipt/Invoice -> Asset; Asset Depreciation Schedule membuat Journal Entry penyusutan secara terjadwal.",
              "Asset Capitalization menggabungkan item stok/aset menjadi aset baru (menyentuh Stock dan Accounts)."],
        file_inti=["assets/doctype/asset/asset.py", "assets/doctype/asset/depreciation.py",
                   "assets/doctype/asset_depreciation_schedule/", "assets/doctype/asset_capitalization/asset_capitalization.py"],
        catatan_rust=["Rumus penyusutan (Straight Line, Written Down Value, Double Declining, Manual, shift-based) harus diuji per tanggal dan pembulatan.",
                      "Job penyusutan terjadwal butuh scheduler di frappe_core."],
        kompleksitas="Sedang-tinggi",
    ),
    "Subcontracting": dict(
        crate="erp_subcontracting", no=10,
        tujuan="Subkontrak (maklon): Subcontracting Order, Subcontracting Receipt, Subcontracting Inward Order, Subcontracting BOM.",
        alur=["Purchase Order (subcontracted) -> Subcontracting Order -> Stock Entry (kirim bahan ke supplier) -> Subcontracting Receipt.",
              "Inward: menerima bahan dari pelanggan untuk diproses (Subcontracting Inward Order)."],
        file_inti=["controllers/subcontracting_controller.py", "controllers/subcontracting_inward_controller.py",
                   "subcontracting/doctype/subcontracting_receipt/subcontracting_receipt.py"],
        catatan_rust=["Berada di lapisan paling atas: bergantung pada Buying, Stock, dan Manufacturing. Kerjakan paling akhir di antara modul transaksi.",
                      "Rasio tes terhadap kode tinggi (13.614 baris tes). Manfaatkan sebagai spesifikasi."],
        kompleksitas="Tinggi",
    ),
    "Support": dict(
        crate="erp_support", no=11,
        tujuan="Layanan pelanggan: Issue, Service Level Agreement, Warranty Claim, Issue Priority/Type.",
        alur=["Issue dibuat dari email/portal; SLA menghitung tenggat respons dan resolusi berdasarkan jam kerja dan hari libur."],
        file_inti=["support/doctype/service_level_agreement/service_level_agreement.py", "support/doctype/issue/issue.py"],
        catatan_rust=["Ketergantungan sangat rendah. Kandidat pilot yang baik, tapi logika SLA (perhitungan jam kerja) cukup teliti.",
                      "Bergantung pada Communication/Email dari Frappe."],
        kompleksitas="Rendah-sedang",
    ),
    "Maintenance": dict(
        crate="erp_maintenance", no=12,
        tujuan="Pemeliharaan purna jual: Maintenance Schedule dan Maintenance Visit untuk item yang dijual ke pelanggan.",
        alur=["Sales Order -> Maintenance Schedule -> Maintenance Visit."],
        file_inti=["maintenance/doctype/maintenance_schedule/maintenance_schedule.py"],
        catatan_rust=["Kecil dan terisolasi. Bisa dikerjakan kapan saja setelah Stock core."],
        kompleksitas="Rendah",
    ),
    "Quality Management": dict(
        crate="erp_quality", no=13,
        tujuan="Manajemen mutu (ISO-style): Quality Goal, Quality Procedure (pohon), Quality Review, Quality Action, Quality Feedback, Quality Meeting, Non Conformance.",
        alur=["Quality Goal dimonitor lewat Quality Review terjadwal; temuan menjadi Quality Action / Non Conformance."],
        file_inti=["quality_management/doctype/quality_procedure/quality_procedure.py"],
        catatan_rust=["Hampir murni CRUD, tanpa import ke modul ERPNext lain. Pilot terbaik untuk menguji frappe_core (metadata, CRUD, tree, permission, API)."],
        kompleksitas="Rendah",
    ),
    "Regional": dict(
        crate="erp_regional", no=14,
        tujuan="Aturan khusus negara: UAE VAT, South Africa VAT, impor faktur supplier (Italia), Lower Deduction Certificate (India), dan regional_overrides.",
        alur=["Hook regional_overrides mengganti fungsi tertentu berdasarkan negara Company."],
        file_inti=["regional/", "hooks.py (regional_overrides)"],
        catatan_rust=["Di Rust, gunakan trait per negara yang dipilih saat runtime berdasarkan Company.country.",
                      "Untuk Indonesia (PPN, e-Faktur, PPh) tidak ada di sini; perlu dibuat sendiri bila dibutuhkan."],
        kompleksitas="Rendah-sedang",
    ),
    "ERPNext Integrations": dict(
        crate="erp_integrations", no=15,
        tujuan="Integrasi pihak ketiga: Plaid (sinkronisasi transaksi bank).",
        alur=["Plaid Settings -> menarik transaksi bank -> Bank Transaction (Accounts)."],
        file_inti=["erpnext_integrations/doctype/plaid_settings/"],
        catatan_rust=["Opsional. Plaid umumnya tidak dipakai di Indonesia; prioritas rendah."],
        kompleksitas="Rendah",
    ),
    "Telephony": dict(
        crate="erp_telephony", no=16,
        tujuan="Telepon: Call Log, Incoming Call Settings, Voice Call Settings, Telephony Call Type.",
        alur=["Integrasi telepon membuat Call Log yang ditautkan ke Lead/Contact."],
        file_inti=["telephony/doctype/call_log/call_log.py"],
        catatan_rust=["Kecil; bergantung pada CRM. Prioritas rendah."],
        kompleksitas="Rendah",
    ),
    "Communication": dict(
        crate="erp_communication", no=17,
        tujuan="Communication Medium: pengaturan kanal komunikasi dan jadwal slot penanganan.",
        alur=["Dipakai Telephony untuk menentukan siapa menerima panggilan."],
        file_inti=["communication/doctype/communication_medium/"],
        catatan_rust=["Sangat kecil."],
        kompleksitas="Rendah",
    ),
    "Bulk Transaction": dict(
        crate="erp_bulk_transaction", no=18,
        tujuan="Membuat dokumen secara massal dari list view (mis. banyak Sales Order -> Sales Invoice) dan mencatat hasilnya di log.",
        alur=["List view -> job latar belakang -> Bulk Transaction Log Detail per dokumen."],
        file_inti=["utilities/bulk_transaction.py", "bulk_transaction/doctype/bulk_transaction_log/"],
        catatan_rust=["Butuh antrian job latar belakang di frappe_core."],
        kompleksitas="Rendah",
    ),
    "EDI": dict(
        crate="erp_edi", no=19,
        tujuan="Daftar kode standar (Code List, Common Code), mis. kode UN/ECE untuk pertukaran data elektronik.",
        alur=["Code List diimpor dari file standar; Common Code dipetakan ke record ERPNext."],
        file_inti=["edi/doctype/code_list/", "edi/doctype/common_code/"],
        catatan_rust=["Kecil dan terisolasi."],
        kompleksitas="Rendah",
    ),
    "Portal": dict(
        crate="erp_portal", no=20,
        tujuan="Pengaturan portal web (Website Attribute, Website Filter Field) untuk tampilan item/pesanan di portal pelanggan.",
        alur=["Dipakai halaman portal di erpnext/www dan templates."],
        file_inti=["portal/", "www/", "templates/"],
        catatan_rust=["Bagian UI web; tergantung keputusan frontend (lihat 00-frappe-framework.md)."],
        kompleksitas="Rendah",
    ),
    "Utilities": dict(
        crate="erp_utilities", no=21,
        tujuan="Utilitas umum: Video, Rename Tool, Portal User, serta fungsi pembantu yang dipakai modul lain.",
        alur=["Rename Tool mengganti nama dokumen secara massal (memperbarui semua link)."],
        file_inti=["utilities/"],
        catatan_rust=["Rename dokumen harus memperbarui semua field Link yang merujuk. Ini fitur frappe_core, bukan modul ERP."],
        kompleksitas="Rendah",
    ),
}

ORDER = sorted(MOD_INFO, key=lambda m: MOD_INFO[m]["no"])

# Fase rewrite per crate. Sebuah crate hanya boleh bergantung pada crate di fase yang sama atau lebih awal.
FASE = {
    "frappe_meta": 0, "frappe_core": 0, "frappe_http": 0, "erp_quality": 0, "erpnext_server": 0,
    "erp_setup": 1, "erp_accounts_core": 1, "erp_stock_core": 1,
    "erp_party": 2, "erp_transactions": 2, "erp_crm": 2,
    "erp_selling": 3, "erp_buying": 3, "erp_stock": 3, "erp_accounts": 3,
    "erp_manufacturing": 4, "erp_assets": 4, "erp_projects": 4, "erp_subcontracting": 4,
    "erp_support": 5, "erp_maintenance": 5, "erp_regional": 5, "erp_integrations": 5,
    "erp_telephony": 5, "erp_communication": 5, "erp_edi": 5, "erp_bulk_transaction": 5,
    "erp_portal": 5, "erp_utilities": 5,
}
for _c, _l, _deps in CRATES:
    for _d in _deps:
        assert FASE[_d] <= FASE[_c], f"{_c} (fase {FASE[_c]}) bergantung pada {_d} (fase {FASE[_d]})"


def slug(m):
    return m.lower().replace(" ", "-")


def fmt_list(items, empty="-"):
    return ", ".join(items) if items else empty


# child table -> parents
parents_of = defaultdict(set)
for name, d in dts.items():
    for t in d["tables"]:
        parents_of[t].add(name)


def module_doc(m):
    s = mods[m]
    info = MOD_INFO[m]
    c = s["code"]
    mine = {k: v for k, v in dts.items() if v["module"] == m}
    parents = sorted(k for k, v in mine.items() if not v["istable"])
    lines = []
    lines.append(f"# {info['no']:02d}. {m}")
    lines.append("")
    lines.append(f"**Crate Rust:** `{info['crate']}`  ")
    lines.append(f"**Folder sumber:** `erpnext/{s['folder']}/`  ")
    lines.append(f"**Kompleksitas rewrite:** {info['kompleksitas']}")
    lines.append("")
    lines.append("## Fungsi")
    lines.append("")
    lines.append(info["tujuan"])
    lines.append("")
    lines.append("## Ukuran")
    lines.append("")
    lines.append("| Metrik | Nilai |")
    lines.append("|---|---|")
    lines.append(f"| DocType | {s['doctypes_total']} ({s['child_tables']} child table) |")
    lines.append(f"| DocType submittable | {len(s['submittable'])} |")
    lines.append(f"| Laporan | {len(s['reports'])} |")
    lines.append(f"| Python (non-tes) | {c.get('.py', 0):,} baris |")
    lines.append(f"| Python tes | {c.get('.py_test', 0):,} baris |")
    lines.append(f"| JS/TS/Vue | {c.get('.js', 0) + c.get('.ts', 0) + c.get('.vue', 0):,} baris |")
    lines.append(f"| Endpoint API (@frappe.whitelist) | {c.get('whitelist', 0)} |")
    lines.append("")
    lines.append("## Alur bisnis utama")
    lines.append("")
    for a in info["alur"]:
        lines.append(f"- {a}")
    lines.append("")
    lines.append("## DocType")
    lines.append("")
    lines.append("Tipe: **T** transaksi (submittable: Draft -> Submitted -> Cancelled), **M** master, **S** settings/single, **P** pohon.")
    lines.append("")
    lines.append("| DocType | Tipe | Field | Baris .py | Child table | Crate |")
    lines.append("|---|---|---|---|---|---|")
    for k in sorted(parents, key=lambda x: (not mine[x]["submittable"], mine[x]["single"], x)):
        v = mine[k]
        t = "T" if v["submittable"] else ("S" if v["single"] else "M")
        if v["tree"]:
            t += " P"
        kids = [x for x in v["tables"] if x in dts and dts[x]["istable"]]
        lines.append(f"| {k} | {t} | {v['fields']} | {v['py_loc']} | {fmt_list(kids)} | `{crate_for(k)}` |")
    orphans = sorted(k for k, v in mine.items() if v["istable"] and not parents_of.get(k))
    if orphans:
        lines.append("")
        lines.append(f"Child table tanpa induk di modul mana pun (mungkin dipakai lewat kode atau sudah usang): {fmt_list(orphans)}.")
    lines.append("")
    lines.append("## Laporan")
    lines.append("")
    if s["reports"]:
        by_type = defaultdict(list)
        for r in s["reports"]:
            by_type[r["type"] or "?"].append(r["name"])
        for t, names in sorted(by_type.items()):
            lines.append(f"- **{t}** ({len(names)}): {fmt_list(names)}")
    else:
        lines.append("Tidak ada.")
    lines.append("")
    lines.append("## Ketergantungan")
    lines.append("")
    imp = s["imports_from"]
    lnk = s["link_deps"]
    lines.append(f"- **Import Python ke modul lain** (jumlah baris import): {fmt_list([f'{k} ({v})' for k, v in imp.items()], 'tidak ada')}")
    lines.append(f"- **Field Link/Table ke DocType modul lain**: {fmt_list([f'{k} ({v})' for k, v in lnk.items()], 'tidak ada')}")
    deps = []
    for cr in info["crate"].replace(" ", "").split("+"):
        deps.extend(CRATE_DEPS.get(cr, []))
    lines.append(f"- **Dependensi crate yang diusulkan**: {fmt_list(sorted(set(deps)))}")
    lines.append("")
    lines.append("## File inti yang harus dipelajari")
    lines.append("")
    for f in info["file_inti"]:
        lines.append(f"- `erpnext/{f}`")
    if s["biggest_controllers"]:
        lines.append("")
        lines.append("Controller DocType terbesar: " + ", ".join(f"{k} ({v} baris)" for k, v in s["biggest_controllers"][:8] if v) + ".")
    lines.append("")
    lines.append("## Catatan untuk rewrite Rust")
    lines.append("")
    for n in info["catatan_rust"]:
        lines.append(f"- {n}")
    lines.append("")
    return "\n".join(lines)


os.makedirs(os.path.join(out, "docs", "modules"), exist_ok=True)
os.makedirs(os.path.join(out, "data"), exist_ok=True)
_dst = os.path.join(out, "data", "erpnext_survey.json")
if not (os.path.exists(_dst) and os.path.samefile(survey_path, _dst)):
    shutil.copy(survey_path, _dst)

index_rows = []
for m in ORDER:
    fn = f"{MOD_INFO[m]['no']:02d}-{slug(m)}.md"
    with open(os.path.join(out, "docs", "modules", fn), "w", encoding="utf-8") as f:
        f.write(module_doc(m))
    s = mods[m]
    c = s["code"]
    index_rows.append(
        f"| {MOD_INFO[m]['no']:02d} | [{m}](docs/modules/{fn}) | {s['doctypes_total']} | {len(s['submittable'])} | "
        f"{len(s['reports'])} | {c.get('.py', 0):,} | {c.get('.py_test', 0):,} | {MOD_INFO[m]['kompleksitas']} | `{MOD_INFO[m]['crate']}` |")

tot_dt = len(dts)
tot_py = sum(m["code"].get(".py", 0) for m in mods.values()) + sum(v["code"].get(".py", 0) for v in S["shared_folders"].values())
tot_test = sum(m["code"].get(".py_test", 0) for m in mods.values()) + sum(v["code"].get(".py_test", 0) for v in S["shared_folders"].values())
tot_js = sum(m["code"].get(".js", 0) + m["code"].get(".ts", 0) + m["code"].get(".vue", 0) for m in mods.values())
tot_api = sum(m["code"].get("whitelist", 0) for m in mods.values())
tot_rep = sum(len(m["reports"]) for m in mods.values())
tot_sub = sum(len(m["submittable"]) for m in mods.values())
tot_child = sum(1 for v in dts.values() if v["istable"])

with open(os.path.join(out, "data", "totals.json"), "w", encoding="utf-8") as f:
    json.dump(dict(doctypes=tot_dt, child=tot_child, submittable=tot_sub, reports=tot_rep, py=tot_py,
                   py_test=tot_test, js_modules=tot_js, api=tot_api), f, indent=1)

print("\n".join(index_rows))


def default_crate(m):
    return MOD_INFO[m]["crate"].replace(" ", "").split("+")[-1]


doctype_crate = {}
for k, v in dts.items():
    if not v["istable"]:
        doctype_crate[k] = crate_for(k)
for k, v in dts.items():
    if v["istable"]:
        ps = sorted(parents_of.get(k, []))
        doctype_crate[k] = crate_for(ps[0]) if ps else default_crate(v["module"])

with open(os.path.join(out, "data", "plan_meta.json"), "w", encoding="utf-8") as f:
    json.dump({
        "modules": {m: {"no": MOD_INFO[m]["no"], "crate": MOD_INFO[m]["crate"], "default_crate": default_crate(m),
                        "kompleksitas": MOD_INFO[m]["kompleksitas"], "folder": mods[m]["folder"],
                        "doc": f"docs/modules/{MOD_INFO[m]['no']:02d}-{slug(m)}.md"} for m in ORDER},
        "crates": [{"name": c, "layer": l, "deps": d, "fase": FASE[c]} for c, l, d in CRATES],
        "doctype_crate": doctype_crate,
        "parents_of": {k: sorted(v) for k, v in parents_of.items()},
    }, f, indent=1, ensure_ascii=False)

# ---------------------------------------------------------------- cargo workspace
crate_desc = {
    "frappe_core": "Pengganti framework Frappe: metadata DocType, persistensi, siklus dokumen, naming, permission, API, job, scheduler.",
    "erp_accounts_core": "Master akuntansi dan ledger (Account, Cost Center, Fiscal Year, GL Entry, Payment Ledger Entry, template pajak).",
    "erp_accounts": "Dokumen akuntansi: Sales/Purchase Invoice, Payment Entry, Journal Entry, POS, bank, langganan, budget.",
    "erp_stock_core": "Master stok dan ledger (Item, Warehouse, Price List, Batch, Serial, Stock Ledger Entry, Bin, valuasi).",
    "erp_stock": "Dokumen stok: Material Request, Purchase Receipt, Delivery Note, Stock Entry, Stock Reconciliation, Pick List.",
    "erp_party": "Master pihak: Customer dan Supplier, plus default pihak (port accounts/party.py). Dipakai Selling, Buying, Accounts, dan Stock.",
    "erp_transactions": "Mesin transaksi bersama (port erpnext/controllers): pajak dan total, pricing rule, retur, status updater, pemetaan dokumen.",
}
crate_desc["frappe_http"] = "Server HTTP REST API kompatibel Frappe v1 (/api/resource, /api/method) di atas frappe_core."
crate_desc["erpnext_server"] = ("Binary server: site config Frappe, PostgreSQL per permintaan, /api, scheduler, "
                                "dan penerusan rute yang belum diport ke Python. Bergantung pada semua modul yang sudah diport.")
crate_desc["frappe_meta"] = ("Metadata DocType: parser JSON DocType Frappe, tipe field, dan codegen struct Rust. "
                             "Ringan, dipakai frappe_core dan build.rs crate ERP.")

# Files carrying this marker are scaffolding owned by this script. Remove the marker line from a file
# to take it over by hand; the script then never rewrites it.
MARKER_TOML = "# scaffold: dibangkitkan tools/gen_docs.py (hapus baris ini untuk mengedit manual)"
MARKER_RS = "//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._"


def write_scaffold(path, text, marker):
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            if marker not in f.read():
                return False
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)
    return True


os.makedirs(os.path.join(out, "crates"), exist_ok=True)
members = []
for cr, layer, deps in CRATES:
    members.append(f'    "crates/{cr}",')
    d = os.path.join(out, "crates", cr, "src")
    os.makedirs(d, exist_ok=True)
    desc = crate_desc.get(cr)
    if not desc:
        mod = next((m for m in MOD_INFO if MOD_INFO[m]["crate"] == cr), None)
        desc = MOD_INFO[mod]["tujuan"].split(":")[0] + "." if mod else cr
        if mod:
            desc = f"Modul {mod}. " + MOD_INFO[mod]["tujuan"]
    toml = [
        MARKER_TOML,
        "[package]",
        f'name = "{cr.replace("_", "-")}"',
        "version.workspace = true",
        "edition.workspace = true",
        "rust-version.workspace = true",
        "license.workspace = true",
        f'description = "Lapisan {layer}"',
        "",
        "[lints]",
        "workspace = true",
        "",
        "[dependencies]",
    ]
    for dep in deps:
        toml.append(f'{dep.replace("_", "-")} = {{ path = "../{dep}" }}')
    write_scaffold(os.path.join(out, "crates", cr, "Cargo.toml"), "\n".join(toml) + "\n", MARKER_TOML)
    owned = sorted(k for k in dts if not dts[k]["istable"] and crate_for(k) == cr)
    lib = [f"//! {desc}", "//!", f"//! Lapisan dependensi: {layer}.", "//!", MARKER_RS]
    if owned:
        lib.append("//!")
        lib.append("//! DocType yang direncanakan di crate ini:")
        for k in owned:
            lib.append(f"//! - {k}")
    lib.append("")
    if deps:
        lib.append("// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.")
        for dep in deps:
            lib.append(f"extern crate {dep} as _;")
        lib.append("")
    write_scaffold(os.path.join(d, "lib.rs"), "\n".join(lib), MARKER_RS)

WORKSPACE_TAIL = '''
[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.85"
license = "GPL-3.0-only"

[workspace.lints.rust]
unsafe_code = "forbid"
missing_debug_implementations = "warn"

[workspace.lints.clippy]
dbg_macro = "warn"
todo = "warn"
unwrap_used = "warn"

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = { version = "1", features = ["arbitrary_precision"] }
thiserror = "2"
tracing = "0.1"
tracing-subscriber = { version = "0.3", default-features = false, features = ["env-filter", "fmt", "std", "registry"] }
rust_decimal = "1"
chrono = { version = "0.4", default-features = false, features = ["std", "serde"] }
syn = { version = "2", features = ["full", "parsing"] }
md5 = "0.7"
sha1_smol = "1"
postgres = "0.19"
fernet = { version = "0.2", default-features = false, features = ["rustcrypto"] }
base64 = "0.22"
axum = { version = "0.8", default-features = false, features = ["http1", "tokio"] }
tokio = { version = "1", features = ["rt", "net"] }
tower = { version = "0.5", default-features = false, features = ["util"] }
form_urlencoded = "1"
hyper-util = { version = "0.1", features = ["client-legacy", "http1", "tokio"] }
chrono-tz = "0.10"
argon2 = { version = "0.5", default-features = false, features = ["alloc", "password-hash"] }
pbkdf2 = { version = "0.12", default-features = false, features = ["hmac"] }
hmac = "0.12"
sha2 = "0.10"
getrandom = "0.3"
unicode-normalization = "0.1"
'''
with open(os.path.join(out, "Cargo.toml"), "w", encoding="utf-8") as f:
    f.write("# Dibangkitkan tools/gen_docs.py: ubah daftar crate dan pengaturan workspace di sana.\n"
            "[workspace]\nresolver = \"3\"\nmembers = [\n" + "\n".join(members) + "\n]\n" + WORKSPACE_TAIL)

print("ok", tot_dt, tot_py, tot_test, tot_js, tot_api, tot_rep, tot_sub, tot_child)
