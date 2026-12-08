//! HTTPS to the sites: rustls on the transport's own sockets.
//!
//! Trust is the system's, as Prowlarr's is (.NET on Linux asks OpenSSL): `SSL_CERT_FILE` and
//! `SSL_CERT_DIR` when set, else the distribution's bundle and certificate directory
//! (`rustls-native-certs`, OpenSSL's rules). A CA the user added to the system is trusted; a
//! system without CA certificates cannot reach HTTPS sites, and the failure says so. The store
//! is read once, on the first HTTPS connection (not at start), on a blocking thread. On Windows
//! the roots are those of the system's stores, and a chain they do not complete is put to the
//! system's chain engine, which installs a root Windows has not fetched yet ([`system_config`]).
//!
//! What the site sees: TLS 1.3 or 1.2, ring's default suites (AES-GCM and ChaCha20-Poly1305,
//! ECDHE only), SNI for names (not for IP addresses), ALPN `http/1.1`, session resumption from an
//! in-memory cache shared by all indexers ([`Sessions`]: two tickets a site for up to 1,024
//! sites). Not offered, unlike OpenSSL under .NET: CBC suites and RSA key exchange.
//!
//! A definition's `certificates` (SHA-1 thumbprints, for sites with an
//! expired, self-signed or misnamed certificate) let its indexer accept exactly those
//! certificates where the system's trust refuses them. Only the site's own certificate
//! counts, not an issuer's; the handshake's signature is still checked against it; other
//! indexers keep full validation. Prowlarr 2.7.0 ignores the list: a deliberate
//! difference (`verify/EXPLAINED.toml`).
//!
//! The service's certificate validation setting ([`Validation`], Prowlarr's three values)
//! skips the certificate checks for some connections: those it covers use one shared
//! configuration that accepts any certificate but still checks the handshake's signature against
//! the certificate presented ([`unchecked`]), with a session cache of its own, so a session made
//! without checks is never resumed by a checked connection.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock};

use rustls::NamedGroup;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{
    ClientSessionStore, Resumption, Tls12ClientSessionValue, Tls13ClientSessionValue, WebPkiServerVerifier,
};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};

/// A certificate's SHA-1 thumbprint, as definitions list them.
pub type Thumbprint = [u8; 20];

/// The client configuration of HTTPS connections trusting `roots`, and also the certificates
/// whose thumbprints are in `accepted` (a definition's `certificates`). Each configuration
/// keeps its own session cache: a session made under one indexer's exceptions is never resumed
/// by another.
pub fn config(roots: Arc<RootCertStore>, accepted: &[Thumbprint]) -> Arc<ClientConfig> {
    made(webpki(roots), accepted)
}

/// [`config`] for the system's roots, as [`system`] reads them. On Windows a chain they do not
/// complete is also put to the system's chain engine ([`Installing`]); elsewhere this is
/// [`config`].
pub fn system_config(roots: Arc<RootCertStore>, accepted: &[Thumbprint]) -> Arc<ClientConfig> {
    #[cfg(windows)]
    return made(Arc::new(Installing::new(roots)), accepted);
    #[cfg(not(windows))]
    config(roots, accepted)
}

fn webpki(roots: Arc<RootCertStore>) -> Arc<WebPkiServerVerifier> {
    WebPkiServerVerifier::builder_with_provider(roots, Arc::new(rustls::crypto::ring::default_provider()))
        .build()
        .expect("a store with roots (`roots` refuses an empty one)")
}

fn made(system: Arc<dyn ServerCertVerifier>, accepted: &[Thumbprint]) -> Arc<ClientConfig> {
    let builder = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions");
    let verifier: Arc<dyn ServerCertVerifier> =
        if accepted.is_empty() { system } else { Arc::new(Excepting { system, accepted: accepted.to_vec() }) };
    let mut c = builder.dangerous().with_custom_certificate_verifier(verifier).with_no_client_auth();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    c.resumption = Resumption::store(Arc::new(Sessions::new(SITES)));
    Arc::new(c)
}

