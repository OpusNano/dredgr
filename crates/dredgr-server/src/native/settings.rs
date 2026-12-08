//! The service settings in dredgr's own API: `/settings`. What wins where is
//! `crate::settings`; here the routes: a change is checked whole, saved in the store, and only
//! then used, under the edit lock, so the store and the running service never disagree.

use hyper::StatusCode;

use super::{Call, Problem};
use crate::openapi::{api_input, api_object};
use crate::settings::{Name, Source};
use crate::tls::Validation;

api_object! {
    /// The service settings: each value as set, and where it comes from. The deadline and the
    /// certificate validation are in use as shown; the address and the URL base take effect at
    /// the next start (`listenInUse` and `urlBaseInUse` are the ones in use until then). The API
    /// key is never shown, and only the config file sets it.
    pub struct Settings {
        /// How long a feed request, a grab or a test may take, in seconds, before dredgr answers
        /// with a failure. The apps stop waiting after 100 s, so a deadline under that lets them
        /// hear of the failure. A request keeps the deadline it started with.
        pub deadline_seconds: u64,
        pub certificate_validation: Validation,
        /// The address and port dredgr listens on from its next start.
        pub listen: String,
        /// The path prefix of every route from the next start (`/dredgr` behind a reverse proxy
        /// serving dredgr under that path); empty for none.
        pub url_base: String,
        /// Where each value comes from.
        pub sources: SettingSources,
        /// The value each setting has when nothing sets it: what `DELETE /settings/{name}`
        /// brings back.
        pub defaults: SettingDefaults,
        /// The address and port dredgr listens on now.
        pub listen_in_use: String,
        /// The path prefix of every route now.
        pub url_base_in_use: String,
        /// The global proxy, in use as shown; null: none.
        pub global_proxy: Option<GlobalProxy>,
        /// Where definitions are downloaded from, every 24 h: the sources in order, apart by a
        /// space (the earlier one wins for an id that several hold). Each is a zip archive of
        /// `<id>.yml` files (as Prowlarr's `package.zip`) or GitHub's archive of
        /// Prowlarr/Indexers' or Jackett's repository; by default Prowlarr/Indexers', then
        /// Jackett's on GitHub. Empty: none are downloaded.
        pub definitions_url: String,
        /// How many days of history are kept (`/history`), 30 by default; 0 keeps everything.
        /// Older entries go within the hour.
        pub history_days: u32,
        /// How much dredgr logs, to stdout and to `logs/dredgr.txt` in its data directory
        /// (1 MiB a file, the 4 before it kept as `dredgr.1.txt` to `dredgr.4.txt`).
        pub log_level: crate::log::Level,
        /// Where scheduled backups are written: empty is `backups` in the data directory; a
        /// relative path is relative to the data directory. Each is the archive `GET /backup`
        /// sends, under the name it offers (`dredgr_backup_v<version>_<UTC time>.zip`); restore
        /// one with `POST /restore` or `dredgr restore <file>`.
        pub backup_folder: String,
        /// The folder scheduled backups are written to, as dredgr resolves `backupFolder`.
        pub backup_folder_in_use: String,
        /// Days between scheduled backups, 7 by default; 0 makes none. dredgr
        /// checks once an hour whether one is due: none in the folder made within the interval.
        pub backup_interval_days: u32,
        /// Days a scheduled backup is kept, 28 by default; older ones are
        /// removed within the hour, the newest always kept. With backups off, none is removed.
        pub backup_retention_days: u32,
        /// How the GUI signs in; the user is `GET /auth`'s and `PUT /auth`'s.
        pub authentication_method: crate::auth::Method,
        pub authentication_required: crate::auth::Required,
        /// Host names (lower case) a local request may name in `Host` and skip the login with
        /// `disabledForLocalAddresses`, besides IP addresses and `localhost`.
        pub allowed_hosts: Vec<String>,
        /// Whether 100.64.0.0/10 (carrier-grade NAT, Tailscale) counts as local.
        pub trust_cgnat_ip_addresses: bool,
        /// Whether Jackett's definitions that Prowlarr/Indexers' `scripts/blocklist.txt` names
        /// (those it does not copy from Jackett) are offered too; false by default. Those blocked
        /// only for refusing Prowlarr's user agent (anirena, magnetz, rutracker-ru) are offered
        /// either way. A change has the next refresh download Jackett's archive again, at once.
        pub offer_blocklisted_definitions: bool,
    }
}

