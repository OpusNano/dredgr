//! The GUI's login in dredgr's own API (V11-b3, D-381, D-382): `GET /auth`, which anyone may
//! read (the GUI asks it before it has a key or a login), and `PUT /auth`, with the key, which
//! sets the method, when the login is asked for, and the one user. The hash is
//! `crate::auth`'s; the method and `required` are settings (`crate::settings`), saved with the
//! user in one transaction ([`super::settings::apply`]). Neither the password nor its hash is
//! ever in an answer or the log.

use std::sync::Arc;

use hyper::StatusCode;

use super::{Call, Problem};
use crate::auth::{Method, Required, User};
use crate::openapi::{api_input, api_object};
use crate::settings::{Name, Source};

api_object! {
    /// How the GUI signs in. Anyone may read it; the username only with the API key.
    pub struct Auth {
        pub method: Method,
        pub required: Required,
        /// Whether a login is set: true under `external` (a reverse proxy signs in), under
        /// `forms` once a user is set; false under `none`, and under `forms` with no user yet,
        /// when the GUI asks for the API key and then for a login.
        pub login_set: bool,
        /// Whether this request is authorised (by the API key).
        pub signed_in: bool,
        /// The user's username (lower case), for an authorised request; null otherwise, or
        /// when no user is set.
        pub username: Option<String>,
        /// Whether a password is set, for an authorised request (it is never shown); false
        /// otherwise.
        pub password_set: bool,
    }
}

api_input! {
    /// The login as it should be; what is left out (or null) stays as it is.
    pub struct AuthInput {
        /// `forms` only with a user, set before or in the same request. `basic` is no longer
        /// supported (as in Prowlarr).
        pub method: Option<Method>,
        pub required: Option<Required>,
        /// 1 to 256 bytes, no control character and no space at either end; kept in lower
        /// case. A first user needs a password with it; a new username alone keeps the
        /// password.
        pub username: Option<String>,
        /// 1 to 1024 bytes, no other rule. Hashed (PBKDF2-HMAC-SHA512) before it is kept.
        pub password: Option<String>,
    }
}

fn view(call: &Call, authorised: bool) -> Auth {
    let sys = &call.state.system;
    let (method, required) = {
        let s = sys.settings.lock().expect("settings lock");
        (s.values.authentication_method, s.values.authentication_required)
    };
    let user = sys.auth.user();
    let login_set = match method {
        Method::None => false,
        Method::Forms => user.is_some(),
        Method::External => true,
    };
    let password_set = authorised && user.is_some();
    Auth { method, required, login_set, signed_in: authorised, username: user.filter(|_| authorised).map(|u| u.username), password_set }
}

pub(super) async fn get_auth(call: Call) -> Result<Auth, Problem> {
    let authorised = crate::api::key_given(&call.state, &call.query, &call.headers);
    Ok(view(&call, authorised))
}

pub(super) async fn update_auth(call: Call, input: AuthInput) -> Result<Auth, Problem> {
    let sys = &call.state.system;
    let _edit = sys.edit.lock().await;
    let bad = |why: String| Problem::new(StatusCode::BAD_REQUEST, format!("{why}. Nothing was changed."));
    let given: Vec<(Name, String)> = [(Name::AuthenticationMethod, input.method.map(|m| m.word())), (Name::AuthenticationRequired, input.required.map(|r| r.word()))].into_iter().filter_map(|(n, w)| w.map(|w| (n, w.to_string()))).collect();
    let mut changes = Vec::with_capacity(given.len());
    let method = {
        let mut check = sys.settings.lock().expect("settings lock").clone();
        super::settings::fixed_at_start(&check, &given.iter().map(|g| g.0).collect::<Vec<_>>())?;
        for (name, text) in given {
            check.set(name, &text, Source::Api).map_err(|why| bad(format!("{}: {why}", name.key())))?;
            changes.push((name, Some(check.values.text(name))));
        }
        check.values.authentication_method
    };
    let username = input.username.as_deref().map(crate::auth::username).transpose().map_err(|why| bad(format!("username: {why}")))?;
    if let Some(p) = &input.password {
        crate::auth::password(p).map_err(|why| bad(format!("password: {why}")))?;
    }
    let current = sys.auth.user();
    let hash = match input.password {
        Some(p) => Some(Arc::new(sys.auth.hash(p).await.map_err(|e| {
            crate::log!(Error, "hashing the GUI's new password: {e}");
            Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "The password could not be hashed; dredgr's log says why. Nothing was changed.")
        })?)),
        None => None,
    };
    let user = match (current.as_ref(), username, hash) {
        (_, None, None) => None,
        (_, Some(username), Some(hash)) => Some(User { username, hash }),
        (Some(c), Some(username), None) => Some(User { username, hash: Arc::clone(&c.hash) }),
        (Some(c), None, Some(hash)) => Some(User { username: c.username.clone(), hash }),
        (None, _, _) => return Err(bad("username, password: a first login needs both".into())),
    };
    if input.method.is_some() {
        super::settings::login_needed(method, user.as_ref().or(current.as_ref()))?;
    }
    if !changes.is_empty() || user.is_some() {
        super::settings::apply(&call, changes, user).await?;
    }
    Ok(view(&call, true))
}