/// The roots read from the Windows stores, and where they lack a chain's root, Windows' own
/// chain engine (`CertGetCertificateChain`, through `rustls-platform-verifier`). A fresh Windows
/// holds only a few roots and installs the others from Windows Update when its chain engine first
/// needs one (automatic root update); without asking the engine, a site under such a root stays
/// unknown until other software on the machine has reached one. The engine's answer may take a
/// download (up to its 10 s timeout, on the thread doing the handshake); once installed, a root
/// is in the stores and the engine answers from them. It also checks the site's certificate for
/// revocation, as Windows does for its own connections.
#[cfg(windows)]
#[derive(Debug)]
struct Installing {
    read: Arc<WebPkiServerVerifier>,
    engine: rustls_platform_verifier::Verifier,
}

#[cfg(windows)]
impl Installing {
    fn new(roots: Arc<RootCertStore>) -> Installing {
        let engine = rustls_platform_verifier::Verifier::new(Arc::new(rustls::crypto::ring::default_provider()))
            .expect("the Windows verifier is made without system calls");
        Installing { read: webpki(roots), engine }
    }
}

#[cfg(windows)]
impl ServerCertVerifier for Installing {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.read.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)) => {
                self.engine.verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
            }
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.read.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.read.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.read.supported_verify_schemes()
    }
}

/// The sites a [`Sessions`] keeps sessions for: more than a user's indexers and their other hosts
/// (download links, mirrors).
pub const SITES: usize = 1024;

/// The TLS 1.3 tickets kept a site: the newest, enough for two new connections at once (sites
/// hand out two a handshake, rustls's and OpenSSL's default).
pub const TICKETS: usize = 2;

/// The sessions a client configuration keeps for resumption. rustls's own cache
/// (`in_memory_sessions(256)`) keeps 8 tickets for each of 32 sites and forgets the site it added
/// first: with more than 32 HTTPS sites asked in turn, as the schedule and the apps do, it never
/// holds the one asked next, and every new connection is a full handshake. Each
/// ticket holds its own copy of the site's certificate chain, so this keeps [`TICKETS`] a site,
/// for up to `sites` sites, forgetting the one used longest ago.
pub struct Sessions {
    sites: usize,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    /// Counts uses, for [`Site::used`].
    clock: u64,
    by_name: HashMap<ServerName<'static>, Site>,
}

#[derive(Default)]
struct Site {
    used: u64,
    kx_hint: Option<NamedGroup>,
    tls12: Option<Tls12ClientSessionValue>,
    /// The newest last.
    tls13: VecDeque<Tls13ClientSessionValue>,
}

impl Sessions {
    pub fn new(sites: usize) -> Sessions {
        Sessions { sites, kept: Mutex::default() }
    }

    /// Change what is kept for `name`, made if new (the site used longest ago forgotten when
    /// `sites` are kept already).
    fn edit(&self, name: ServerName<'static>, f: impl FnOnce(&mut Site)) {
        let mut kept = self.kept.lock().expect("sessions lock");
        kept.clock += 1;
        let used = kept.clock;
        if !kept.by_name.contains_key(&name) && kept.by_name.len() >= self.sites {
            let oldest = kept.by_name.iter().min_by_key(|(_, s)| s.used).map(|(n, _)| n.clone());
            if let Some(oldest) = oldest {
                kept.by_name.remove(&oldest);
            }
        }
        let site = kept.by_name.entry(name).or_default();
        site.used = used;
        f(site);
    }
}

impl std::fmt::Debug for Sessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Not the sessions themselves: they hold secrets.
        f.debug_struct("Sessions").field("sites", &self.sites).finish_non_exhaustive()
    }
}

impl ClientSessionStore for Sessions {
    fn set_kx_hint(&self, name: ServerName<'static>, group: NamedGroup) {
        self.edit(name, |s| s.kx_hint = Some(group));
    }

    fn kx_hint(&self, name: &ServerName<'_>) -> Option<NamedGroup> {
        self.kept.lock().expect("sessions lock").by_name.get(name).and_then(|s| s.kx_hint)
    }

