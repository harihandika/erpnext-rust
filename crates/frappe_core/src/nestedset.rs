//! Nested set untuk DocType pohon (FRM-03-005). Port dari `frappe/utils/nestedset.py`.
//!
//! Nilai `lft`/`rgt` dihitung dengan algoritma yang sama persis dengan Frappe, supaya Python dan Rust bisa
//! mengubah pohon yang sama di database bersama (ADR-001). Semua node dibaca lewat [`Store`](crate::Store),
//! dihitung di memori, lalu hanya baris yang berubah yang ditulis, tanpa mengubah `modified`
//! (`update_modified=False`).
//!
//! Pemakaian dari controller, setara mewarisi `NestedSet` di Python:
//!
//! ```ignore
//! impl Controller for ItemGroup {
//!     fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> { nestedset::validate_parent(ctx, self) }
//!     fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> { nestedset::on_update(ctx, self) }
//!     fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> { nestedset::on_trash(ctx, self) }
//! }
//! ```

use frappe_meta::DocType;
use frappe_meta::serde_json::Value;

use crate::document::{self, Controller, to_row};
use crate::query::{self, Filter, ListQuery};
use crate::store::{Row, Store, set_value as set};
use crate::{Ctx, Error, Result};

const OLD_PARENT: &str = "old_parent";

/// Simpul tampilan pohon (`frappe.desk.treeview`): nama dan apakah punya anak (grup).
#[derive(Debug, Clone, PartialEq, Eq, frappe_meta::serde::Serialize)]
#[serde(crate = "frappe_meta::serde")]
pub struct TreeNode {
    /// Nama dokumen.
    pub value: String,
    /// Node grup yang bisa dibuka. Dikirim sebagai `1`/`0` seperti `is_group` di Python.
    #[serde(serialize_with = "frappe_meta::value::bool_int::serialize")]
    pub expandable: bool,
}

/// Field induk pohon: `nsm_parent_field` di metadata, atau `parent_<doctype>`.
pub fn parent_field(meta: &DocType) -> String {
    meta.nsm_parent_field
        .clone()
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| format!("parent_{}", scrub(&meta.name)))
}

/// `make_tree_args` (`frappe/desk/treeview.py`): argumen form tampilan pohon untuk dokumen baru. `cmd` dibuang,
/// `is_root` teks `"true"`/`"false"` menjadi boolean, dan field `parent_<doctype>` diisi dari `parent` bila DocType
/// induknya bukan DocType itu sendiri. `doctype` dan `is_root` wajib ada.
pub fn make_tree_args(mut args: Row) -> Result<Row> {
    args.remove("cmd");
    let required = |args: &Row, key: &str| {
        args.get(key).cloned().ok_or_else(|| {
            Error::validation_kind(
                "FrappeTypeError",
                format!("make_tree_args() missing required argument: '{key}'"),
            )
        })
    };
    let doctype = required(&args, "doctype")?;
    let doctype = doctype.as_str().unwrap_or_default();
    let parent_field = format!("parent_{}", scrub(doctype));
    let is_root = match required(&args, "is_root")?.as_str() {
        Some("false") => Some(false),
        Some("true") => Some(true),
        _ => None,
    };
    if let Some(is_root) = is_root {
        args.insert("is_root".into(), Value::Bool(is_root));
    }
    // `kwarg.get("parent") or kwarg.get(parent_field)`
    let parent = match args.get("parent") {
        Some(p) if crate::conf::truthy(p) => p.clone(),
        _ => args.get(&parent_field).cloned().unwrap_or(Value::Null),
    };
    if parent.as_str() != Some(doctype) {
        args.insert(parent_field, parent);
    }
    Ok(args)
}

/// `frappe.scrub`: `Quality Procedure` -> `quality_procedure`.
fn scrub(text: &str) -> String {
    text.replace([' ', '-'], "_").to_lowercase()
}