api_object! {
    /// The global proxy: it carries the requests (searches, logins, grabs, caps) of every
    /// indexer that no proxy of `/proxies` carries, except to the hosts it bypasses, which are
    /// reached straight; so are the calls to the apps and the download of the upstream
    /// definitions (`definitionsUrl`).
    pub struct GlobalProxy {
        pub kind: super::proxies::ProxyKind,
        /// A name or an IP address (an IPv6 one without brackets).
        pub host: String,
        pub port: u16,
        /// The user name sent to the proxy; empty: none.
        pub username: String,
        /// Whether a password is set (it is never shown).
        pub password_set: bool,
        /// Hosts reached straight, not through it: names or addresses, `*` for any run of
        /// characters (`*.example.org`, `192.168.1.*`), letter case aside.
        pub bypass: Vec<String>,
        /// Whether local addresses are reached straight too: loopback addresses and names
        /// without a dot (`localhost`, `tracker`).
        pub bypass_local: bool,
        /// What dredgr's connections through it have found, as a proxy's (`/proxies`).
        pub status: super::proxies::ReachStatus,
    }
}

api_input! {
    /// The global proxy as it should be, every value but the password, which is kept unless
    /// given. Not tested before it is saved. None: `DELETE
    /// /settings/globalProxy`.
    pub struct GlobalProxyInput {
        pub kind: super::proxies::ProxyKind,
        /// A name or an IP address, without a scheme, port or path.
        pub host: String,
        pub port: u16,
        /// Left out or empty: none. An HTTP proxy's cannot hold `:`.
        pub username: Option<String>,
        /// Left out or null keeps the one set while the user name stays the same (none
        /// otherwise); empty: none. SOCKS4 takes none; SOCKS5 takes a user name and a password
        /// together.
        pub password: Option<String>,
        /// Hosts reached straight: names or addresses, `*` for any run of characters, no
        /// scheme, port or path. Left out: none.
        pub bypass: Option<Vec<String>>,
        /// Whether local addresses (loopback, names without a dot) are reached straight. Left
        /// out: true.
        pub bypass_local: Option<bool>,
    }
}

api_object! {
    /// Where each setting's value comes from. One the config file sets is changed there only.
    pub struct SettingSources {
        pub deadline_seconds: Source,
        pub certificate_validation: Source,
        pub listen: Source,
        pub url_base: Source,
        pub global_proxy: Source,
        pub definitions_url: Source,
        pub history_days: Source,
        pub log_level: Source,
        pub backup_folder: Source,
        pub backup_interval_days: Source,
        pub backup_retention_days: Source,
        pub authentication_method: Source,
        pub authentication_required: Source,
        pub allowed_hosts: Source,
        pub trust_cgnat_ip_addresses: Source,
        pub offer_blocklisted_definitions: Source,
    }
}

api_object! {
    /// Each setting's default, as `Settings` shows the value.
    pub struct SettingDefaults {
        pub deadline_seconds: u64,
        pub certificate_validation: Validation,
        pub listen: String,
        pub url_base: String,
        pub global_proxy: Option<GlobalProxy>,
        pub definitions_url: String,
        pub history_days: u32,
        pub log_level: crate::log::Level,
        pub backup_folder: String,
        pub backup_interval_days: u32,
        pub backup_retention_days: u32,
        pub authentication_method: crate::auth::Method,
        pub authentication_required: crate::auth::Required,
        pub allowed_hosts: Vec<String>,
        pub trust_cgnat_ip_addresses: bool,
        pub offer_blocklisted_definitions: bool,
    }
}

