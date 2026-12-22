//! Master tanpa logika di Python (`pass`): cukup penamaan, field wajib, dan permission dari pipeline dokumen.

use frappe_core::document::Controller;

use crate::{Competitor, MarketSegment, OpportunityLostReason, OpportunityType, SalesStage};

impl Controller for Competitor {}
impl Controller for MarketSegment {}
impl Controller for OpportunityLostReason {}
impl Controller for OpportunityType {}
impl Controller for SalesStage {}
