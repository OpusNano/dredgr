//! HTTPS to the sites: rustls on the transport's own sockets (D-007, D-147).
//!
//! Trust is the system's, as Prowlarr's is (.NET on Linux asks OpenSSL): `SSL_CERT_FILE` and
//! `SSL_CERT_DIR` when set, else the distribution's bundle and certificate directory
//! (`rustls-native-certs`, OpenSSL's rules). A CA the user added to the system is trusted; a
//! system without CA certificates cannot reach HTTPS sites, and the failure says so. The store
//! is read once, on the first HTTPS connection (not at start: most of a start's cost would be
//! this read, D-147 (3)), on a blocking thread.
//!
//! What the site sees: TLS 1.3 or 1.2, ring's default suites (AES-GCM and ChaCha20-Poly1305,
//! ECDHE only), SNI for names (not for IP addresses), ALPN `http/1.1`, session resumption from an
//! in-memory cache shared by all indexers. Not offered, unlike OpenSSL under .NET: CBC suites and
//! RSA key exchange (D-147 (2)).

use std::sync::{Arc, OnceLock};

use rustls::ClientConfig;
use rustls::pki_types::{CertificateDer, ServerName};

/// The client configuration every HTTPS connection uses, built from `roots`.
pub fn config(roots: rustls::RootCertStore) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut c = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(c)
}

/// Roots from certificates, how many could not be used, or why there are none.
pub fn roots(certs: Vec<CertificateDer<'static>>) -> Result<rustls::RootCertStore, String> {
    let mut store = rustls::RootCertStore::empty();
    let (added, _ignored) = store.add_parsable_certificates(certs);
    if added == 0 {
        return Err("no trusted root certificates on this system (looked at SSL_CERT_FILE, SSL_CERT_DIR and the usual bundle files): install the ca-certificates package or point SSL_CERT_FILE at a bundle".into());
    }
    Ok(store)
}

static SYSTEM: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();

/// The configuration trusting the system's roots; read on first use, then kept.
pub async fn system() -> Result<Arc<ClientConfig>, String> {
    if let Some(c) = SYSTEM.get() {
        return c.clone();
    }
    let built = tokio::task::spawn_blocking(|| roots(rustls_native_certs::load_native_certs().certs).map(config))
        .await
        .unwrap_or_else(|e| Err(format!("reading the system's root certificates failed: {e}")));
    SYSTEM.get_or_init(|| built).clone()
}

/// The name the certificate must be valid for: the URL's host without port and brackets.
pub fn server_name(host: &str) -> Result<ServerName<'static>, String> {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or(v6, |(a, _)| a),
        None => host.rsplit_once(':').map_or(host, |(n, _)| n),
    };
    ServerName::try_from(name.to_string()).map_err(|e| format!("{name} is not a name a certificate can be checked against: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_port_and_brackets() {
        assert_eq!(format!("{:?}", server_name("site.example:8443").unwrap()), format!("{:?}", ServerName::try_from("site.example").unwrap()));
        assert_eq!(format!("{:?}", server_name("site.example").unwrap()), format!("{:?}", ServerName::try_from("site.example").unwrap()));
        assert!(matches!(server_name("127.0.0.1:443").unwrap(), ServerName::IpAddress(_)));
        assert!(matches!(server_name("[::1]:8443").unwrap(), ServerName::IpAddress(_)));
        assert!(server_name("bad name:443").is_err());
    }

    #[test]
    fn no_roots_is_an_error_that_says_what_to_do() {
        let e = roots(Vec::new()).unwrap_err();
        assert!(e.contains("SSL_CERT_FILE"), "{e}");
    }
}

