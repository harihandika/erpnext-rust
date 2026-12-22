//! Master tanpa logika di Python (`pass`): cukup penamaan, field wajib, dan permission dari pipeline dokumen.

use frappe_core::document::Controller;

use crate::{IssuePriority, IssueType};

impl Controller for IssuePriority {}
impl Controller for IssueType {}
