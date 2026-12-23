"""Query builder tiruan (subset `frappe.qb`) di atas baris di memori, agar query asli ERPNext bisa dijalankan.

Semantik NULL seperti SQL: perbandingan dengan None selalu salah.
"""

import datetime

from frappe_stub import Dict


class Predicate:
    def __init__(self, test):
        self.test = test  # test(env) -> bool; env: nama tabel -> baris

    def __and__(self, other):
        return Predicate(lambda env: self.test(env) and other.test(env))

    def __or__(self, other):
        return Predicate(lambda env: self.test(env) or other.test(env))


class Field:
    def __init__(self, table, name, aggregate=None, alias=None):
        self.table, self.name, self.aggregate, self.alias = table, name, aggregate, alias

    __hash__ = object.__hash__

    def value(self, env):
        return env[self.table].get(self.name)

    def as_(self, alias):
        return Field(self.table, self.name, self.aggregate, alias)

    def _compare(self, other, operator):
        def test(env):
            left = self.value(env)
            right = other.value(env) if isinstance(other, Field) else other
            return left is not None and right is not None and operator(left, right)

        return Predicate(test)

    def __eq__(self, other):
        return self._compare(other, lambda a, b: a == b)

    def __ne__(self, other):
        return self._compare(other, lambda a, b: a != b)

    def __lt__(self, other):
        return self._compare(other, lambda a, b: a < b)

    def __le__(self, other):
        return self._compare(other, lambda a, b: a <= b)

    def __gt__(self, other):
        return self._compare(other, lambda a, b: a > b)

    def __ge__(self, other):
        return self._compare(other, lambda a, b: a >= b)

    def isin(self, values):
        return Predicate(lambda env: self.value(env) in values)

    def isnull(self):
        return Predicate(lambda env: self.value(env) is None)


def Sum(field):
    return Field(field.table, field.name, "sum", field.alias)


def Max(field):
    return Field(field.table, field.name, "max", field.alias)


class Table:
    def __init__(self, name):
        self._name = name

    def __getattr__(self, field):
        return Field(self._name, field)

    def __getitem__(self, field):
        return Field(self._name, field)


class Query:
    def __init__(self, db, table):
        self.db, self.table = db, table._name
        self.fields, self.conditions, self.group = [], [], None

    def select(self, *fields):
        self.fields.extend(fields)
        return self

    def where(self, condition):
        self.conditions.append(condition)
        return self

    def groupby(self, field):
        self.group = field if isinstance(field, str) else field.name
        return self

    def force_index(self, name):
        return self

    def matching(self, outer):
        for row in self.db.get(self.table, []):
            env = {**outer, self.table: row}
            if all(c.test(env) for c in self.conditions):
                yield row

    def run(self, as_dict=1, pluck=False):
        rows = list(self.matching({}))
        if self.group:
            groups = {}
            for row in rows:
                groups.setdefault(row.get(self.group), []).append(row)
            groups = list(groups.values())
        else:
            groups = [[row] for row in rows]
        out = []
        for members in groups:
            result = Dict()
            for f in self.fields:
                values = [m.get(f.name) for m in members if m.get(f.name) is not None]
                if f.aggregate == "sum":
                    value = sum(values) if values else None
                elif f.aggregate == "max":
                    value = max(values) if values else None
                else:
                    value = members[0].get(f.name)
                result[f.alias or f.name] = value
            out.append(result)
        return out


def exists(query):
    return Predicate(lambda env: next(query.matching(env), None) is not None)


class QB:
    def __init__(self, db):
        self.db = db

    def DocType(self, name):
        return Table(name)

    def from_(self, table):
        return Query(self.db, table)


class Db:
    """`frappe.db` di atas `db`: doctype -> daftar baris."""

    db_type = "postgres"

    def __init__(self, db):
        self.db = db

    def get_all(self, doctype, filters=None, fields=None, pluck=None, order_by=None, limit=None, **kwargs):
        def matches(row):
            for key, wanted in (filters or {}).items():
                value = row.get(key)
                if isinstance(wanted, (tuple, list)) and wanted and wanted[0] == "<":
                    limit_value = wanted[1]
                    if isinstance(limit_value, str):
                        limit_value = datetime.date.fromisoformat(limit_value)
                    if value is None or not value < limit_value:
                        return False
                elif value != wanted:
                    return False
            return True

        rows = [Dict(r) for r in self.db.get(doctype, []) if matches(r)]
        if order_by:
            field, _, direction = order_by.partition(" ")
            rows.sort(key=lambda r: r[field], reverse=direction == "desc")
        if limit:
            rows = rows[:limit]
        if pluck:
            return [r[pluck] for r in rows]
        return rows

    def count(self, doctype):
        return len(self.db.get(doctype, []))

    def get_default(self, key):
        return None