    fn set_tls12_session(&self, name: ServerName<'static>, value: Tls12ClientSessionValue) {
        self.edit(name, |s| s.tls12 = Some(value));
    }

    fn tls12_session(&self, name: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        self.kept.lock().expect("sessions lock").by_name.get(name).and_then(|s| s.tls12.clone())
    }

    fn remove_tls12_session(&self, name: &ServerName<'static>) {
        if let Some(s) = self.kept.lock().expect("sessions lock").by_name.get_mut(name) {
            s.tls12 = None;
        }
    }

    fn insert_tls13_ticket(&self, name: ServerName<'static>, value: Tls13ClientSessionValue) {
        self.edit(name, |s| {
            if s.tls13.len() == TICKETS {
                s.tls13.pop_front();
            }
            s.tls13.push_back(value);
        });
    }

    fn take_tls13_ticket(&self, name: &ServerName<'static>) -> Option<Tls13ClientSessionValue> {
        let mut kept = self.kept.lock().expect("sessions lock");
        kept.clock += 1;
        let used = kept.clock;
        let site = kept.by_name.get_mut(name)?;
        site.used = used;
        site.tls13.pop_back()
    }
}

/// The thumbprints of a definition's `certificates`: 40 hex digits each, either case. Anything
/// else can name no certificate and is left out.
pub fn thumbprints(listed: &[String]) -> Vec<Thumbprint> {
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    listed
        .iter()
        .filter_map(|t| {
            let t = t.trim().as_bytes();
            if t.len() != 40 {
                return None;
            }
            let mut out = [0u8; 20];
            for (o, pair) in out.iter_mut().zip(t.chunks(2)) {
                *o = digit(pair[0])? << 4 | digit(pair[1])?;
            }
            Some(out)
        })
        .collect()
}

/// The system's validation, and where it refuses, the certificates a definition names.
#[derive(Debug)]
struct Excepting {
    system: Arc<dyn ServerCertVerifier>,
    accepted: Vec<Thumbprint>,
}

impl ServerCertVerifier for Excepting {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.system.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
            Err(_) if self.accepted.contains(&dredgr_engine::sha1::sha1(end_entity)) => {
                Ok(ServerCertVerified::assertion())
            }
            other => other,
        }
    }

    // The handshake is signed with the key of the certificate accepted above, whichever way it
    // was: the same checks as without exceptions.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.system.supported_verify_schemes()
    }
}

crate::openapi::api_enum! {
    /// Which sites' certificates are checked (Prowlarr's setting, Settings, General, and its
    /// values). Under every value, sites addressed as this machine (`localhost`, `127.0.0.1`,
    /// `[::1]`, and reached at a loopback address) are not checked.
    pub enum Validation {
        /// Every other certificate is checked.
        Enabled = "enabled",
        /// Not checked for sites the connection reached at a local address (the user's own
        /// servers on the LAN).
        DisabledForLocalAddresses = "disabledForLocalAddresses",
        /// Never checked.
        Disabled = "disabled",
    }
}

#[allow(clippy::derivable_impls, reason = "`api_enum!` declares the enum and takes no derives")]
impl Default for Validation {
    fn default() -> Validation {
        Validation::Enabled
    }
}

/// The setting as the running service holds it, shared by every indexer's transport and
/// changed through the API without a restart: one relaxed load a new
/// connection, nothing on a pooled one.
#[derive(Clone, Debug, Default)]
pub struct Shared(Arc<std::sync::atomic::AtomicU8>);

impl Shared {
    pub fn get(&self) -> Validation {
        match self.0.load(std::sync::atomic::Ordering::Relaxed) {
            0 => Validation::Enabled,
            1 => Validation::DisabledForLocalAddresses,
            _ => Validation::Disabled,
        }
    }

    pub fn set(&self, v: Validation) {
        self.0.store(v as u8, std::sync::atomic::Ordering::Relaxed);
    }
}

impl From<Validation> for Shared {
    fn from(v: Validation) -> Shared {
        let s = Shared::default();
        s.set(v);
        s
    }
}

