//! The GUI's login: the settings' words ([`Method`],
//! [`Required`]), the one user and its password hash ([`Hash`], [`User`]), and the check of a
//! login ([`Auth::check`]). The feeds, `/api/v1` and every request with the API key never need
//! a login: this is only for dredgr's own API as the GUI uses it.
//!
//! The hash is PBKDF2-HMAC-SHA512 from `ring` (OWASP's 210,000 iterations, a 16-byte random
//! salt, 64 bytes out), kept as `pbkdf2-sha512$<iterations>$<salt>$<hash>` (standard base64, as
//! Prowlarr's `Users` row keeps its salt and hash), so Prowlarr's own (10,000 iterations, 32
//! bytes out) verifies as it is and is rehashed at its first good login. A check runs on a
//! blocking thread, at most [`CHECKS_AT_ONCE`] at once; a username that is not the user's is
//! checked against a dummy hash of the same cost, so the answer takes the same time.

pub mod failures;
pub mod local;
pub mod logins;

use std::num::NonZeroU32;
use std::sync::{Arc, RwLock};

use ring::pbkdf2;

crate::openapi::api_enum! {
    /// How the GUI signs in. The API key opens every route whichever is set.
    pub enum Method {
        /// No login: the GUI asks for the API key (its key gate).
        None = "none",
        /// A login page: the username and password set with `PUT /auth`.
        Forms = "forms",
        /// A reverse proxy in front of dredgr signs users in; the GUI asks for the API key.
        External = "external",
    }
    refused: [("basic", "basic is no longer supported: use forms, a login page, or external, a reverse proxy that signs users in")]
}

crate::openapi::api_enum! {
    /// When the login is asked for.
    pub enum Required {
        /// Always.
        Enabled = "enabled",
        /// Not from a local address (loopback and private ranges; 100.64.0.0/10 only with
        /// `trustCgnatIpAddresses`) when `Host` is an IP address, `localhost` or one of
        /// `allowedHosts`, and no proxy header is sent.
        DisabledForLocalAddresses = "disabledForLocalAddresses",
    }
}

/// The iterations of a new hash: OWASP's figure for PBKDF2-HMAC-SHA512.
pub const ITERATIONS: u32 = 210_000;
/// The bytes of a new hash's random salt.
pub const SALT_LEN: usize = 16;
/// The bytes a new hash derives: SHA-512's whole output.
pub const HASH_LEN: usize = 64;
/// The longest password taken, in bytes (the shortest is one).
pub const PASSWORD_MAX: usize = 1024;
/// The longest username taken, in bytes.
pub const USERNAME_MAX: usize = 256;
/// How many password checks (or hashes) run at once; more wait their turn.
pub const CHECKS_AT_ONCE: usize = 2;

const SCHEME: &str = "pbkdf2-sha512";
/// What a hash read is held to: Prowlarr's 10,000 iterations and more (a hash from a later
/// dredgr may have more), a salt and an output of a sane size.
const READ_ITERATIONS: std::ops::RangeInclusive<u32> = 1_000..=10_000_000;
const READ_SALT: std::ops::RangeInclusive<usize> = 8..=64;
const READ_HASH: std::ops::RangeInclusive<usize> = 16..=64;

/// A password hash. Its `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Hash {
    iterations: NonZeroU32,
    salt: Vec<u8>,
    derived: Vec<u8>,
}

impl std::fmt::Debug for Hash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hash(********)")
    }
}

impl Hash {
    /// A new hash of `password`: [`ITERATIONS`], a random salt. Slow: call it off the runtime's
    /// workers, as [`Auth::hash`] does.
    pub fn new(password: &str) -> std::io::Result<Hash> {
        let mut salt = vec![0; SALT_LEN];
        crate::links::random_bytes(&mut salt)?;
        Ok(Hash::with(password, NonZeroU32::new(ITERATIONS).expect("not zero"), salt, HASH_LEN))
    }