/// Certificates for tests: a CA, sites it signed, and a site no trusted CA signed.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::{Arc, OnceLock};

    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

    pub struct Pki {
        /// Trusts the test CA only.
        pub client: Arc<rustls::ClientConfig>,
        /// A site for `localhost` and `127.0.0.1`, signed by the test CA.
        pub site: Arc<rustls::ServerConfig>,
        /// The same CA's certificate for `other.example` only.
        pub other_name: Arc<rustls::ServerConfig>,
        /// A certificate for `localhost` and `127.0.0.1` that signed itself.
        pub self_signed: Arc<rustls::ServerConfig>,
    }

    fn server(chain: Vec<CertificateDer<'static>>, key: &KeyPair) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        Arc::new(rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().expect("versions").with_no_client_auth().with_single_cert(chain, key).expect("server certificate"))
    }

    pub fn pki() -> &'static Pki {
        static PKI: OnceLock<Pki> = OnceLock::new();
        PKI.get_or_init(|| {
            let ca_key = KeyPair::generate().expect("key");
            let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("params");
            ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            ca_params.distinguished_name.push(rcgen::DnType::CommonName, "dredgr test CA");
            let ca = ca_params.self_signed(&ca_key).expect("ca");
            let issuer = Issuer::new(ca_params, ca_key);
            let leaf = |names: Vec<String>| {
                let key = KeyPair::generate().expect("key");
                let cert = CertificateParams::new(names).expect("params").signed_by(&key, &issuer).expect("leaf");
                server(vec![cert.der().clone(), ca.der().clone()], &key)
            };
            let local = || vec!["localhost".to_string(), "127.0.0.1".to_string()];
            let own_key = KeyPair::generate().expect("key");
            // A name of its own: under the CA's, the CA would be taken for its issuer.
            let mut own = CertificateParams::new(local()).expect("params");
            own.distinguished_name.push(rcgen::DnType::CommonName, "dredgr test, self-signed");
            let own = own.self_signed(&own_key).expect("self-signed");
            Pki {
                client: super::config(super::roots(vec![ca.der().clone()]).expect("roots")),
                site: leaf(local()),
                other_name: leaf(vec!["other.example".to_string()]),
                self_signed: server(vec![own.der().clone()], &own_key),
            }
        })
    }
}

/// What reading this system's store costs (D-147 (3)): `cargo test --release -p dredgr-server
/// --lib system_store -- --ignored --nocapture`.
#[cfg(test)]
#[tokio::test]
#[ignore = "reads the system's certificate store; a measurement, not a check"]
async fn system_store_cost() {
    for _ in 0..3 {
        let t = std::time::Instant::now();
        let loaded = rustls_native_certs::load_native_certs();
        let read = t.elapsed();
        let n = loaded.certs.len();
        let store = roots(loaded.certs).expect("roots");
        println!("{n} certificates read in {read:?}, {} roots, all in {:?}", store.len(), t.elapsed());
    }
    let t = std::time::Instant::now();
    assert!(system().await.is_ok());
    println!("system() first call {:?}", t.elapsed());
}