impl Validation {
    /// Whether the certificate of the site the URL's `host` (port and brackets allowed) names,
    /// reached at `peer`, is checked.
    pub fn checks(self, host: &str, peer: IpAddr) -> bool {
        let peer = peer.to_canonical();
        let this_machine = ["localhost", "127.0.0.1", "::1"].iter().any(|h| bare_host(host).eq_ignore_ascii_case(h));
        if this_machine && peer.is_loopback() {
            return false;
        }
        match self {
            Validation::Enabled => true,
            Validation::DisabledForLocalAddresses => !is_local(peer),
            Validation::Disabled => false,
        }
    }
}

impl Validation {
    /// [`Validation::checks`] for a site whose address may not be known: reached through a
    /// proxy that resolves its name. An address in the URL is the site's; otherwise
    /// only "disabled" skips the checks (whether the site is local, or this machine, cannot be
    /// told from here).
    pub fn checks_site(self, host: &str, site: Option<IpAddr>) -> bool {
        match site.or_else(|| bare_host(host).parse().ok()) {
            Some(ip) => self.checks(host, ip),
            None => self != Validation::Disabled,
        }
    }
}

/// A local address as Prowlarr's "disabled for local addresses" counts them:
/// loopback, 10/8, 172.16/12, 192.168/16, 169.254/16, fc00::/7, fe80::/10; IPv4-mapped IPv6
/// addresses as their IPv4 address. Not 100.64/10 (shared address space: the carrier's network
/// as often as the user's).
pub fn is_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    }
}

/// The configuration of connections whose certificate is not checked ([`Validation`]): any
/// certificate is accepted, the handshake's signature is still verified against it. One for all
/// indexers, with its own session cache; it needs no roots, so the system's store is not read
/// for it.
pub fn unchecked() -> Arc<ClientConfig> {
    static UNCHECKED: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    UNCHECKED
        .get_or_init(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let algorithms = provider.signature_verification_algorithms;
            let mut c = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("ring supports the default protocol versions")
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(Unchecked { algorithms }))
                .with_no_client_auth();
            c.alpn_protocols = vec![b"http/1.1".to_vec()];
            c.resumption = Resumption::store(Arc::new(Sessions::new(SITES)));
            Arc::new(c)
        })
        .clone()
}