    /// `password` hashed with `iterations`, `salt` and `len` bytes out.
    fn with(password: &str, iterations: NonZeroU32, salt: Vec<u8>, len: usize) -> Hash {
        let mut derived = vec![0; len];
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA512, iterations, &salt, password.as_bytes(), &mut derived);
        Hash { iterations, salt, derived }
    }

    /// A hash as [`Hash::text`] writes it, or `None` for anything else.
    pub fn parse(text: &str) -> Option<Hash> {
        let mut parts = text.split('$');
        let (scheme, iterations, salt, derived) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if scheme != SCHEME || parts.next().is_some() || !iterations.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let iterations: u32 = iterations.parse().ok().filter(|i| READ_ITERATIONS.contains(i))?;
        let salt = dredgr_engine::filter::base64_decode(salt).filter(|s| READ_SALT.contains(&s.len()))?;
        let derived = dredgr_engine::filter::base64_decode(derived).filter(|d| READ_HASH.contains(&d.len()))?;
        Some(Hash { iterations: NonZeroU32::new(iterations)?, salt, derived })
    }

    /// The hash as the store keeps it: `pbkdf2-sha512$<iterations>$<salt>$<hash>`, standard
    /// base64.
    pub fn text(&self) -> String {
        format!(
            "{SCHEME}${}${}${}",
            self.iterations,
            dredgr_engine::filter::base64_encode(&self.salt),
            dredgr_engine::filter::base64_encode(&self.derived)
        )
    }

    /// Whether `password` is the one hashed, in constant time (`ring::pbkdf2::verify`).
    pub fn verify(&self, password: &str) -> bool {
        pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA512, self.iterations, &self.salt, password.as_bytes(), &self.derived)
            .is_ok()
    }

    /// Weaker than a new hash (an imported one): rehashed at its first good login.
    pub fn outdated(&self) -> bool {
        self.iterations.get() < ITERATIONS || self.salt.len() < SALT_LEN || self.derived.len() < HASH_LEN
    }

    /// A hash nobody's password matches, of the same cost as `like`'s, for a username that is
    /// not the user's: checking against it takes as long.
    fn dummy(like: Option<&Hash>) -> Hash {
        let (iterations, salt, len) = like
            .map_or((NonZeroU32::new(ITERATIONS).expect("not zero"), SALT_LEN, HASH_LEN), |h| {
                (h.iterations, h.salt.len(), h.derived.len())
            });
        Hash { iterations, salt: vec![0; salt], derived: vec![0; len] }
    }
}

/// The one user: the username (lower case) and the password's hash.
#[derive(Clone, PartialEq, Eq)]
pub struct User {
    pub username: String,
    pub hash: Arc<Hash>,
}

impl std::fmt::Debug for User {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("User").field("username", &self.username).field("hash", &*self.hash).finish()
    }
}

impl User {
    /// The user from the store's rows (`authUser`, `authPassword`), or why it cannot be read.
    pub fn from_rows(username: String, hash: &str) -> Result<User, String> {
        let hash = Hash::parse(hash).ok_or("the stored password hash is not one dredgr reads")?;
        let username = self::username(&username)?;
        Ok(User { username, hash: Arc::new(hash) })
    }
}

/// A username as kept: in lower case (as Prowlarr's), 1 to [`USERNAME_MAX`] bytes, no control
/// character and no space at either end.
pub fn username(text: &str) -> Result<String, String> {
    if text.is_empty() || text.len() > USERNAME_MAX {
        return Err(format!("a username is 1 to {USERNAME_MAX} bytes"));
    }
    if text.chars().any(char::is_control) || text.trim() != text {
        return Err("a username holds no control character and no space at either end".into());
    }
    Ok(text.to_lowercase())
}

/// Whether `password` is one taken: 1 to [`PASSWORD_MAX`] bytes, no other rule.
pub fn password(password: &str) -> Result<(), String> {
    if password.is_empty() || password.len() > PASSWORD_MAX {
        return Err(format!("a password is 1 to {PASSWORD_MAX} bytes"));
    }
    Ok(())
}

/// A good login's outcome: the hash to keep instead when the user's was [`Hash::outdated`],
/// and the hash that was checked (the upgrade is kept only while it is still the user's).
#[derive(Debug)]
pub struct Good {
    pub upgraded: Option<Hash>,
    pub checked: Arc<Hash>,
}

/// The user as it stands, the turns of the password checks, the login sessions, the
/// failed logins per client and the CSRF token of the requests let in as local.
pub struct Auth {
    user: RwLock<Option<User>>,
    turns: tokio::sync::Semaphore,
    pub logins: logins::Logins,
    pub failures: failures::Failures,
    /// The CSRF token a change let in as local sends (`GET /auth` gives it), new at each start;
    /// `None` when no random bytes could be had, and then no such change is taken.
    pub local_csrf: Option<Arc<str>>,
}

impl Default for Auth {
    fn default() -> Auth {
        Auth::new(None)
    }
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Auth")
            .field("user", &self.user())
            .field("logins", &self.logins)
            .field("failures", &self.failures)
            .finish_non_exhaustive()
    }
}

