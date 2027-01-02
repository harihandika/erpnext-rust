//! Autentikasi permintaan API (FRM-05-001): token API dan penyimpanan secret. Port dari `frappe/auth.py`
//! (`validate_auth`, `validate_auth_via_api_keys`, `validate_api_key_secret`, `validate_ip_address`),
//! `frappe/utils/password.py` (`hash_api_secret`, `check_api_secret`, `encrypt`, `decrypt`,
//! `get_decrypted_password`, `set_encrypted_password`), dan `frappe/utils/ip_network.py`.
//!
//! Frappe menyimpan `api_secret` User sebagai hash HMAC-SHA256 dengan kunci berupa teks UTF-8 `encryption_key`
//! dari konfigurasi situs. Situs lama yang belum dimigrasi masih memakai Fernet.
//!
//! Belum: login dengan password dan sesi (`sid`), OAuth bearer, header `Frappe-Authorization-Source`, `auth_hooks`,
//! dan pencatatan kegagalan ke Activity Log. Bila `encryption_key` belum ada, Rust tidak membuatnya (Python
//! menulisnya ke `site_config.json`).

use std::net::IpAddr;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use fernet::Fernet;
use frappe_meta::serde_json::Value;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::conf::{SiteConfig, truthy};
use crate::permissions::GUEST;
use crate::{Ctx, Error, Result, single, store};

fn invalid_key() -> Error {
    Error::validation("Encryption key is invalid! Please check site_config.json")
}

fn fernet(encryption_key: &str) -> Result<Fernet> {
    Fernet::new(encryption_key).ok_or_else(invalid_key)
}

/// `encryption_key` dari site config.
pub fn encryption_key(conf: &SiteConfig) -> Result<&str> {
    conf.get("encryption_key")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| Error::validation("encryption_key tidak ada di site_config.json"))
}

/// `encrypt(txt)`: token Fernet.
pub fn encrypt(text: &str, encryption_key: &str) -> Result<String> {
    Ok(fernet(encryption_key)?.encrypt(text.as_bytes()))
}

/// `decrypt(txt)`. Error bila token tidak cocok dengan kunci.
pub fn decrypt(token: &str, encryption_key: &str) -> Result<String> {
    let bytes = fernet(encryption_key)?
        .decrypt(token)
        .map_err(|_| invalid_key())?;
    String::from_utf8(bytes).map_err(|_| invalid_key())
}

/// `get_decrypted_password(doctype, name, fieldname, raise_exception=False)`: `None` bila tidak ada atau tidak bisa
/// didekripsi. Kunci yang formatnya salah tetap menghasilkan error.
pub fn get_decrypted_password(
    ctx: &mut Ctx<'_>,
    conf: &SiteConfig,
    doctype: &str,
    name: &str,
    fieldname: &str,
) -> Result<Option<String>> {
    let Some(token) = ctx
        .store
        .encrypted_password(doctype, name, fieldname)?
        .filter(|t| !t.is_empty())
    else {
        return Ok(None);
    };
    let key = encryption_key(conf)?;
    fernet(key)?;
    Ok(decrypt(&token, key).ok())
}

/// `set_encrypted_password(doctype, name, pwd, fieldname)`.
pub fn set_encrypted_password(
    ctx: &mut Ctx<'_>,
    conf: &SiteConfig,
    doctype: &str,
    name: &str,
    fieldname: &str,
    value: &str,
) -> Result<()> {
    let token = encrypt(value, encryption_key(conf)?)?;
    ctx.store.set_encrypted_password(doctype, name, fieldname, &token)
}

/// `AuthenticationError` tanpa pesan, seperti `reject_api_key_auth`.
fn rejected() -> Error {
    Error::Authentication(String::new())
}