/// Accepts any certificate; checks the handshake's signature as rustls's own verifier does.
#[derive(Debug)]
struct Unchecked {
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Unchecked {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Roots from certificates, how many could not be used, or why there are none.
pub fn roots(certs: Vec<CertificateDer<'static>>) -> Result<Arc<RootCertStore>, String> {
    let mut store = RootCertStore::empty();
    let (added, _ignored) = store.add_parsable_certificates(certs);
    if added == 0 {
        return Err("no trusted root certificates on this system (looked at SSL_CERT_FILE, SSL_CERT_DIR and the usual bundle files): install the ca-certificates package or point SSL_CERT_FILE at a bundle".into());
    }
    Ok(Arc::new(store))
}

/// The system's roots, and the configuration trusting them that indexers without exceptions
/// share (one session cache).
pub type System = (Arc<RootCertStore>, Arc<ClientConfig>);

static SYSTEM: OnceLock<Result<System, String>> = OnceLock::new();

/// The system's roots and the shared configuration trusting them; read on first use, then kept.
pub async fn system() -> Result<System, String> {
    if let Some(c) = SYSTEM.get() {
        return c.clone();
    }
    let built = tokio::task::spawn_blocking(|| {
        roots(rustls_native_certs::load_native_certs().certs).map(|r| (r.clone(), system_config(r, &[])))
    })
    .await
    .unwrap_or_else(|e| Err(format!("reading the system's root certificates failed: {e}")));
    SYSTEM.get_or_init(|| built).clone()
}

/// The name the certificate must be valid for: the URL's host without port and brackets.
pub fn server_name(host: &str) -> Result<ServerName<'static>, String> {
    let name = bare_host(host);
    ServerName::try_from(name.to_string())
        .map_err(|e| format!("{name} is not a name a certificate can be checked against: {e}"))
}

/// A URL's host without port and brackets.
fn bare_host(host: &str) -> &str {
    match host.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or(v6, |(a, _)| a),
        None => host.rsplit_once(':').map_or(host, |(n, _)| n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_port_and_brackets() {
        assert_eq!(
            format!("{:?}", server_name("site.example:8443").unwrap()),
            format!("{:?}", ServerName::try_from("site.example").unwrap())
        );
        assert_eq!(
            format!("{:?}", server_name("site.example").unwrap()),
            format!("{:?}", ServerName::try_from("site.example").unwrap())
        );
        assert!(matches!(server_name("127.0.0.1:443").unwrap(), ServerName::IpAddress(_)));
        assert!(matches!(server_name("[::1]:8443").unwrap(), ServerName::IpAddress(_)));
        assert!(server_name("bad name:443").is_err());
    }

    #[test]
    fn thumbprints_are_forty_hex_digits_in_either_case() {
        let listed = [
            "0ada0a28308d9af9ad428cc96dc873beeb707d56",
            " 0ADA0A28308D9AF9AD428CC96DC873BEEB707D56 ",
            "0ada0a28",
            "0ada0a28308d9af9ad428cc96dc873beeb707d5g",
            "0ada0a28308d9af9ad428cc96dc873beeb707d5600",
            "",
        ];
        let parsed = thumbprints(&listed.map(String::from));
        let want: Thumbprint = [
            0x0a, 0xda, 0x0a, 0x28, 0x30, 0x8d, 0x9a, 0xf9, 0xad, 0x42, 0x8c, 0xc9, 0x6d, 0xc8, 0x73, 0xbe, 0xeb, 0x70,
            0x7d, 0x56,
        ];
        assert_eq!(parsed, [want, want]);
    }

    /// Local as Prowlarr counts it, IPv4-mapped addresses as IPv4.
    #[test]
    fn local_addresses_are_prowlarrs() {
        let local = [
            "127.0.0.1",
            "127.0.2.4",
            "10.77.0.1",
            "172.16.5.1",
            "172.31.255.255",
            "192.168.7.1",
            "169.254.9.1",
            "::1",
            "fd12:3456::1",
            "fc00::1",
            "fe80::1",
            "::ffff:192.168.7.1",
            "::ffff:127.0.0.1",
        ];
        let not = [
            "100.64.3.1",
            "172.32.0.1",
            "172.15.255.255",
            "203.0.113.7",
            "8.8.8.8",
            "2001:db8::7",
            "fec0::1",
            "::ffff:203.0.113.7",
            "0.0.0.0",
            "::",
        ];
        for a in local {
            assert!(is_local(a.parse().unwrap()), "{a}");
        }
        for a in not {
            assert!(!is_local(a.parse().unwrap()), "{a}");
        }
    }

    /// Which connections each setting checks: sites addressed as this machine and reached
    /// at loopback never; local peers under "disabled for local addresses"; none under "disabled".
    /// The peer decides locality, the URL's host only the exemption for this machine.
    #[test]
    fn each_setting_checks_what_it_says() {
        use Validation::*;
        let ip = |a: &str| a.parse::<IpAddr>().unwrap();
        // (host as in the URL, peer, checked under enabled, local addresses, disabled)
        let cases = [
            ("localhost:8443", "127.0.0.1", [false, false, false]),
            ("LOCALHOST", "::1", [false, false, false]),
            ("127.0.0.1:443", "127.0.0.1", [false, false, false]),
            ("[::1]:443", "::1", [false, false, false]),
            ("localhost", "::ffff:127.0.0.1", [false, false, false]),
            ("localhost", "192.168.7.1", [true, false, false]),
            ("localhost", "203.0.113.7", [true, true, false]),
            ("127.0.2.4", "127.0.2.4", [true, false, false]),
            ("ip6-localhost", "::1", [true, false, false]),
            ("tracker.example", "127.0.0.1", [true, false, false]),
            ("nas.lan:9117", "10.77.0.1", [true, false, false]),
            ("nas.lan", "fe80::1", [true, false, false]),
            ("cgnat.example", "100.64.3.1", [true, true, false]),
            ("tracker.example", "203.0.113.7", [true, true, false]),
            ("tracker.example", "2001:db8::7", [true, true, false]),
        ];
        for (host, peer, want) in cases {
            let got = [Enabled, DisabledForLocalAddresses, Disabled].map(|v| v.checks(host, ip(peer)));
            assert_eq!(got, want, "{host} at {peer}");
        }
        assert_eq!(Validation::default(), Enabled);
        let parsed: Vec<Validation> =
            serde_json::from_str(r#"["enabled", "disabledForLocalAddresses", "disabled"]"#).unwrap();
        assert_eq!(parsed, [Enabled, DisabledForLocalAddresses, Disabled]);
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
        /// The test CA, as a store of roots.
        pub roots: Arc<rustls::RootCertStore>,
        /// Trusts the test CA only.
        pub client: Arc<rustls::ClientConfig>,
        /// A site for `localhost`, `127.0.0.1` and `127.0.0.2`, signed by the test CA.
        pub site: Arc<rustls::ServerConfig>,
        /// The same CA's certificate for `other.example` only.
        pub other_name: Arc<rustls::ServerConfig>,
        /// The same CA's certificate for `*.sites.test`: any number of sites.
        pub many: Arc<rustls::ServerConfig>,
        /// A certificate for the same names that signed itself.
        pub self_signed: Arc<rustls::ServerConfig>,
        /// The self-signed certificate, the handshake signed with another key: a site that does
        /// not hold the certificate's key.
        pub stolen: Arc<rustls::ServerConfig>,
        /// The DER of each server's certificate (its thumbprint is what definitions list): the
        /// site's, the other name's, the self-signed one's, the CA's.
        pub ders: [CertificateDer<'static>; 4],
    }

    fn server(chain: Vec<CertificateDer<'static>>, key: &KeyPair) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("versions")
                .with_no_client_auth()
                .with_single_cert(chain, key)
                .expect("server certificate"),
        )
    }

    /// A server presenting `chain` and signing with `key`, whether or not the key is the
    /// certificate's (rustls's own builder refuses a key that is not).
    fn server_signing_with(chain: Vec<CertificateDer<'static>>, key: &KeyPair) -> Arc<rustls::ServerConfig> {
        #[derive(Debug)]
        struct Fixed(Arc<rustls::sign::CertifiedKey>);
        impl rustls::server::ResolvesServerCert for Fixed {
            fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
                Some(self.0.clone())
            }
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let signing = provider.key_provider.load_private_key(key).expect("signing key");
        let fixed = Fixed(Arc::new(rustls::sign::CertifiedKey::new(chain, signing)));
        Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("versions")
                .with_no_client_auth()
                .with_cert_resolver(Arc::new(fixed)),
        )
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
                (server(vec![cert.der().clone(), ca.der().clone()], &key), cert.der().clone())
            };
            let local = || vec!["localhost".to_string(), "127.0.0.1".to_string(), "127.0.0.2".to_string()];
            let own_key = KeyPair::generate().expect("key");
            // A name of its own: under the CA's, the CA would be taken for its issuer.
            let mut own = CertificateParams::new(local()).expect("params");
            own.distinguished_name.push(rcgen::DnType::CommonName, "dredgr test, self-signed");
            let own = own.self_signed(&own_key).expect("self-signed");
            let roots = super::roots(vec![ca.der().clone()]).expect("roots");
            let ((site, site_der), (other_name, other_der)) = (leaf(local()), leaf(vec!["other.example".to_string()]));
            Pki {
                client: super::config(roots.clone(), &[]),
                roots,
                site,
                other_name,
                many: leaf(vec!["*.sites.test".to_string()]).0,
                self_signed: server(vec![own.der().clone()], &own_key),
                stolen: server_signing_with(vec![own.der().clone()], &KeyPair::generate().expect("key")),
                ders: [site_der, other_der, own.der().clone(), ca.der().clone()],
            }
        })
    }
}

