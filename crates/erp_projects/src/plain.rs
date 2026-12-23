//! Master tanpa logika di Python (`pass`): cukup penamaan, field wajib, dan permission dari pipeline dokumen.

use frappe_core::document::Controller;

use crate::{ActivityType, ProjectUpdate, TaskType};

impl Controller for ActivityType {}
impl Controller for TaskType {}
/// PRJ-05-001: `ProjectUpdate` tanpa logika (`pass`); pengingat dan email progres harian belum diport.
impl Controller for ProjectUpdate {}