impl Auth {
    pub fn new(user: Option<User>) -> Auth {
        let local_csrf = logins::random_text()
            .map_err(|e| crate::log!(Error, "no CSRF token for local requests (their changes are refused): {e}"))
            .ok()
            .map(Arc::from);
        Auth {
            user: RwLock::new(user),
            turns: tokio::sync::Semaphore::new(CHECKS_AT_ONCE),
            logins: Default::default(),
            failures: Default::default(),
            local_csrf,
        }
    }

    /// With the login sessions the store kept.
    pub fn holding(mut self, logins: logins::Logins) -> Auth {
        self.logins = logins;
        self
    }

    pub fn user(&self) -> Option<User> {
        self.user.read().expect("user lock").clone()
    }

    /// The user from now on (saved by the caller first).
    pub fn set(&self, user: Option<User>) {
        *self.user.write().expect("user lock") = user;
    }

    /// `f` on a blocking thread, in its turn.
    async fn in_turn<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> std::io::Result<T> {
        let _turn = self.turns.acquire().await.map_err(|_| std::io::Error::other("the checks are closed"))?;
        tokio::task::spawn_blocking(f).await.map_err(|e| std::io::Error::other(format!("a password check failed: {e}")))
    }

    /// A new hash of `password` ([`Hash::new`]), in its turn.
    pub async fn hash(&self, password: String) -> std::io::Result<Hash> {
        self.in_turn(move || Hash::new(&password)).await?
    }

    /// Whether `username` (any letter case) and `password` are the user's. A username that is
    /// not the user's (or no user) is checked against a dummy hash, so the answer takes as
    /// long either way. `None` for a wrong login, or when the check could not run.
    pub async fn check(&self, username: &str, password: &str) -> Option<Good> {
        let user = self.user();
        let given = username.to_lowercase();
        let (hash, known) = match user {
            Some(u) if u.username == given => (u.hash, true),
            other => (Arc::new(Hash::dummy(other.as_ref().map(|u| &*u.hash))), false),
        };
        let password = password.to_string();
        let good = self
            .in_turn(move || {
                let good = hash.verify(&password) && known;
                good.then(|| Good {
                    upgraded: if hash.outdated() { Hash::new(&password).ok() } else { None },
                    checked: hash,
                })
            })
            .await;
        good.ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex")).collect()
    }