fn text(row: &Row, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn int(row: &Row, key: &str) -> i64 {
    row.get(key).and_then(Value::as_i64).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq)]
struct Node {
    name: String,
    parent: String,
    lft: i64,
    rgt: i64,
}

/// Semua node satu DocType, dengan nilai `lft`/`rgt` yang dapat diubah lalu ditulis balik.
struct Tree {
    doctype: String,
    nodes: Vec<Node>,
    before: Vec<Node>,
}

impl Tree {
    fn load(store: &mut dyn Store, doctype: &str, parent_field: &str) -> Result<Tree> {
        let nodes: Vec<Node> = store
            .find(doctype, &[])?
            .iter()
            .map(|r| Node {
                name: text(r, "name"),
                parent: text(r, parent_field),
                lft: int(r, "lft"),
                rgt: int(r, "rgt"),
            })
            .collect();
        Ok(Tree {
            doctype: doctype.to_string(),
            before: nodes.clone(),
            nodes,
        })
    }

    fn get(&self, name: &str) -> Result<&Node> {
        self.nodes
            .iter()
            .find(|n| n.name == name)
            .ok_or_else(|| Error::not_found(&self.doctype, name))
    }

    /// `UPDATE ... SET ... WHERE pred` pada semua node.
    fn update(&mut self, pred: impl Fn(&Node) -> bool, f: impl Fn(&mut Node)) {
        self.nodes.iter_mut().filter(|n| pred(n)).for_each(f);
    }

    /// `validate_loop`: node tidak boleh dipindah ke bawah dirinya sendiri atau keturunannya.
    fn validate_loop(&self, name: &str, lft: i64, rgt: i64) -> Result<()> {
        if self
            .nodes
            .iter()
            .any(|n| n.name == name && n.lft <= lft && n.rgt >= rgt)
        {
            return Err(Error::validation_kind(
                "NestedSetRecursionError",
                "Item cannot be added to its own descendants",
            ));
        }
        Ok(())
    }

    /// `update_add_node`: node baru menjadi anak terakhir `parent`, atau root terakhir.
    fn add(&mut self, name: &str, parent: &str) -> Result<()> {
        let right = if parent.is_empty() {
            let max = self
                .nodes
                .iter()
                .filter(|n| n.parent.is_empty())
                .map(|n| n.rgt)
                .max();
            max.unwrap_or(0) + 1
        } else {
            let p = self.get(parent)?.clone();
            self.validate_loop(name, p.lft, p.rgt)?;
            p.rgt
        };
        let right = if right == 0 { 1 } else { right };
        self.update(|n| n.rgt >= right, |n| n.rgt += 2);
        self.update(|n| n.lft >= right, |n| n.lft += 2);
        if self.nodes.iter().any(|n| n.lft == right || n.rgt == right + 1) {
            return Err(Error::validation(
                "Nested set error. Please contact the Administrator.",
            ));
        }
        self.update(|n| n.name == name, |n| (n.lft, n.rgt) = (right, right + 1));
        Ok(())
    }

    /// `update_move_node`: pindahkan subtree `name` (posisi `lft..rgt`) ke bawah `parent`, atau jadi root.
    fn move_to(&mut self, name: &str, lft: i64, rgt: i64, parent: &str) -> Result<()> {
        if !parent.is_empty() {
            let p = self.get(parent)?.clone();
            self.validate_loop(name, p.lft, p.rgt)?;
        }
        // Subtree dipindah ke "sisi gelap" (nilai negatif), lalu celahnya ditutup.
        self.update(
            |n| n.lft >= lft && n.rgt <= rgt,
            |n| (n.lft, n.rgt) = (-n.lft, -n.rgt),
        );
        let diff = rgt - lft + 1;
        self.update(|n| n.lft > rgt, |n| (n.lft, n.rgt) = (n.lft - diff, n.rgt - diff));
        self.update(|n| n.lft < lft && n.rgt > rgt, |n| n.rgt -= diff);
        let new_diff = if parent.is_empty() {
            self.nodes.iter().map(|n| n.rgt).max().unwrap_or(0) + 1 - lft
        } else {
            let p = self.get(parent)?.clone();
            self.update(|n| n.name == parent, |n| n.rgt += diff);
            self.update(
                |n| n.lft > p.rgt,
                |n| (n.lft, n.rgt) = (n.lft + diff, n.rgt + diff),
            );
            self.update(|n| n.lft < p.lft && n.rgt > p.rgt, |n| n.rgt += diff);
            p.rgt - lft
        };
        self.update(
            |n| n.lft < 0,
            |n| (n.lft, n.rgt) = (-n.lft + new_diff, -n.rgt + new_diff),
        );
        Ok(())
    }

