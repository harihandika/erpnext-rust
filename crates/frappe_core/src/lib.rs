//! Pengganti framework Frappe: metadata DocType, persistensi, siklus dokumen, naming, permission, API,
//! job, dan scheduler.
//!
//! Alur pemakaian dari crate modul:
//!
//! ```ignore
//! let mut registry = Registry::default();
//! registry.load_json(erp_quality::DOCTYPE_JSON)?;            // metadata sekali saat startup
//! let mut ctx = Ctx::new(&mut store, &registry, "Administrator");
//! let mut goal: QualityGoal = document::new_doc(&ctx)?;     // default dari metadata
//! goal.goal = Some("Reduce Returns".into());
//! document::insert(&mut ctx, &mut goal)?;                    // naming, validasi, hook, tulis: satu transaksi
//! ```
//!
//! Status per tugas ada di `docs/rencana-kerja/status.json`; ringkasan di `docs/HANDOVER.md`.

pub mod auth;
pub mod builtin;
pub mod collab;
pub mod conf;
pub mod context;
pub mod custom;
pub mod data_exchange;
mod data_option;
pub use data_option::invalid_email;
pub mod dates;
pub mod defaults;
/// Struct DocType bawaan Frappe hasil codegen (Currency, Address, Contact, ...).
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}
pub mod document;
pub mod error;
pub mod files;
pub mod float;
pub mod format;
pub mod links;
pub mod logging;
pub mod mapper;
pub mod method;
pub mod naming;
pub mod nestedset;
pub mod num;
pub mod password;
pub mod permissions;
#[cfg(feature = "postgres")]
pub mod pg;
pub mod query;
pub mod queue;
pub mod rename;
pub mod report;
pub mod resource;
pub mod safe_eval;
mod sanitize;
pub mod scheduler;
pub mod schema;
pub mod search;
pub mod session;
pub mod single;
pub mod site;
pub mod store;
pub mod template;
pub mod users;
pub mod validate;
pub mod version;

pub use context::{Ctx, Flags, Message, Registry, TRANSACTION_RETRIES};
pub use document::{Action, Controller};
pub use error::{Error, Result};
/// Metadata DocType (parser, tipe field, codegen).
pub use frappe_meta as meta;
pub use permissions::Perm;
#[cfg(feature = "postgres")]
pub use pg::{PgPool, PgStore, PooledStore};
pub use store::{MemoryStore, Row, Store, test_store};

/// JSON DocType inti Frappe yang dipakai `frappe_core`: User, User Type, Role, Has Role, User Permission, DocShare,
/// Scheduled Job Type, Scheduled Job Log, System Settings, DefaultValue, dan Version. Isinya subset field dari `frappe/core/doctype/*` (nama, tipe, dan opsi
/// field sama), cukup untuk membaca tabel database bersama dan membuat tabel tes. Daftarkan dengan
/// `registry.load_json(frappe_core::CORE_DOCTYPE_JSON)`.
pub const CORE_DOCTYPE_JSON: &[&str] = &[
    include_str!("../core/user.json"),
    include_str!("../core/user_type.json"),
    include_str!("../core/role.json"),
    include_str!("../core/has_role.json"),
    include_str!("../core/user_permission.json"),
    include_str!("../core/docshare.json"),
    include_str!("../core/scheduled_job_type.json"),
    include_str!("../core/scheduled_job_log.json"),
    include_str!("../core/system_settings.json"),
    include_str!("../core/defaultvalue.json"),
    include_str!("../core/version.json"),
];