/// `hmac.compare_digest`: waktu perbandingan tidak bergantung pada isi.
fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `validate_auth`: user dari header `Authorization`, yaitu `token <api_key>:<api_secret>` atau
/// `Basic base64(<api_key>:<api_secret>)`.
/// - Tanpa header, atau header yang tidak terdiri dari dua bagian, hasilnya Guest.
/// - Header dua bagian yang tidak menghasilkan user ditolak dengan [`Error::Authentication`] (HTTP 401).
/// - User yang berhasil dicek terhadap `User.restrict_ip` dengan `client_ip` ([`validate_ip_address`]).
pub fn validate_auth(
    ctx: &mut Ctx<'_>,
    conf: &SiteConfig,
    authorization: Option<&str>,
    client_ip: Option<&str>,
) -> Result<String> {
    let parts: Vec<&str> = authorization.unwrap_or_default().split(' ').collect();
    let [auth_type, token] = parts[..] else {
        return Ok(GUEST.to_string());
    };
    let pair = match auth_type.to_lowercase().as_str() {
        "basic" => {
            let bytes = STANDARD.decode(token).map_err(|_| {
                Error::validation_kind(
                    "InvalidAuthorizationToken",
                    "Failed to decode token, please provide a valid base64-encoded token.",
                )
            })?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
        "token" => token.to_string(),
        _ => return Err(rejected()),
    };
    let user = match pair.split(':').collect::<Vec<_>>()[..] {
        [api_key, api_secret] => validate_api_key_secret(ctx, conf, api_key, api_secret)?,
        _ => return Err(rejected()),
    };
    validate_ip_address(ctx, &user, client_ip)?;
    Ok(user)
}

/// `validate_api_key_secret` untuk DocType User: user aktif dengan `api_key` itu, dan `api_secret` cocok dengan
/// `__Auth`.
/// - Bila ada hash, hanya hash yang menentukan, seperti `check_api_secret`. Tanpa `encryption_key` hasilnya 401,
///   supaya klien anonim tidak melihat keadaan konfigurasi.
/// - Bila tidak ada hash, secret Fernet masih diterima untuk situs yang Frappe-nya belum diperbarui atau belum
///   `bench migrate`. Frappe terbaru menolaknya; perbedaan ini keputusan pemilik (2 Jan 2027).
pub fn validate_api_key_secret(
    ctx: &mut Ctx<'_>,
    conf: &SiteConfig,
    api_key: &str,
    api_secret: &str,
) -> Result<String> {
    if api_key.is_empty() || api_secret.is_empty() {
        return Err(rejected());
    }
    let filters = [("api_key", Value::from(api_key)), ("enabled", Value::from(1))];
    let Some(user) = ctx
        .store
        .find("User", &filters)?
        .first()
        .and_then(|r| r.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return Err(rejected());
    };
    let valid = match ctx.store.password_hash("User", &user, "api_secret")? {
        Some(hash) => {
            let Ok(key) = encryption_key(conf) else {
                return Err(rejected());
            };
            let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).map_err(|_| invalid_key())?;
            mac.update(api_secret.as_bytes());
            let computed = format!("{:x}", mac.finalize().into_bytes());
            same_secret(hash.as_bytes(), computed.as_bytes())
        }
        None => get_decrypted_password(ctx, conf, "User", &user, "api_secret")?
            .is_some_and(|s| same_secret(s.as_bytes(), api_secret.as_bytes())),
    };
    if valid { Ok(user) } else { Err(rejected()) }
}

/// `validate_ip_address`: tolak user yang punya `restrict_ip` bila `client_ip` di luar jaringan itu. Tanpa IP,
/// Frappe memakai `127.0.0.1`.
pub fn validate_ip_address(ctx: &mut Ctx<'_>, user: &str, client_ip: Option<&str>) -> Result<()> {
    let ip = client_ip.unwrap_or("127.0.0.1");
    if is_ip_allowed(ctx, user, ip)? {
        return Ok(());
    }
    Err(Error::Authentication(format!(
        "Access not allowed from this IP Address: {ip}"
    )))
}

