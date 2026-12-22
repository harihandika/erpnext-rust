//! Master tanpa logika di Python (`pass`): cukup penamaan, field wajib, dan permission dari pipeline dokumen.

use frappe_core::document::Controller;

use crate::{ActivityType, TaskType};

impl Controller for ActivityType {}
impl Controller for TaskType {}