/// Sessions are resumed for every one of many sites asked in turn, where rustls's own cache
/// (32 sites, the first added forgotten) resumes none of 60; two tickets a site, so two new
/// connections at once resume and a third does not; past `sites` the site used longest ago is
/// the one forgotten. In memory, no sockets.
#[cfg(test)]
#[test]
fn sessions_resume_across_many_sites() {
    fn open(client: &Arc<ClientConfig>, name: &str) -> rustls::ClientConnection {
        rustls::ClientConnection::new(client.clone(), server_name(name).unwrap()).unwrap()
    }
    /// Completes `c`'s handshake and takes the site's tickets; whether it resumed.
    fn finish(mut c: rustls::ClientConnection, server: &Arc<rustls::ServerConfig>) -> bool {
        fn pass(from: &mut dyn FnMut(&mut Vec<u8>), to: &mut dyn FnMut(&mut &[u8])) {
            let mut wire = Vec::new();
            from(&mut wire);
            let mut rest = &wire[..];
            while !rest.is_empty() {
                to(&mut rest);
            }
        }
        let mut s = rustls::ServerConnection::new(server.clone()).unwrap();
        for _ in 0..4 {
            pass(
                &mut |w| {
                    while c.wants_write() {
                        c.write_tls(w).unwrap();
                    }
                },
                &mut |r| {
                    s.read_tls(r).unwrap();
                    s.process_new_packets().unwrap();
                },
            );
            pass(
                &mut |w| {
                    while s.wants_write() {
                        s.write_tls(w).unwrap();
                    }
                },
                &mut |r| {
                    c.read_tls(r).unwrap();
                    c.process_new_packets().unwrap();
                },
            );
        }
        assert!(!c.is_handshaking() && !s.is_handshaking());
        c.handshake_kind() == Some(rustls::HandshakeKind::Resumed)
    }
    let pki = testing::pki();
    let site = || {
        let mut s = (*pki.many).clone();
        s.session_storage = rustls::server::ServerSessionMemoryCache::new(4096);
        Arc::new(s)
    };
    let names: Vec<String> = (0..60).map(|i| format!("s{i}.sites.test")).collect();
    let round = |client: &Arc<ClientConfig>, server: &Arc<rustls::ServerConfig>| {
        names.iter().filter(|n| finish(open(client, n), server)).count()
    };
    let with = |resumption: Resumption| {
        let mut c = (*config(pki.roots.clone(), &[])).clone();
        c.resumption = resumption;
        Arc::new(c)
    };

    let (rustls_own, server) = (with(Resumption::default()), site());
    assert_eq!(
        (round(&rustls_own, &server), round(&rustls_own, &server)),
        (0, 0),
        "rustls's own cache, 60 sites in turn"
    );
    let (ours, server) = (config(pki.roots.clone(), &[]), site());
    assert_eq!(
        [round(&ours, &server), round(&ours, &server), round(&ours, &server)],
        [0, 60, 60],
        "dredgr's, 60 sites in turn"
    );

    let opened = [open(&ours, "s0.sites.test"), open(&ours, "s0.sites.test"), open(&ours, "s0.sites.test")];
    assert_eq!(opened.map(|c| finish(c, &server)), [true, true, false], "two tickets kept a site");

    let (four, server) = (with(Resumption::store(Arc::new(Sessions::new(4)))), site());
    let visit = |name: &str| finish(open(&four, name), &server);
    for n in ["a", "b", "c", "d"] {
        assert!(!visit(&format!("{n}.sites.test")));
    }
    assert!(visit("a.sites.test"), "a kept");
    assert!(!visit("e.sites.test"), "e new; b, used longest ago, forgotten");
    assert!(visit("c.sites.test") && visit("a.sites.test") && visit("d.sites.test"), "c, a and d kept");
    assert!(!visit("b.sites.test"), "b forgotten");
}

