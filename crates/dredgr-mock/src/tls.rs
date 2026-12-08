//! HTTPS for the mock's sites.
//!
//! The rig's CA is made by the first mock started with `--tls-dir` and kept there (`ca.pem`, the
//! certificate the systems under test trust through `SSL_CERT_FILE`, and `ca.key`); every later
//! mock signs with the same CA, so a system started earlier keeps trusting it. The directory
//! lives under `.rig/` and is never committed: the key is a throwaway that signs loopback names
//! only.
//!
//! Each connection gets a certificate for the name it asked for: the TLS server name when the
//! client sent one, else the address it connected to (clients send no name for an IP address).
//! The site whose `host` is that name decides which certificate (`tls` in its config): the rig
//! CA's for that name by default, or one the client must refuse (another CA's, self-signed,
//! expired, for another name).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};

/// The certificate a site's connections get.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cert {
    /// The rig CA's certificate for the name asked for.
    #[default]
    Good,
    /// A certificate for the name signed by a CA nobody trusts (made at mock start, never written).
    UnknownCa,
    /// A certificate for the name that signed itself.
    SelfSigned,
    /// The rig CA's certificate for the name, valid only in 2020.
    Expired,
    /// The rig CA's certificate for `wrong.invalid` only.
    WrongName,
}

pub struct Pki {
    ca: Issuer<'static, KeyPair>,
    ca_der: CertificateDer<'static>,
    other_ca: Issuer<'static, KeyPair>,
    other_ca_der: CertificateDer<'static>,
    configs: Mutex<HashMap<(String, Cert, bool), Arc<ServerConfig>>>,
    /// Each name's certificate of each kind, made once: the same certificate whether sessions
    /// resume or not, so its thumbprint can be asked for before any connection.
    chains: Mutex<HashMap<(String, Cert), Chain>>,
}

type Chain = (Vec<CertificateDer<'static>>, Arc<PrivateKeyDer<'static>>);

/// The rig CA's parameters: fixed, so that the key alone rebuilds the issuer of `ca.pem`.
fn ca_params(name: &str) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("no names");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(DnType::CommonName, name);
    params
}

fn new_ca(name: &str) -> Result<(Issuer<'static, KeyPair>, CertificateDer<'static>), String> {
    let key = KeyPair::generate().map_err(|e| e.to_string())?;
    let params = ca_params(name);
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    Ok((Issuer::new(params, key), cert.der().clone()))
}

const RIG_CA: &str = "dredgr rig CA (throwaway, loopback only)";

impl Pki {
    /// The rig CA of `dir` (made and written there if absent) and a second CA of its own.
    pub fn load_or_create(dir: &Path) -> Result<Pki, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let (cert_path, key_path) = (dir.join("ca.pem"), dir.join("ca.key"));
        if !cert_path.exists() || !key_path.exists() {
            let key = KeyPair::generate().map_err(|e| e.to_string())?;
            let cert = ca_params(RIG_CA).self_signed(&key).map_err(|e| e.to_string())?;
            // Renamed into place, key first: a mock starting at the same moment never reads half
            // a file or a `ca.pem` whose key is not there yet.
            let write = |path: &Path, text: &str| -> Result<(), String> {
                let tmp = path.with_extension(format!("tmp{}", std::process::id()));
                std::fs::write(&tmp, text)
                    .and_then(|()| std::fs::rename(&tmp, path))
                    .map_err(|e| format!("{}: {e}", path.display()))
            };
            write(&key_path, &key.serialize_pem())?;
            write(&cert_path, &cert.pem())?;
        }
        let read = |path: &Path| std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()));
        let key = KeyPair::from_pem(&read(&key_path)?).map_err(|e| format!("{}: {e}", key_path.display()))?;
        let pem = read(&cert_path)?;
        let ca_der = pem_der(&pem).ok_or_else(|| format!("{}: no certificate", cert_path.display()))?;
        let (other_ca, other_ca_der) = new_ca("dredgr mock, a CA nobody trusts")?;
        Ok(Pki {
            ca: Issuer::new(ca_params(RIG_CA), key),
            ca_der,
            other_ca,
            other_ca_der,
            configs: Mutex::default(),
            chains: Mutex::default(),
        })
    }

    /// The server configuration for a connection to `name` (a host name or an address). With
    /// `resume` it remembers sessions and hands out TLS 1.3 tickets (rustls's defaults, as most
    /// sites do); without, every handshake is a full one.
    pub fn config(&self, name: &str, cert: Cert, resume: bool) -> Result<Arc<ServerConfig>, String> {
        let key = (name.to_string(), cert, resume);
        if let Some(c) = self.configs.lock().unwrap().get(&key) {
            return Ok(c.clone());
        }
        let (chain, leaf_key) = self.chain(name, cert)?;
        let leaf_key = leaf_key.clone_key();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(chain, leaf_key)
            .map_err(|e| e.to_string())?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        if !resume {
            config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
            config.send_tls13_tickets = 0;
        }
        let config = Arc::new(config);
        self.configs.lock().unwrap().insert(key, config.clone());
        Ok(config)
    }

    /// The SHA-1 of each certificate a connection to `name` is served, the site's own first, in
    /// lowercase hex: what the definitions' `certificates` list.
    pub fn thumbprints(&self, name: &str, cert: Cert) -> Result<Vec<String>, String> {
        let (chain, _) = self.chain(name, cert)?;
        Ok(chain
            .iter()
            .map(|c| {
                ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, c)
                    .as_ref()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect()
            })
            .collect())
    }

    /// The certificate chain and key a connection to `name` is served, made on first use.
    fn chain(&self, name: &str, cert: Cert) -> Result<Chain, String> {
        let key = (name.to_string(), cert);
        if let Some(c) = self.chains.lock().unwrap().get(&key) {
            return Ok(c.clone());
        }
        let made = self.make_chain(name, cert)?;
        Ok(self.chains.lock().unwrap().entry(key).or_insert(made).clone())
    }

    fn make_chain(&self, name: &str, cert: Cert) -> Result<Chain, String> {
        let leaf_key = KeyPair::generate().map_err(|e| e.to_string())?;
        let subject = if cert == Cert::WrongName { "wrong.invalid" } else { name };
        let mut params = CertificateParams::new(vec![subject.to_string()]).map_err(|e| e.to_string())?;
        params.distinguished_name.push(DnType::CommonName, subject);
        if cert == Cert::Expired {
            params.not_before = rcgen::date_time_ymd(2020, 1, 1);
            params.not_after = rcgen::date_time_ymd(2021, 1, 1);
        }
        let err = |e: rcgen::Error| e.to_string();
        let chain = match cert {
            Cert::Good | Cert::Expired | Cert::WrongName => {
                vec![params.signed_by(&leaf_key, &self.ca).map_err(err)?.der().clone(), self.ca_der.clone()]
            }
            Cert::UnknownCa => {
                vec![params.signed_by(&leaf_key, &self.other_ca).map_err(err)?.der().clone(), self.other_ca_der.clone()]
            }
            Cert::SelfSigned => vec![params.self_signed(&leaf_key).map_err(err)?.der().clone()],
        };
        Ok((chain, Arc::new(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())))))
    }
}

