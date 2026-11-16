//! The service settings in dredgr's own API (API-d2, D-173): `/settings`. What wins where is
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
        /// The address and port dredgr listens on now.
        pub listen_in_use: String,
        /// The path prefix of every route now.
        pub url_base_in_use: String,
    }
}

api_object! {
    /// Where each setting's value comes from. One the config file sets is changed there only.
    pub struct SettingSources {
        pub deadline_seconds: Source,
        pub certificate_validation: Source,
        pub listen: Source,
        pub url_base: Source,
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
        sources: SettingSources { deadline_seconds: s.source(Name::DeadlineSeconds), certificate_validation: s.source(Name::CertificateValidation), listen: s.source(Name::Listen), url_base: s.source(Name::UrlBase) },
        listen_in_use: sys.listen.to_string(),
        url_base_in_use: call.state.url_base.clone(),
    }
}

pub(super) async fn get_settings(call: Call) -> Result<Settings, Problem> {
    Ok(view(&call))
}

/// Save `changes` (by name: a value, or None for the default) to the store, then put them in
/// effect. Under the edit lock, the settings already checked against the ones in effect.
async fn apply(call: &Call, changes: Vec<(Name, Option<String>)>) -> Result<(), Problem> {
    let store = match &call.state.system.store {
        Some(s) if s.running() => s.clone(),
        _ => return Err(Problem::new(StatusCode::SERVICE_UNAVAILABLE, "The store has stopped: nothing can be changed. dredgr's log says why; restart dredgr.")),
    };
    let rows: Vec<(&'static str, Option<String>)> = changes.iter().map(|(n, v)| (n.key(), v.clone())).collect();
    if let Err(e) = store.call(move |c| crate::store::settings::save(c, &rows)).await {
        eprintln!("dredgr: settings in the store: {e}");
        return Err(Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "The store refused the work; dredgr's log says why. Nothing was changed."));
    }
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
    Ok(())
}

/// 409 for settings the config file sets.
fn not_the_files(set: &crate::settings::Settings, names: &[Name]) -> Result<(), Problem> {
    let file: Vec<&str> = names.iter().filter(|&&n| set.source(n) == Source::File).map(|n| n.file_key()).collect();
    if file.is_empty() {
        return Ok(());
    }
    Err(Problem::new(StatusCode::CONFLICT, format!("The config file sets {}: change it there, then restart dredgr. Nothing was changed.", file.join(", "))))
}

pub(super) async fn update_settings(call: Call, input: SettingsInput) -> Result<Settings, Problem> {
    let given = [
        (Name::DeadlineSeconds, input.deadline_seconds.map(|s| s.to_string())),
        (Name::CertificateValidation, input.certificate_validation.map(|v| v.word().to_string())),
        (Name::Listen, input.listen),
        (Name::UrlBase, input.url_base),
    ];
    let given: Vec<(Name, String)> = given.into_iter().filter_map(|(n, v)| v.map(|v| (n, v))).collect();
    let _edit = call.state.system.edit.lock().await;
    let mut changes = Vec::with_capacity(given.len());
    {
        let mut check = call.state.system.settings.lock().expect("settings lock").clone();
        not_the_files(&check, &given.iter().map(|g| g.0).collect::<Vec<_>>())?;
        for (name, text) in given {
            check.set(name, &text, Source::Api).map_err(|why| Problem::new(StatusCode::BAD_REQUEST, format!("{}: {why}. Nothing was changed.", name.key())))?;
            // Saved as it is used (`dredgr` as `/dredgr`).
            changes.push((name, Some(check.values.text(name))));
        }
    }
    if !changes.is_empty() {
        apply(&call, changes).await?;
    }
    Ok(view(&call))
}

pub(super) async fn reset_setting(call: Call) -> Result<Settings, Problem> {
    let raw = call.param("name");
    let Some(name) = Name::from_key(raw) else {
        let names: Vec<&str> = Name::ALL.iter().map(|n| n.key()).collect();
        return Err(Problem::new(StatusCode::NOT_FOUND, format!("No setting is called {raw:?}; the settings are {}.", names.join(", "))));
    };
    let _edit = call.state.system.edit.lock().await;
    not_the_files(&call.state.system.settings.lock().expect("settings lock"), &[name])?;
    apply(&call, vec![(name, None)]).await?;
    Ok(view(&call))
}