    fn iterations(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).expect("not zero")
    }

    /// The published PBKDF2-HMAC-SHA512 vectors ("password"/"salt" at 1, 2 and 4096
    /// iterations, and the long pair at 4096, 64 bytes out).
    #[test]
    fn the_hash_is_pbkdf2_hmac_sha512() {
        for (password, salt, n, want) in [
            (
                "password",
                "salt",
                1,
                "867f70cf1ade02cff3752599a3a53dc4af34c7a669815ae5d513554e1c8cf252c02d470a285a0501bad999bfe943c08f050235d7d68b1da55e63f73b60a57fce",
            ),
            (
                "password",
                "salt",
                2,
                "e1d9c16aa681708a45f5c7c4e215ceb66e011a2e9f0040713f18aefdb866d53cf76cab2868a39b9f7840edce4fef5a82be67335c77a6068e04112754f27ccf4e",
            ),
            (
                "password",
                "salt",
                4096,
                "d197b1b33db0143e018b12f3d1d1479e6cdebdcc97c5c0f87f6902e072f457b5143f30602641b3d55cd335988cb36b84376060ecd532e039b742a239434af2d5",
            ),
            (
                "passwordPASSWORDpassword",
                "saltSALTsaltSALTsaltSALTsaltSALTsalt",
                4096,
                "8c0511f4c6e597c6ac6315d8f0362e225f3c501495ba23b868c005174dc4ee71115b59f9e60cd9532fa33e0f75aefe30225c583a186cd82bd4daea9724a3d3b8",
            ),
        ] {
            let h = Hash::with(password, iterations(n), salt.as_bytes().to_vec(), 64);
            assert_eq!(h.derived, hex(want), "{password} at {n}");
            assert!(h.verify(password));
        }
    }

    /// A new hash: the module's scheme, cost and sizes, a fresh salt each time; its text
    /// reads back to the same hash, which takes the password and refuses others.
    #[test]
    fn a_hash_round_trips_and_refuses_a_wrong_password() {
        let h = Hash::new("hunter2 ünïcode").expect("hash");
        let text = h.text();
        assert!(text.starts_with("pbkdf2-sha512$210000$"), "{text}");
        assert_eq!((h.salt.len(), h.derived.len(), h.outdated()), (SALT_LEN, HASH_LEN, false));
        let back = Hash::parse(&text).expect("reads back");
        assert_eq!(back, h);
        assert!(back.verify("hunter2 ünïcode"));
        for wrong in ["hunter2 ünïcodE", "hunter2 ünïcode ", "", "hunter2"] {
            assert!(!back.verify(wrong), "{wrong:?}");
        }
        assert_ne!(Hash::new("hunter2 ünïcode").expect("hash").salt, h.salt, "a fresh salt");
        assert!(
            !format!("{h:?}{:?}", User { username: "me".into(), hash: Arc::new(h.clone()) }).contains(&text[21..30]),
            "Debug shows nothing of it"
        );
    }

    /// Prowlarr's hash (10,000 iterations, a 16-byte salt, 32 bytes out) verifies as it is and
    /// is outdated; what is not a hash is not read.
    #[test]
    fn prowlarrs_hash_reads_and_other_text_does_not() {
        let p = Hash::with("pw", iterations(10_000), vec![7; 16], 32);
        let text = format!(
            "pbkdf2-sha512$10000${}${}",
            dredgr_engine::filter::base64_encode(&p.salt),
            dredgr_engine::filter::base64_encode(&p.derived)
        );
        let read = Hash::parse(&text).expect("Prowlarr's");
        assert!(read.verify("pw") && !read.verify("pW") && read.outdated());
        for bad in [
            "",
            "pbkdf2-sha512$10000$AAAAAAAAAAAAAAAAAAAAAA==",
            "pbkdf2-sha256$10000$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAA==",
            "pbkdf2-sha512$+10000$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAA==",
            "pbkdf2-sha512$0$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAA==",
            "pbkdf2-sha512$10000$AA==$AAAAAAAAAAAAAAAAAAAAAA==",
            "pbkdf2-sha512$10000$AAAAAAAAAAAAAAAAAAAAAA==$!!",
            "pbkdf2-sha512$10000$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAA==$x",
        ] {
            assert_eq!(Hash::parse(bad), None, "{bad:?}");
        }
    }

    /// The check: the user's login in any letter case of the username; a wrong password, an
    /// unknown username and no user at all are refused after a check of the same cost (the
    /// dummy's); an outdated hash comes back upgraded.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_login_is_checked_against_the_user_or_a_dummy() {
        let auth = Auth::default();
        assert!(auth.check("me", "pw").await.is_none(), "no user");
        let old = Hash::with("pw", iterations(10_000), vec![1; 16], 32);
        auth.set(Some(User { username: "me".into(), hash: Arc::new(old.clone()) }));
        let good = auth.check("ME", "pw").await.expect("good");
        let new = good.upgraded.expect("upgraded");
        assert!(!new.outdated() && new.verify("pw"));
        assert!(auth.check("me", "PW").await.is_none());
        assert!(auth.check("you", "pw").await.is_none(), "another username, even with the password");
        let dummy = Hash::dummy(Some(&old));
        assert_eq!(
            (dummy.iterations, dummy.salt.len(), dummy.derived.len()),
            (old.iterations, 16, 32),
            "the dummy costs what the user's hash does"
        );
        let dummy = Hash::dummy(None);
        assert_eq!((dummy.iterations.get(), dummy.salt.len(), dummy.derived.len()), (ITERATIONS, SALT_LEN, HASH_LEN));
        auth.set(Some(User { username: "me".into(), hash: Arc::new(new) }));
        assert!(auth.check("me", "pw").await.expect("good").upgraded.is_none(), "a current hash stays");
    }

    #[test]
    fn usernames_and_passwords_taken() {
        assert_eq!(username("Ädmin"), Ok("ädmin".into()));
        for bad in ["", " me", "me ", "m\te", &"x".repeat(USERNAME_MAX + 1)] {
            assert!(username(bad).is_err(), "{bad:?}");
        }
        assert!(password("x").is_ok() && password(&"x".repeat(PASSWORD_MAX)).is_ok());
        assert!(password("").is_err() && password(&"x".repeat(PASSWORD_MAX + 1)).is_err());
    }

    #[test]
    fn basic_is_refused_with_why() {
        let e = serde_json::from_str::<Method>("\"basic\"").expect_err("refused");
        assert!(e.to_string().contains("no longer supported"), "{e}");
        assert_eq!(serde_json::from_str::<Method>("\"forms\"").expect("forms"), Method::Forms);
    }
}
