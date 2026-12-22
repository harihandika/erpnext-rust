"""Menjalankan fungsi Python Frappe/ERPNext asli tanpa bench, untuk membuat golden test (FRM-11-001).

Fungsi diambil dari file sumber lewat AST (tanpa meng-import paketnya), lalu dijalankan dengan modul `frappe` tiruan.
Dengan begitu yang diuji adalah kode Python aslinya, bukan salinan yang ditulis ulang.
"""

import ast


class Dict(dict):
    """`frappe._dict`."""

    __getattr__ = dict.get
    __setattr__ = dict.__setitem__


def load_functions(path, names, namespace):
    """Jalankan definisi fungsi/kelas `names` (dan konstanta bernama sama) dari `path` di `namespace`."""
    with open(path, encoding="utf-8") as f:
        tree = ast.parse(f.read(), filename=path)
    wanted = []
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.ClassDef)) and node.name in names:
            # `@overload` hanya deklarasi tipe
            if any(getattr(d, "id", "") == "overload" for d in node.decorator_list):
                continue
            if isinstance(node, ast.FunctionDef):
                node.decorator_list = []
            wanted.append(node)
        elif isinstance(node, ast.Assign) and any(getattr(t, "id", "") in names for t in node.targets):
            wanted.append(node)
    found = {getattr(n, "name", None) or n.targets[0].id for n in wanted}
    missing = set(names) - found
    if missing:
        raise SystemExit(f"tidak ditemukan di {path}: {sorted(missing)}")
    module = ast.Module(body=[ast.ImportFrom("__future__", [ast.alias("annotations")], 0), *wanted], type_ignores=[])
    exec(compile(ast.fix_missing_locations(module), path, "exec"), namespace)
    return namespace