/// The system's trust accepts what its roots sign and refuses what they do not, also on Windows,
/// where the refusal is the chain engine's: the test CA is in no Windows store and Windows
/// Update has no such root to install. A definition's thumbprints still accept a site the roots
/// refuse. In memory, no sockets.
#[cfg(test)]
#[test]
fn system_trust_is_the_roots_and_the_systems() {
    fn handshake(client: Arc<ClientConfig>, server: &Arc<rustls::ServerConfig>) -> Result<(), rustls::Error> {
        let mut c = rustls::ClientConnection::new(client, server_name("localhost").unwrap()).unwrap();
        let mut s = rustls::ServerConnection::new(server.clone()).unwrap();
        let mut wire = Vec::new();
        while c.is_handshaking() {
            wire.clear();
            while c.wants_write() {
                c.write_tls(&mut wire).unwrap();
            }
            let mut rest = &wire[..];
            while !rest.is_empty() {
                s.read_tls(&mut rest).unwrap();
                s.process_new_packets()?;
            }
            wire.clear();
            while s.wants_write() {
                s.write_tls(&mut wire).unwrap();
            }
            let mut rest = &wire[..];
            while !rest.is_empty() {
                c.read_tls(&mut rest).unwrap();
                c.process_new_packets()?;
            }
        }
        Ok(())
    }
    let pki = testing::pki();
    let unrelated = roots(vec![pki.ders[2].clone()]).unwrap();
    let unknown = Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer));
    assert_eq!(handshake(system_config(pki.roots.clone(), &[]), &pki.site), Ok(()), "signed by a root");
    assert_eq!(
        handshake(system_config(unrelated.clone(), &[]), &pki.site),
        unknown,
        "signed by no root here or the system's"
    );
    assert_eq!(handshake(config(unrelated.clone(), &[]), &pki.site), unknown, "the roots given only");
    let listed = thumbprints(&[dredgr_engine::sha1::sha1(&pki.ders[0]).iter().map(|b| format!("{b:02x}")).collect()]);
    assert_eq!(handshake(system_config(unrelated, &listed), &pki.site), Ok(()), "the site's thumbprint listed");
}

