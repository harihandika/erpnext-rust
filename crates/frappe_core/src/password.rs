//! Hash password (`__Auth` dengan `encrypted` = 0), kompatibel dengan `passlib` di `frappe/utils/password.py`:
//! `pbkdf2_sha256` (600.000 putaran) untuk hash baru, dan `argon2` untuk verifikasi.

use argon2::{Argon2, PasswordHash, PasswordVerifier};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use sha2::Sha256;
use unicode_normalization::UnicodeNormalization;

use crate::context::Ctx;
use crate::{Error, Result};

/// `PBKDF2_ROUNDS`.
pub const PBKDF2_ROUNDS: u32 = 600_000;
/// `MAX_PASSWORD_SIZE`.
pub const MAX_PASSWORD_SIZE: usize = 512;

/// Byte acak yang aman untuk kriptografi.
pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|e| Error::Database(format!("random source failed: {e}")))?;
    Ok(out)
}

/// `validate_password_size`.
pub fn validate_size(password: &str) -> Result<()> {
    if password.chars().count() > MAX_PASSWORD_SIZE {
        return Err(Error::validation(
            "Password size exceeded the maximum allowed size.",
        ));
    }
    Ok(())
}

/// Base64 `ab64` passlib: tanpa padding, `+` ditulis `.`.
fn ab64(bytes: &[u8]) -> String {
    STANDARD_NO_PAD.encode(bytes).replace('+', ".")
}

fn ab64_decode(text: &str) -> Option<Vec<u8>> {
    STANDARD_NO_PAD.decode(text.replace('.', "+")).ok()
}

fn pbkdf2(password: &str, salt: &[u8], rounds: u32, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, rounds, &mut out);
    out
}

fn hash_with(password: &str, salt: &[u8], rounds: u32) -> String {
    let normalized: String = password.nfc().collect();
    format!(
        "$pbkdf2-sha256${rounds}${}${}",
        ab64(salt),
        ab64(&pbkdf2(&normalized, salt, rounds, 32))
    )
}

/// Hash baru untuk `password`.
pub fn hash(password: &str) -> Result<String> {
    validate_size(password)?;
    Ok(hash_with(password, &random::<16>()?, PBKDF2_ROUNDS))
}

/// Perbandingan yang waktunya tidak bergantung pada isi.
pub(crate) fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn matches(password: &str, hashed: &str) -> bool {
    if hashed.starts_with("$argon2") {
        return PasswordHash::new(hashed)
            .is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok());
    }
    let Some(rest) = hashed.strip_prefix("$pbkdf2-sha256$") else {
        return false;
    };
    let mut parts = rest.split('$');
    let (Some(Ok(rounds)), Some(Some(salt)), Some(Some(sum)), None) = (
        parts.next().map(str::parse::<u32>),
        parts.next().map(ab64_decode),
        parts.next().map(ab64_decode),
        parts.next(),
    ) else {
        return false;
    };
    rounds > 0 && !sum.is_empty() && constant_eq(&pbkdf2(password, &salt, rounds, sum.len()), &sum)
}

/// Hasil verifikasi: cocok atau tidak, dan apakah hash perlu diperbarui.
fn verify(password: &str, hashed: &str) -> (bool, bool) {
    let normalized: String = password.nfc().collect();
    // Hash dengan putaran lebih sedikit (atau skema lama) diperbarui.
    let outdated = !hashed.starts_with("$argon2")
        && hashed
            .split('$')
            .nth(2)
            .and_then(|r| r.parse::<u32>().ok())
            .is_none_or(|r| r < PBKDF2_ROUNDS);
    if matches(&normalized, hashed) {
        return (true, outdated);
    }
    // Hash yang disimpan sebelum normalisasi NFC.
    if normalized != password && matches(password, hashed) {
        return (true, true);
    }
    (false, false)
}

/// `update_password`.
pub fn update_password(ctx: &mut Ctx<'_>, user: &str, password: &str) -> Result<()> {
    let hashed = hash(password)?;
    ctx.store.set_password_hash("User", user, "password", &hashed)
}

/// `check_password`: [`Error::Authentication`] bila salah. Hash lama diperbarui.
pub fn check_password(ctx: &mut Ctx<'_>, user: &str, password: &str) -> Result<()> {
    validate_size(password)?;
    let stored = ctx.store.password_hash("User", user, "password")?;
    let (matched, rehash) = match &stored {
        Some(hashed) => verify(password, hashed),
        None => {
            // Waktu yang sama untuk pengguna tanpa password.
            pbkdf2(password, b"placeholder-salt", PBKDF2_ROUNDS, 32);
            (false, false)
        }
    };
    if !matched {
        return Err(Error::Authentication("Incorrect User or Password".into()));
    }
    if rehash {
        update_password(ctx, user, password)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vektor dalam format `passlib`, dihitung dengan `hashlib.pbkdf2_hmac` Python.
    #[test]
    fn verifies_passlib_hashes() {
        let python =
            "$pbkdf2-sha256$29000$MDEyMzQ1Njc4OWFiY2RlZg$YY8GVSopAZBEcQ0aAc/M9hg93KvlekMf/3zTlUAr7Ao";
        assert_eq!(hash_with("rahasia", b"0123456789abcdef", 29_000), python);
        assert!(matches("rahasia", python));
        let low = hash_with("rahasia", b"0123456789abcdef", 29_000);
        assert_eq!(verify("rahasia", &low), (true, true));
        assert_eq!(verify("salah", &low), (false, false));
        assert!(!matches("x", "$pbkdf2-sha256$abc$x$y"));
        assert!(!matches("x", "polos"));
    }
}