/// [`SettingDefaults`] from the defaults themselves, so the two cannot differ.
fn defaults() -> SettingDefaults {
    let d = crate::settings::Values::default();
    SettingDefaults {
        deadline_seconds: d.deadline_s,
        certificate_validation: d.certificate_validation,
        listen: d.listen.to_string(),
        url_base: d.url_base,
        global_proxy: d.global_proxy.as_ref().map(|g| shown(g, &crate::proxy::Shared::default())),
        definitions_url: d.definitions_url,
        history_days: d.history_days,
        log_level: d.log_level,
        backup_folder: d.backup_folder,
        backup_interval_days: d.backup_interval_days,
        backup_retention_days: d.backup_retention_days,
        authentication_method: d.authentication_method,
        authentication_required: d.authentication_required,
        allowed_hosts: d.allowed_hosts,
        trust_cgnat_ip_addresses: d.trust_cgnat_ip_addresses,
        offer_blocklisted_definitions: d.offer_blocklisted_definitions,
    }
}

api_input! {
    /// The settings to change; one left out (or `null`) stays as it is. Back to the default:
    /// `DELETE /settings/{name}`.
    pub struct SettingsInput {
        /// Seconds, 1 to 600; at once.
        pub deadline_seconds: Option<u64>,
        /// At once: a connection made without the check the new value asks for is not used again.
        pub certificate_validation: Option<Validation>,
        /// An IP address and a port other than 0 (`0.0.0.0:9696`, `[::]:9696`); at the next start.
        pub listen: Option<String>,
        /// Path segments of letters, digits and `-._~` (`/dredgr`; a missing first `/` is added,
        /// a last one dropped); empty for none. At the next start.
        pub url_base: Option<String>,
        /// The global proxy; at once (connections already made through another way are not
        /// used for a request that now goes this way).
        pub global_proxy: Option<GlobalProxyInput>,
        /// `http` or `https` URLs in order, apart by spaces or line breaks, none twice; empty
        /// for no download. At once (a new source is asked right away).
        pub definitions_url: Option<String>,
        /// Days, 0 (keep everything) to 36500; at once (older entries go within the hour).
        pub history_days: Option<u32>,
        /// At once.
        pub log_level: Option<crate::log::Level>,
        /// A folder (empty: `backups` in the data directory; relative: to the data directory),
        /// made when the first backup is written; used from the next hourly check.
        pub backup_folder: Option<String>,
        /// Days, 0 (none) to 365; from the next hourly check.
        pub backup_interval_days: Option<u32>,
        /// Days, 1 to 3650; from the next hourly check.
        pub backup_retention_days: Option<u32>,
        /// At once. `forms` only once a login is set (`PUT /auth`, which also takes the method).
        pub authentication_method: Option<crate::auth::Method>,
        /// At once.
        pub authentication_required: Option<crate::auth::Required>,
        /// Host names: letters, digits, `-` and `.`, no port; at most 100. At once.
        pub allowed_hosts: Option<Vec<String>>,
        /// At once.
        pub trust_cgnat_ip_addresses: Option<bool>,
        /// At once: Jackett's archive is downloaded again, its blocklisted definitions written
        /// (or, back to false, removed but for those an indexer uses).
        pub offer_blocklisted_definitions: Option<bool>,
    }
}