/// What a TLS handshake costs the client in CPU (H-b2, D-149), without sockets: client and server
/// exchange records in memory on one thread, and only the client's calls are timed (thread CPU
/// clock). Full handshakes (the site keeps no sessions) and resumed ones (the client's cache, the
/// site's defaults), each with the test CA's ECDSA P-256 chain:
/// `cargo test --release -p dredgr-server --lib handshake_cost -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore = "a measurement, not a check"]
fn handshake_cost() {
    use std::io::{Read as _, Write as _};

    fn thread_cpu_ns() -> u64 {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: writes the out-parameter only.
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
    }
    /// One connection: handshake, one request and a 46 kB answer; the client's CPU in ns.
    fn one(client: &Arc<ClientConfig>, server: &Arc<rustls::ServerConfig>) -> (u64, bool) {
        let mut spent = 0;
        let mut timed = |f: &mut dyn FnMut()| {
            let t = thread_cpu_ns();
            f();
            spent += thread_cpu_ns() - t;
        };
        let mut c = None;
        timed(&mut || c = Some(rustls::ClientConnection::new(client.clone(), server_name("localhost:443").unwrap()).unwrap()));
        let mut c = c.unwrap();
        let mut s = rustls::ServerConnection::new(server.clone()).unwrap();
        let mut wire = Vec::new();
        let answer = vec![b'x'; 46_000];
        let mut got = Vec::new();
        timed(&mut || c.writer().write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap());
        for _ in 0..20 {
            wire.clear();
            timed(&mut || while c.wants_write() {
                c.write_tls(&mut wire).unwrap();
            });
            s.read_tls(&mut &wire[..]).unwrap();
            s.process_new_packets().unwrap();
            if !s.is_handshaking() {
                let mut req = [0u8; 64];
                if s.reader().read(&mut req).is_ok_and(|n| n > 0) {
                    s.writer().write_all(&answer).unwrap();
                }
            }
            wire.clear();
            while s.wants_write() {
                s.write_tls(&mut wire).unwrap();
            }
            timed(&mut || {
                let mut rest = &wire[..];
                let mut buf = [0u8; 16_384];
                while !rest.is_empty() {
                    c.read_tls(&mut rest).unwrap();
                    c.process_new_packets().unwrap();
                    while let Ok(n) = c.reader().read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        got.extend_from_slice(&buf[..n]);
                    }
                }
            });
            if got.len() == answer.len() {
                break;
            }
        }
        assert_eq!(got.len(), answer.len());
        (spent, c.handshake_kind() == Some(rustls::HandshakeKind::Resumed))
    }
    let pki = testing::pki();
    let mut no_resume = (*pki.site).clone();
    no_resume.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    no_resume.send_tls13_tickets = 0;
    let no_resume = Arc::new(no_resume);
    for (what, server) in [("full", &no_resume), ("resumed", &pki.site)] {
        let mut ns = Vec::new();
        let mut resumed = 0;
        for _ in 0..400 {
            let (n, r) = one(&pki.client, server);
            ns.push(n);
            resumed += usize::from(r);
        }
        ns.sort_unstable();
        println!("{what}: client CPU per connection (handshake, request, 46 kB answer) p50 {} us, p10 {} us, p90 {} us; {resumed} of 400 resumed", ns[200] / 1000, ns[40] / 1000, ns[360] / 1000);
    }
    // An answer alone on a kept connection: what decrypting it costs, fed to rustls as the
    // transport does (4 kB per `read_tls`, rustls's own limit) with the plaintext taken in 16 kB.
    for size in [46_000usize, 168_000] {
        let mut c = rustls::ClientConnection::new(pki.client.clone(), server_name("localhost:443").unwrap()).unwrap();
        let mut s = rustls::ServerConnection::new(pki.site.clone()).unwrap();
        while c.is_handshaking() || s.is_handshaking() {
            let mut wire = Vec::new();
            while c.wants_write() {
                c.write_tls(&mut wire).unwrap();
            }
            s.read_tls(&mut &wire[..]).unwrap();
            s.process_new_packets().unwrap();
            wire.clear();
            while s.wants_write() {
                s.write_tls(&mut wire).unwrap();
            }
            c.read_tls(&mut &wire[..]).unwrap();
            c.process_new_packets().unwrap();
        }
        let answer = vec![b'x'; size];
        let mut ns = Vec::new();
        for _ in 0..400 {
            let mut wire = Vec::new();
            let mut left = &answer[..];
            while !left.is_empty() {
                let n = s.writer().write(left).unwrap();
                left = &left[n..];
                while s.wants_write() {
                    s.write_tls(&mut wire).unwrap();
                }
            }
            let mut got = 0;
            let mut buf = vec![0u8; 16_384];
            let t = thread_cpu_ns();
            let mut rest = &wire[..];
            while !rest.is_empty() {
                c.read_tls(&mut rest).unwrap();
                c.process_new_packets().unwrap();
                while let Ok(n) = c.reader().read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    got += n;
                }
            }
            ns.push(thread_cpu_ns() - t);
            assert_eq!(got, size);
        }
        ns.sort_unstable();
        println!("answer of {size} bytes on a kept connection: client CPU p50 {} us, p10 {} us, p90 {} us ({:?})", ns[200] / 1000, ns[40] / 1000, ns[360] / 1000, c.negotiated_cipher_suite().map(|s| s.suite()));
    }
}
