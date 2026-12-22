//! Konvensi logging: semua crate memakai `tracing`. Binary memanggil [`init`] sekali saat start.
//!
//! Level diatur lewat `RUST_LOG`, mis. `RUST_LOG=info,frappe_core=debug`. Default `info`.

use tracing_subscriber::EnvFilter;

/// Memasang subscriber `tracing` ke stderr. Aman dipanggil lebih dari sekali (panggilan berikutnya diabaikan).
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

#[cfg(test)]
mod tests {
    #[test]
    fn init_is_idempotent() {
        super::init();
        super::init();
        tracing::info!("logging aktif");
    }
}