fn view(call: &Call) -> Settings {
    let sys = &call.state.system;
    let s = sys.settings.lock().expect("settings lock");
    let v = &s.values;
    Settings {
        deadline_seconds: v.deadline_s,
        certificate_validation: v.certificate_validation,
        listen: v.listen.to_string(),
        url_base: v.url_base.clone(),
        sources: SettingSources {
            deadline_seconds: s.source(Name::DeadlineSeconds),
            certificate_validation: s.source(Name::CertificateValidation),
            listen: s.source(Name::Listen),
            url_base: s.source(Name::UrlBase),
            global_proxy: s.source(Name::GlobalProxy),
            definitions_url: s.source(Name::DefinitionsUrl),
            history_days: s.source(Name::HistoryDays),
            log_level: s.source(Name::LogLevel),
            backup_folder: s.source(Name::BackupFolder),
            backup_interval_days: s.source(Name::BackupIntervalDays),
            backup_retention_days: s.source(Name::BackupRetentionDays),
            authentication_method: s.source(Name::AuthenticationMethod),
            authentication_required: s.source(Name::AuthenticationRequired),
            allowed_hosts: s.source(Name::AllowedHosts),
            trust_cgnat_ip_addresses: s.source(Name::TrustCgnatIpAddresses),
            offer_blocklisted_definitions: s.source(Name::OfferBlocklistedDefinitions),
        },
        defaults: defaults(),
        listen_in_use: sys.listen.to_string(),
        url_base_in_use: call.state.url_base.clone(),
        global_proxy: v.global_proxy.as_ref().map(|g| shown(g, &sys.global_proxy)),
        definitions_url: v.definitions_url.clone(),
        history_days: v.history_days,
        log_level: v.log_level,
        backup_folder: v.backup_folder.clone(),
        backup_folder_in_use: v.backup_dir(&sys.data_dir).to_string_lossy().into_owned(),
        backup_interval_days: v.backup_interval_days,
        backup_retention_days: v.backup_retention_days,
        authentication_method: v.authentication_method,
        authentication_required: v.authentication_required,
        allowed_hosts: v.allowed_hosts.clone(),
        trust_cgnat_ip_addresses: v.trust_cgnat_ip_addresses,
        offer_blocklisted_definitions: v.offer_blocklisted_definitions,
    }
}

/// The global proxy `g` as shown, its status what `seen` has of it.
fn shown(g: &crate::proxy::Global, seen: &crate::proxy::Shared) -> GlobalProxy {
    let p = &*g.proxy;
    let status = super::proxies::reach_of(seen.seen(p));
    GlobalProxy {
        kind: super::proxies::ProxyKind::of(p.kind),
        host: p.host.clone(),
        port: p.port,
        username: p.username.clone(),
        password_set: !p.password.is_empty(),
        bypass: g.bypass.clone(),
        bypass_local: g.bypass_local,
        status,
    }
}

/// The global proxy `input` describes, as a setting's text; `current` the one set now, whose
/// password is kept unless the input gives one. Checked by `Values::set`.
fn global_text(input: GlobalProxyInput, current: Option<&crate::proxy::Global>) -> String {
    let proxy = crate::proxy::Proxy {
        kind: input.kind.kind(),
        host: super::proxies::bare_host(&input.host).to_string(),
        port: input.port,
        username: input.username.unwrap_or_default(),
        password: String::new(),
    };
    let password = super::proxies::kept_password(input.password, &proxy.username, current.map(|c| &*c.proxy));
    let proxy = crate::proxy::Proxy { password, ..proxy };
    let bypass = input.bypass.unwrap_or_default().into_iter().map(|b| b.trim().to_string()).collect();
    crate::proxy::Global { proxy: std::sync::Arc::new(proxy), bypass, bypass_local: input.bypass_local.unwrap_or(true) }
        .text()
}

pub(super) async fn get_settings(call: Call) -> Result<Settings, Problem> {
    Ok(view(&call))
}