    /// Tulis `lft`/`rgt` yang berubah, tanpa menyentuh `modified`.
    fn save(self, store: &mut dyn Store) -> Result<()> {
        for (n, old) in self.nodes.iter().zip(&self.before) {
            if n != old {
                set(
                    store,
                    &self.doctype,
                    &n.name,
                    &[("lft", n.lft.into()), ("rgt", n.rgt.into())],
                )?;
            }
        }
        Ok(())
    }
}

/// `update_nsm` atas baris dokumen. `saved`: `Some(Some(prev))` saat save, `Some(None)` saat insert,
/// `None` saat on_trash (tanpa pemulihan nilai).
fn update_nsm(ctx: &mut Ctx<'_>, meta: &DocType, row: &mut Row, saved: Option<Option<&Row>>) -> Result<()> {
    let parent_field = parent_field(meta);
    let name = text(row, "name");
    // `restore_nsm_fields`: lft/rgt/old_parent dari klien diganti nilai tersimpan.
    if let Some(prev) = saved {
        let (lft, rgt) = prev.map_or((0, 0), |p| (int(p, "lft"), int(p, "rgt")));
        let old = prev
            .and_then(|p| p.get(OLD_PARENT))
            .cloned()
            .unwrap_or(Value::Null);
        row.insert("lft".into(), lft.into());
        row.insert("rgt".into(), rgt.into());
        row.insert(OLD_PARENT.into(), old);
        set(
            ctx.store,
            &meta.name,
            &name,
            &[("lft", lft.into()), ("rgt", rgt.into())],
        )?;
    }
    let parent = text(row, &parent_field);
    let old_parent = text(row, OLD_PARENT);
    let (lft, rgt) = (int(row, "lft"), int(row, "rgt"));
    if lft == 0 && rgt == 0 {
        let mut tree = Tree::load(ctx.store, &meta.name, &parent_field)?;
        tree.add(&name, &parent)?;
        tree.save(ctx.store)?;
    } else if old_parent != parent {
        let mut tree = Tree::load(ctx.store, &meta.name, &parent_field)?;
        tree.move_to(&name, lft, rgt, &parent)?;
        tree.save(ctx.store)?;
    }
    set(ctx.store, &meta.name, &name, &[(OLD_PARENT, parent.into())])
}

/// Hook `on_update` `NestedSet`: posisikan node, muat ulang dokumen (`doc.reload()`), lalu `validate_ledger`.
pub fn on_update<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    let prev = document::previous_row(ctx, doc);
    let mut row = to_row(doc)?;
    update_nsm(ctx, meta, &mut row, Some(prev.as_ref()))?;
    *doc = document::get(ctx, &doc.base().name)?;
    validate_ledger(ctx, meta, &to_row(doc)?)
}

/// Hook `on_trash` `NestedSet`: tolak bila masih punya anak, lalu pindahkan node menjadi root.
pub fn on_trash<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    let parent_field = parent_field(meta);
    let name = doc.base().name.clone();
    if !ctx
        .store
        .find(&meta.name, &[(parent_field.as_str(), name.as_str().into())])?
        .is_empty()
    {
        return Err(Error::validation_kind(
            "NestedSetChildExistsError",
            format!("Cannot delete {name} as it has child nodes"),
        ));
    }
    let mut row = to_row(doc)?;
    row.insert(parent_field, "".into());
    update_nsm(ctx, meta, &mut row, None)?;
    *doc = document::get(ctx, &name)?;
    Ok(())
}

