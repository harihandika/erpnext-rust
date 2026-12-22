//! Settings tanpa logika di Python.

use frappe_core::document::Controller;

use crate::{LedgerHealthMonitor, PeggedCurrencies, SubscriptionSettings};

impl Controller for LedgerHealthMonitor {}

impl Controller for PeggedCurrencies {}

impl Controller for SubscriptionSettings {}