/// Save `changes` (by name: a value, or None for the default) and `user`, when given, to the
/// store in one transaction, then put them in effect. Under the edit lock, the settings already
/// checked against the ones in effect. A new user (or password) or another method ends every
/// login session, in the same transaction; the answer says whether they were ended.
pub(super) async fn apply(
    call: &Call,
    changes: Vec<(Name, Option<String>)>,
    user: Option<crate::auth::User>,
) -> Result<bool, Problem> {
    let store = match &call.state.system.store {
        Some(s) if s.running() => s.clone(),
        _ => {
            return Err(Problem::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "The store has stopped: nothing can be changed. dredgr's log says why; restart dredgr.",
            ));
        }
    };
    let mut rows: Vec<(&'static str, Option<String>)> = changes.iter().map(|(n, v)| (n.key(), v.clone())).collect();
    if let Some(u) = &user {
        rows.extend(crate::store::settings::user_rows(Some((u.username.clone(), u.hash.text()))));
    }
    let method = |s: &crate::settings::Settings| s.values.authentication_method;
    let ends = user.is_some() || {
        let mut after = call.state.system.settings.lock().expect("settings lock").clone();
        let before = method(&after);
        for (name, value) in changes.iter().filter(|(n, _)| *n == Name::AuthenticationMethod) {
            match value {
                Some(text) => after.set(*name, text, Source::Api).expect("checked before it was saved"),
                None => after.reset(*name),
            }
        }
        method(&after) != before
    };
    let saved = store
        .call(move |c| {
            let tx = c.transaction()?;
            crate::store::settings::save_in(&tx, &rows)?;
            if ends {
                crate::store::logins::clear(&tx)?;
            }
            tx.commit()
        })
        .await;
    if let Err(e) = saved {
        crate::log!(Error, "settings in the store: {e}");
        return Err(Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The store refused the work; dredgr's log says why. Nothing was changed.",
        ));
    }
    // Names only: the global proxy's text holds its password.
    let names: Vec<&str> = changes.iter().filter(|(_, v)| v.is_some()).map(|(n, _)| n.key()).collect();
    let reset: Vec<&str> = changes.iter().filter(|(_, v)| v.is_none()).map(|(n, _)| n.key()).collect();
    let sys = &call.state.system;
    let mut s = sys.settings.lock().expect("settings lock");
    for (name, value) in changes {
        match value {
            Some(text) => s.set(name, &text, Source::Api).expect("checked before it was saved"),
            None => s.reset(name),
        }
    }
    call.state.deadline.set(s.values.deadline());
    sys.validation.set(s.values.certificate_validation);
    sys.global_proxy.set(s.values.global_proxy.clone());
    crate::log::set_level(s.values.log_level);
    drop(s);
    if let Some(u) = user {
        sys.auth.set(Some(u));
        crate::log!(Info, "the GUI's login (username or password) changed through the API");
    }
    if ends && sys.auth.logins.end_all() > 0 {
        crate::log!(Info, "the GUI's login sessions ended: the user, the password or the method changed");
    }
    if !names.is_empty() {
        crate::log!(Info, "settings changed through the API: {}", names.join(", "));
    }
    if !reset.is_empty() {
        crate::log!(Info, "settings back to their defaults through the API: {}", reset.join(", "));
    }
    super::proxies::forget_unused(sys);
    let text = sys.settings.lock().expect("settings lock").values.definitions_url.clone();
    sys.catalogue.set_sources(&sys.data_dir, crate::upstream::catalogue_dirs(&sys.data_dir, &text));
    sys.definitions.wake();
    Ok(ends)
}

/// 400 when the method would be `forms` with no user to sign in as.
pub(super) fn login_needed(method: crate::auth::Method, user: Option<&crate::auth::User>) -> Result<(), Problem> {
    if method == crate::auth::Method::Forms && user.is_none() {
        return Err(Problem::new(
            StatusCode::BAD_REQUEST,
            "authenticationMethod: forms needs a login to sign in with: set a username and a password (PUT /dredgr/v1/auth takes them with the method). Nothing was changed.",
        ));
    }
    Ok(())
}