/// `validate_nsm_parent`: induk baru tidak boleh keturunan sendiri dan harus grup (bila ada `is_group`).
pub fn validate_parent<T: Controller>(ctx: &mut Ctx<'_>, doc: &T) -> Result<()> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    let parent_field = parent_field(meta);
    let parent = text(&to_row(doc)?, &parent_field);
    if parent.is_empty() || !document::has_value_changed(ctx, doc, &parent_field)? {
        return Ok(());
    }
    let Some(node) = crate::store::get(ctx.store, &meta.name, &parent)? else {
        return Ok(());
    };
    let tree = Tree::load(ctx.store, &meta.name, &parent_field)?;
    tree.validate_loop(&doc.base().name, int(&node, "lft"), int(&node, "rgt"))?;
    if meta.field("is_group").is_some() && int(&node, "is_group") == 0 {
        return Err(Error::validation(format!(
            "{} {parent} must be a group node",
            meta.name
        )));
    }
    Ok(())
}

/// `get_root_of`: node akar pertama DocType pohon (tanpa induk), urut `lft`.
pub fn root_of(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Option<String>> {
    let parent = parent_field(ctx.doctype(doctype)?);
    let query = ListQuery::filtered(vec![Filter::new(parent, "is", "not set")])
        .order_by("lft asc")
        .limit(1);
    Ok(query::get_all(ctx, doctype, &query)?
        .first()
        .and_then(|r| r.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// `validate_one_root`: pohon hanya boleh punya satu akar.
pub fn validate_one_root<T: Controller>(ctx: &mut Ctx<'_>, doc: &T) -> Result<()> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    let parent = parent_field(meta);
    if !text(&to_row(doc)?, &parent).is_empty() {
        return Ok(());
    }
    let query = ListQuery::filtered(vec![Filter::new(parent, "is", "not set")]);
    if query::get_all(ctx, &meta.name, &query)?.len() > 1 {
        return Err(Error::validation_kind(
            "NestedSetMultipleRootsError",
            "Multiple root nodes not allowed.",
        ));
    }
    Ok(())
}

/// `validate_ledger`: node bukan grup tidak boleh punya anak yang belum dibatalkan.
fn validate_ledger(ctx: &mut Ctx<'_>, meta: &DocType, row: &Row) -> Result<()> {
    if meta.field("is_group").is_none() || int(row, "is_group") != 0 {
        return Ok(());
    }
    let name = text(row, "name");
    let children = ctx
        .store
        .find(&meta.name, &[(parent_field(meta).as_str(), name.as_str().into())])?;
    if children.iter().any(|c| int(c, "docstatus") != 2) {
        return Err(Error::validation(format!(
            "{} {name} cannot be a leaf node as it has children",
            meta.name
        )));
    }
    Ok(())
}

fn related(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    pick: fn(&Node, &Node) -> bool,
) -> Result<Vec<String>> {
    let meta = ctx.doctype(doctype)?;
    let tree = Tree::load(ctx.store, doctype, &parent_field(meta))?;
    let me = tree.get(name)?.clone();
    let mut found: Vec<&Node> = tree.nodes.iter().filter(|n| pick(n, &me)).collect();
    found.sort_by_key(|n| std::cmp::Reverse(n.lft));
    Ok(found.into_iter().map(|n| n.name.clone()).collect())
}

/// `get_ancestors_of`: leluhur, urut `lft desc` (induk langsung lebih dulu).
pub fn ancestors_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Vec<String>> {
    related(ctx, doctype, name, |n, me| n.lft < me.lft && n.rgt > me.rgt)
}

/// `get_descendants_of`: semua keturunan, urut `lft desc`.
pub fn descendants_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Vec<String>> {
    related(ctx, doctype, name, |n, me| n.lft > me.lft && n.rgt < me.rgt)
}

/// `rebuild_tree`: hitung ulang semua `lft`/`rgt`. Root dan anak diurutkan menurut nama.
pub fn rebuild_tree(ctx: &mut Ctx<'_>, doctype: &str) -> Result<()> {
    fn rebuild(tree: &mut Tree, parent: &str, left: i64) -> i64 {
        let mut children: Vec<String> = tree
            .nodes
            .iter()
            .filter(|n| n.parent == parent)
            .map(|n| n.name.clone())
            .collect();
        children.sort();
        let mut right = left + 1;
        for child in children {
            right = rebuild(tree, &child, right);
        }
        tree.update(|n| n.name == parent, |n| (n.lft, n.rgt) = (left, right));
        right + 1
    }
    let meta = ctx.doctype(doctype)?;
    if meta.field("lft").is_none() || meta.field("rgt").is_none() {
        return Err(Error::validation(format!(
            "Rebuilding of tree is not supported for {doctype}"
        )));
    }
    let mut tree = Tree::load(ctx.store, doctype, &parent_field(meta))?;
    let mut roots: Vec<String> = tree
        .nodes
        .iter()
        .filter(|n| n.parent.is_empty())
        .map(|n| n.name.clone())
        .collect();
    roots.sort();
    let mut right = 1;
    for root in roots {
        right = rebuild(&mut tree, &root, right);
    }
    tree.save(ctx.store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(nodes: &[(&str, &str, i64, i64)]) -> Tree {
        let nodes: Vec<Node> = nodes
            .iter()
            .map(|(name, parent, lft, rgt)| Node {
                name: (*name).into(),
                parent: (*parent).into(),
                lft: *lft,
                rgt: *rgt,
            })
            .collect();
        Tree {
            doctype: "T".into(),
            before: nodes.clone(),
            nodes,
        }
    }

    fn pos(t: &Tree) -> Vec<(String, i64, i64)> {
        t.nodes.iter().map(|n| (n.name.clone(), n.lft, n.rgt)).collect()
    }

    #[test]
    fn add_and_move_like_frappe() -> Result<()> {
        // A(1,6) > B(2,3), C(4,5); D baru di bawah A, lalu C pindah ke bawah B, lalu B jadi root.
        let mut t = tree(&[
            ("A", "", 1, 6),
            ("B", "A", 2, 3),
            ("C", "A", 4, 5),
            ("D", "A", 0, 0),
        ]);
        t.add("D", "A")?;
        assert_eq!(pos(&t)[3], ("D".into(), 6, 7));
        assert_eq!(pos(&t)[0], ("A".into(), 1, 8));

        t.move_to("C", 4, 5, "B")?;
        let p = pos(&t);
        assert_eq!((p[1].1, p[1].2, p[2].1, p[2].2), (2, 5, 3, 4), "B(2,5) > C(3,4)");
        assert_eq!((p[0].1, p[0].2, p[3].1, p[3].2), (1, 8, 6, 7));

        t.move_to("B", 2, 5, "")?;
        let p = pos(&t);
        assert_eq!((p[0].1, p[0].2), (1, 4), "A(1,4) > D(2,3)");
        assert_eq!(
            (p[1].1, p[1].2, p[2].1, p[2].2),
            (5, 8, 6, 7),
            "B jadi root di kanan"
        );
        Ok(())
    }

    #[test]
    fn rejects_moving_under_own_descendant() {
        let mut t = tree(&[("A", "", 1, 4), ("B", "A", 2, 3)]);
        let err = t.move_to("A", 1, 4, "B").map_err(|e| e.kind().to_string());
        assert_eq!(err, Err("NestedSetRecursionError".to_string()));
    }
}