/// `is_ip_allowed`, termasuk pengecualian Two Factor Auth (`bypass_restrict_ip_check_if_2fa_enabled` di System
/// Settings atau di User).
fn is_ip_allowed(ctx: &mut Ctx<'_>, user: &str, ip: &str) -> Result<bool> {
    let Some(row) = store::get(ctx.store, "User", user)? else {
        return Ok(true);
    };
    let restrict = row.get("restrict_ip").and_then(Value::as_str).unwrap_or_default();
    if restrict.split(',').all(|e| e.trim().is_empty()) || is_ip_in_networks(ip, &ip_networks(restrict)) {
        return Ok(true);
    }
    let mut bypass = truthy(&single::system_setting(
        ctx,
        "bypass_restrict_ip_check_if_2fa_enabled",
    )?);
    if truthy(&single::system_setting(ctx, "enable_two_factor_auth")?) && !bypass {
        bypass = row
            .get("bypass_restrict_ip_check_if_2fa_enabled")
            .is_some_and(truthy);
    }
    Ok(bypass)
}

/// Jaringan IPv4 atau IPv6 dalam notasi CIDR, seperti `ipaddress.ip_network` (ketat: bit host harus nol).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNetwork {
    addr: IpAddr,
    prefix: u32,
}

fn bits(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(a) => u128::from(u32::from(a)),
        IpAddr::V6(a) => u128::from(a),
    }
}

fn width(ip: IpAddr) -> u32 {
    if ip.is_ipv4() { 32 } else { 128 }
}

impl IpNetwork {
    /// `ip_network(entry)`. Alamat tanpa prefix menjadi satu host (/32 atau /128). `None` bila tidak valid.
    pub fn parse(entry: &str) -> Option<IpNetwork> {
        let (addr, prefix) = match entry.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (entry, None),
        };
        let addr: IpAddr = addr.parse().ok()?;
        let prefix = match prefix {
            None => width(addr),
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                p.parse::<u32>().ok().filter(|p| *p <= width(addr))?
            }
            Some(_) => return None,
        };
        let net = IpNetwork { addr, prefix };
        (net.masked(addr) == bits(addr)).then_some(net)
    }

    fn masked(&self, ip: IpAddr) -> u128 {
        let w = width(ip);
        let mask = match self.prefix {
            0 => 0,
            p => (u128::MAX >> (128 - w)) & !((1u128 << (w - p)).wrapping_sub(1)),
        };
        bits(ip) & mask
    }

    /// `address in network`; IPv4 hanya cocok dengan jaringan IPv4, dan sebaliknya.
    pub fn contains(&self, ip: IpAddr) -> bool {
        ip.is_ipv4() == self.addr.is_ipv4() && self.masked(ip) == bits(self.addr)
    }
}

/// `get_ip_networks`: jaringan valid dalam daftar yang dipisah koma; entri tidak valid diabaikan.
pub fn ip_networks(value: &str) -> Vec<IpNetwork> {
    value
        .split(',')
        .filter_map(|e| IpNetwork::parse(e.trim()))
        .collect()
}

/// `is_ip_in_networks`: alamat IPv6 hasil pemetaan IPv4 (`::ffff:a.b.c.d`) juga dicocokkan ke jaringan IPv4.
pub fn is_ip_in_networks(ip: &str, networks: &[IpNetwork]) -> bool {
    let Ok(addr) = ip.parse::<IpAddr>() else {
        return false;
    };
    let mapped = match addr {
        IpAddr::V6(a) => a.to_ipv4_mapped().map(IpAddr::V4),
        IpAddr::V4(_) => None,
    };
    networks
        .iter()
        .any(|n| n.contains(addr) || mapped.is_some_and(|m| n.contains(m)))
}

/// `TRUSTED_PROXY_NETWORKS`: proxy di host ini atau di jaringan privat.
const TRUSTED_PROXIES: [&str; 8] = [
    "127.0.0.0/8",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
];

/// `parse_forwarded_address`: alamat IP di satu entri `X-Forwarded-For`, tanpa port.
fn forwarded_address(hop: &str) -> Option<IpAddr> {
    let hop = hop.trim();
    let brackets = |s: &str| s.trim_matches(['[', ']']).to_string();
    let before_port = hop.rsplit_once(':').map_or("", |(a, _)| a);
    [hop.to_string(), brackets(hop), brackets(before_port)]
        .iter()
        .find_map(|c| c.parse().ok())
}

