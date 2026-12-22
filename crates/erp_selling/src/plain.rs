//! Master tanpa logika di Python (`pass`): cukup penamaan, field wajib, dan permission dari pipeline dokumen.

use frappe_core::document::Controller;

use crate::{DeliveryScheduleItem, IndustryType, SalesPartnerType};

impl Controller for DeliveryScheduleItem {}
impl Controller for IndustryType {}
impl Controller for SalesPartnerType {}
