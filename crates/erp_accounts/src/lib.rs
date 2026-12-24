//! Dokumen akuntansi: Sales/Purchase Invoice, Payment Entry, Journal Entry, POS, bank, langganan, budget.
//!
//! Lapisan dependensi: 7.
//!
//! Struct 86 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

#[macro_use]
mod common;
pub mod address;
mod advances;
pub mod bank;
pub mod bank_reconciliation;
pub mod bank_rules;
pub mod budget;
pub mod dashboard;
pub mod default_accounts;
pub mod deferred;
pub mod dunning;
pub mod exchange_rate_revaluation;
pub mod form_api;
pub mod invoice_discounting;
pub mod jobs;
pub mod journal_entry;
pub mod loyalty;
pub mod mappers;
pub mod master_api;
pub mod minor;
pub mod opening_invoices;
pub mod party_match;
pub mod payment_api;
pub mod payment_entry;
pub mod payment_mapper;
pub mod payment_order;
pub mod payment_reconciliation;
pub mod payment_request;
pub mod period_closing;
pub mod pos;
mod pos_invoice;
pub mod pos_session;
pub mod pricing_api;
pub mod process_reconciliation;
pub mod purchase_invoice;
pub mod record_payment;
pub mod reports;
pub mod repost;
pub mod returns;
pub mod sales_invoice;
pub mod share_transfer;
pub mod statements;
pub mod subscription;
pub mod tools;
pub mod tools_api;
pub mod unreconcile;

mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};
use subscription::Billing;

/// Mendaftarkan DocType dokumen akuntansi dan controllernya. DocType Setup dan akuntansi inti didaftarkan
/// terpisah.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<BankGuarantee>()
        .controller::<InvoiceDiscounting>()
        .controller::<ProcessDeferredAccounting>()
        .controller::<BisectAccountingStatements>()
        .controller::<CurrencyExchangeSettings>()
        .controller::<PosSettings>()
        .controller::<ProcessPaymentReconciliation>()
        .controller::<CashierClosing>()
        .controller::<ShareTransfer>()
        .controller::<RepostAccountingLedger>()
        .controller::<RepostPaymentLedger>()
        .controller::<UnreconcilePayment>()
        .controller::<LedgerHealthMonitor>()
        .controller::<PeggedCurrencies>()
        .controller::<SubscriptionSettings>()
        .controller::<BankTransaction>()
        .controller::<Budget>()
        .controller::<CostCenterAllocation>()
        .controller::<Dunning>()
        .controller::<ExchangeRateRevaluation>()
        .controller::<JournalEntry>()
        .controller::<PaymentEntry>()
        .controller::<PaymentOrder>()
        .controller::<PaymentRequest>()
        .controller::<Billing>()
        .controller::<ProcessSubscription>()
        .controller::<PeriodClosingVoucher>()
        .controller::<PosOpeningEntry>()
        .controller::<PosInvoice>()
        .controller::<PosInvoiceMergeLog>()
        .controller::<PosClosingEntry>()
        .controller::<PurchaseInvoice>()
        .controller::<SalesInvoice>();
    reports::register(reg);
    minor::register(reg);
    jobs::register(reg);
    payment_order::register(reg);
    payment_mapper::register(reg);
    payment_request::register(reg);
    loyalty::register(reg);
    subscription::register(reg);
    pos_session::register(reg);
    journal_entry::register(reg);
    invoice_discounting::register(reg);
    opening_invoices::register(reg);
    mappers::register(reg);
    deferred::register(reg);
    tools::register(reg);
    default_accounts::register(reg);
    returns::register(reg);
    payment_api::register(reg);
    record_payment::register(reg);
    form_api::register(reg);
    pricing_api::register(reg);
    dashboard::register(reg);
    statements::register(reg);
    address::register(reg);
    pos_invoice::register(reg);
    bank_rules::register(reg);
    process_reconciliation::register(reg);
    master_api::register(reg);
    tools_api::register(reg);
    repost::register(reg);
    unreconcile::register(reg);
    bank::register(reg);
    bank_reconciliation::register(reg);
    dunning::register(reg);
    exchange_rate_revaluation::register(reg);
    payment_reconciliation::register(reg);
    // job `update_invoice_status` dan endpoint controller transaksi (`get_item_details` dan lain-lain)
    erp_transactions::register(reg);
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