/// `get_client_ip`: alamat klien dari `peer` dan header `X-Forwarded-For`. Header hanya dibaca bila `peer` adalah
/// proxy tepercaya, dari kanan, sampai alamat pertama yang bukan proxy.
pub fn client_ip(peer: Option<&str>, forwarded_for: &[&str]) -> Option<String> {
    let trusted: Vec<IpNetwork> = TRUSTED_PROXIES
        .iter()
        .filter_map(|n| IpNetwork::parse(n))
        .collect();
    if let Some(p) = peer.filter(|p| !is_ip_in_networks(p, &trusted)) {
        return Some(p.to_string());
    }
    let mut client = peer.map(str::to_string);
    let hops: Vec<&str> = forwarded_for.iter().flat_map(|v| v.split(',')).collect();
    for hop in hops.iter().rev() {
        let Some(addr) = forwarded_address(hop) else {
            break;
        };
        client = Some(addr.to_string());
        if !is_ip_in_networks(&addr.to_string(), &trusted) {
            break;
        }
    }
    client
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vektor uji dari spesifikasi Fernet (`fernet/spec`, `generate.json`).
    const SPEC_SECRET: &str = "cw_0x689RpI-jtRR7oE8h_eQsKImvJapLeSbXpwF4e4=";
    const SPEC_TOKEN: &str = "gAAAAAAdwJ6wAAECAwQFBgcICQoLDA0ODy021cpGVWKZ_eEwCGM4BLLF_5CV9dOPmrhuVUPgJobwOz7JcbmrR64jVmpU4IwqDA==";

    #[test]
    fn fernet_like_python_cryptography() -> Result<()> {
        assert_eq!(decrypt(SPEC_TOKEN, SPEC_SECRET)?, "hello");
        let token = encrypt("rahasia", SPEC_SECRET)?;
        assert_eq!(decrypt(&token, SPEC_SECRET)?, "rahasia");
        let other = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        assert!(decrypt(&token, other).is_err(), "kunci lain");
        assert!(encrypt("x", "bukan-kunci").is_err());
        Ok(())
    }

    #[test]
    fn ip_networks_like_python_ipaddress() {
        let nets = ip_networks("10.0.0.0/24, 203.0.113.7, 2001:db8::/32, 10.0.0.1/24, bukan-ip, 1.2.3.0/+24");
        assert_eq!(
            nets.len(),
            3,
            "bit host terisi, teks, dan prefix bertanda dibuang"
        );
        for (ip, inside) in [
            ("10.0.0.200", true),
            ("10.0.1.1", false),
            ("203.0.113.7", true),
            ("203.0.113.8", false),
            ("2001:db8:1::5", true),
            ("::ffff:10.0.0.9", true),
            ("::ffff:10.0.9.9", false),
            ("", false),
        ] {
            assert_eq!(is_ip_in_networks(ip, &nets), inside, "{ip}");
        }
        assert!(is_ip_in_networks("8.8.8.8", &ip_networks("0.0.0.0/0")));
        assert!(is_ip_in_networks("2001:db8::9", &ip_networks("::/0")));
    }

    #[test]
    fn client_ip_reads_forwarded_for_only_from_trusted_proxy() {
        assert_eq!(
            client_ip(Some("203.0.113.5"), &["1.1.1.1"]).as_deref(),
            Some("203.0.113.5")
        );
        assert_eq!(
            client_ip(Some("127.0.0.1"), &["6.6.6.6, 198.51.100.4:8080", "10.0.0.2"]).as_deref(),
            Some("198.51.100.4"),
            "berhenti di alamat pertama dari kanan yang bukan proxy"
        );
        assert_eq!(
            client_ip(Some("10.0.0.1"), &["bukan-ip"]).as_deref(),
            Some("10.0.0.1")
        );
        assert_eq!(
            client_ip(Some("::1"), &["[2001:db8::1]:443"]).as_deref(),
            Some("2001:db8::1")
        );
    }
}
