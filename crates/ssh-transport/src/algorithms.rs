





use std::borrow::Cow;
use std::str::FromStr;

use russh::keys::Algorithm;
use russh::{cipher, compression, kex, mac, Preferred};


/// Whether a recorded connection stays unreadable for a quantum computer. These exchanges mix a
/// lattice secret with a classic one, so breaking one of the two is not enough (RFC 10042).
pub fn is_post_quantum(kex: &str) -> bool {
    kex.starts_with("mlkem") || kex.starts_with("sntrup")
}

fn is_post_quantum_key(key: &Algorithm) -> bool {
    matches!(key, Algorithm::MlDsa44Ed25519 | Algorithm::MlDsa87P384)
}

/// Asks a server for its post-quantum host key first, unless another key of it is known:
/// a different key would look like somebody in between.
pub(crate) fn order_host_keys(preferred: &mut Preferred, known: &[Algorithm]) {
    if known.is_empty() || known.iter().any(is_post_quantum_key) {
        preferred.key.to_mut().sort_by_key(|key| !is_post_quantum_key(key));
    }
}

/// What is offered unless the profile says otherwise: the choice of russh, the other
/// post-quantum exchanges, and the large fixed groups, which it leaves out because they are
/// slow. Some servers know nothing else.
pub(crate) fn preferred() -> Preferred {
    let mut all = Preferred::DEFAULT;
    let mut names = all.kex.to_vec();
    let large = [kex::DH_G16_SHA512, kex::DH_G18_SHA512, kex::DH_G17_SHA512, kex::DH_G15_SHA512];
    let place = names.iter().position(|name| *name == kex::DH_G14_SHA256).unwrap_or(names.len());
    names.splice(place..place, large.into_iter().filter(|name| !all.kex.contains(name)));
    let place = names.iter().position(|name| !is_post_quantum(name.as_ref())).unwrap_or(names.len());
    names.splice(place..place, [kex::MLKEM1024NISTP384_SHA384, kex::MLKEM768NISTP256_SHA256]);
    all.kex = Cow::Owned(names);
    all
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SshAlgorithms {
    pub kex: Vec<String>,
    pub host_key: Vec<String>,
    pub cipher: Vec<String>,
    pub mac: Vec<String>,
    pub compression: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlgorithmRow {
    Kex,
    HostKey,
    Cipher,
    Mac,
    Compression,
}

impl Default for SshAlgorithms {
    
    fn default() -> Self {
        let d = preferred();
        let extension = |n: &str| n.starts_with("ext-info-") || n.starts_with("kex-strict-");
        Self {
            kex: d
                .kex
                .iter()
                .map(|n| n.as_ref().to_string())
                .filter(|n| !extension(n))
                .collect(),
            host_key: d.key.iter().map(|a| a.to_string()).collect(),
            cipher: d.cipher.iter().map(|n| n.as_ref().to_string()).collect(),
            mac: d.mac.iter().map(|n| n.as_ref().to_string()).collect(),
            compression: d
                .compression
                .iter()
                .map(|n| n.as_ref().to_string())
                .collect(),
        }
    }
}


pub fn parse_list(text: &str) -> Vec<String> {
    text.split([',', '\n', ' ', '\t'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}



pub fn supported(row: AlgorithmRow) -> Vec<String> {
    fn names<N: AsRef<str>>(all: &[&N], allow_none: bool) -> Vec<String> {
        all.iter()
            .map(|n| n.as_ref().to_string())
            .filter(|n| allow_none || !matches!(n.as_str(), "none" | "clear"))
            .collect()
    }
    match row {
        AlgorithmRow::Kex => names(kex::ALL_KEX_ALGORITHMS, false),
        AlgorithmRow::HostKey => Preferred::DEFAULT
            .key
            .iter()
            .map(|a| a.to_string())
            .collect(),
        AlgorithmRow::Cipher => names(cipher::ALL_CIPHERS, false),
        AlgorithmRow::Mac => names(mac::ALL_MAC_ALGORITHMS, false),
        AlgorithmRow::Compression => names(compression::ALL_COMPRESSION_ALGORITHMS, true),
    }
}

fn pick<N: Copy + AsRef<str>>(
    row: &str,
    wanted: &[String],
    all: &[&N],
    allow_none: bool,
) -> Result<Vec<N>, String> {
    if wanted.is_empty() {
        return audit::observe(
            Err(format!("{row}: the list is empty")),
            "connection",
            "pick",
            file!(),
            line!(),
        );
    }
    wanted
        .iter()
        .map(|w| {
            all.iter()
                .find(|n| {
                    n.as_ref() == w && (allow_none || !matches!(w.as_str(), "none" | "clear"))
                })
                .map(|n| **n)
                .ok_or_else(|| format!("{row}: '{w}' is not supported by this client"))
        })
        .collect()
}

impl SshAlgorithms {
    
    pub fn to_preferred(&self) -> Result<Preferred, String> {
        let mut kex = audit::observe(
            pick("Key exchange", &self.kex, kex::ALL_KEX_ALGORITHMS, false),
            "connection",
            "to_preferred",
            file!(),
            line!(),
        )?;
        
        
        kex.extend([
            kex::EXTENSION_SUPPORT_AS_CLIENT,
            kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
        ]);
        let key = audit::observe(
            self.host_key
                .iter()
                .map(|n| {
                    Algorithm::from_str(n)
                        .ok()
                        .filter(|a| Preferred::DEFAULT.key.contains(a))
                        .ok_or_else(|| format!("Host key: '{n}' is not supported by this client"))
                })
                .collect::<Result<Vec<_>, _>>(),
            "connection",
            "to_preferred",
            file!(),
            line!(),
        )?;
        if key.is_empty() {
            return audit::observe(
                Err("Host key: the list is empty".into()),
                "connection",
                "to_preferred",
                file!(),
                line!(),
            );
        }
        Ok(Preferred {
            kex: Cow::Owned(kex),
            key: Cow::Owned(key),
            host_key_certificates: Cow::Borrowed(&[]),
            cipher: Cow::Owned(audit::observe(
                pick("Encryption", &self.cipher, cipher::ALL_CIPHERS, false),
                "connection",
                "to_preferred",
                file!(),
                line!(),
            )?),
            mac: Cow::Owned(audit::observe(
                pick("Data integrity", &self.mac, mac::ALL_MAC_ALGORITHMS, false),
                "connection",
                "to_preferred",
                file!(),
                line!(),
            )?),
            compression: Cow::Owned(audit::observe(
                pick(
                    "Compression",
                    &self.compression,
                    compression::ALL_COMPRESSION_ALGORITHMS,
                    true,
                ),
                "connection",
                "to_preferred",
                file!(),
                line!(),
            )?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_quantum_comes_first_and_a_known_host_keeps_its_key() {
        let d = SshAlgorithms::default();
        let hybrids = d.kex.iter().take_while(|name| is_post_quantum(name)).count();
        assert_eq!(d.kex[0], "mlkem768x25519-sha256");
        assert!(hybrids >= 5 && d.kex[hybrids..].iter().all(|name| !is_post_quantum(name)), "{:?}", d.kex);
        let first = |known: &[Algorithm]| {
            let mut all = preferred();
            order_host_keys(&mut all, known);
            assert_eq!(all.key.len(), preferred().key.len());
            all.key[0].clone()
        };
        assert_eq!(first(&[]), Algorithm::MlDsa44Ed25519);
        assert_eq!(first(&[Algorithm::Ed25519, Algorithm::MlDsa44Ed25519]), Algorithm::MlDsa44Ed25519);
        assert_eq!(first(&[Algorithm::Ed25519]), Algorithm::Ed25519);
    }

    #[test]
    fn defaults_round_trip_and_vendor_only_names_are_refused() {
        let d = SshAlgorithms::default();
        assert!(
            d.kex.contains(&"curve25519-sha256".to_string()),
            "{:?}",
            d.kex
        );
        assert!(!d.kex.iter().any(|n| n.starts_with("ext-info")));
        assert!(
            d.cipher.contains(&"aes256-gcm@openssh.com".to_string()),
            "{:?}",
            d.cipher
        );
        let p = d.to_preferred().expect("defaults are valid");
        assert!(p
            .kex
            .iter()
            .any(|n| n.as_ref() == "kex-strict-c-v00@openssh.com"));
        let mut bad = d.clone();
        bad.kex = parse_list("mlkem512x25519-sha256, curve25519-sha256");
        assert!(bad
            .to_preferred()
            .unwrap_err()
            .contains("mlkem512x25519-sha256"));
        let mut bad = d.clone();
        bad.cipher = parse_list("none");
        assert!(
            bad.to_preferred().is_err(),
            "an unencrypted cipher is never accepted"
        );
        let mut bad = d.clone();
        bad.mac.clear();
        assert!(bad.to_preferred().unwrap_err().contains("empty"));
        // Servers from a few years back may know only one of these.
        for name in ["diffie-hellman-group14-sha256", "diffie-hellman-group15-sha512", "diffie-hellman-group16-sha512", "diffie-hellman-group17-sha512", "diffie-hellman-group18-sha512", "diffie-hellman-group-exchange-sha256"] {
            assert_eq!(d.kex.iter().filter(|n| *n == name).count(), 1, "{name}");
        }
        for (row, names) in [
            (AlgorithmRow::Kex, &["mlkem768x25519-sha256", "mlkem768nistp256-sha256", "mlkem1024nistp384-sha384", "ecdh-sha2-nistp256", "ecdh-sha2-nistp384", "ecdh-sha2-nistp521", "diffie-hellman-group14-sha1", "diffie-hellman-group1-sha1", "diffie-hellman-group-exchange-sha1"][..]),
            (AlgorithmRow::HostKey, &["ssh-mldsa44-ed25519", "ssh-mldsa87-p384", "ssh-ed25519", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521", "rsa-sha2-512", "rsa-sha2-256", "ssh-rsa"]),
            (AlgorithmRow::Cipher, &["chacha20-poly1305@openssh.com", "aes128-gcm@openssh.com", "aes256-ctr", "aes192-ctr", "aes128-ctr", "aes256-cbc", "aes192-cbc", "aes128-cbc"]),
            (AlgorithmRow::Mac, &["hmac-sha1", "hmac-sha1-etm@openssh.com", "hmac-sha2-256", "hmac-sha2-512-etm@openssh.com"]),
            (AlgorithmRow::Compression, &["none", "zlib", "zlib@openssh.com"]),
        ] {
            let known = supported(row);
            for name in names { assert!(known.iter().any(|n| n == name), "{name} is gone"); }
        }
        let mut ok = d;
        ok.compression = parse_list("none, zlib@openssh.com");
        ok.to_preferred().expect("compression none is allowed");
        assert_eq!(parse_list("a,b\n c  d"), ["a", "b", "c", "d"]);
    }
}