/// The DER of the first certificate in a PEM text.
pub(crate) fn pem_der(pem: &str) -> Option<CertificateDer<'static>> {
    let body = pem.split_once("-----BEGIN CERTIFICATE-----")?.1.split_once("-----END CERTIFICATE-----")?.0;
    let b64: Vec<u8> = body.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    base64_decode(&b64).map(CertificateDer::from)
}

fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let input = input.strip_suffix(b"==").or_else(|| input.strip_suffix(b"=")).unwrap_or(input);
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    for chunk in input.chunks(4) {
        let mut acc = 0u32;
        for &c in chunk {
            acc = (acc << 6) | value(c)?;
        }
        match chunk.len() {
            4 => out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]),
            3 => out.extend_from_slice(&[(acc >> 10) as u8, (acc >> 2) as u8]),
            2 => out.push((acc >> 4) as u8),
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use rustls::client::danger::ServerCertVerifier as _;

    use super::*;

    #[test]
    fn the_written_ca_signs_what_it_signed_before() {
        let dir = std::env::temp_dir().join(format!("dredgr-mock-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = Pki::load_or_create(&dir).expect("made");
        let pem = std::fs::read_to_string(dir.join("ca.pem")).expect("ca.pem");
        assert_eq!(pem_der(&pem).as_ref(), Some(&first.ca_der));
        let second = Pki::load_or_create(&dir).expect("read");
        assert_eq!(second.ca_der, first.ca_der);
        let mut roots = rustls::RootCertStore::empty();
        roots.add(first.ca_der.clone()).expect("root");
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .expect("verifier");
        let now = rustls::pki_types::UnixTime::now();
        let check = |pki: &Pki, name: &str, cert: Cert| -> Result<(), String> {
            pki.config(name, cert, true).expect("a server configuration");
            let (chain, _) = pki.chain(name, cert).expect("chain");
            let server = rustls::pki_types::ServerName::try_from(name.to_string()).expect("name");
            verifier
                .verify_server_cert(&chain[0], &chain[1..], &server, &[], now)
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        assert_eq!(check(&second, "127.0.9.1", Cert::Good), Ok(()));
        assert_eq!(check(&second, "localhost", Cert::Good), Ok(()));
        for (cert, why) in [
            (Cert::UnknownCa, "UnknownIssuer"),
            (Cert::SelfSigned, "UnknownIssuer"),
            (Cert::Expired, "expired"),
            (Cert::WrongName, "not valid for name"),
        ] {
            let e = check(&second, "127.0.9.1", cert).expect_err("refused");
            assert!(e.contains(why), "{cert:?}: {e}");
        }
        let prints = second.thumbprints("127.0.9.1", Cert::UnknownCa).expect("thumbprints");
        assert_eq!(prints.len(), 2);
        assert!(
            prints.iter().all(|p| p.len() == 40 && p.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
            "{prints:?}"
        );
        second.config("127.0.9.1", Cert::UnknownCa, false).expect("no resumption");
        assert_eq!(second.thumbprints("127.0.9.1", Cert::UnknownCa).expect("again"), prints);
        assert_eq!(second.thumbprints("127.0.9.1", Cert::SelfSigned).expect("self-signed").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