/// 409 for settings given at start (the config file, the environment, a flag), each named as
/// it was given.
pub(super) fn fixed_at_start(set: &crate::settings::Settings, names: &[Name]) -> Result<(), Problem> {
    let fixed: Vec<String> =
        names.iter().filter(|&&n| set.source(n).fixed()).map(|&n| n.given_as(set.source(n))).collect();
    if fixed.is_empty() {
        return Ok(());
    }
    Err(Problem::new(
        StatusCode::CONFLICT,
        format!("Set at start by {}: change it there, then restart dredgr. Nothing was changed.", fixed.join(", ")),
    ))
}

pub(super) async fn update_settings(call: Call, input: SettingsInput) -> Result<Settings, Problem> {
    let _edit = call.state.system.edit.lock().await;
    let global = input.global_proxy.map(|g| {
        global_text(g, call.state.system.settings.lock().expect("settings lock").values.global_proxy.as_ref())
    });
    let given = [
        (Name::DeadlineSeconds, input.deadline_seconds.map(|s| s.to_string())),
        (Name::CertificateValidation, input.certificate_validation.map(|v| v.word().to_string())),
        (Name::Listen, input.listen),
        (Name::UrlBase, input.url_base),
        (Name::GlobalProxy, global),
        (Name::DefinitionsUrl, input.definitions_url),
        (Name::HistoryDays, input.history_days.map(|d| d.to_string())),
        (Name::LogLevel, input.log_level.map(|l| l.word().to_string())),
        (Name::BackupFolder, input.backup_folder),
        (Name::BackupIntervalDays, input.backup_interval_days.map(|d| d.to_string())),
        (Name::BackupRetentionDays, input.backup_retention_days.map(|d| d.to_string())),
        (Name::AuthenticationMethod, input.authentication_method.map(|m| m.word().to_string())),
        (Name::AuthenticationRequired, input.authentication_required.map(|r| r.word().to_string())),
        (Name::AllowedHosts, input.allowed_hosts.map(|h| h.join(","))),
        (Name::TrustCgnatIpAddresses, input.trust_cgnat_ip_addresses.map(|t| t.to_string())),
        (Name::OfferBlocklistedDefinitions, input.offer_blocklisted_definitions.map(|o| o.to_string())),
    ];
    let given: Vec<(Name, String)> = given.into_iter().filter_map(|(n, v)| v.map(|v| (n, v))).collect();
    let mut changes = Vec::with_capacity(given.len());
    {
        let mut check = call.state.system.settings.lock().expect("settings lock").clone();
        fixed_at_start(&check, &given.iter().map(|g| g.0).collect::<Vec<_>>())?;
        for (name, text) in given {
            check.set(name, &text, Source::Api).map_err(|why| {
                Problem::new(StatusCode::BAD_REQUEST, format!("{}: {why}. Nothing was changed.", name.key()))
            })?;
            let normalized = check.values.text(name);
            changes.push((name, Some(normalized)));
        }
        if changes.iter().any(|(n, _)| *n == Name::AuthenticationMethod) {
            login_needed(check.values.authentication_method, call.state.system.auth.user().as_ref())?;
        }
    }
    if !changes.is_empty() {
        apply(&call, changes, None).await?;
    }
    Ok(view(&call))
}

pub(super) async fn reset_setting(call: Call) -> Result<Settings, Problem> {
    let raw = call.param("name");
    let Some(name) = Name::from_key(raw) else {
        let names: Vec<&str> = Name::ALL.iter().map(|n| n.key()).collect();
        return Err(Problem::new(
            StatusCode::NOT_FOUND,
            format!("No setting is called {raw:?}; the settings are {}.", names.join(", ")),
        ));
    };
    let _edit = call.state.system.edit.lock().await;
    fixed_at_start(&call.state.system.settings.lock().expect("settings lock"), &[name])?;
    apply(&call, vec![(name, None)], None).await?;
    Ok(view(&call))
}