/// What reading this system's store costs: `cargo test --release -p dredgr-server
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

/// What a TLS handshake costs the client in CPU, without sockets: client and server
/// exchange records in memory on one thread, and only the client's calls are timed (thread CPU
/// clock). Full handshakes (the site keeps no sessions) and resumed ones (the client's cache, the
/// site's defaults), each with the test CA's ECDSA P-256 chain:
/// `cargo test --release -p dredgr-server --lib handshake_cost -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore = "a measurement, not a check"]
fn handshake_cost() {
    use std::io::{Read as _, Write as _};

    #[cfg(unix)]
    fn thread_cpu_ns() -> u64 {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: writes the out-parameter only.
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
    }
    #[cfg(windows)]
    fn thread_cpu_ns() -> u64 {
        use windows_sys::Win32::{
            Foundation::FILETIME,
            System::Threading::{GetCurrentThread, GetThreadTimes},
        };
        let t = || FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (t(), t(), t(), t());
        // SAFETY: the current thread's pseudo-handle; writes the out-parameters only.
        unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) };
        let ns = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime)) * 100;
        ns(kernel) + ns(user)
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
        timed(&mut || {
            c = Some(rustls::ClientConnection::new(client.clone(), server_name("localhost:443").unwrap()).unwrap())
        });
        let mut c = c.unwrap();
        let mut s = rustls::ServerConnection::new(server.clone()).unwrap();
        let mut wire = Vec::new();
        let answer = vec![b'x'; 46_000];
        let mut got = Vec::new();
        timed(&mut || c.writer().write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap());
        for _ in 0..20 {
            wire.clear();
            timed(&mut || {
                while c.wants_write() {
                    c.write_tls(&mut wire).unwrap();
                }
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
        println!(
            "{what}: client CPU per connection (handshake, request, 46 kB answer) p50 {} us, p10 {} us, p90 {} us; {resumed} of 400 resumed",
            ns[200] / 1000,
            ns[40] / 1000,
            ns[360] / 1000
        );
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
        println!(
            "answer of {size} bytes on a kept connection: client CPU p50 {} us, p10 {} us, p90 {} us ({:?})",
            ns[200] / 1000,
            ns[40] / 1000,
            ns[360] / 1000,
            c.negotiated_cipher_suite().map(|s| s.suite())
        );
    }
}
