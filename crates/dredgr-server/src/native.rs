//! dredgr's own API, under `{url base}/dredgr/v1/`: JSON resources,
//! errors as RFC 9457 problem details (`application/problem+json`), the API key as the feeds take
//! it (the `X-Api-Key` header or the `apikey` query parameter), and the OpenAPI document at
//! `/dredgr/v1/openapi.json`, generated from [`ROUTES`] ([`crate::openapi`]).
//!
//! The router and the document read the same table: a route is reached only through its entry,
//! and its entry names the handler's answer type, which the compiler holds to the handler's.
//! These routes are not on the search path: each answer's future is boxed, and a handler may
//! ask the store.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;
use hyper::header::{
    ALLOW, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, HeaderValue, RETRY_AFTER, SET_COOKIE, VARY,
    WWW_AUTHENTICATE,
};
use hyper::{Method, Request, Response, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};

use crate::api::{Reply, State};
use crate::openapi::{Components, DateTime, Operation, Schema, api_object};

/// Where the API's routes start, after the URL base.
pub const PREFIX: &str = "/dredgr/v1";

type Answer = crate::api::Answer;
type Pending = Pin<Box<dyn Future<Output = Answer> + Send>>;

pub(crate) mod apps;
mod auth;
pub(crate) use auth::sign_in_needed;
pub(crate) mod backup;
pub(crate) mod events;
pub(crate) mod health;
mod history;
mod import;
pub(crate) mod indexers;
mod logs;
pub(crate) mod proxies;
pub(crate) mod search;
mod settings;
mod stats;
mod tags;
pub(crate) mod webhooks;

use apps::{
    create_app, create_sync_profile, delete_app, delete_sync_profile, get_app, get_sync_profile, list_apps,
    list_sync_profiles, sync_app, sync_targets, test_app, test_apps, update_app, update_sync_profile,
};
use auth::{get_auth, login, logout, update_auth};
use backup::{
    backup_schedule, delete_scheduled_backup, get_backup, get_scheduled_backup, list_backups, make_backup, restore,
    restore_scheduled_backup,
};
use events::events;
use health::health_checks;
use history::list_history;
use import::import_backup;
use indexers::{
    answer_captcha, change_indexers, create_indexer, delete_indexer, delete_indexers, fetch_captcha, get_captcha,
    get_definition, get_definition_refresh, get_indexer, list_definition_files, list_definitions, list_indexers,
    list_presets, patch_indexer, refresh_definitions, test_indexer, test_indexers, test_unsaved, update_indexer,
};
use logs::list_logs;
use proxies::{create_proxy, delete_proxy, get_proxy, list_proxies, test_proxy, update_proxy};
use search::search;
use settings::{get_settings, reset_setting, update_settings};
use stats::{metrics, stats};
use tags::{create_tag, delete_tag, get_tag, list_tags, update_tag};
use webhooks::{create_webhook, delete_webhook, get_webhook, list_webhooks, test_webhook, update_webhook};

pub struct Call {
    pub state: Arc<State>,
    /// The path's parameters (`{id}` in a route's path), by name, percent-decoded.
    pub params: Vec<(&'static str, String)>,
    /// The query's parameters, names in lower case (as the feeds take them, `api::params`: the
    /// first of a name given twice).
    pub query: std::collections::HashMap<String, String>,
    /// The query as sent (`a=1&b=2`), for a route that takes a name more than once.
    pub query_text: String,
    /// The request's body (at most [`BODY_LIMIT`] bytes), and whether it was sent as JSON.
    pub body: Bytes,
    pub json: bool,
    pub headers: hyper::HeaderMap,
    pub via: Via,
    /// The client's address, when known (a failed login is counted against it).
    pub peer: Option<std::net::IpAddr>,
}

/// How a request is signed in: with the API key, with a login session's cookie (only
/// under `forms`, and only for this API), as local (`disabledForLocalAddresses`), or not
/// at all (a public route).
#[derive(Clone, Debug)]
pub enum Via {
    Key,
    Login(crate::auth::logins::Session),
    Local,
    Nobody,
}

/// The largest request body taken. An indexer with every setting is a few kB; a site's cookie
/// header rarely passes 8 kB.
pub const BODY_LIMIT: usize = 256 * 1024;

impl Call {
    /// The path parameter `name` (a route only names those its path has).
    pub fn param(&self, name: &str) -> &str {
        self.params.iter().find(|(n, _)| *n == name).map_or("", |(_, v)| v.as_str())
    }

    /// The body as a `T`: 415 when it was not sent as JSON, 400 with serde's reason (which names
    /// the field and the position) when it is not a `T`.
    fn input<T: serde::de::DeserializeOwned>(&self) -> Result<T, Problem> {
        if !self.json {
            return Err(Problem::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Send the body as JSON, with Content-Type: application/json.",
            ));
        }
        serde_json::from_slice(&self.body)
            .map_err(|e| Problem::new(StatusCode::BAD_REQUEST, format!("The body is not what this route takes: {e}.")))
    }

    /// The query flag `name` (any letter case): false when left out, 400 when not `true` or
    /// `false` (letter case aside, as ASP.NET binds Prowlarr's).
    pub fn flag(&self, name: &str) -> Result<bool, Problem> {
        match self.query.get(&name.to_ascii_lowercase()).map(String::as_str) {
            None => Ok(false),
            Some(v) if v.eq_ignore_ascii_case("true") => Ok(true),
            Some(v) if v.eq_ignore_ascii_case("false") => Ok(false),
            Some(v) => Err(Problem::new(StatusCode::BAD_REQUEST, format!("{name}: {v:?} is neither true nor false."))),
        }
    }
}

pub struct Route {
    pub op: Operation,
    run: fn(Call) -> Pending,
    /// The largest body the route takes ([`BODY_LIMIT`] unless its entry says `raw`).
    limit: usize,
}

/// One entry of [`ROUTES`]: the handler's answer type, and the request body's type for a route
/// that takes one, are written here once, and the compiler checks them against the handler's
/// (`async fn(Call) -> Result<Answer, Problem>`, or `async fn(Call, Body) -> ...`). `status` is
/// a success's (200 unless given). `raw: (content type, limit)` names a route that reads its
/// body as bytes itself (`Call::body`), up to its own limit.
macro_rules! route {
    (@run $handler:ident, $answer:ty, $status:expr) => {
        |call| Box::pin(async move { reply::<$answer>($status, $handler(call).await) })
    };
    (@run $handler:ident, $answer:ty, $status:expr, $body:ty) => {
        |call| {
            Box::pin(async move {
                let result = match call.input::<$body>() {
                    Ok(input) => $handler(call, input).await,
                    Err(p) => Err(p),
                };
                reply::<$answer>($status, result)
            })
        }
    };
    (@status) => { 200 };
    (@status $status:literal) => { $status };
    (@body) => { None };
    (@body $body:ty) => { Some(<$body as Schema>::schema) };
    (@limit) => { BODY_LIMIT };
    (@limit $limit:expr) => { $limit };
    (@raw) => { None };
    (@events) => { None };
    (@events $events:literal) => { Some($events) };
    (@raw $ctype:literal, $limit:expr) => { Some(($ctype, $limit)) };
    (
        $method:literal $path:literal => $handler:ident $(($body:ty))? -> $answer:ty $(, $status:literal)?,
        id: $id:literal, tag: $tag:literal, public: $public:literal,
        $(raw: ($ctype:literal, $limit:expr),)?
        $(events: $events:literal,)?
        summary: $summary:literal, description: $description:literal,
        $(params: [$(($pname:literal, $pty:ty, $pdoc:literal)),* $(,)?],)?
        $(query: [$(($qname:literal, $qty:ty, $qdoc:literal)),* $(,)?],)?
        $(headers: [$(($hname:literal, $hdoc:literal)),* $(,)?],)?
        errors: [$(($estatus:literal, $why:literal)),* $(,)?] $(,)?
    ) => {
        Route {
            op: Operation {
                method: $method,
                path: $path,
                public: $public,
                status: route!(@status $($status)?),
                #[cfg(test)]
                id: $id,
                #[cfg(test)]
                tag: $tag,
                #[cfg(test)]
                summary: $summary,
                #[cfg(test)]
                description: $description,
                #[cfg(test)]
                answer: <$answer as Schema>::schema,
                #[cfg(test)]
                answer_type: <$answer as Schema>::CONTENT_TYPE,
                #[cfg(test)]
                body: route!(@body $($body)?),
                #[cfg(test)]
                raw: route!(@raw $($ctype, $limit)?),
                #[cfg(test)]
                events: route!(@events $($events)?),
                #[cfg(test)]
                params: &[$($(($pname, <$pty as Schema>::schema, $pdoc)),*)?],
                #[cfg(test)]
                query: &[$($(($qname, <$qty as Schema>::schema, $qdoc)),*)?],
                #[cfg(test)]
                headers: &[$($(($hname, $hdoc)),*)?],
                #[cfg(test)]
                errors: &[$(($estatus, $why)),*],
            },
            run: route!(@run $handler, $answer, route!(@status $($status)?) $(, $body)?),
            limit: route!(@limit $($limit)?),
        }
    };
}

/// Every route of the API, in the document's order.
pub static ROUTES: &[Route] = &[
    route! {
        "GET" "/system/status" => system_status -> SystemStatus,
        id: "getSystemStatus", tag: "system", public: false,
        summary: "What runs, and since when.",
        description: "dredgr's version, the platform, when the process started, its URL base and data directory, and how many indexers are configured.",
        errors: [],
    },
    route! {
        "GET" "/health" => health -> Health,
        id: "getHealth", tag: "system", public: true,
        summary: "Whether dredgr can do its work (no API key needed).",
        description: "For a container's or a supervisor's health check: 200 while dredgr serves and can save what changes, 503 when it cannot (its store has stopped). Says nothing more, so it needs no API key.",
        errors: [(503, "dredgr cannot do its work; the detail says why.")],
    },
    route! {
        "GET" "/health/checks" => health_checks -> Vec<health::HealthIssue>,
        id: "listHealthChecks", tag: "system", public: false,
        summary: "What keeps dredgr, an indexer or a definition from working.",
        description: "Every issue the health checks find now, most severe first; empty when there is none. Reads the definition folders as `/definitions` does: the first answer after a start, or after the files change, takes longer.",
        errors: [],
    },
    route! {
        "GET" "/openapi.json" => openapi -> OpenApiDocument,
        id: "getOpenApi", tag: "system", public: true,
        summary: "This API's description (no API key needed).",
        description: "The OpenAPI 3.1 document of every route, generated from the code that serves them. The same for every installation of a version, so it needs no API key. Sent with `Cache-Control: no-cache` and an ETag: a request whose `If-None-Match` names it is answered 304 with no body.",
        headers: [("ETag", "The document's tag, another one for the gzipped answer: sent back in `If-None-Match`.")],
        errors: [],
    },
    route! {
        "GET" "/settings" => get_settings -> settings::Settings,
        id: "getSettings", tag: "system", public: false,
        summary: "The service settings, and where each comes from.",
        description: "Each setting's value and its source: dredgr's default, the config file, or this API. The deadline and the certificate validation are in use as shown; the address and URL base take effect at the next start, and the ones in use until then are shown beside them. The API key is never shown.",
        errors: [],
    },
    route! {
        "PATCH" "/settings" => update_settings(settings::SettingsInput) -> settings::Settings,
        id: "updateSettings", tag: "system", public: false,
        summary: "Change service settings.",
        description: "Sets the settings given and keeps the others; all or none (one value refused changes nothing). The deadline and the certificate validation take effect at once (a request under way keeps its deadline; a connection made without the check a new validation asks for is not used again), the address and URL base at the next start. A setting the config file sets is the file's: change it there. The answer is the settings as `GET /settings` shows them.",
        errors: [
            (400, "The body is not settings, or a value is not one the setting takes; the detail names it."),
            (409, "A setting given is set at start (the config file, a DREDGR_* environment variable or a flag); the detail names it."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "DELETE" "/settings/{name}" => reset_setting -> settings::Settings,
        id: "resetSetting", tag: "system", public: false,
        summary: "Set a setting back to its default.",
        description: "Forgets the value set through the API: the setting takes dredgr's default, at once or at the next start as for a change. The answer is the settings as `GET /settings` shows them.",
        params: [("name", String, "The setting's name, as `GET /settings` gives it (`deadlineSeconds`).")],
        errors: [
            (404, "No setting has this name."),
            (409, "The setting is set at start (the config file, a DREDGR_* environment variable or a flag)."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "GET" "/auth" => get_auth -> auth::Auth,
        id: "getAuth", tag: "system", public: true,
        summary: "How the GUI signs in (no API key needed).",
        description: "The login method (`none`, `forms` or `external`), when the login is asked for, and whether one is set, so the GUI knows whether to show its login page or ask for the API key. Signed in (the API key, a login's cookie, or as local) it also names the user. Under `forms` with `disabledForLocalAddresses`, a request to this API is let in as local without a login when it comes from a local address (loopback, the private ranges, link-local, IPv6 unique-local; `100.64.0.0/10` only with `trustCgnatIpAddresses`), sends no `X-Forwarded-For`, `Forwarded` or `X-Real-IP`, and its `Host` is an IP address, `localhost` or one of `allowedHosts`; its changes send `csrf` (a token of this run of dredgr's) in `X-Dredgr-Csrf`. The feeds, `/api/v1` and every request with the API key never need a login. Never shows the password or its hash.",
        errors: [],
    },
    route! {
        "POST" "/auth/login" => login(auth::LoginInput) -> auth::LoggedIn,
        id: "login", tag: "system", public: true,
        summary: "Sign in to the GUI (method `forms`).",
        description: "Checks the username (any letter case) and password and opens a session: its cookie `DredgrAuth` (`HttpOnly; SameSite=Strict`, the URL base's path, `Secure` behind a proxy that says `https`) lasts 7 days with `rememberMe`, else the browser's session. A session ends at its logout, after 7 days unused, 30 days after its login, at any change of the user, the password or the method, and at a restore. The cookie authorises this API only, never the feeds or `/api/v1`. A change (`POST`, `PUT`, `PATCH`, `DELETE`) signed in with it needs the header `X-Dredgr-Csrf` with the session's `csrf`, given here and by `GET /auth`. The body is JSON only. Failed logins are slowed per client: 3 are free, each further one makes it wait 2^(n-3) s (at most 5 min, 429 `too-many-logins`). The answer is `GET /auth`'s as the new session sees it.",
        headers: [("Set-Cookie", "The session's cookie, `DredgrAuth`.")],
        errors: [
            (400, "The body is not a login, or the method is not `forms` (or no user is set): the detail says which."),
            (401, "The username or password is wrong (`login-failed`)."),
            (403, "The request's `Origin` is another site's."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (429, "Too many failed logins from this client (`too-many-logins`): nothing was checked; `Retry-After` gives the seconds to wait."),
            (500, "The password could not be checked, or no session could be made; dredgr's log says why."),
            (503, "dredgr's store has stopped: no session can be kept."),
        ],
    },
    route! {
        "POST" "/auth/logout" => logout -> auth::LoggedIn,
        id: "logout", tag: "system", public: false,
        summary: "Sign out of the GUI.",
        description: "Ends the session of the request's cookie, when it has one, and clears the cookie. With the API key alone it ends nothing. The answer is `GET /auth`'s as the request is signed in now.",
        headers: [("Set-Cookie", "`DredgrAuth`, cleared.")],
        errors: [],
    },
    route! {
        "PUT" "/auth" => update_auth(auth::AuthInput) -> auth::LoggedIn,
        id: "updateAuth", tag: "system", public: false,
        summary: "Set the login method and the user.",
        description: "Sets what is given and keeps the rest; all or none. The method, `required`, `allowedHosts` and `trustCgnatIpAddresses` are the settings of those names (`authenticationMethod`, `authenticationRequired`; also in `GET /settings`), here so that a change of the login and of the local rule is one request, checked with `currentPassword`. One user: a first one needs a username and a password; then either alone changes it. `forms` is refused while no user is set. Signed in with a login (not the key), it also needs `currentPassword`. A change of the user, the password or the method ends every login session; the request's own gets a new cookie (`Set-Cookie`). Locked out: start dredgr with `DREDGR_AUTHENTICATION_METHOD=external` (or send this with the API key). The answer is `GET /auth`'s.",
        headers: [("Set-Cookie", "A new `DredgrAuth`, for a request signed in with a login whose change ended its session.")],
        errors: [
            (400, "The body is not a login, or a value is refused (`basic`, a username or password out of bounds, `forms` without a user, a first user without a password); the detail names it."),
            (403, "Signed in with a login (or let in as local): `currentPassword` is missing or wrong."),
            (409, "The method, `required`, `allowedHosts` or `trustCgnatIpAddresses` is set at start (the config file, a DREDGR_* environment variable or a flag)."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (429, "Too many wrong `currentPassword`s from this client (`too-many-logins`): `Retry-After` gives the seconds to wait."),
            (500, "The password could not be hashed."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "GET" "/definitions" => list_definitions -> Vec<indexers::Definition>,
        id: "listDefinitions", tag: "definitions", public: false,
        summary: "The definitions indexers can be made of.",
        description: "Every definition in the definition folders (the data directory's `definitions/custom` first, then the folders of the sources `definitionsUrl` lists in its order, then the configured ones; the first folder holding a name has it), by id, with the settings an indexer of it takes and how far it is verified. A file the loader refuses is not offered, nor one its source dropped (kept while an indexer uses it); `/definition-files` lists both. dredgr's native trackers (`kind` `native`, AvistaZ) are listed among them, at the level `prowlarrOnly`. Read when asked, not at start: the first answer after a start, or after the files change, takes longer.",
        errors: [],
    },
    route! {
        "GET" "/definition-files" => list_definition_files -> Vec<indexers::DefinitionFile>,
        id: "listDefinitionFiles", tag: "definitions", public: false,
        summary: "Every file in the definition folders, and what became of it.",
        description: "Each `.yml` file of the definition folders, by id and then in the folders' order: offered, refused by dredgr's loader (and why), hidden by a file of the same id in an earlier folder, or dropped by its source (kept while an indexer uses it). For finding out why a definition is not offered.",
        errors: [],
    },
    route! {
        "GET" "/definition-refresh" => get_definition_refresh -> indexers::DefinitionRefresh,
        id: "getDefinitionRefresh", tag: "definitions", public: false,
        summary: "The downloaded definitions' refresh: each source's folder, schedule, last outcome.",
        description: "The sources `definitionsUrl` lists (Prowlarr/Indexers', then Jackett's repository on GitHub by default) are each kept in a folder of their own in the data directory's `definitions` and asked for again every 24 h, with `If-None-Match` and `If-Modified-Since`; a failed ask is tried again after 5 min, doubling up to the 24 h, that folder kept meanwhile and the other sources unaffected. For an id that several folders hold, `definitions/custom` wins, then the sources in the listed order. A definition a source drops is no longer offered from it; an indexer that uses it moves to the file the folders offer for its id, or keeps it while none does. One a source changes is taken at once by the indexers that use it.",
        errors: [],
    },
    route! {
        "POST" "/definition-refresh" => refresh_definitions -> indexers::DefinitionRefresh,
        id: "refreshDefinitions", tag: "definitions", public: false,
        summary: "Refresh the downloaded definitions now.",
        description: "Asks every source now, together (after the refresh under way, if one is), each conditionally on what its folder holds, and answers the refresh's state after it: a new archive is mirrored into its folder and taken at once by the indexers whose definition changed. A failure is answered in that source's state (`outcome` `failed`, `error`), not as an error; its folder stays as it was.",
        errors: [(409, "No source is set: `definitionsUrl` is empty.")],
    },
    route! {
        "GET" "/definitions/{id}" => get_definition -> indexers::Definition,
        id: "getDefinition", tag: "definitions", public: false,
        summary: "One definition and the settings it takes.",
        description: "The definition `id` as the definition folders offer it, or dredgr's native tracker of that id when no folder does.",
        params: [("id", String, "The definition's id: its file's name without `.yml`, or a native tracker's id.")],
        errors: [(404, "Neither a definition folder nor dredgr's native trackers offer this id.")],
    },
    route! {
        "GET" "/presets" => list_presets -> Vec<indexers::Preset>,
        id: "listPresets", tag: "definitions", public: false,
        summary: "The Generic Newznab and Torznab sites dredgr knows by name.",
        description: "Presets: Usenet indexers (and three torrent sites) that answer the Newznab or Torznab API themselves, each with its base URL and API path. An indexer of one is a `newznab` or `torznab` indexer made with these values and the site's API key.",
        errors: [],
    },
    route! {
        "GET" "/indexers" => list_indexers -> Vec<indexers::Indexer>,
        id: "listIndexers", tag: "indexers", public: false,
        summary: "Every configured indexer.",
        description: "The indexers dredgr serves, from the config file and the API, by id. Secret settings are never shown: only whether they are set.",
        errors: [],
    },
    route! {
        "GET" "/indexers/{id}" => get_indexer -> indexers::Indexer,
        id: "getIndexer", tag: "indexers", public: false,
        summary: "One indexer.",
        description: "The indexer `id` as dredgr serves it. Secret settings are never shown: only whether they are set.",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        errors: [(404, "No indexer has this id.")],
    },
    route! {
        "POST" "/indexers" => create_indexer(indexers::IndexerInput) -> indexers::Indexer, 201,
        id: "createIndexer", tag: "indexers", public: false,
        summary: "Add an indexer.",
        description: "Saves a new indexer and serves it at once; its id is given by dredgr and never given again, even after it is deleted. A definition or native indexer's settings are checked against its definition. An indexer that is enabled is tested first, as `POST /indexers/{id}/test` does, and not saved when the test fails (the detail says why; a site that answers with no releases worked), unless `forceSave` is true; the session of its test's login is kept. A site whose login shows a captcha is saved with `forceSave`, then its captcha answered (`/indexers/{id}/captcha`). Every app not disabled is then synced in the background (`POST /apps/{id}/sync`). The answer is the indexer as `GET /indexers/{id}` shows it.",
        query: [("forceSave", bool, "Save the indexer without testing it. Left out: false.")],
        errors: [
            (400, "The body is not an indexer, a value is not one the indexer takes, or a native tracker's test failed; the detail names it."),
            (409, "Another indexer has this name."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "PUT" "/indexers/{id}" => update_indexer(indexers::IndexerInput) -> indexers::Indexer,
        id: "updateIndexer", tag: "indexers", public: false,
        summary: "Change an indexer.",
        description: "Saves the indexer as the body gives it and serves it so at once: values left out take their default, except secrets (secret settings and the API key), which keep their value unless given. Unless the body changes nothing, an indexer that is enabled is tested first and not saved when the test fails, unless `forceSave` is true, as for `POST /indexers`. A search under way finishes as it started. The session is kept only while the definition, base URL and settings stay the same, and so is a back-off the site caused. An indexer the config file lists is changed in the file, not here. When anything changed, every app not disabled is then synced in the background.",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        query: [("forceSave", bool, "Save the indexer without testing it. Left out: false.")],
        errors: [
            (400, "The body is not an indexer, a value is not one the indexer takes, or a native tracker's test failed; the detail names it."),
            (404, "No indexer has this id."),
            (409, "The config file lists this indexer, another indexer has this name, or another request changed the indexer while a native tracker's test ran."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "PATCH" "/indexers/{id}" => patch_indexer(indexers::IndexerPatch) -> indexers::Indexer,
        id: "patchIndexer", tag: "indexers", public: false,
        summary: "Change some of an indexer's values.",
        description: "Changes only the values the body gives (a JSON merge patch, RFC 7396, sent as `application/merge-patch+json` or `application/json`) and keeps the others, as the indexer is when the change is made: a change another client made meanwhile is kept. `settings` names only the settings that change. Then as `PUT /indexers/{id}`: unless the patch changes nothing, an indexer that is enabled is tested first and not saved when the test fails, unless `forceSave` is true; when anything changed, every app not disabled is synced in the background. The answer is the indexer as `GET /indexers/{id}` shows it.",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        query: [("forceSave", bool, "Save the indexer without testing it. Left out: false.")],
        errors: [
            (400, "The body is not a patch of an indexer, a value is not one the indexer takes, or its test failed; the detail names it."),
            (404, "No indexer has this id."),
            (409, "The config file lists this indexer, another indexer has this name, or other requests changed the indexer while this one tested or applied it."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "DELETE" "/indexers/{id}" => delete_indexer -> NoContent, 204,
        id: "deleteIndexer", tag: "indexers", public: false,
        summary: "Delete an indexer.",
        description: "Deletes the indexer and its saved session; its feed answers 404 from then on, and its id is never given to another indexer. A search under way finishes. An indexer the config file lists is removed from the file, not here. Every app not disabled is then synced in the background (its entry deleted).",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        errors: [
            (404, "No indexer has this id."),
            (409, "The config file lists this indexer."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "PATCH" "/indexers" => change_indexers(indexers::IndexersChange) -> Vec<indexers::IndexerChanged>,
        id: "changeIndexers", tag: "indexers", public: false,
        summary: "Change several indexers at once.",
        description: "Sets the values the body gives (enabled, priority, tags added and taken off) on every indexer it names and keeps their other values, each as `PATCH /indexers/{id}` would: as the indexer is when it is changed, and an indexer that is enabled by the change, or stays enabled, is tested first and not changed when its test fails, unless `forceSave` is true. Tests run several at once. Answers each indexer in the order named, with the indexer as it is after or why it was not changed: one refused leaves the others changed. When any changed, every app not disabled is synced once, in the background.",
        query: [("forceSave", bool, "Change the indexers without testing them. Left out: false.")],
        errors: [
            (400, "The body names no indexer, one twice, no change, a priority out of range, a tag both added and taken off, or a tag to add that does not exist; the detail names it."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "DELETE" "/indexers" => delete_indexers(indexers::IndexerIds) -> Vec<indexers::IndexerDeleted>,
        id: "deleteIndexers", tag: "indexers", public: false,
        summary: "Delete several indexers at once.",
        description: "Deletes each indexer the body names, as `DELETE /indexers/{id}` does, in one write to the store. Answers each indexer in the order named, deleted or why not (one the config file lists, an unknown id): those are left and the others deleted. When any was deleted, every app not disabled is synced once, in the background.",
        errors: [
            (400, "The body names no indexer, or one twice."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "POST" "/indexers/test" => test_indexers(indexers::IndexerIds) -> Vec<indexers::IndexerTested>,
        id: "testIndexers", tag: "indexers", public: false,
        summary: "Test several indexers now.",
        description: "Tests each indexer the body names as `POST /indexers/{id}/test` does, several at once, and answers each in the order named: what its test found, or why it was not tested (an unknown id). Takes as long as the slowest sites do, each up to the search deadline.",
        errors: [
            (400, "The body names no indexer, or one twice."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
        ],
    },
    route! {
        "POST" "/indexers/{id}/test" => test_indexer -> indexers::IndexerTest,
        id: "testIndexer", tag: "indexers", public: false,
        summary: "Test an indexer now.",
        description: "Asks the site what an app's RSS check asks (a search without terms) and answers whether it gave releases, also when the test fails (`ok` false and the reason). Sent even while the indexer is in back-off: a test that works ends the back-off, one that fails starts one. A Generic Torznab or Newznab site's capabilities are fetched again first. When the site's login shows a captcha, the answer carries it (`captcha`): answer it with `POST /indexers/{id}/captcha/answer`. Takes as long as the site does, up to the search deadline.",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        errors: [(404, "No indexer has this id.")],
    },
    route! {
        "POST" "/indexer-test" => test_unsaved(indexers::IndexerInput) -> indexers::IndexerTest,
        id: "testUnsavedIndexer", tag: "indexers", public: false,
        summary: "Test an indexer before saving it.",
        description: "Tests the indexer the body gives, as `POST /indexers` would before saving it, and saves nothing: the same search as `POST /indexers/{id}/test` sends, through the proxy its tags pick, and the same answer, also when the test fails (`ok` false and the reason). Its values are checked as for `POST /indexers`, except the name against the other indexers' and the tags and sync profile against those that exist. Tested whether `enable` is true or not. Nothing outlives the test: no session is kept and no back-off started (`disabledUntil` is null), and a captcha at the site's login is told in `reason` (`captcha` is null): only a saved indexer can answer one (save it with `forceSave`, then `POST /indexers/{id}/captcha`). Takes as long as the site does, up to the search deadline.",
        errors: [
            (400, "The body is not an indexer, or a value is not one the indexer takes; the detail names it."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
        ],
    },
    route! {
        "GET" "/indexers/{id}/captcha" => get_captcha -> indexers::CaptchaCheck,
        id: "getIndexerCaptcha", tag: "indexers", public: false,
        summary: "The captcha waiting for an answer.",
        description: "For an indexer whose login can show a captcha (a definition's, or LostFilm's): the captcha its last login met (a search, a grab or a test, which then failed) or the last `POST /indexers/{id}/captcha` fetched, until it is answered or replaced; null when none waits. Nothing is asked of the site.",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        errors: [(400, "The indexer's login shows no captcha (a Torznab or Newznab feed, a definition without one, a tracker written in code other than LostFilm), or the indexer cannot be used."), (404, "No indexer has this id.")],
    },
    route! {
        "POST" "/indexers/{id}/captcha" => fetch_captcha -> indexers::CaptchaCheck,
        id: "fetchIndexerCaptcha", tag: "indexers", public: false,
        summary: "Fetch the site's login page and its captcha now.",
        description: "Asks the site for its login page and the captcha image it shows, and keeps both in the indexer's session in place of any captcha kept before; the indexer's cookies stay as they were. The next login (`POST /indexers/{id}/captcha/answer`, or a search when the session ends) submits that page with the answer, without asking for the page again. Null when the page shows no captcha this time: the next login then submits it as it is. Sent even while the indexer is in back-off, and changes no back-off. Use it when an indexer is added (dredgr saves a definition's indexer without logging in) or when the captcha shown is unreadable.",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        errors: [(400, "The indexer's login shows no captcha (a Torznab or Newznab feed, a definition without one, a tracker written in code other than LostFilm), or the indexer cannot be used."), (404, "No indexer has this id."), (502, "The site did not give the login page or the image; the detail says why.")],
    },
    route! {
        "POST" "/indexers/{id}/captcha/answer" => answer_captcha(indexers::CaptchaAnswer) -> indexers::IndexerTest,
        id: "answerIndexerCaptcha", tag: "indexers", public: false,
        summary: "Answer the captcha and log in with it.",
        description: "Takes the answer to the captcha waiting under `captchaId`, then tests the indexer at once as `POST /indexers/{id}/test` does: the test's login submits the kept login page with the answer, and the session it gets is the indexer's from then on (kept and saved, so its searches need no new login until the site ends the session). The answer is the test's; when the site refused the answer, the test failed and, if the site showed a new captcha, it is in `captcha`.",
        params: [("id", u32, "The indexer's id, as in its feed's URL (`/{id}/api`).")],
        errors: [
            (400, "The body is not an answer, the answer is empty, or the indexer's login shows no captcha."),
            (404, "No indexer has this id."),
            (409, "The captcha `captchaId` names waits no more: another login met a new one, or it was answered. Nothing was sent; the detail says what to do."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
        ],
    },
    route! {
        "GET" "/search" => search -> search::Search,
        id: "search", tag: "search", public: false,
        events: "Sent when the request's `Accept` names `text/event-stream`: first one `start` event naming every indexer searched (its data a `SearchStart`), then one `indexer` event per indexer as its part is there (its data a `SearchIndexer`, as JSON on one line), then one `end` event (its data a `SearchEnd`), then the stream closes.",
        summary: "Search many indexers at once, each part sent as it is there.",
        description: "Searches every indexer named (every one switched on when none is) at once, each as an app's feed request would search it: an indexer in back-off or at its query limit is not asked, identical searches share one request to the site, and every query let through counts against the indexer's limit. Each indexer's part (its releases, or why it has none) is sent the moment it is there, in the order they come: with `Accept: text/event-stream` as server-sent events, otherwise as one JSON object written as the parts come. The whole search ends at dredgr's deadline (`deadlineSeconds`); an indexer that has not answered by then is listed as `timedOut`. Every indexer searched is listed, also when it failed or was skipped.",
        query: [
            ("query", String, "The search term. Left out: the indexers' latest releases (as an app's RSS sync asks)."),
            ("type", search::SearchMode, "What the search looks for. Left out: `search`. A parameter below that the type does not take is refused."),
            ("indexerIds", String, "Indexer ids, separated by commas or one per parameter; `-1` names every usenet indexer switched on, `-2` every torrent one. Left out: every indexer switched on. An indexer switched off is searched only when named, and listed as `disabled`."),
            ("categories", String, "Category ids, separated by commas or one per parameter, sent to each indexer as an app's `cat` is."),
            ("limit", u32, "Releases each indexer is asked for, where the site takes it."),
            ("offset", String, "Releases each indexer skips, where the site pages: one number for every indexer, or an indexer's id, a colon and the number, separated by commas (`3:100,7:50`, each part's `nextOffset`), the two mixed (the number for every indexer not named). An indexer that does not page answers a page past the first empty, without asking its site."),
            ("imdbId", String, "IMDb id (`tt0133093`). Only with type=tvsearch or movie."),
            ("tmdbId", String, "TMDb id. Only with type=tvsearch or movie."),
            ("tvdbId", String, "TheTVDB id. Only with type=tvsearch."),
            ("tvMazeId", String, "TVmaze id. Only with type=tvsearch."),
            ("traktId", String, "Trakt id. Only with type=tvsearch or movie."),
            ("doubanId", String, "Douban id. Only with type=tvsearch or movie."),
            ("rId", String, "TVRage id. Only with type=tvsearch."),
            ("season", String, "Season. Only with type=tvsearch."),
            ("episode", String, "Episode. Only with type=tvsearch."),
            ("year", String, "Year. Only with type=tvsearch, movie, music or book."),
            ("genre", String, "Genre. Only with type=tvsearch, movie, music or book."),
            ("artist", String, "Artist. Only with type=music."),
            ("album", String, "Album. Only with type=music."),
            ("label", String, "Record label. Only with type=music."),
            ("track", String, "Track. Only with type=music."),
            ("author", String, "Author. Only with type=book."),
            ("title", String, "Book title. Only with type=book."),
            ("publisher", String, "Publisher. Only with type=book."),
        ],
        errors: [(400, "A parameter is not one the search takes, or a value is not one it takes (an unknown type, a parameter the type does not take, an id or category that is not a number, an id no indexer has); the detail names it.")],
    },
    route! {
        "GET" "/history" => list_history -> history::History,
        id: "listHistory", tag: "history", public: false,
        summary: "What the indexers were asked, newest first.",
        description: "Every query and grab that counts against an indexer's limits, as it ended: who asked, what, what came of it, how long it took, and for a query that found nothing the site's last answer (to tell a true \"nothing found\" from a login page or a changed layout). Entries are kept for `historyDays` (30 by default), and go with their indexer. Newest first, `limit` at a time: `next` asks for the older page, `prev` for the newer one, and `total` says how many match.",
        query: [
            ("indexerIds", String, "Indexer ids, separated by commas or one per parameter. Left out: every indexer."),
            ("events", String, "`query`, `rss`, `grab`, separated by commas or one per parameter. Left out: every one."),
            ("successful", bool, "Only the entries that worked (`true`) or failed (`false`). Left out: both."),
            ("source", String, "Only the entries of these sources (`Sonarr`: as `source` gives them, by case), separated by commas or one per parameter; an empty one (`source=`) the entries that had none. Left out: every source."),
            ("before", i64, "Only the entries older than this id, newest first: the `next` of the page before."),
            ("after", i64, "Only the entries newer than this id, the `limit` just after it (not the newest), newest first: the `prev` of the page after. Not with `before`."),
            ("limit", u32, "Entries in the answer, 1 to 1000; 100 when left out."),
        ],
        errors: [
            (400, "A parameter's value is not one it takes; the detail names it."),
            (503, "dredgr's store has stopped: the history cannot be read."),
        ],
    },
    route! {
        "GET" "/stats" => stats -> stats::Stats,
        id: "getStats", tag: "history", public: false,
        summary: "The history summed by indexer and by app.",
        description: "For each indexer and each app (the history's `source`: the product name of the request's `User-Agent`), its queries, RSS searches and grabs: how many, how many failed, and the mean and 95th percentile time of those that worked. Summed from the history (`GET /history`), so over at most the `historyDays` kept, and only entries of indexers still there.",
        query: [
            ("since", String, "Only the entries that ended at or after this time (RFC 3339, `2026-11-16T00:00:00Z`). Left out: every entry kept."),
            ("until", String, "Only the entries that ended before this time (RFC 3339). Left out: now."),
            ("indexerIds", String, "Indexer ids, separated by commas or one per parameter. Left out: every indexer."),
        ],
        errors: [
            (400, "A parameter's value is not one it takes, or `since` is not before `until`; the detail names it."),
            (503, "dredgr's store has stopped: the history cannot be read."),
        ],
    },
    route! {
        "GET" "/metrics" => metrics -> stats::MetricsText,
        id: "getMetrics", tag: "system", public: false,
        summary: "Metrics for Prometheus, in its text format.",
        description: "Since dredgr started, per indexer: its queries, RSS searches and grabs (those that count against its limits, as the history keeps them) by outcome, with a histogram of their times; and at the time of the scrape whether it is switched on, the seconds left in its back-off and whether it is failing. Then the HTTP requests served, memory (resident, the allocator's bytes in use and free) and the start time. A scraper sends the API key as the `apikey` query parameter (Prometheus: `params: { apikey: [...] }`) or in the `X-Api-Key` header.",
        errors: [],
    },
    route! {
        "GET" "/events" => events -> events::Events,
        id: "watchEvents", tag: "system", public: false,
        summary: "What changes, as it changes (server-sent events).",
        description: "A stream that stays open and says what changed, so a client reads a list again only when it changed instead of asking every few seconds: `changed` names the lists (`indexers` also when an indexer's status changes, `health` also when an issue comes or goes with time, `history` when a query or grab is recorded), at once and then at most once a second, many changes in one event. `sync` gives each sync of an app as it ends; with `log`, every line of the log as it is written. Events are not kept for a client that is not connected: `ready`, sent first and again when a slow client missed some, means read again what is shown. The stream ends when dredgr starts again (a restore); connect again then.",
        query: [
            ("log", crate::log::Level, "Follow the log too: each line written at this level or a more severe one, as a `log` event. Left out: no lines (the `logLevel` setting says what is written at all)."),
        ],
        errors: [
            (400, "`log` is not a level; the detail says so."),
        ],
    },
    route! {
        "GET" "/logs" => list_logs -> logs::Logs,
        id: "listLogs", tag: "system", public: false,
        summary: "dredgr's log, newest first.",
        description: "The entries of the log as written to its file (`logFile` in `GET /system/status`) and to stdout: what failed, what changed and, at `debug`, every request, query and grab (the `logLevel` setting says how much is written). Read from the file and the 4 older ones kept (about 5 MiB in all), so what the process wrote to stdout only (the file could not be written) is not here. Newest first, `limit` at a time; `next` asks for the page after, and goes on where this page ended however many entries were written meanwhile.",
        query: [
            ("level", crate::log::Level, "The least severe level wanted: `error` only errors, `warn` warnings and errors, `info` also what changed. Left out: every entry."),
            ("before", String, "Only the entries older than where a page ended: its `next`."),
            ("limit", u32, "Entries in the answer, 1 to 1000; 100 when left out."),
        ],
        errors: [
            (400, "A parameter's value is not one it takes; the detail names it."),
            (500, "The log files could not be read; the detail says why."),
        ],
    },
    route! {
        "GET" "/tags" => list_tags -> Vec<tags::Tag>,
        id: "listTags", tag: "tags", public: false,
        summary: "Every tag, with what holds it.",
        description: "The tags, by id, each with the indexers, the apps and the proxies that hold it. A tag binds what holds it: an app with tags gets the indexers that share one of them; an indexer reaches its site through the proxy of lowest id that shares one with it.",
        errors: [(503, "dredgr's store has stopped.")],
    },
    route! {
        "GET" "/tags/{id}" => get_tag -> tags::Tag,
        id: "getTag", tag: "tags", public: false,
        summary: "One tag, with what holds it.",
        description: "The tag `id` and the indexers, apps and proxies that hold it.",
        params: [("id", u32, "The tag's id.")],
        errors: [(404, "No tag has this id."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "POST" "/tags" => create_tag(tags::TagInput) -> tags::Tag, 201,
        id: "createTag", tag: "tags", public: false,
        summary: "Add a tag, or find the one with this label.",
        description: "Saves a tag of this label, in lower case, and answers with it; when a tag has the label already (in any letter case), answers with that one and adds none. A tag's id is never given again, even after it is deleted.",
        errors: [
            (400, "The body is not a tag, or the label is empty or holds something but letters, digits and `-`."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "PUT" "/tags/{id}" => update_tag(tags::TagInput) -> tags::Tag,
        id: "updateTag", tag: "tags", public: false,
        summary: "Rename a tag.",
        description: "Gives the tag `id` the label, in lower case. What holds the tag keeps holding it.",
        params: [("id", u32, "The tag's id.")],
        errors: [
            (400, "The body is not a tag, or the label is empty or holds something but letters, digits and `-`."),
            (404, "No tag has this id."),
            (409, "Another tag has this label."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "DELETE" "/tags/{id}" => delete_tag -> NoContent, 204,
        id: "deleteTag", tag: "tags", public: false,
        summary: "Delete a tag nothing holds.",
        description: "Deletes the tag; its id is never given again. A tag an indexer, an app or a proxy holds is not deleted: take it off them first (the detail names them).",
        params: [("id", u32, "The tag's id.")],
        errors: [
            (404, "No tag has this id."),
            (409, "An indexer, an app or a proxy holds the tag."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "GET" "/proxies" => list_proxies -> Vec<proxies::Proxy>,
        id: "listProxies", tag: "proxies", public: false,
        summary: "Every proxy, with the indexers it carries.",
        description: "The proxies, by id. An indexer reaches its site (searches, logins, grabs, caps) through the proxy of lowest id that shares a tag with it, or, for the config file's indexers, that the file names it under; a proxy without tags carries nothing. A FlareSolverr is one of them, bound the same way: an indexer it carries has no proxy of its own, and its requests a site's bot check stops are solved by it. Passwords are never shown.",
        errors: [],
    },
    route! {
        "GET" "/proxies/{id}" => get_proxy -> proxies::Proxy,
        id: "getProxy", tag: "proxies", public: false,
        summary: "One proxy.",
        description: "The proxy `id` and the indexers it carries. Its password is never shown.",
        params: [("id", u32, "The proxy's id.")],
        errors: [(404, "No proxy has this id.")],
    },
    route! {
        "POST" "/proxies" => create_proxy(proxies::ProxyInput) -> proxies::Proxy, 201,
        id: "createProxy", tag: "proxies", public: false,
        summary: "Add a proxy.",
        description: "Saves a new proxy; its id is given by dredgr and never given again. It is tested first, as `POST /proxies/{id}/test` does, on the indexers it would carry, and not saved when the test fails (the detail says why), unless `forceSave` is true. The indexers sharing one of its tags, unless a proxy of lower id shares one too, reach their sites through it from their next request on (they keep their back-off, session and limits; their definitions are compiled again).",
        query: [("forceSave", bool, "Save the proxy even when its test fails. Left out: false.")],
        errors: [
            (400, "The body is not a proxy, a value is not one the proxy takes, a tag does not exist, or the proxy's test failed; the detail names it."),
            (409, "Another proxy has this name."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "PUT" "/proxies/{id}" => update_proxy(proxies::ProxyInput) -> proxies::Proxy,
        id: "updateProxy", tag: "proxies", public: false,
        summary: "Change a proxy.",
        description: "Saves the proxy as the body gives it: values left out take their default, except the password, which is kept unless given. Unless the body changes nothing, it is tested first and not saved when the test fails, unless `forceSave` is true, as for `POST /proxies`. The indexers whose proxy this changes go the new way from their next request on.",
        params: [("id", u32, "The proxy's id.")],
        query: [("forceSave", bool, "Save the proxy even when its test fails. Left out: false.")],
        errors: [
            (400, "The body is not a proxy, a value is not one the proxy takes, a tag does not exist, or the proxy's test failed; the detail names it."),
            (404, "No proxy has this id."),
            (409, "Another proxy has this name, the config file lists the proxy, or the proxy was changed by another request during the test (send the change again)."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "POST" "/proxies/{id}/test" => test_proxy -> proxies::ProxyTest,
        id: "testProxy", tag: "proxies", public: false,
        summary: "Test a proxy now.",
        description: "Reaches, through the proxy, the site of each enabled indexer it carries, all at once, each within the connect limit (10 s): a tunnel to the site opened (TLS spoken with the site through it for HTTPS), without a request; a plain site through an HTTP proxy, which has no tunnel, is asked `HEAD` of the indexer's address through it. A proxy that carries no enabled indexer is tried alone: a connection to it (and SOCKS5's greeting with the credentials). A FlareSolverr is asked `sessions.list` through its API, within 10 s (or its timeout, if shorter), the way its calls go: no page is opened, so no site is asked. The answer says whether it works, also when it does not (`ok` false, the reason, the outcome per site). No third party is asked. Nothing is recorded for the indexers; what it found of the proxy itself is in its `status` and the health check `proxiesFailing`.",
        params: [("id", u32, "The proxy's id.")],
        errors: [(404, "No proxy has this id.")],
    },
    route! {
        "DELETE" "/proxies/{id}" => delete_proxy -> NoContent, 204,
        id: "deleteProxy", tag: "proxies", public: false,
        summary: "Delete a proxy.",
        description: "Forgets the proxy; its id is never given again. The indexers it carried reach their sites through the next proxy they share a tag with, or straight, from their next request on.",
        params: [("id", u32, "The proxy's id.")],
        errors: [
            (404, "No proxy has this id."),
            (409, "The config file lists the proxy."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "GET" "/apps" => list_apps -> Vec<apps::App>,
        id: "listApps", tag: "apps", public: false,
        summary: "The apps dredgr keeps in step with its indexers.",
        description: "Every app (Sonarr, Radarr), by id. Their API keys are never shown.",
        errors: [(503, "dredgr's store has stopped.")],
    },
    route! {
        "GET" "/apps/{id}" => get_app -> apps::App,
        id: "getApp", tag: "apps", public: false,
        summary: "One app.",
        description: "The app `id`. Its API key is never shown.",
        params: [("id", u32, "The app's id.")],
        errors: [(404, "No app has this id."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "POST" "/apps" => create_app(apps::AppInput) -> apps::App, 201,
        id: "createApp", tag: "apps", public: false,
        summary: "Add an app.",
        description: "Saves a new app; its id is given by dredgr and never given again. Values left out take the defaults for the kind of app. Unless its sync level is `disabled`, the app is tested first, as `POST /apps/{id}/test` does, and not saved when the test fails (the detail says why), unless `forceSave` is true. Once saved, dredgr syncs it in the background (`POST /apps/{id}/sync`; dredgr's log says what was written). The answer is the app as `GET /apps/{id}` shows it.",
        query: [("forceSave", bool, "Save the app even when its test fails. Left out: false.")],
        errors: [
            (400, "The body is not an app, a value is not one the app takes, or the app's test failed; the detail names it."),
            (409, "Another app has this name."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "PUT" "/apps/{id}" => update_app(apps::AppInput) -> apps::App,
        id: "updateApp", tag: "apps", public: false,
        summary: "Change an app.",
        description: "Saves the app as the body gives it: values left out take their default, except the API key, which is kept unless given. Unless its sync level is `disabled`, the app is tested first and not saved when the test fails, unless `forceSave` is true; once saved, it is synced in the background, as for `POST /apps`.",
        params: [("id", u32, "The app's id.")],
        query: [("forceSave", bool, "Save the app even when its test fails. Left out: false.")],
        errors: [
            (400, "The body is not an app, a value is not one the app takes, or the app's test failed; the detail names it."),
            (404, "No app has this id."),
            (409, "Another app has this name, or the app was changed by another request during the test (send the change again)."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "DELETE" "/apps/{id}" => delete_app -> NoContent, 204,
        id: "deleteApp", tag: "apps", public: false,
        summary: "Delete an app.",
        description: "Forgets the app. The indexer entries dredgr made in it stay there; delete them in the app if they should go.",
        params: [("id", u32, "The app's id.")],
        errors: [(404, "No app has this id."), (503, "dredgr's store has stopped: nothing can be changed.")],
    },
    route! {
        "POST" "/apptests" => test_apps -> Vec<apps::AppTested>,
        id: "testApps", tag: "apps", public: false,
        summary: "Test every app now, all at once.",
        description: "Tests each app as `POST /apps/{id}/test` does, all at the same time; the answer lists every app with its outcome, by id, also those that do not work (200 all the same). Each outcome counts for the app's `status`: a failure puts it in back-off, a pass ends it (and runs a sync it missed meanwhile). Nothing is written into the apps.",
        errors: [(503, "dredgr's store has stopped.")],
    },
    route! {
        "POST" "/apps/{id}/test" => test_app -> apps::AppTest,
        id: "testApp", tag: "apps", public: false,
        summary: "Test an app now.",
        description: "Asks the app its version and has it test an indexer entry at dredgr's test feed (`{dredgrUrl}/0/api`): the answer says whether the app works with dredgr, also when it does not (`ok` false and the reason: the app cannot be reached, refuses the key, is not Sonarr or Radarr 3 or later, or cannot reach dredgr at `dredgrUrl`). Nothing is written into the app. Sent also while the app is in back-off; the outcome counts for its `status` (a pass ends the back-off and runs a sync it missed meanwhile).",
        params: [("id", u32, "The app's id.")],
        errors: [(404, "No app has this id."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "POST" "/apps/{id}/sync" => sync_app -> apps::SyncReport,
        id: "syncApp", tag: "apps", public: false,
        summary: "Sync an app now.",
        description: "Brings the app's indexer entries in line with dredgr's indexers at the app's sync level: adds an entry for each indexer the app should have (by its sync categories and tags), deletes dredgr's entries it should not, and at `fullSync` writes dredgr's values into dredgr's entries that differ. Entries dredgr did not make are never touched, but those at dredgr's feed URL, which dredgr adopts. Takes as long as the app does: the app tests each entry it is sent by searching dredgr. An entry the app refuses because its own test failed is saved anyway and named in `warnings`. Sent also while the app is in back-off (the automatic syncs wait); the outcome counts for its `status`.",
        params: [("id", u32, "The app's id.")],
        errors: [
            (404, "No app has this id."),
            (502, "The app could not be reached, refused dredgr's key for it, or is not Sonarr or Radarr 3 or later: nothing was written."),
            (503, "dredgr's store has stopped."),
        ],
    },
    route! {
        "GET" "/sync/targets" => sync_targets -> apps::SyncTargets,
        id: "syncTargets", tag: "apps", public: false,
        summary: "Where each indexer goes: the apps a sync sends it to.",
        description: "For every indexer, the apps whose sync gives it an entry that searches, by the sync's own rules: the app's sync level is not `disabled`, the indexer is enabled, it shares one of the app's tags (an app without tags takes every indexer), and it has one of the app's sync categories (Sonarr's anime categories count too). An indexer goes to no app when none of these holds; a disabled indexer's entries stay in the apps with their searches off. No site is asked: while an app syncs, an enabled indexer whose categories cannot be known now (a Generic site whose caps were not read since dredgr started, a definition that cannot be used) is left out. The apps' own entries that dredgr did not make are not counted.",
        errors: [(503, "dredgr's store has stopped.")],
    },
    route! {
        "GET" "/syncprofiles" => list_sync_profiles -> Vec<apps::SyncProfile>,
        id: "listSyncProfiles", tag: "sync profiles", public: false,
        summary: "Every sync profile, with the indexers that hold it.",
        description: "The sync profiles, by id. Profile 1 is the default: an indexer has it unless it names another.",
        errors: [(503, "dredgr's store has stopped.")],
    },
    route! {
        "GET" "/syncprofiles/{id}" => get_sync_profile -> apps::SyncProfile,
        id: "getSyncProfile", tag: "sync profiles", public: false,
        summary: "One sync profile.",
        description: "The sync profile `id` and the indexers that hold it.",
        params: [("id", u32, "The profile's id.")],
        errors: [(404, "No sync profile has this id."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "POST" "/syncprofiles" => create_sync_profile(apps::SyncProfileInput) -> apps::SyncProfile, 201,
        id: "createSyncProfile", tag: "sync profiles", public: false,
        summary: "Add a sync profile.",
        description: "Saves a new sync profile; its id is never given again. Values left out take the default profile's first values (every search on, one seeder).",
        errors: [
            (400, "The body is not a sync profile, or a value is not one it takes; the detail names it."),
            (409, "Another sync profile has this name."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "PUT" "/syncprofiles/{id}" => update_sync_profile(apps::SyncProfileInput) -> apps::SyncProfile,
        id: "updateSyncProfile", tag: "sync profiles", public: false,
        summary: "Change a sync profile.",
        description: "Saves the profile as the body gives it (values left out take their default). The indexers holding it keep it; every app not disabled is then synced in the background.",
        params: [("id", u32, "The profile's id.")],
        errors: [
            (400, "The body is not a sync profile, or a value is not one it takes; the detail names it."),
            (404, "No sync profile has this id."),
            (409, "Another sync profile has this name."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "DELETE" "/syncprofiles/{id}" => delete_sync_profile -> NoContent, 204,
        id: "deleteSyncProfile", tag: "sync profiles", public: false,
        summary: "Delete a sync profile no indexer holds.",
        description: "Deletes the profile; its id is never given again. The default profile (1) is never deleted, and a profile an indexer holds is not: give the indexers another first (the detail names them).",
        params: [("id", u32, "The profile's id.")],
        errors: [
            (404, "No sync profile has this id."),
            (409, "It is the default profile, or an indexer holds it."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "GET" "/webhooks" => list_webhooks -> Vec<webhooks::Webhook>,
        id: "listWebhooks", tag: "webhooks", public: false,
        summary: "The webhooks dredgr sends its health events to.",
        description: "Every webhook, by id. Their passwords are never shown.",
        errors: [(503, "dredgr's store has stopped.")],
    },
    route! {
        "POST" "/webhooks" => create_webhook(webhooks::WebhookInput) -> webhooks::Webhook, 201,
        id: "createWebhook", tag: "webhooks", public: false,
        summary: "Add a webhook.",
        description: "Saves a new webhook; its id is given by dredgr and never given again. It is sent a `Test` event first and not saved when that fails (no answer of 2xx; the detail says why), unless `forceSave` is true. When no other webhook wanted health events, the issues standing are sent to it at the next look (every 15 seconds, after the first 15 minutes of a start).",
        query: [("forceSave", bool, "Save the webhook even when its test fails. Left out: false.")],
        errors: [
            (400, "The body is not a webhook, a value is not one it takes, or its test failed; the detail names it."),
            (409, "Another webhook has this name."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "GET" "/webhooks/{id}" => get_webhook -> webhooks::Webhook,
        id: "getWebhook", tag: "webhooks", public: false,
        summary: "One webhook.",
        description: "The webhook `id`. Its password is never shown.",
        params: [("id", u32, "The webhook's id.")],
        errors: [(404, "No webhook has this id."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "PUT" "/webhooks/{id}" => update_webhook(webhooks::WebhookInput) -> webhooks::Webhook,
        id: "updateWebhook", tag: "webhooks", public: false,
        summary: "Change a webhook.",
        description: "Saves the webhook as the body gives it: values left out take their default, except the password, which is kept unless given. It is sent a `Test` event first and not saved when that fails, unless `forceSave` is true.",
        params: [("id", u32, "The webhook's id.")],
        query: [("forceSave", bool, "Save the webhook even when its test fails. Left out: false.")],
        errors: [
            (400, "The body is not a webhook, a value is not one it takes, or its test failed; the detail names it."),
            (404, "No webhook has this id."),
            (409, "Another webhook has this name."),
            (413, "The body is too large."),
            (415, "The body is not sent as JSON."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
    route! {
        "POST" "/webhooks/{id}/test" => test_webhook -> webhooks::WebhookTest,
        id: "testWebhook", tag: "webhooks", public: false,
        summary: "Test a webhook now.",
        description: "Sends the webhook a `Test` event (`{\"applicationUrl\": \"\", \"eventType\": \"Test\", \"instanceName\": \"dredgr\"}`); the answer says whether the receiver took it, also when it did not (200 all the same).",
        params: [("id", u32, "The webhook's id.")],
        errors: [(404, "No webhook has this id."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "DELETE" "/webhooks/{id}" => delete_webhook -> NoContent, 204,
        id: "deleteWebhook", tag: "webhooks", public: false,
        summary: "Delete a webhook.",
        description: "Forgets the webhook; its id is never given again.",
        params: [("id", u32, "The webhook's id.")],
        errors: [(404, "No webhook has this id."), (503, "dredgr's store has stopped: nothing can be changed.")],
    },
    route! {
        "GET" "/backup" => get_backup -> backup::BackupFile,
        id: "getBackup", tag: "system", public: false,
        summary: "A backup of dredgr: everything a restore needs, as a zip archive.",
        description: "Made now: a consistent copy of the store (indexers with their credentials, apps, tags, sync profiles, proxies, the settings set through the API, sessions, back-off, history, the limits' counts), with what was waiting to be stored; the download-link key, so the links the apps hold work after a restore; the config file; the custom definitions and the downloaded definitions the indexers run on (one its source has dropped since is in no later download). Sent as it is read, with its length; while the store is copied (a second or so for a large history) changes through the API wait. The archive holds every credential dredgr holds: keep it as safe as the data directory. `POST /restore` takes it back.",
        headers: [("Content-Disposition", "`attachment; filename=\"dredgr_backup_v<version>_<UTC date>_<UTC time>.zip\"`: the name a scheduled backup made then would have.")],
        errors: [(500, "The backup could not be made (the data directory could not be read or written); the detail says why."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "GET" "/backups" => list_backups -> Vec<backup::ScheduledBackup>,
        id: "listBackups", tag: "system", public: false,
        summary: "The backups dredgr made on its schedule, newest first.",
        description: "Every `backupIntervalDays` days dredgr writes a backup, the archive `GET /backup` sends, to the folder in use (`backupFolderInUse` in `GET /settings`) and removes those older than `backupRetentionDays`, the newest always kept. These are the backups in that folder now, read from their names (other files there are not listed, nor one still being written); the folder absent: none. One is sent by `GET /backups/{name}`.",
        errors: [(500, "The folder could not be read; the detail says why.")],
    },
    route! {
        "GET" "/backups/{name}" => get_scheduled_backup -> backup::BackupFile,
        id: "getScheduledBackup", tag: "system", public: false,
        summary: "A backup dredgr made on its schedule, as it was written.",
        description: "The file, as `GET /backups` lists it: a backup as `GET /backup` sends one, made when its name says. `POST /restore` takes it. It holds every credential dredgr held then.",
        params: [("name", String, "The backup's file name, as `GET /backups` gives it.")],
        headers: [("Content-Disposition", "`attachment; filename=\"<name>\"`.")],
        errors: [(404, "No backup in the folder in use has this name."), (500, "The folder or the file could not be read; the detail says why.")],
    },
    route! {
        "POST" "/backups" => make_backup -> backup::ScheduledBackup, 201,
        id: "makeBackup", tag: "system", public: false,
        summary: "Make a backup now, into the backups' folder.",
        description: "Writes a backup, the archive `GET /backup` sends, to the folder in use as the schedule does, also when none is due or the schedule is off (`backupIntervalDays` 0), and answers it as `GET /backups` lists it. It counts as the schedule's last backup (the next is due an interval after it); with the schedule on, the backups past their retention are then removed, the newest kept. One made in the same second as another replaces it. It works: the health check `backupFailing` ends.",
        errors: [(500, "The backup could not be made or written (the folder cannot be made or written, the disk is full); the detail says why, and the health check `backupFailing` reports it."), (503, "dredgr's store has stopped.")],
    },
    route! {
        "GET" "/backups/schedule" => backup_schedule -> backup::BackupSchedule,
        id: "getBackupSchedule", tag: "system", public: false,
        summary: "The backups' schedule and how its last run went.",
        description: "The settings that make it (`backupIntervalDays`, `backupRetentionDays`, the folder in use), the newest backup, when dredgr last checked (once an hour, first at start) and why that failed, and when the next backup is due.",
        errors: [],
    },
    route! {
        "DELETE" "/backups/{name}" => delete_scheduled_backup -> NoContent, 204,
        id: "deleteScheduledBackup", tag: "system", public: false,
        summary: "Delete a backup in the backups' folder.",
        description: "Removes the file `GET /backups` lists under this name; only such a name is taken, never a path, and no other file in the folder is touched.",
        params: [("name", String, "The backup's file name, as `GET /backups` gives it.")],
        errors: [(404, "No backup in the folder in use has this name."), (500, "The file could not be removed; the detail says why.")],
    },
    route! {
        "POST" "/backups/{name}/restore" => restore_scheduled_backup -> backup::Restarting,
        id: "restoreScheduledBackup", tag: "system", public: false,
        summary: "Make dredgr what a backup in the backups' folder holds, then start again.",
        description: "As `POST /restore` with the file `GET /backups/{name}` sends as the body: checked first, staged, and dredgr starts again with it once this answer is sent; nothing is changed when it is refused.",
        params: [("name", String, "The backup's file name, as `GET /backups` gives it.")],
        errors: [
            (400, "The file is not a dredgr backup, or one this dredgr cannot take; the detail says why. Nothing was changed."),
            (404, "No backup in the folder in use has this name."),
            (409, "dredgr would not start with this backup and the config file as they are; the detail says why. Nothing was changed."),
            (413, "The file, or what its files unpack to, is larger than a restore through the API reads: restore from the command line."),
            (500, "The folder could not be read or the data directory written; the detail says why. Nothing was changed."),
            (503, "dredgr's store has stopped."),
        ],
    },
    route! {
        "POST" "/restore" => restore -> backup::Restarting,
        id: "restoreBackup", tag: "system", public: false,
        raw: ("application/zip", crate::backup::BODY_LIMIT),
        summary: "Make dredgr what a backup holds, then start again.",
        description: "The body is a backup `GET /backup` made, by this dredgr or another (another data directory too: the definitions' paths are moved to this one's). It is checked first: its store must be dredgr's, undamaged and not from a newer dredgr (an older one is migrated), and dredgr must be able to start with it and the config file as it is now (the file's indexers and proxies against the backup's, an API key from the file or the backup). Then, once this answer is sent, dredgr starts again (the same process, the same arguments) and takes it: the store, the download-link key and the custom definitions replaced, the downloaded definitions the backup's indexers run on put back where missing. The replaced files are kept beside, named `*.before-restore-<time>`, until the next restore. The config file is never written: the file's settings stay over the backup's, and the file's indexers replace the backup's file indexers, as at every start; the answer says whether the backup's copy of the file differs. Changes through the API wait from the check to the new start. The API key in use after is the config file's, else the backup's. From the command line, with dredgr stopped: `dredgr restore <backup.zip> --config <file>`.",
        errors: [
            (400, "The body is not a dredgr backup, or one this dredgr cannot take (its store is damaged, not dredgr's or from a newer dredgr); the detail says why. Nothing was changed."),
            (409, "dredgr would not start with this backup and the config file as they are (the file's indexers clash with the backup's, no API key, the file names another data directory or does not load); the detail says why. Nothing was changed."),
            (413, "The body, or what its files unpack to, is larger than the route takes: restore from the command line."),
            (500, "The data directory could not be written; the detail says why. Nothing was changed."),
            (503, "dredgr's store has stopped."),
        ],
    },
    route! {
        "POST" "/import" => import_backup -> import::ImportReport,
        id: "importProwlarrBackup", tag: "import", public: false,
        raw: ("application/zip", import::BODY_LIMIT),
        summary: "Make dredgr what a Prowlarr backup holds.",
        description: "The body is a backup Prowlarr made (System, Backup: the zip itself, as the file's bytes). Into a dredgr without indexers, apps, tags or sync profiles of its own, it writes Prowlarr's indexers, apps (with the indexer entries Prowlarr made in them, adopted at their first sync), tags, sync profiles, the last day's queries and grabs (counted against the indexers' limits), settings and the key of Prowlarr's download links (so the links the apps still hold from Prowlarr are served, given the API key as Prowlarr took them), every one with Prowlarr's id, in one go or not at all; then serves them at once. The deadline and certificate validation are in use at once; the address, the URL base and Prowlarr's API key from dredgr's next start (until then the key in use stays). What is not imported, or imported with a difference, is in the answer's notes. When indexers of the backup run on definitions dredgr does not have yet (none downloaded so far, or older ones), the definitions sources (`definitionsUrl`) are asked first, through the global proxy and under the certificate validation the import brings; with no source set, those indexers are not imported and the notes say so. No app is synced by the import: each is at its next scheduled sync, or `POST /apps/{id}/sync`. From the command line, with dredgr stopped: `dredgr import <backup.zip> --config <file>`.",
        errors: [
            (400, "The backup could not be read (not a Prowlarr backup, or from a Prowlarr on Postgres); the detail says why."),
            (409, "dredgr already holds indexers, apps, tags or sync profiles (the detail names them): nothing was imported."),
            (413, "The body is larger than the import takes."),
            (502, "Indexers of the backup lack their definitions and downloading them from a definitions source failed (the detail names them and the reason): nothing was imported. Import again once the source answers, or set `definitionsUrl` to \"\" to import without them."),
            (503, "dredgr's store has stopped: nothing can be changed."),
        ],
    },
];

api_object! {
    /// An error, as RFC 9457 problem details (`application/problem+json`).
    pub struct Problem {
        /// A URI naming the kind of problem: `about:blank` when the HTTP status says it all, else
        /// one of dredgr's problem types (`x-problemTypes`): `https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-`
        /// and the type's name. A client tells the kinds apart by this, never by the words.
        pub r#type: String,
        /// A short summary of the kind of problem (for `about:blank`, the status's reason phrase).
        pub title: String,
        /// The HTTP status code of the answer.
        pub status: u16,
        /// What went wrong in this case.
        pub detail: String,
        /// For `test-failed` and `captcha`: why the test failed, in the words of the site, app,
        /// proxy or webhook (secrets redacted), without dredgr's advice around it; null otherwise.
        pub reason: Option<String>,
        /// For `too-many-logins`: the seconds to wait, as the header `Retry-After` says; null
        /// otherwise.
        pub retry_after: Option<u64>,
    }
}

/// The start of every problem type of dredgr's: the name follows, and the URI lands on the type's
/// words in `docs/user/api.md`.
pub const PROBLEM_TYPES: &str = "https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-";

/// A kind of problem a client acts on by itself: `type` is [`PROBLEM_TYPES`] and its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemType {
    /// A save (or change) was refused because its test failed: `?forceSave=true` saves it all the same.
    TestFailed,
    /// An indexer's save was refused because its test met a captcha at the site's login.
    Captcha,
    /// A login was refused: the username or the password is wrong.
    LoginFailed,
    /// A change signed in with a login lacked the session's CSRF token, or came from another
    /// site.
    Csrf,
    /// A login was refused unchecked: too many failed ones from the client.
    TooManyLogins,
}

impl ProblemType {
    pub const ALL: [ProblemType; 5] = [
        ProblemType::TestFailed,
        ProblemType::Captcha,
        ProblemType::LoginFailed,
        ProblemType::Csrf,
        ProblemType::TooManyLogins,
    ];

    pub fn status(self) -> StatusCode {
        match self {
            ProblemType::TestFailed | ProblemType::Captcha => StatusCode::BAD_REQUEST,
            ProblemType::LoginFailed => StatusCode::UNAUTHORIZED,
            ProblemType::Csrf => StatusCode::FORBIDDEN,
            ProblemType::TooManyLogins => StatusCode::TOO_MANY_REQUESTS,
        }
    }

    /// The name `type` ends with.
    pub fn name(self) -> &'static str {
        match self {
            ProblemType::TestFailed => "test-failed",
            ProblemType::Captcha => "captcha",
            ProblemType::LoginFailed => "login-failed",
            ProblemType::Csrf => "csrf",
            ProblemType::TooManyLogins => "too-many-logins",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ProblemType::TestFailed => "The test failed",
            ProblemType::Captcha => "The site's login asks for a captcha",
            ProblemType::LoginFailed => "The username or password is wrong",
            ProblemType::Csrf => "The change lacks the session's CSRF token",
            ProblemType::TooManyLogins => "Too many failed logins",
        }
    }

    pub fn meaning(self) -> &'static str {
        match self {
            ProblemType::TestFailed => {
                "Status 400. An indexer, app, proxy or webhook that is tested before it is saved (or changed, alone or in a bulk change) was not saved because its test failed; `reason` says why, in the words of what was tested. The values may all be right (a site down for a while): the same request with `?forceSave=true` saves it untested."
            }
            ProblemType::Captcha => {
                "Status 400. An indexer was not saved because its test met a captcha at the site's login, which only a person can answer; `reason` is the test's failure. Save it with `?forceSave=true`, then fetch the captcha (`POST /indexers/{id}/captcha`) and answer it (`POST /indexers/{id}/captcha/answer`); `captchaWaiting` in its status says one waits."
            }
            ProblemType::LoginFailed => {
                "Status 401. `POST /auth/login` was sent a username or password that is not the user's; which one is never said. Nothing else changed."
            }
            ProblemType::Csrf => {
                "Status 403. A `POST`, `PUT`, `PATCH` or `DELETE` signed in with the login's cookie (not the API key) lacked the header `X-Dredgr-Csrf` with the session's `csrf` (`GET /auth` gives it), or its `Origin` was another site's. Nothing was changed. The API key needs neither."
            }
            ProblemType::TooManyLogins => {
                "Status 429. Too many logins (or `currentPassword`s) from this client failed: 3 cost nothing, each further one makes it wait 2^(n-3) seconds, at most 5 minutes. The login was not checked. `retryAfter` and the header `Retry-After` give the seconds to wait. A good login clears the count; 15 minutes without a failure forget it. The client is the address (an IPv6 one by its /64), or the one a reverse proxy on dredgr's machine names last in `X-Forwarded-For` (else `Forwarded`)."
            }
        }
    }
}

impl Problem {
    /// A problem the HTTP status names (`type` `about:blank`).
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Problem {
        Problem {
            r#type: "about:blank".into(),
            title: status.canonical_reason().unwrap_or("Error").into(),
            status: status.as_u16(),
            detail: detail.into(),
            reason: None,
            retry_after: None,
        }
    }

    /// A problem of one of dredgr's problem types, with the test's `reason`.
    pub fn typed(kind: ProblemType, detail: impl Into<String>, reason: impl Into<String>) -> Problem {
        Problem { reason: Some(reason.into()), ..Problem::of(kind, detail) }
    }

    /// A problem of one of dredgr's problem types, with no `reason`.
    pub fn of(kind: ProblemType, detail: impl Into<String>) -> Problem {
        Problem {
            r#type: format!("{PROBLEM_TYPES}{}", kind.name()),
            title: kind.title().into(),
            status: kind.status().as_u16(),
            detail: detail.into(),
            reason: None,
            retry_after: None,
        }
    }

    fn answer(&self) -> Answer {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut r = json_answer(status, "application/problem+json", self);
        if let Some(wait) = self.retry_after {
            r.headers_mut().insert(RETRY_AFTER, HeaderValue::from(wait));
        }
        r
    }
}

fn json_answer(status: StatusCode, content_type: &'static str, body: &impl Serialize) -> Answer {
    // Serializing these types cannot fail (no maps with non-text keys, no failing `Serialize`).
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    let mut r = Response::new(Reply::whole(bytes));
    *r.status_mut() = status;
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    r
}

/// What a handler answers with on success: by default JSON text, whole.
pub trait Body {
    /// The answer with this body and a success's `status`.
    fn into_answer(self, status: u16) -> Answer;
}

/// A success's answer: `body` as JSON, whole.
pub fn json_success(status: u16, body: &impl Serialize) -> Answer {
    json_answer(StatusCode::from_u16(status).unwrap_or(StatusCode::OK), "application/json", body)
}

fn reply<T: Body>(status: u16, result: Result<T, Problem>) -> Answer {
    match result {
        Ok(_) if status == 204 => NoContent.into_answer(status),
        Ok(body) => body.into_answer(status),
        Err(p) => p.answer(),
    }
}

/// The answer of a route that sends no body (204).
pub struct NoContent;

impl Body for NoContent {
    fn into_answer(self, _: u16) -> Answer {
        let mut r = Response::new(Reply::whole(Bytes::new()));
        *r.status_mut() = StatusCode::NO_CONTENT;
        r
    }
}

impl Schema for NoContent {
    fn schema(_: &mut Components) -> Value {
        Value::Null
    }
}

impl<T: Serialize> Body for Vec<T> {
    fn into_answer(self, status: u16) -> Answer {
        json_success(status, &self)
    }
}

/// `path`'s parameters if it is a path of `pattern` (`/indexers/{id}`): a `{name}` takes one
/// whole segment, not empty, percent-decoded (to UTF-8, or the path is not the route's); every
/// other segment must be equal. Two patterns one path could match differ only where one has a word
/// and the other a parameter, the word in the same one each time (tested): the router takes it.
fn matches(pattern: &'static str, path: &str) -> Option<Vec<(&'static str, String)>> {
    let mut params = Vec::new();
    let (mut want, mut got) = (pattern.split('/'), path.split('/'));
    loop {
        match (want.next(), got.next()) {
            (None, None) => return Some(params),
            (Some(w), Some(g)) => match w.strip_prefix('{').and_then(|n| n.strip_suffix('}')) {
                Some(name) if !g.is_empty() => params.push((name, percent_decode(g)?)),
                None if w == g => {}
                _ => return None,
            },
            _ => return None,
        }
    }
}

/// A path segment percent-decoded (`+` is itself in a path), if it is UTF-8 after.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |x: u8| (x as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).and_then(|&x| hex(x)), b.get(i + 2).and_then(|&x| hex(x)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The routes of `path`, with its parameters: those of the one pattern that matches it with the
/// fewest parameters (a concrete path before a templated one, as OpenAPI 3.1 matches them:
/// `/indexers/test` before `/indexers/{id}`), each of its methods.
fn at(path: &str) -> Vec<(&'static Route, Vec<(&'static str, String)>)> {
    let mut found: Vec<(&Route, Vec<(&'static str, String)>)> =
        ROUTES.iter().filter_map(|r| matches(r.op.path, path).map(|p| (r, p))).collect();
    if let Some(fewest) = found.iter().map(|(_, p)| p.len()).min() {
        found.retain(|(_, p)| p.len() == fewest);
    }
    found
}

/// Answer a request from `peer` whose path, after the URL base, is `PREFIX` followed by `path`.
pub async fn handle<B>(state: Arc<State>, req: Request<B>, path: &str, peer: Option<std::net::IpAddr>) -> Answer
where
    B: hyper::body::Body + Send,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let at_path = at(path);
    if at_path.is_empty() {
        return Problem::new(
            StatusCode::NOT_FOUND,
            format!("No route {PREFIX}{path}; the routes are listed in {PREFIX}/openapi.json."),
        )
        .answer();
    }
    // HEAD is GET without the body, which hyper leaves out of the answer.
    let method = if req.method() == Method::HEAD { &Method::GET } else { req.method() };
    let Some((route, params)) = at_path.into_iter().find(|(r, _)| r.op.method == method.as_str()) else {
        let allow = at(path).iter().map(|(r, _)| r.op.method).collect::<Vec<_>>().join(", ");
        let mut r = Problem::new(
            StatusCode::METHOD_NOT_ALLOWED,
            format!("{PREFIX}{path} answers {allow}, not {}.", req.method()),
        )
        .answer();
        if let Ok(v) = HeaderValue::from_str(&allow) {
            r.headers_mut().insert(ALLOW, v);
        }
        return r;
    };
    let query = crate::api::params(req.uri().query());
    let query_text = req.uri().query().unwrap_or("").to_string();
    let via = auth::via(&state, &query, req.headers(), peer);
    if !route.op.public && matches!(via, Via::Nobody) {
        let mut r = Problem::new(
            StatusCode::UNAUTHORIZED,
            "The API key is missing or wrong: send it in the X-Api-Key header or the apikey query parameter.",
        )
        .answer();
        // RFC 9110 15.5.2: a 401 names how to authenticate. No registered scheme fits an API
        // key; this one says where it goes.
        r.headers_mut()
            .insert(WWW_AUTHENTICATE, HeaderValue::from_static("ApiKey header=\"X-Api-Key\", query=\"apikey\""));
        return r;
    }
    if route.op.method != "GET"
        && !route.op.public
        && let Err(p) = auth::csrf(&state, &via, req.headers())
    {
        return p.answer();
    }
    let renewed_cookie = match &via {
        Via::Login(session) if session.touched => auth::refreshed(&state, req.headers(), session),
        _ => None,
    };
    let gzip = crate::gui::accepts_gzip(req.headers());
    let json = req.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(is_json);
    let (head, body) = req.into_parts();
    let body = match http_body_util::BodyExt::collect(http_body_util::Limited::new(body, route.limit)).await {
        Ok(b) => b.to_bytes(),
        Err(e) if e.downcast_ref::<http_body_util::LengthLimitError>().is_some() => {
            return Problem::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("The body is larger than {} bytes.", route.limit),
            )
            .answer();
        }
        Err(_) => return Problem::new(StatusCode::BAD_REQUEST, "The body could not be read to its end.").answer(),
    };
    let hub = (route.op.method != "GET").then(|| state.system.events());
    let mut answer =
        (route.run)(Call { state, params, query, query_text, body, json, headers: head.headers, via, peer }).await;
    if let Some(cookie) = renewed_cookie
        && !answer.headers().contains_key(SET_COOKIE)
    {
        answer.headers_mut().insert(SET_COOKIE, cookie);
    }
    if let Some(hub) = hub
        && answer.status().is_success()
        && !events::touched(route.op.path).is_empty()
    {
        hub.changed(events::touched(route.op.path));
    }
    compressed(answer, gzip).await
}

/// The smallest JSON answer sent gzipped: one under an Ethernet TCP segment goes in one packet
/// either way.
const GZIP_MIN: usize = 1460;

/// A JSON answer this long is gzipped off the runtime's workers, so that no search's task waits
/// on it.
const GZIP_OFF_WORKERS: usize = 32 << 10;

/// `answer` gzipped when it is JSON, whole, at least [`GZIP_MIN`] bytes and the client takes gzip;
/// every JSON answer says it varies by `Accept-Encoding`. Streams (the search's parts, `/events`),
/// files and archives are sent as they are.
pub(crate) async fn compressed(mut answer: Answer, gzip: bool) -> Answer {
    let json =
        answer.headers().get(CONTENT_TYPE).is_some_and(|v| v == "application/json" || v == "application/problem+json");
    if !json {
        return answer;
    }
    answer.headers_mut().append(VARY, HeaderValue::from_static("accept-encoding"));
    if !gzip || answer.headers().contains_key(CONTENT_ENCODING) {
        return answer;
    }
    let body = match answer.body() {
        Reply::Whole(Some(body)) if body.len() >= GZIP_MIN => body.clone(),
        _ => return answer,
    };
    let packed = if body.len() < GZIP_OFF_WORKERS {
        crate::deflate::gzip(&body)
    } else {
        match indexers::blocking(move || crate::deflate::gzip(&body)).await {
            Ok(packed) => packed,
            Err(_) => return answer,
        }
    };
    *answer.body_mut() = Reply::whole(packed);
    answer.headers_mut().insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    answer
}

/// Whether a Content-Type names JSON: `application/json` or a `+json` type, parameters allowed.
fn is_json(content_type: &str) -> bool {
    let essence = content_type.split(';').next().unwrap_or("").trim().as_bytes();
    essence.eq_ignore_ascii_case(b"application/json")
        || (essence.len() > 5 && essence[essence.len() - 5..].eq_ignore_ascii_case(b"+json") && essence.contains(&b'/'))
}

/// The document as the tests build it from [`ROUTES`], for `url_base`.
#[cfg(test)]
pub fn document(url_base: &str) -> Value {
    let operations: Vec<&Operation> = ROUTES.iter().map(|r| &r.op).collect();
    let mut doc = crate::openapi::document(&operations, &format!("{url_base}{PREFIX}"), Problem::schema);
    let types: Vec<Value> = ProblemType::ALL.iter().map(|t| json!({ "type": format!("{PROBLEM_TYPES}{}", t.name()), "name": t.name(), "title": t.title(), "description": t.meaning() })).collect();
    doc["components"]["schemas"]["Problem"]["x-problemTypes"] = Value::Array(types);
    doc
}

api_object! {
    /// What runs, and since when.
    pub struct SystemStatus {
        /// dredgr's version.
        pub version: String,
        /// The operating system, as Rust names it (`linux`, `macos`, `windows`, `freebsd`).
        pub os: String,
        /// The processor architecture, as Rust names it (`x86_64`, `aarch64`, `arm`).
        pub arch: String,
        /// When the process started.
        pub start_time: DateTime,
        /// Whole seconds since the process started.
        pub uptime_seconds: u64,
        /// The path prefix before every route, empty when there is none (`/dredgr` behind a
        /// reverse proxy that serves dredgr under that path).
        pub url_base: String,
        /// Where dredgr keeps its state: the store, the download-link key.
        pub data_directory: String,
        /// The file the log is written to (`GET /logs` reads it and the older ones beside it);
        /// null when the lines go to stdout only (the file could not be written).
        pub log_file: Option<String>,
        /// How many indexers are configured.
        pub indexers: u32,
        /// Whether syncs of the apps a change asked for are queued or running (they run in the
        /// background after an app, indexer or sync profile changes).
        pub app_syncs_pending: bool,
    }
}

async fn system_status(call: Call) -> Result<SystemStatus, Problem> {
    let s = &call.state;
    let started = s.system.started;
    Ok(SystemStatus {
        version: env!("CARGO_PKG_VERSION").into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        start_time: DateTime(started),
        uptime_seconds: started.elapsed().map_or(0, |d| d.as_secs()),
        url_base: s.url_base.clone(),
        data_directory: s.system.data_dir.display().to_string(),
        log_file: crate::log::file().map(|f| f.display().to_string()),
        indexers: s.config.with(|c| c.indexers.len()) as u32,
        app_syncs_pending: crate::sync::run::pending(s),
    })
}

api_object! {
    /// dredgr serves and can save what changes.
    pub struct Health {
        /// Always `ok` (otherwise the answer is a 503 problem).
        pub status: String,
    }
}

async fn health(call: Call) -> Result<Health, Problem> {
    match &call.state.system.store {
        Some(store) if !store.running() => Err(Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The store has stopped: nothing can be saved. dredgr's log says why; restart dredgr.",
        )),
        _ => Ok(Health { status: "ok".into() }),
    }
}

/// The OpenAPI document as the tests built it ([`crate::openapi`]), its server `/dredgr/v1`:
/// `src/openapi.json` (pretty, as committed and reviewed) as raw deflate data, inflated when asked
/// for.
const OPENAPI_DEFLATED: &[u8] = include_bytes!("openapi.json.deflate");

/// More than the document will ever be.
const OPENAPI_LIMIT: usize = 16 << 20;

fn openapi_text() -> Result<String, Problem> {
    let text = crate::decode::inflate_raw(OPENAPI_DEFLATED, OPENAPI_LIMIT).ok().and_then(|t| String::from_utf8(t).ok());
    text.ok_or_else(|| {
        Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The OpenAPI document built into dredgr does not decode: the binary is damaged.",
        )
    })
}

/// Where the document names its server, the one place the URL base goes in.
const OPENAPI_SERVER: &str = "\"servers\": [\n    {\n      \"url\": \"/dredgr/v1\"\n    }\n  ]";

/// The OpenAPI 3.1 document: JSON text, the same gzipped, or a 304; each with its ETag.
pub enum OpenApiDocument {
    Text(String, String),
    Gzip(Vec<u8>, String),
    NotModified(String),
}

impl Body for OpenApiDocument {
    fn into_answer(self, status: u16) -> Answer {
        let (body, tag, gzip) = match self {
            OpenApiDocument::Text(text, tag) => (Some(Bytes::from(text)), tag, false),
            OpenApiDocument::Gzip(packed, tag) => (Some(Bytes::from(packed)), tag, true),
            OpenApiDocument::NotModified(tag) => (None, tag, false),
        };
        let mut r = Response::new(Reply::whole(body.clone().unwrap_or_default()));
        *r.status_mut() = if body.is_some() {
            StatusCode::from_u16(status).unwrap_or(StatusCode::OK)
        } else {
            StatusCode::NOT_MODIFIED
        };
        let h = r.headers_mut();
        if body.is_some() {
            h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        } else {
            h.insert(VARY, HeaderValue::from_static("accept-encoding"));
        }
        if gzip {
            h.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        // Asked again each time, answered 304 while the document is the same.
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        if let Ok(v) = HeaderValue::from_str(&tag) {
            h.insert(ETAG, v);
        }
        r
    }
}

impl Schema for OpenApiDocument {
    fn schema(_: &mut Components) -> Value {
        json!({ "type": "object", "description": "An OpenAPI 3.1 document." })
    }
}

fn openapi_with_base(base: &str) -> Result<String, Problem> {
    let text = openapi_text()?;
    if base.is_empty() {
        return Ok(text);
    }
    let url = serde_json::to_string(&format!("{base}{PREFIX}")).unwrap_or_default();
    let server = OPENAPI_SERVER.replacen(&format!("\"{PREFIX}\""), &url, 1);
    Ok(text.replacen(OPENAPI_SERVER, &server, 1))
}

/// The CRC-32 and length of [`openapi_text`], found once: the built-in deflate data is then sent
/// as it is to a client that takes gzip, wrapped as a gzip member.
fn openapi_sum() -> Result<(u32, usize), Problem> {
    static SUM: std::sync::OnceLock<Option<(u32, usize)>> = std::sync::OnceLock::new();
    let sum = SUM.get_or_init(|| openapi_text().ok().map(|t| (crate::decode::crc32(t.as_bytes()), t.len())));
    sum.ok_or_else(|| {
        Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The OpenAPI document built into dredgr does not decode: the binary is damaged.",
        )
    })
}

/// The document: gzipped when the client takes it, its ETag the text's CRC-32 and length (`-gz`
/// added when gzipped: RFC 9110 8.8.3, another representation), 304 when `If-None-Match` names it.
async fn openapi(call: Call) -> Result<OpenApiDocument, Problem> {
    let gzip = crate::gui::accepts_gzip(&call.headers);
    let base = &call.state.url_base;
    let sends_built_in_data = base.is_empty() && gzip;
    let text = if sends_built_in_data { None } else { Some(openapi_with_base(base)?) };
    let (crc, len) = match &text {
        Some(t) => (crate::decode::crc32(t.as_bytes()), t.len()),
        None => openapi_sum()?,
    };
    let tag = format!("\"{crc:08x}{len:x}{}\"", if gzip { "-gz" } else { "" });
    if crate::gui::none_match(&call.headers, &tag) {
        return Ok(OpenApiDocument::NotModified(tag));
    }
    Ok(match text {
        None => OpenApiDocument::Gzip(crate::deflate::gzip_member(OPENAPI_DEFLATED, crc, len), tag),
        Some(t) if gzip => {
            let packed = indexers::blocking(move || crate::deflate::gzip(t.as_bytes())).await;
            OpenApiDocument::Gzip(
                packed.map_err(|_| {
                    Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "Compressing the OpenAPI document failed.")
                })?,
                tag,
            )
        }
        Some(t) => OpenApiDocument::Text(t, tag),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use http_body_util::{BodyExt as _, Full};

    use super::*;
    use crate::api::{Snapshot, System, handle as serve};
    use crate::config::IndexerConfig;
    use crate::links::LinkKey;
    use crate::store::{Current, Store};
    use crate::transport::HostQueue;
    use crate::tz::LocalZone;

    /// The OpenAPI 3.1 schema (`https://spec.openapis.org/oas/3.1/schema/2022-10-07`, from the
    /// OpenAPI Initiative, Apache License 2.0), fetched 2026-11-16.
    const OAS_SCHEMA: &str = include_str!("../testdata/oas-3.1-schema.json");

    fn state(url_base: &str, system: System) -> Arc<State> {
        state_with(url_base, system, Vec::new())
    }

    fn state_with(url_base: &str, system: System, indexers: Vec<IndexerConfig>) -> Arc<State> {
        let indexers = indexers.into_iter().map(|c| (c.id, Arc::new(crate::indexer::Indexer::new(c)))).collect();
        Arc::new(State {
            api_key: "k/y+1".into(),
            url_base: url_base.into(),
            deadline: Duration::from_secs(10).into(),
            config: Current::new(Snapshot { indexers }),
            hosts: HostQueue::default(),
            zone: LocalZone::utc(),
            links: LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system,
        })
    }

    const RIG_DEFS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs");

    fn rig_def(name: &str) -> std::path::PathBuf {
        std::path::Path::new(RIG_DEFS).join(format!("{name}.yml"))
    }

    fn setting_pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// Indexers of each kind and source: a login site from the file (its password and user name
    /// secrets), a definition of every setting type, a Generic Torznab site from the API (its key
    /// a secret), and a definition whose file is gone (every setting a secret).
    fn fixture_indexers() -> Vec<IndexerConfig> {
        let ix =
            |id: u32, name: &str, definition: Option<std::path::PathBuf>, settings: &[(&str, &str)]| IndexerConfig {
                id,
                name: name.into(),
                definition,
                torznab: None,
                native: None,
                newznab: None,
                base_url: format!("http://127.0.0.1:9/{name}/"),
                settings: setting_pairs(settings),
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: crate::config::Source::File,
            };
        let mut generic = ix(7, "tz", None, &[]);
        generic.torznab = Some(crate::config::TorznabConfig {
            api_path: "/api".into(),
            api_key: Some("tzk3y-SECRET".into()),
            additional_parameters: Some("&extended=1".into()),
        });
        generic.source = crate::config::Source::Api;
        generic.request_timeout_s = Some(20);
        generic.tags = vec![2];
        vec![
            ix(
                1,
                "login",
                Some(rig_def("dredgrbenchlogin")),
                &[("username", "alice-SECRET"), ("password", "pw-SECRET"), ("unknown", "u-SECRET")],
            ),
            ix(
                2,
                "probe",
                Some(rig_def("dredgrprobejson")),
                &[("flag", "false"), ("mode", "failfield"), ("word", "w-SECRET"), ("countstr", "")],
            ),
            generic,
            ix(9, "gone", Some(rig_def("dredgr-no-such-file")), &[("mode", "m-SECRET")]),
        ]
    }

    fn fixture(url_base: &str) -> Arc<State> {
        let system = System {
            catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])),
            ..System::default()
        };
        state_with(url_base, system, fixture_indexers())
    }

    /// A scheduled backup's name, the file the route test puts in the backups' folder.
    const EVERY_BACKUP: &str = "dredgr_backup_v1.1.0_2026.11.29_10.00.00.zip";

    /// A route's path with its parameters filled with values the fixture has, and its body: an
    /// indexer made, the API's indexer (7) changed and deleted, a tag added, the unheld tag (1)
    /// renamed and deleted, in [`ROUTES`]' order. Whatever is tested before it is saved is saved
    /// untested: nothing listens at the fixture's addresses.
    fn example(method: &str, path: &str) -> (String, Option<Value>) {
        let id = if method == "GET" || path.ends_with("/test") { "2" } else { "7" };
        let profile = if method == "GET" { "1" } else { "2" };
        let path = path
            .replace("/definitions/{id}", "/definitions/dredgrbenchlogin")
            .replace("/indexers/{id}/captcha", "/indexers/3/captcha")
            .replace("/indexers/{id}", &format!("/indexers/{id}"))
            .replace("/tags/{id}", "/tags/1")
            .replace("/settings/{name}", "/settings/deadlineSeconds")
            .replace("/backups/{name}", &format!("/backups/{EVERY_BACKUP}"))
            .replace("/apps/{id}/test", "/apps/2/test")
            .replace("/apps/{id}/sync", "/apps/2/sync")
            .replace("/apps/{id}", "/apps/1")
            .replace("/syncprofiles/{id}", &format!("/syncprofiles/{profile}"))
            .replace("/proxies/{id}/test", "/proxies/1/test")
            .replace("/proxies/{id}", if method == "GET" { "/proxies/1" } else { "/proxies/2" })
            .replace("/webhooks/{id}", "/webhooks/1");
        let saved_untested = matches!(
            (method, path.as_str()),
            ("POST", "/webhooks" | "/proxies" | "/indexers")
                | ("PUT", "/webhooks/1" | "/proxies/2" | "/apps/1" | "/indexers/7")
        ) || (method == "PATCH" && path.starts_with("/indexers"));
        let path = if saved_untested { format!("{path}?forceSave=true") } else { path };
        let body = match (method, path.as_str()) {
            ("POST", "/indexers?forceSave=true") => Some(
                json!({ "name": "made", "kind": "definition", "definition": "dredgrprobejson", "settings": [{ "name": "mode", "value": "failfield" }, { "name": "word", "value": "w-SECRET" }], "tags": [2], "syncProfileId": 1 }),
            ),
            ("PUT", "/indexers/7?forceSave=true") => Some(
                json!({ "name": "tz changed", "kind": "torznab", "baseUrl": "http://127.0.0.1:9/tz2/", "generic": { "apiPath": "/torznab/api" } }),
            ),
            ("PATCH", "/indexers/7?forceSave=true") => {
                Some(json!({ "priority": 10, "torrent": { "minimumSeeders": 3 } }))
            }
            ("PATCH", "/indexers?forceSave=true") => Some(json!({ "ids": [10, 2], "priority": 5, "tagsAdded": [2] })),
            ("DELETE", "/indexers") => Some(json!({ "ids": [10, 2, 99] })),
            ("POST", "/indexers/test") => Some(json!({ "ids": [2, 99] })),
            ("POST", "/indexer-test") => Some(
                json!({ "name": "probe", "kind": "definition", "definition": "dredgrprobejson", "settings": [{ "name": "mode", "value": "failfield" }, { "name": "word", "value": "w-SECRET" }] }),
            ),
            ("POST", "/indexers/3/captcha/answer") => Some(json!({ "captchaId": "", "answer": "XK7P2" })),
            ("POST", "/tags") => Some(json!({ "label": "New-One" })),
            ("PUT", "/tags/1") => Some(json!({ "label": "renamed" })),
            ("PATCH", "/settings") => Some(json!({ "deadlineSeconds": 30, "urlBase": "x", "listen": null })),
            ("POST", "/auth/login") => Some(json!({ "username": "Me", "password": "pw", "rememberMe": true })),
            ("PUT", "/auth") => Some(json!({ "required": "enabled", "username": "me", "password": "pw" })),
            ("POST", "/apps") => Some(
                json!({ "name": "Radarr", "kind": "radarr", "apiKey": "radarr-SECRET", "tags": [2], "syncLevel": "disabled", "baseUrl": "http://127.0.0.1:9" }),
            ),
            ("PUT", "/apps/1?forceSave=true") => Some(
                json!({ "name": "Sonarr 4", "kind": "sonarr", "syncLevel": "addOnly", "baseUrl": "http://127.0.0.1:9", "animeSyncCategories": [] }),
            ),
            ("POST", "/proxies?forceSave=true") => Some(
                json!({ "name": "Office", "kind": "http", "host": "[::1]", "port": 3128, "username": "u", "password": "p-SECRET", "tags": [2] }),
            ),
            ("PUT", "/proxies/2?forceSave=true") => Some(
                json!({ "name": "Office 2", "kind": "socks4", "host": "proxy.example", "port": 1080, "password": "" }),
            ),
            ("POST", "/syncprofiles") => {
                Some(json!({ "name": "RSS only", "enableAutomaticSearch": false, "enableInteractiveSearch": false }))
            }
            ("POST", "/webhooks?forceSave=true") => Some(
                json!({ "name": "Ntfy", "url": "http://127.0.0.1:9/hook?k=1", "username": "u", "password": "p-SECRET", "includeHealthWarnings": true }),
            ),
            ("PUT", "/webhooks/1?forceSave=true") => Some(
                json!({ "name": "Ntfy 2", "url": "https://127.0.0.1:9/h", "method": "PUT", "onHealthRestored": false }),
            ),
            ("PUT", "/syncprofiles/2") => Some(
                json!({ "name": "Interactive only", "enableRss": false, "enableAutomaticSearch": false, "minimumSeeders": 3 }),
            ),
            _ => None,
        };
        (path, body)
    }

    struct Got {
        status: StatusCode,
        content_type: String,
        headers: hyper::HeaderMap,
        body: Value,
        /// The body as sent (a backup's archive).
        bytes: Bytes,
    }

    async fn ask(state: &Arc<State>, method: &str, uri: &str, key: Option<&str>) -> Got {
        send(state, method, uri, key, None).await
    }

    async fn send_json(state: &Arc<State>, method: &str, uri: &str, body: Value) -> Got {
        send(state, method, uri, Some("k/y+1"), Some(("application/json", body.to_string()))).await
    }

    async fn send(state: &Arc<State>, method: &str, uri: &str, key: Option<&str>, body: Option<(&str, String)>) -> Got {
        send_bytes(state, method, uri, key, body.map(|(t, b)| (t, Bytes::from(b)))).await
    }

    async fn send_bytes(
        state: &Arc<State>,
        method: &str,
        uri: &str,
        key: Option<&str>,
        body: Option<(&str, Bytes)>,
    ) -> Got {
        let key: Vec<(&str, &str)> = key.map(|k| ("X-Api-Key", k)).into_iter().collect();
        send_with(state, method, uri, &key, body).await
    }

    /// A request with `headers` (no key unless they give it) and `body`.
    async fn send_with(
        state: &Arc<State>,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<(&str, Bytes)>,
    ) -> Got {
        send_from(state, None, method, uri, headers, body).await
    }

    /// [`send_with`] from the client address `peer`.
    async fn send_from(
        state: &Arc<State>,
        peer: Option<&str>,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<(&str, Bytes)>,
    ) -> Got {
        let mut req = Request::builder().method(method).uri(uri).header("host", "localhost:9696");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let body = match body {
            Some((content_type, bytes)) => {
                req = req.header(CONTENT_TYPE, content_type);
                Full::new(bytes)
            }
            None => Full::new(Bytes::new()),
        };
        let peer = peer.map(|p| p.parse().expect("an address"));
        let r = crate::api::handle_from(Arc::clone(state), req.body(body).expect("request"), peer).await;
        let status = r.status();
        let headers = r.headers().clone();
        let content_type = headers.get(CONTENT_TYPE).map(|v| v.to_str().expect("text").to_string()).unwrap_or_default();
        let bytes = r.into_body().collect().await.expect("body").to_bytes();
        let body = if bytes.is_empty() {
            Value::Null
        } else if content_type.starts_with("text/plain") {
            Value::String(String::from_utf8(bytes.to_vec()).expect("UTF-8"))
        } else if content_type == "application/zip" {
            Value::String(format!("{} bytes", bytes.len()))
        } else {
            serde_json::from_slice(&bytes).expect("JSON")
        };
        Got { status, content_type, headers, body, bytes }
    }

    /// A GET with the key and `headers`: its status, headers and body as sent.
    async fn get_raw(state: &Arc<State>, uri: &str, headers: &[(&str, &str)]) -> (StatusCode, hyper::HeaderMap, Bytes) {
        let mut req =
            Request::builder().method("GET").uri(uri).header("host", "localhost:9696").header("X-Api-Key", "k/y+1");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let r = serve(Arc::clone(state), req.body(Full::new(Bytes::new())).expect("request")).await;
        let (status, headers) = (r.status(), r.headers().clone());
        (status, headers, r.into_body().collect().await.expect("body").to_bytes())
    }

    /// A header's value as text, empty when absent.
    fn hv(h: &hyper::HeaderMap, name: hyper::header::HeaderName) -> &str {
        h.get(name).map_or("", |v| v.to_str().expect("text"))
    }

    /// A gzip member as a client reads it (dredgr's own decoder, its CRC and length checked).
    fn gunzip(body: &Bytes) -> Bytes {
        let mut h = vec![("content-encoding".to_string(), "gzip".to_string())];
        Bytes::from(crate::decode::decode(&mut h, body.to_vec(), 16 << 20).expect("a whole gzip member"))
    }

    /// JSON answers go gzipped to a client that takes gzip, from [`GZIP_MIN`] bytes on, and say
    /// they vary by `Accept-Encoding`; the bytes inflated are the identity answer's.
    #[tokio::test]
    async fn json_answers_gzipped_when_taken() {
        let s = fixture("");
        let (st, h, plain) = get_raw(&s, "/dredgr/v1/definitions", &[]).await;
        assert_eq!(st, StatusCode::OK);
        assert!(plain.len() >= GZIP_OFF_WORKERS, "the definitions are gzipped off the workers: {} bytes", plain.len());
        assert!(!h.contains_key(CONTENT_ENCODING));
        assert_eq!(h[VARY], "accept-encoding");
        for taken in ["gzip", "br, gzip;q=0.5", "*"] {
            let (st, h, packed) = get_raw(&s, "/dredgr/v1/definitions", &[("accept-encoding", taken)]).await;
            assert_eq!(
                (st, hv(&h, CONTENT_ENCODING), hv(&h, VARY), hv(&h, CONTENT_TYPE)),
                (StatusCode::OK, "gzip", "accept-encoding", "application/json"),
                "{taken}"
            );
            assert!(packed.len() * 4 < plain.len(), "{taken}: {} of {} bytes", packed.len(), plain.len());
            assert_eq!(gunzip(&packed), plain, "{taken}");
        }
        for refused in ["gzip;q=0", "br, deflate", "identity"] {
            let (_, h, body) = get_raw(&s, "/dredgr/v1/definitions", &[("accept-encoding", refused)]).await;
            assert!(!h.contains_key(CONTENT_ENCODING), "{refused}");
            assert_eq!(body, plain, "{refused}");
        }
        let (_, _, plain) = get_raw(&s, "/dredgr/v1/indexers", &[]).await;
        assert!(
            (GZIP_MIN..GZIP_OFF_WORKERS).contains(&plain.len()),
            "the indexers are gzipped on a worker: {} bytes",
            plain.len()
        );
        let (_, h, packed) = get_raw(&s, "/dredgr/v1/indexers", &[("accept-encoding", "gzip")]).await;
        assert_eq!(h[CONTENT_ENCODING], "gzip");
        assert_eq!(gunzip(&packed), plain);
        for uri in ["/dredgr/v1/tags", "/dredgr/v1/indexers/999"] {
            let (_, h, body) = get_raw(&s, uri, &[("accept-encoding", "gzip")]).await;
            assert!(body.len() < GZIP_MIN && !h.contains_key(CONTENT_ENCODING), "{uri}");
            assert_eq!(h[VARY], "accept-encoding", "{uri}");
        }
    }

    /// `/openapi.json` gzipped is the built-in deflate data as it is (no URL base) or the text with
    /// the base gzipped; each representation has its ETag, answered 304 when sent back.
    #[tokio::test]
    async fn the_document_gzipped_with_an_etag() {
        for base in ["", "/base"] {
            let s = state(base, System::default());
            let uri = format!("{base}/dredgr/v1/openapi.json");
            let (st, h, plain) = get_raw(&s, &uri, &[]).await;
            assert_eq!(st, StatusCode::OK);
            assert!(!h.contains_key(CONTENT_ENCODING));
            assert_eq!((hv(&h, VARY), hv(&h, CACHE_CONTROL)), ("accept-encoding", "no-cache"), "{base}");
            let tag = h[ETAG].to_str().expect("text").to_string();
            let (st, h, packed) = get_raw(&s, &uri, &[("accept-encoding", "gzip, br")]).await;
            assert_eq!(
                (st, hv(&h, CONTENT_ENCODING), hv(&h, VARY)),
                (StatusCode::OK, "gzip", "accept-encoding"),
                "{base}"
            );
            assert_eq!(gunzip(&packed), plain, "{base}");
            assert!(packed.len() * 5 < plain.len(), "{base}: {} of {} bytes", packed.len(), plain.len());
            let gz_tag = h[ETAG].to_str().expect("text").to_string();
            assert_eq!(gz_tag, format!("{}-gz\"", tag.trim_end_matches('"')), "{base}");
            for (accept, sent, fresh) in
                [("", &tag, true), ("gzip", &gz_tag, true), ("gzip", &tag, false), ("", &gz_tag, false)]
            {
                let inm = format!("W/\"x\", {sent}");
                let (st, h, body) = get_raw(&s, &uri, &[("accept-encoding", accept), ("if-none-match", &inm)]).await;
                if fresh {
                    assert_eq!((st, body.len()), (StatusCode::NOT_MODIFIED, 0), "{base} {accept} {sent}");
                    assert_eq!((hv(&h, ETAG), hv(&h, VARY)), (sent.as_str(), "accept-encoding"));
                } else {
                    assert_eq!(st, StatusCode::OK, "{base} {accept} {sent}");
                }
            }
        }
        let tag = |base: &'static str| async move {
            get_raw(&state(base, System::default()), &format!("{base}/dredgr/v1/openapi.json"), &[]).await.1[ETAG]
                .clone()
        };
        assert_ne!(tag("").await, tag("/base").await, "another URL base, another tag");
    }

    /// An event stream as a client reads it (`GET /events`).
    struct Events {
        status: StatusCode,
        content_type: String,
        body: crate::api::Reply,
        buf: String,
    }

    impl Events {
        async fn open(state: &Arc<State>, uri: &str) -> Events {
            let req = Request::builder()
                .uri(uri)
                .header("host", "localhost:9696")
                .header("X-Api-Key", "k/y+1")
                .body(Full::new(Bytes::new()))
                .expect("request");
            let r = serve(Arc::clone(state), req).await;
            let status = r.status();
            let content_type =
                r.headers().get(CONTENT_TYPE).map(|v| v.to_str().expect("text").to_string()).unwrap_or_default();
            Events { status, content_type, body: r.into_body(), buf: String::new() }
        }

        /// The next event's name and data (comments skipped); None when the stream ended.
        async fn next_or_end(&mut self) -> Option<(String, Value)> {
            loop {
                if let Some(at) = self.buf.find("\n\n") {
                    let block: String = self.buf.drain(..at + 2).collect();
                    if block.starts_with(':') {
                        continue;
                    }
                    let field =
                        |f: &str| block.lines().find_map(|l| l.strip_prefix(f)).map(str::to_string).unwrap_or_default();
                    return Some((field("event: "), serde_json::from_str(&field("data: ")).expect("data as JSON")));
                }
                let frame =
                    tokio::time::timeout(Duration::from_secs(5), self.body.frame()).await.expect("an event within 5 s");
                let data = frame?.expect("a frame").into_data().expect("data");
                self.buf.push_str(std::str::from_utf8(&data).expect("UTF-8"));
            }
        }

        async fn next(&mut self) -> (String, Value) {
            self.next_or_end().await.expect("the stream goes on")
        }

        /// The next `name` event's data, the others before it skipped (the log's lines, which
        /// other tests write too).
        async fn named(&mut self, name: &str) -> Value {
            loop {
                let (n, data) = self.next().await;
                if n == name {
                    return data;
                }
            }
        }
    }

    /// The fixture with a store holding its indexers (the file's written as at start, the
    /// Generic one as the API's) and a session saver, as `main` builds it. Its directory goes at
    /// the end of the test (`Stored::done`).
    struct Stored {
        state: Arc<State>,
        store: Store,
        dir: std::path::PathBuf,
    }

    impl Stored {
        async fn new(url_base: &str, tag: &str) -> Stored {
            Stored::with(url_base, tag, vec![RIG_DEFS.into()]).await
        }

        async fn with(url_base: &str, tag: &str, definition_dirs: Vec<std::path::PathBuf>) -> Stored {
            let dir = std::env::temp_dir().join(format!("dredgr-native-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let store = Store::open(&dir).expect("store");
            let all = fixture_indexers();
            let file: Vec<IndexerConfig> =
                all.iter().filter(|i| i.source == crate::config::Source::File).cloned().collect();
            store
                .call(move |c| {
                    crate::store::indexers::sync_file(c, &file).expect("file indexers");
                    c.execute("INSERT INTO indexer (id, name, kind, base_url, api_path, api_key, additional_parameters, request_timeout_s, source) VALUES (7, 'tz', 'torznab', 'http://127.0.0.1:9/tz/', '/api', 'tzk3y-SECRET', '&extended=1', 20, 'api')", [])?;
                    c.execute_batch("INSERT INTO tag (id, label) VALUES (1, 'unheld'), (2, 'held'); INSERT INTO indexer_tag (indexer, tag) VALUES (7, 2);")?;
                    c.execute_batch(
                        "INSERT INTO sync_profile (id, name, rss, automatic, interactive, minimum_seeders) VALUES (2, 'Interactive', 0, 0, 1, 7);
                        INSERT INTO app (id, name, kind, level, base_url, api_key, dredgr_url, sync_categories, anime_categories, anime_standard_format_search, reject_blocklisted)
                            VALUES (1, 'Sonarr', 'sonarr', 'fullSync', 'http://127.0.0.1:9', 'sonarr-SECRET', 'http://127.0.0.1:9696', '[5000,5040]', '[5070]', 1, 0);
                        INSERT INTO proxy (id, name, kind, host, port, username, password, source) VALUES (1, 'vpn', 'socks5', '127.0.0.1', 9, 'pu', 'pp-SECRET', 'api');
                        INSERT INTO proxy_tag (proxy, tag) VALUES (1, 2);",
                    )?;
                    Ok(())
                })
                .await
                .expect("fixture rows");
            let proxies = store.call(|c| crate::store::proxies::load(c)).await.expect("proxies");
            let loaded = store.call(|c| crate::store::indexers::load(c)).await.expect("load");
            assert_eq!(loaded, all, "the store holds the fixture as the snapshot has it");
            let system = System {
                catalogue: Arc::new(crate::catalogue::Catalogue::new(definition_dirs)),
                store: Some(store.clone()),
                saver: Some(crate::store::Saver::new(store.clone())),
                data_dir: dir.clone(),
                proxies: std::sync::Mutex::new(crate::proxy::Proxies::new(proxies)),
                ..System::default()
            };
            Stored { state: state_with(url_base, system, all), store, dir }
        }

        /// A store holding nothing, as a new data directory's, the catalogue the rig's definitions.
        async fn empty(tag: &str) -> Stored {
            Stored::empty_with(tag, |_| {}).await
        }

        /// [`Stored::empty`] with its `System` changed by `change`.
        async fn empty_with(tag: &str, change: impl FnOnce(&mut System)) -> Stored {
            let dir = std::env::temp_dir().join(format!("dredgr-native-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let store = Store::open(&dir).expect("store");
            let system = System {
                catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])),
                store: Some(store.clone()),
                saver: Some(crate::store::Saver::new(store.clone())),
                data_dir: dir.clone(),
                ..System::default()
            };
            let mut system = system;
            change(&mut system);
            never_ask_the_real_definitions_source(&system);
            Stored { state: state_with("", system, Vec::new()), store, dir }
        }

        async fn stored(&self) -> Vec<IndexerConfig> {
            self.store.call(|c| crate::store::indexers::load(c)).await.expect("load")
        }

        async fn done(self) {
            self.store.close().await;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// An import whose indexers lack their definitions downloads them from the source: none unless
    /// the test set one.
    fn never_ask_the_real_definitions_source(system: &System) {
        let mut s = system.settings.lock().expect("settings");
        if s.source(crate::settings::Name::DefinitionsUrl) == crate::settings::Source::Default {
            s.set(crate::settings::Name::DefinitionsUrl, "", crate::settings::Source::Default).expect("no source");
        }
    }

    /// A validator for `schema` (a `$ref` into `doc`'s components, or inline), with every object
    /// schema closed (`additionalProperties: false`), so a field the answer has and the document
    /// lacks fails too.
    fn validator(doc: &Value, schema: &Value) -> jsonschema::Validator {
        fn close(v: &mut Value) {
            match v {
                Value::Object(o) => {
                    if o.contains_key("properties") {
                        o.insert("additionalProperties".into(), Value::Bool(false));
                    }
                    o.values_mut().for_each(close);
                }
                Value::Array(a) => a.iter_mut().for_each(close),
                _ => {}
            }
        }
        let mut components = doc["components"].clone();
        close(&mut components);
        let root = json!({ "$schema": "https://json-schema.org/draft/2020-12/schema", "allOf": [schema], "components": components });
        jsonschema::draft202012::new(&root).expect("schema compiles")
    }

    pub(crate) fn assert_valid(doc: &Value, schema: &Value, value: &Value, what: &str) {
        let v = validator(doc, schema);
        let errors: Vec<String> = v.iter_errors(value).map(|e| format!("{} at {}", e, e.instance_path())).collect();
        assert!(errors.is_empty(), "{what}: {value} does not match its schema {schema}: {errors:?}");
    }

    #[test]
    fn the_document_is_valid_openapi_3_1() {
        let doc = document("/base");
        let oas: Value = serde_json::from_str(OAS_SCHEMA).expect("schema JSON");
        let v = jsonschema::draft202012::new(&oas).expect("OAS schema compiles");
        let errors: Vec<String> = v.iter_errors(&doc).map(|e| format!("{} at {}", e, e.instance_path())).collect();
        assert!(errors.is_empty(), "{errors:#?}");
        // The OAS schema leaves Schema Objects open; each must be a valid JSON Schema itself.
        for (name, s) in doc["components"]["schemas"].as_object().expect("schemas") {
            assert!(jsonschema::meta::is_valid(s), "component {name} is not a valid JSON Schema: {s}");
        }
        assert_eq!(doc["servers"], json!([{ "url": "/base/dredgr/v1" }]));
    }

    /// The served document is the generated one, written as `src/openapi.json` (pretty, two-space
    /// indents, a final line break) and deflated as `src/openapi.json.deflate`, which the binary
    /// carries. After a change to the API, `DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server
    /// --lib native` writes them anew; commit the files with the change.
    #[test]
    fn the_served_document_is_the_generated_one() {
        let doc = document("");
        let generated = serde_json::to_string_pretty(&doc).expect("JSON") + "\n";
        let reference = crate::api_doc::markdown(&doc) + "\n";
        const REFERENCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/user/api.md");
        if std::env::var_os("DREDGR_WRITE_OPENAPI").is_some() {
            std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/openapi.json"), &generated)
                .expect("write openapi.json");
            let mut deflate = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
            std::io::Write::write_all(&mut deflate, generated.as_bytes()).expect("deflate");
            std::fs::write(
                concat!(env!("CARGO_MANIFEST_DIR"), "/src/openapi.json.deflate"),
                deflate.finish().expect("deflate"),
            )
            .expect("write openapi.json.deflate");
            std::fs::write(REFERENCE, &reference).expect("write docs/user/api.md");
            return;
        }
        const COMMITTED: &str = include_str!("openapi.json");
        assert!(
            COMMITTED == generated,
            "src/openapi.json is not the document the code describes: run DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native, check its diff, commit it"
        );
        // Compared as text: another version of the encoder may compress it to other bytes.
        assert!(
            openapi_text().is_ok_and(|t| t == generated),
            "src/openapi.json.deflate is not src/openapi.json deflated: run DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native, commit both"
        );
        assert!(
            std::fs::read_to_string(REFERENCE).is_ok_and(|r| r == reference),
            "docs/user/api.md is not the document in words: run DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native, check its diff, commit it"
        );
        assert_eq!(generated.matches(OPENAPI_SERVER).count(), 1, "the server entry is not where the URL base goes in");
    }

    /// Every request body the users' guides send (`curl ... -d '...'` in `docs/user/`)
    /// is one the API takes: valid against its route's input schema, closed to unknown names.
    #[test]
    fn the_guides_request_bodies_match_the_schema() {
        let doc = document("");
        let mut seen = 0;
        for guide in
            [include_str!("../../../docs/user/configuration.md"), include_str!("../../../docs/user/switching.md")]
        {
            for (i, part) in guide.split(" -d '").enumerate().skip(1) {
                let body = part.split('\'').next().expect("a body ends");
                let before = guide.split(" -d '").nth(i - 1).expect("before").lines().last().unwrap_or("");
                let schema = ["indexers", "apps", "webhooks"]
                    .into_iter()
                    .find(|r| before.contains(&format!("/{r}")))
                    .map(|r| match r {
                        "apps" => "AppInput",
                        "webhooks" => "WebhookInput",
                        _ => "IndexerInput",
                    })
                    .unwrap_or_else(|| panic!("a body for no known route: {before}"));
                let value: Value = serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {body}"));
                assert_valid(
                    &doc,
                    &json!({ "$ref": format!("#/components/schemas/{schema}") }),
                    &value,
                    "a guide's body",
                );
                seen += 1;
            }
        }
        assert!(seen >= 4, "the guides' examples are gone");
    }

    #[test]
    fn the_document_has_exactly_the_routes() {
        let doc = document("");
        let documented: BTreeSet<(String, String)> = doc["paths"]
            .as_object()
            .expect("paths")
            .iter()
            .flat_map(|(p, item)| {
                item.as_object().expect("item").keys().map(move |m| (m.to_ascii_uppercase(), p.clone()))
            })
            .collect();
        let routed: BTreeSet<(String, String)> =
            ROUTES.iter().map(|r| (r.op.method.to_string(), r.op.path.to_string())).collect();
        assert_eq!(documented, routed);
        assert_eq!(routed.len(), ROUTES.len(), "a method and path twice in ROUTES");
        let ids: BTreeSet<&str> = ROUTES.iter().map(|r| r.op.id).collect();
        assert_eq!(ids.len(), ROUTES.len(), "an operationId twice");
    }

    /// Every route, asked as documented, answers its success status with JSON its documented
    /// schema accepts (the request's body accepted by its own); asked without the key, a route
    /// that needs it answers 401 and a public one 200.
    #[tokio::test]
    async fn every_route_answers_as_documented() {
        let fx = Stored::new("/base", "every").await;
        let s = &fx.state;
        s.system
            .settings
            .lock()
            .expect("settings")
            .set(crate::settings::Name::DefinitionsUrl, "http://127.0.0.1:9/package.zip", crate::settings::Source::Api)
            .expect("url");
        s.system.auth.set(Some(crate::auth::User {
            username: "me".into(),
            hash: Arc::new(crate::auth::Hash::new("pw").expect("hash")),
        }));
        s.system
            .settings
            .lock()
            .expect("settings")
            .set(crate::settings::Name::AuthenticationMethod, "forms", crate::settings::Source::Api)
            .expect("forms");
        let doc = document("/base");
        let backups = s.system.data_dir.join(crate::backup::scheduled::FOLDER);
        std::fs::create_dir_all(&backups).expect("backups");
        std::fs::write(backups.join(EVERY_BACKUP), "PK").expect("a backup");
        let site = CaptchaSite::start().await;
        let mut captcha_id = Value::Null;
        for r in ROUTES {
            let (path, mut body) = example(r.op.method, r.op.path);
            if path.starts_with("/indexers/3/captcha") && s.indexer(3).is_none() {
                crate::native::indexers::swap(s, 3, Some(site.indexer(3)));
            }
            if let Some(b) = body.as_mut().filter(|_| path.ends_with("/captcha/answer")) {
                b["captchaId"] = captcha_id.clone();
            }
            let uri = format!("/base{PREFIX}{path}");
            assert!(!uri.contains('{'), "{uri}: no example for its parameters");
            let operation = &doc["paths"][r.op.path][r.op.method.to_ascii_lowercase()];
            if let Some((content_type, _)) = r.op.raw {
                assert!(operation["requestBody"]["content"][content_type].is_object(), "{uri}: its body documented");
                let empty = Stored::empty("every-raw").await;
                let file = if path == "/restore" {
                    ask(s, "GET", &format!("/base{PREFIX}/backup"), Some("k/y+1")).await.bytes
                } else {
                    backup()
                };
                let got = send_bytes(
                    &empty.state,
                    r.op.method,
                    &format!("{PREFIX}{path}"),
                    Some("k/y+1"),
                    Some((content_type, file)),
                )
                .await;
                assert_eq!(
                    (got.status.as_u16(), got.content_type.as_str()),
                    (r.op.status, "application/json"),
                    "{uri}: {}",
                    got.body
                );
                assert_valid(
                    &doc,
                    &operation["responses"][r.op.status.to_string()]["content"]["application/json"]["schema"],
                    &got.body,
                    &uri,
                );
                assert_problem(
                    &doc,
                    &ask(&empty.state, r.op.method, &format!("{PREFIX}{path}"), None).await,
                    StatusCode::UNAUTHORIZED,
                    &uri,
                );
                empty.done().await;
                continue;
            }
            if r.op.path == "/backups/{name}/restore" {
                let empty = Stored::empty("every-listed").await;
                let folder = empty.state.system.data_dir.join(crate::backup::scheduled::FOLDER);
                std::fs::create_dir_all(&folder).expect("backups");
                std::fs::write(
                    folder.join(EVERY_BACKUP),
                    ask(s, "GET", &format!("/base{PREFIX}/backup"), Some("k/y+1")).await.bytes,
                )
                .expect("a backup");
                let got = ask(&empty.state, r.op.method, &format!("{PREFIX}{path}"), Some("k/y+1")).await;
                assert_eq!(
                    (got.status.as_u16(), got.content_type.as_str()),
                    (r.op.status, "application/json"),
                    "{uri}: {}",
                    got.body
                );
                assert_valid(
                    &doc,
                    &operation["responses"][r.op.status.to_string()]["content"]["application/json"]["schema"],
                    &got.body,
                    &uri,
                );
                assert_problem(
                    &doc,
                    &ask(&empty.state, r.op.method, &format!("{PREFIX}{path}"), None).await,
                    StatusCode::UNAUTHORIZED,
                    &uri,
                );
                empty.done().await;
                continue;
            }
            if r.op.answer_type == "text/event-stream" {
                let mut ev = Events::open(s, &uri).await;
                assert_eq!((ev.status.as_u16(), ev.content_type.as_str()), (r.op.status, "text/event-stream"), "{uri}");
                let (name, data) = ev.next().await;
                assert_eq!(name, "ready", "{uri}");
                assert_valid(&doc, &json!({"$ref": "#/components/schemas/Ready"}), &data, &uri);
                assert_problem(&doc, &ask(s, r.op.method, &uri, None).await, StatusCode::UNAUTHORIZED, &uri);
                continue;
            }
            assert_eq!(
                body.is_some(),
                operation["requestBody"].is_object(),
                "{uri}: a body exactly where one is documented"
            );
            if let Some(b) = &body {
                assert_valid(
                    &doc,
                    &operation["requestBody"]["content"]["application/json"]["schema"],
                    b,
                    &format!("{uri} request"),
                );
            }
            let got =
                send(s, r.op.method, &uri, Some("k/y+1"), body.as_ref().map(|b| ("application/json", b.to_string())))
                    .await;
            assert_eq!(got.status.as_u16(), r.op.status, "{uri}: {}", got.body);
            if r.op.status == 204 {
                assert_eq!((got.body.clone(), got.content_type.as_str()), (Value::Null, ""), "{uri}");
                assert!(
                    operation["responses"]["204"].is_object() && operation["responses"]["204"].get("content").is_none(),
                    "{uri}"
                );
            } else {
                assert_eq!(got.content_type, r.op.answer_type, "{uri}");
                let schema = &operation["responses"][r.op.status.to_string()]["content"][r.op.answer_type]["schema"];
                assert_valid(&doc, schema, &got.body, &uri);
            }
            if r.op.method == "POST" && path.ends_with("/captcha") {
                captcha_id = got.body["captcha"]["id"].clone();
            }
            if path.ends_with("/captcha/answer") {
                crate::native::indexers::swap(s, 3, None);
            }

            let anon =
                send(s, r.op.method, &uri, None, body.as_ref().map(|b| ("application/json", b.to_string()))).await;
            if r.op.public {
                assert_eq!(anon.status, StatusCode::OK, "{uri} without a key");
            } else {
                assert_problem(&doc, &anon, StatusCode::UNAUTHORIZED, &uri);
                assert!(anon.headers.contains_key(WWW_AUTHENTICATE), "{uri}: 401 without WWW-Authenticate");
                assert!(operation["responses"]["401"].is_object(), "{uri}: 401 not documented");
            }
        }
        let got = ask(s, "GET", "/base/dredgr/v1/openapi.json", None).await;
        assert_eq!(got.body, doc, "the document served is the one generated, for its URL base");
        for base in ["", "/a \"b\\"] {
            let text = openapi(Call {
                state: state(base, System::default()),
                params: Vec::new(),
                query: Default::default(),
                query_text: String::new(),
                body: Bytes::new(),
                json: false,
                headers: Default::default(),
                via: Via::Nobody,
                peer: None,
            })
            .await
            .expect("document");
            let OpenApiDocument::Text(text, _) = text else { panic!("identity without Accept-Encoding") };
            assert_eq!(serde_json::from_str::<Value>(&text).expect("JSON"), document(base), "{base}: escaped");
        }
        fx.done().await;
    }

    fn assert_problem(doc: &Value, got: &Got, status: StatusCode, what: &str) {
        assert_eq!(got.status, status, "{what}: {}", got.body);
        assert_eq!(got.content_type, "application/problem+json", "{what}");
        assert_valid(doc, &json!({ "$ref": "#/components/schemas/Problem" }), &got.body, what);
        assert_eq!(got.body["status"], status.as_u16(), "{what}");
        assert_eq!(got.body["type"], "about:blank", "{what}");
        assert_eq!(got.body["title"], status.canonical_reason().expect("reason"), "{what}");
        assert_eq!(got.body["reason"], Value::Null, "{what}");
    }

    /// A 400 of one of dredgr's problem types: its URI, title and the test's `reason`
    /// (given back), the detail still saying the way out.
    fn assert_typed<'a>(doc: &Value, got: &'a Got, kind: ProblemType, what: &str) -> &'a str {
        assert_eq!(got.status, StatusCode::BAD_REQUEST, "{what}: {}", got.body);
        assert_eq!(got.content_type, "application/problem+json", "{what}");
        assert_valid(doc, &json!({ "$ref": "#/components/schemas/Problem" }), &got.body, what);
        assert_eq!(got.body["status"], 400, "{what}");
        assert_eq!(
            got.body["type"],
            format!("https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-{}", kind.name()),
            "{what}"
        );
        assert_eq!(got.body["title"], kind.title(), "{what}");
        assert!(got.body["detail"].as_str().is_some_and(|d| d.contains("?forceSave=true")), "{what}: {}", got.body);
        let reason = got.body["reason"].as_str().unwrap_or_default();
        assert!(!reason.is_empty() && !reason.contains("forceSave"), "{what}: {}", got.body);
        reason
    }

    #[tokio::test]
    async fn the_key_is_taken_as_the_feeds_take_it() {
        let s = state("", System::default());
        let doc = document("");
        let status = "/dredgr/v1/system/status";
        assert_eq!(ask(&s, "GET", status, Some("k/y+1")).await.status, StatusCode::OK);
        assert_eq!(ask(&s, "GET", &format!("{status}?apikey=k%2Fy%2B1"), None).await.status, StatusCode::OK);
        assert_eq!(ask(&s, "GET", &format!("{status}?ApiKey=k%2Fy%2B1"), None).await.status, StatusCode::OK);
        for (key, query) in [(Some("k/y+2"), ""), (Some(""), ""), (None, "?apikey=k/y"), (None, "?apikey=")] {
            let got = ask(&s, "GET", &format!("{status}{query}"), key).await;
            assert_problem(&doc, &got, StatusCode::UNAUTHORIZED, &format!("key {key:?}, query {query:?}"));
        }
    }

    #[tokio::test]
    async fn unknown_routes_and_methods_are_problems() {
        let s = state("/base", System::default());
        let doc = document("/base");
        for path in [
            "/base/dredgr/v1",
            "/base/dredgr/v1/",
            "/base/dredgr/v1/nothing",
            "/base/dredgr/v1/system/status/",
            "/base/dredgr/v1/System/Status",
        ] {
            for key in [Some("k/y+1"), None] {
                assert_problem(&doc, &ask(&s, "GET", path, key).await, StatusCode::NOT_FOUND, path);
            }
        }
        let got = ask(&s, "POST", "/base/dredgr/v1/system/status", Some("k/y+1")).await;
        assert_problem(&doc, &got, StatusCode::METHOD_NOT_ALLOWED, "POST");
        assert_eq!(got.headers.get(ALLOW).map(|v| v.to_str().expect("text")), Some("GET"));
        assert_eq!(
            ask(&s, "HEAD", "/base/dredgr/v1/system/status", Some("k/y+1")).await.status,
            StatusCode::OK,
            "HEAD is GET"
        );
        let outside = ask(&s, "GET", "/dredgr/v1/health", None).await;
        assert_eq!(
            (outside.status, outside.body),
            (StatusCode::NOT_FOUND, Value::Null),
            "outside the URL base: the feeds' 404"
        );
        let near = ask(&s, "GET", "/base/dredgr/v1x/health", None).await;
        assert_eq!(
            (near.status, near.body),
            (StatusCode::NOT_FOUND, Value::Null),
            "a path only starting like the API's: the feeds' 404"
        );
    }

    #[tokio::test]
    async fn status_says_what_runs() {
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-status", std::process::id()));
        let started = std::time::SystemTime::now() - Duration::from_secs(125);
        let s = state("", System { started, data_dir: dir.clone(), ..System::default() });
        let got = ask(&s, "GET", "/dredgr/v1/system/status", Some("k/y+1")).await;
        let b = &got.body;
        assert_eq!(b["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(b["os"], std::env::consts::OS);
        assert_eq!(b["startTime"], crate::openapi::rfc3339(started));
        assert!((125..130).contains(&b["uptimeSeconds"].as_u64().expect("uptime")), "{b}");
        assert_eq!(b["urlBase"], "");
        assert_eq!(b["dataDirectory"], dir.display().to_string());
        assert_eq!(b["indexers"], 0);
        assert_eq!(b["appSyncsPending"], false);
    }

    #[tokio::test]
    async fn the_log_is_read_newest_first_by_level_and_in_pages() {
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-logs", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = state("", System { data_dir: dir.clone(), ..System::default() });
        assert_eq!(
            ask(&s, "GET", "/dredgr/v1/system/status", Some("k/y+1")).await.body["logFile"],
            Value::Null,
            "the tests write no log file"
        );
        let got = ask(&s, "GET", "/dredgr/v1/logs", Some("k/y+1")).await;
        assert_eq!(
            (got.status, &got.body),
            (StatusCode::OK, &json!({"entries": [], "next": null})),
            "a folder with no log yet"
        );
        let logs = crate::log::dir(&dir);
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("dredgr.1.txt"), "2026-11-18T12:34:56.789Z INFO  started\n2026-11-18T12:34:57.000Z WARN  a search failed:\n  the site said no\n").unwrap();
        std::fs::write(
            logs.join("dredgr.txt"),
            "2026-11-18T12:35:00.001Z DEBUG GET /x\n2026-11-18T12:35:01.000Z ERROR the store\n",
        )
        .unwrap();
        let got = ask(&s, "GET", "/dredgr/v1/logs", Some("k/y+1")).await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        let words = |b: &Value| {
            b["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| format!("{} {}", e["level"].as_str().unwrap(), e["message"].as_str().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words(&got.body),
            ["error the store", "debug GET /x", "warn a search failed:\nthe site said no", "info started"]
        );
        assert_eq!(got.body["entries"][0]["at"], "2026-11-18T12:35:01.000Z");
        assert_eq!(got.body["entries"][1]["at"], "2026-11-18T12:35:00.001Z");
        assert_eq!(got.body["next"], Value::Null);
        let got = ask(&s, "GET", "/dredgr/v1/logs?level=warn", Some("k/y+1")).await;
        assert_eq!(words(&got.body), ["error the store", "warn a search failed:\nthe site said no"]);
        let got = ask(&s, "GET", "/dredgr/v1/logs?limit=2", Some("k/y+1")).await;
        assert_eq!(words(&got.body), ["error the store", "debug GET /x"]);
        let next = got.body["next"].as_str().expect("a next page").to_string();
        let got = ask(&s, "GET", &format!("/dredgr/v1/logs?limit=2&before={next}"), Some("k/y+1")).await;
        assert_eq!(
            words(&got.body),
            ["warn a search failed:\nthe site said no", "info started"],
            "the second page goes on into the older file"
        );
        assert_eq!(got.body["next"], Value::Null, "the second page is the last");
        for bad in ["level=verbose", "limit=0", "limit=1001", "limit=x", "before=12", "before="] {
            let got = ask(&s, "GET", &format!("/dredgr/v1/logs?{bad}"), Some("k/y+1")).await;
            assert_eq!(got.status, StatusCode::BAD_REQUEST, "{bad}: {}", got.body);
        }
        // Prowlarr's word for its most is taken as `debug`.
        assert_eq!(words(&ask(&s, "GET", "/dredgr/v1/logs?level=trace", Some("k/y+1")).await.body).len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn changes_are_announced_as_they_come() {
        let fx = Stored::new("", "events").await;
        let s = &fx.state;
        let saver = Arc::clone(s.system.saver.as_ref().expect("saver"));
        let mut ev = Events::open(s, "/dredgr/v1/events").await;
        assert_eq!((ev.status, ev.content_type.as_str()), (StatusCode::OK, "text/event-stream"));
        let (name, ready) = ev.next().await;
        assert_eq!((name.as_str(), &ready["missed"]), ("ready", &json!(false)), "{ready}");
        let age = |ready: &Value, list: &str| {
            ready["ages"]
                .as_array()
                .expect("ages")
                .iter()
                .find(|a| a["list"] == list)
                .and_then(|a| a["ms"].as_u64())
                .expect("each list's age")
        };
        assert_eq!(ready["ages"].as_array().map(Vec::len), Some(crate::events::List::ALL.len()), "{ready}");
        let a_later_whole_millisecond = Duration::from_millis(3);
        std::thread::sleep(a_later_whole_millisecond);
        let got = send_json(s, "POST", "/dredgr/v1/tags", json!({"label": "fresh"})).await;
        assert_eq!(got.status, StatusCode::CREATED, "{}", got.body);
        let first = std::time::Instant::now();
        assert_eq!(
            ev.next().await,
            ("changed".into(), json!({"lists": ["indexers", "apps", "proxies", "tags", "webhooks"]})),
            "a tag's change names what holds tags too"
        );
        std::thread::sleep(Duration::from_millis(20));
        let mut later = Events::open(s, "/dredgr/v1/events").await;
        let (_, ready) = later.next().await;
        assert!(
            age(&ready, "tags") < age(&ready, "settings"),
            "a later stream is told the tags changed just now: {ready}"
        );
        drop(later);
        saver.save_status(7, crate::indexer::Backoff::default());
        saver.save_history(crate::history::Entry {
            at_ms: 1,
            indexer: 7,
            event: crate::history::Event::Query,
            route: crate::history::Route::Feed,
            source: "Sonarr".into(),
            what: crate::history::What::Title("x".into()),
            successful: true,
            results: Some(1),
            elapsed_ms: 1,
            upstream: crate::history::Upstream::Asked,
            error: None,
            status: None,
            answer: None,
        });
        assert_eq!(
            ev.next().await,
            ("changed".into(), json!({"lists": ["indexers", "health", "history"]})),
            "changes not made through the API in one event"
        );
        assert!(first.elapsed() >= Duration::from_millis(950), "a second apart: {:?}", first.elapsed());
        let got = ask(s, "POST", "/dredgr/v1/apps/1/sync", Some("k/y+1")).await;
        assert_eq!(got.status, StatusCode::BAD_GATEWAY, "{}", got.body);
        let synced = ev.named("sync").await;
        assert_eq!((&synced["appId"], &synced["report"]), (&json!(1), &Value::Null), "{synced}");
        assert!(synced["failure"].as_str().is_some_and(|f| !f.is_empty()), "{synced}");
        assert_eq!(ev.next().await, ("changed".into(), json!({"lists": ["apps", "health"]})));
        assert_eq!(send_json(s, "POST", "/dredgr/v1/tags", json!({"label": ""})).await.status, StatusCode::BAD_REQUEST);
        assert_eq!(ask(s, "GET", "/dredgr/v1/events?log=loud", Some("k/y+1")).await.status, StatusCode::BAD_REQUEST);
        let mut logged = Events::open(s, "/dredgr/v1/events?log=error").await;
        assert_eq!(logged.next().await.0, "ready");
        crate::log!(Warn, "events test: a warning, not followed at error");
        crate::log!(Error, "events test: followed\nover two lines");
        loop {
            let line = logged.named("log").await;
            let message = line["message"].as_str().expect("message");
            assert_ne!(message, "events test: a warning, not followed at error");
            if message.starts_with("events test:") {
                assert_eq!((message, &line["level"]), ("events test: followed\nover two lines", &json!("error")));
                break;
            }
        }
        s.system.events().close();
        assert_eq!(ev.next_or_end().await, None, "a restart ends every stream");
        assert_eq!(logged.next_or_end().await, None, "a restart ends every stream");
        fx.done().await;
    }

    #[tokio::test]
    async fn health_that_changes_alone_is_announced_at_the_next_look() {
        let fx = Stored::new("", "events-health").await;
        let s = &fx.state;
        let mut ev = Events::open(s, "/dredgr/v1/events").await;
        assert_eq!(ev.next().await.0, "ready");
        crate::webhook::tick(s).await;
        let before = crate::native::health::issues(s).await.expect("issues");
        for id in s.config.with(|c| c.indexers.keys().copied().collect::<Vec<_>>()) {
            crate::native::indexers::swap(s, id, None);
        }
        assert_ne!(crate::native::health::issues(s).await.expect("issues"), before, "the issues changed");
        crate::webhook::tick(s).await;
        assert_eq!(ev.next().await, ("changed".into(), json!({"lists": ["health"]})));
        crate::webhook::tick(s).await;
        s.system.events().close();
        assert_eq!(ev.next_or_end().await, None, "nothing new, nothing sent");
        fx.done().await;
    }

    #[tokio::test]
    async fn a_stream_goes_with_its_client() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let fx = Stored::new("", "events-tcp").await;
        let s = Arc::clone(&fx.state);
        let hub = s.system.events();
        let listener = crate::api::listen("127.0.0.1:0".parse().expect("addr")).expect("listen");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            crate::api::serve_connection(s, stream, Duration::from_secs(5)).await;
        });
        let mut c = tokio::net::TcpStream::connect(addr).await.expect("connect");
        c.write_all(b"GET /dredgr/v1/events HTTP/1.1\r\nHost: x\r\nX-Api-Key: k/y+1\r\n\r\n").await.expect("write");
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        while !String::from_utf8_lossy(&got).contains("event: ready\ndata: {\"missed\":false,")
            || !String::from_utf8_lossy(&got).contains("]}\n\n")
        {
            let n = c.read(&mut buf).await.expect("read");
            assert!(n > 0, "closed before ready: {}", String::from_utf8_lossy(&got));
            got.extend_from_slice(&buf[..n]);
        }
        let head = String::from_utf8_lossy(&got).to_ascii_lowercase();
        assert!(
            head.contains("transfer-encoding: chunked\r\n") && head.contains("cache-control: no-store\r\n"),
            "{head}"
        );
        assert!(hub.watched());
        drop(c);
        hub.changed(&[crate::events::List::Tags]);
        tokio::time::timeout(Duration::from_secs(5), server).await.expect("the connection ended").expect("server");
        for _ in 0..500 {
            if !hub.watched() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!hub.watched(), "the stream let go of the hub");
        fx.done().await;
    }

    #[test]
    fn every_change_through_the_api_is_announced() {
        let changes_nothing = ["/indexer-test"];
        for r in ROUTES.iter().filter(|r| r.op.method != "GET" && !changes_nothing.contains(&r.op.path)) {
            assert!(!events::touched(r.op.path).is_empty(), "{} {}: names no list it changes", r.op.method, r.op.path);
        }
    }

    #[tokio::test]
    async fn health_follows_the_store() {
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-health", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).expect("store");
        let s = state("", System { store: Some(store.clone()), ..System::default() });
        let doc = document("");
        let got = ask(&s, "GET", "/dredgr/v1/health", None).await;
        assert_eq!((got.status, got.body), (StatusCode::OK, json!({ "status": "ok" })));
        store.close().await;
        let got = ask(&s, "GET", "/dredgr/v1/health", None).await;
        assert_problem(&doc, &got, StatusCode::SERVICE_UNAVAILABLE, "store closed");
        assert!(doc["paths"]["/health"]["get"]["responses"]["503"].is_object());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A request signed in with `cookie` (its `DredgrAuth=...`) and the other `headers`, its
    /// body JSON when given.
    async fn as_login(
        s: &Arc<State>,
        method: &str,
        uri: &str,
        cookie: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Got {
        let mut all = vec![("cookie", cookie)];
        all.extend_from_slice(headers);
        send_with(s, method, uri, &all, body.map(|b| ("application/json", Bytes::from(b.to_string())))).await
    }

    async fn post_login(s: &Arc<State>, body: Value, headers: &[(&str, &str)]) -> Got {
        send_with(
            s,
            "POST",
            "/dredgr/v1/auth/login",
            headers,
            Some(("application/json", Bytes::from(body.to_string()))),
        )
        .await
    }

    /// The `Set-Cookie` sent, whole.
    fn set_cookie_of(got: &Got) -> String {
        got.headers.get(SET_COOKIE).map(|v| v.to_str().expect("text").to_string()).unwrap_or_default()
    }

    /// The cookie a browser sends back for `got`'s `Set-Cookie`.
    fn cookie_of(got: &Got) -> String {
        set_cookie_of(got).split(';').next().unwrap_or_default().to_string()
    }

    fn assert_kind(doc: &Value, got: &Got, kind: ProblemType, what: &str) {
        assert_eq!(
            (got.status, got.content_type.as_str()),
            (kind.status(), "application/problem+json"),
            "{what}: {}",
            got.body
        );
        assert_valid(doc, &json!({ "$ref": "#/components/schemas/Problem" }), &got.body, what);
        assert_eq!(
            (got.body["type"].clone(), got.body["status"].clone(), got.body["title"].clone()),
            (json!(format!("{PROBLEM_TYPES}{}", kind.name())), json!(kind.status().as_u16()), json!(kind.title())),
            "{what}"
        );
    }

    async fn login_rows(fx: &Stored) -> Vec<crate::store::logins::Row> {
        fx.store.call(|c| crate::store::logins::load(c, i64::MIN / 4, 0, 0)).await.expect("rows")
    }

    /// Local addresses: under `forms` with a user and
    /// `disabledForLocalAddresses`, a request to this API from a local address, with no proxy
    /// header and a `Host` that is an address, `localhost` or allowed, counts as signed in; its
    /// changes need the per-process CSRF token (and this host's `Origin`), a change of the login
    /// its current password. Nothing else lets it in: another address, a proxy header, another
    /// `Host` (DNS rebinding), CGNAT untrusted, `enabled`, or a method other than `forms`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn local_addresses_count_as_signed_in_by_the_rule_only() {
        let fx = Stored::new("", "local").await;
        let s = &fx.state;
        let doc = document("");
        let from = |peer: &'static str, headers: &'static [(&'static str, &'static str)]| async move {
            send_from(s, Some(peer), "GET", "/dredgr/v1/indexers", headers, None).await.status
        };
        assert_eq!(from("127.0.0.1", &[]).await, StatusCode::UNAUTHORIZED, "under none");
        let set = send_json(
            s,
            "PUT",
            "/dredgr/v1/auth",
            json!({ "method": "forms", "username": "admin", "password": "pw-1" }),
        )
        .await;
        assert_eq!(set.status, StatusCode::OK);
        assert_eq!(from("127.0.0.1", &[]).await, StatusCode::UNAUTHORIZED, "required: enabled");
        assert_eq!(
            send_json(s, "PUT", "/dredgr/v1/auth", json!({ "required": "disabledForLocalAddresses" })).await.status,
            StatusCode::OK
        );
        for peer in [
            "127.0.0.1",
            "::1",
            "10.0.0.1",
            "172.31.255.254",
            "192.168.1.9",
            "169.254.0.1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.9",
        ] {
            assert_eq!(from(peer, &[]).await, StatusCode::OK, "{peer}");
        }
        for peer in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert_eq!(from(peer, &[]).await, StatusCode::UNAUTHORIZED, "{peer}");
        }
        for proxy in [("x-forwarded-for", "127.0.0.1"), ("forwarded", "for=127.0.0.1"), ("x-real-ip", "127.0.0.1")] {
            let headers: &'static [(&str, &str)] = Box::leak(Box::new([proxy]));
            assert_eq!(from("127.0.0.1", headers).await, StatusCode::UNAUTHORIZED, "{proxy:?}");
        }
        assert_eq!(
            send_from(s, None, "GET", "/dredgr/v1/indexers", &[], None).await.status,
            StatusCode::UNAUTHORIZED,
            "an unknown peer"
        );
        let rebound = |peer: &'static str| async move {
            let req = Request::builder()
                .uri("/dredgr/v1/indexers")
                .header("host", "nas.lan:9696")
                .body(Full::new(Bytes::new()))
                .expect("request");
            crate::api::handle_from(Arc::clone(s), req, Some(peer.parse().expect("address"))).await.status()
        };
        assert_eq!(rebound("127.0.0.1").await, StatusCode::UNAUTHORIZED, "DNS rebinding");
        let got = send_json(
            s,
            "PATCH",
            "/dredgr/v1/settings",
            json!({ "allowedHosts": ["NAS.lan"], "trustCgnatIpAddresses": true }),
        )
        .await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_eq!((rebound("127.0.0.1").await, rebound("8.8.8.8").await), (StatusCode::OK, StatusCode::UNAUTHORIZED));
        assert_eq!(
            (from("100.64.0.1", &[]).await, from("100.127.255.255", &[]).await, from("100.128.0.0", &[]).await),
            (StatusCode::OK, StatusCode::OK, StatusCode::UNAUTHORIZED),
            "CGNAT trusted"
        );

        let auth = send_from(s, Some("127.0.0.1"), "GET", "/dredgr/v1/auth", &[], None).await.body;
        let token = s.system.auth.local_csrf.as_deref().expect("a token").to_string();
        assert_eq!(
            (auth["signedIn"].clone(), auth["username"].clone(), auth["csrf"].clone()),
            (json!(true), json!("admin"), json!(token))
        );
        assert_eq!(token.len(), 43);
        let tag = |headers: &'static [(&'static str, &'static str)]| async move {
            send_from(
                s,
                Some("127.0.0.1"),
                "POST",
                "/dredgr/v1/tags",
                headers,
                Some(("application/json", Bytes::from(json!({ "label": "x" }).to_string()))),
            )
            .await
        };
        assert_kind(&doc, &tag(&[]).await, ProblemType::Csrf, "no token");
        assert_kind(&doc, &tag(&[("x-dredgr-csrf", "nope")]).await, ProblemType::Csrf, "a wrong token");
        let good: &'static [(&str, &str)] =
            Box::leak(Box::new([("x-dredgr-csrf", Box::leak(token.clone().into_boxed_str()) as &str)]));
        let evil: &'static [(&str, &str)] = Box::leak(Box::new([good[0], ("origin", "http://evil.example")]));
        assert_kind(&doc, &tag(evil).await, ProblemType::Csrf, "another site");
        assert_eq!(tag(good).await.status, StatusCode::CREATED);
        let local_put = |body: Value| async move {
            send_from(
                s,
                Some("127.0.0.1"),
                "PUT",
                "/dredgr/v1/auth",
                good,
                Some(("application/json", Bytes::from(body.to_string()))),
            )
            .await
        };
        assert_problem(&doc, &local_put(json!({ "password": "pw-2" })).await, StatusCode::FORBIDDEN, "currentPassword");
        let got = local_put(json!({ "required": "enabled", "currentPassword": "pw-1" })).await;
        assert_eq!(
            (got.status, got.body["signedIn"].clone(), got.body["csrf"].clone()),
            (StatusCode::OK, json!(false), Value::Null),
            "its own change ended it: {}",
            got.body
        );
        assert_eq!(from("127.0.0.1", &[]).await, StatusCode::UNAUTHORIZED);
        assert_eq!(
            send_json(
                s,
                "PUT",
                "/dredgr/v1/auth",
                json!({ "required": "disabledForLocalAddresses", "method": "external" })
            )
            .await
            .status,
            StatusCode::OK
        );
        assert_eq!(
            from("127.0.0.1", &[]).await,
            StatusCode::UNAUTHORIZED,
            "external: the proxy signs in, the GUI asks for the key"
        );
        fx.done().await;
    }

    /// Failed logins slowed per client, on a paused clock: 3 are free,
    /// the fourth blocks 2 s, the fifth 4 s; a blocked client gets 429 `too-many-logins` with
    /// `Retry-After` even with the right password (nothing is checked), another client does not;
    /// a good login clears the count. Behind a proxy on this machine the client is the last
    /// address it names. A wrong `currentPassword` counts too. The log names the client, never
    /// the username or the password.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_logins_are_slowed_per_client() {
        let fx = Stored::new("", "slowed").await;
        let s = &fx.state;
        let doc = document("");
        let mut tail = crate::log::tail();
        let t0 = 1_900_000_000;
        s.system.clock.set(t0);
        assert_eq!(
            send_json(
                s,
                "PUT",
                "/dredgr/v1/auth",
                json!({ "method": "forms", "username": "admin", "password": "Right-PW" })
            )
            .await
            .status,
            StatusCode::OK
        );
        let login = |peer: &'static str, xff: Option<&'static str>, password: &'static str| async move {
            let headers: Vec<(&str, &str)> = xff.map(|x| ("x-forwarded-for", x)).into_iter().collect();
            send_from(
                s,
                Some(peer),
                "POST",
                "/dredgr/v1/auth/login",
                &headers,
                Some((
                    "application/json",
                    Bytes::from(json!({ "username": "ADMIN", "password": password }).to_string()),
                )),
            )
            .await
        };
        let wait_of = |got: &Got| {
            (
                got.headers.get(RETRY_AFTER).map(|v| v.to_str().expect("text").to_string()),
                got.body["retryAfter"].clone(),
            )
        };
        for n in 1..=4 {
            assert_kind(
                &doc,
                &login("203.0.113.9", None, "Wrong-PW").await,
                ProblemType::LoginFailed,
                &format!("failure {n}"),
            );
        }
        let blocked = login("203.0.113.9", None, "Right-PW").await;
        assert_kind(&doc, &blocked, ProblemType::TooManyLogins, "blocked, the right password unchecked");
        assert_eq!(wait_of(&blocked), (Some("2".into()), json!(2)));
        assert!(blocked.headers.get(SET_COOKIE).is_none());
        assert_eq!(login("203.0.113.10", None, "Right-PW").await.status, StatusCode::OK, "another client");
        assert_eq!(login("2001:db8:1:2::5", None, "Wrong-PW").await.status, StatusCode::UNAUTHORIZED);
        s.system.clock.set(t0 + 1);
        assert_eq!(wait_of(&login("203.0.113.9", None, "Wrong-PW").await), (Some("1".into()), json!(1)));
        s.system.clock.set(t0 + 2);
        assert_kind(
            &doc,
            &login("203.0.113.9", None, "Wrong-PW").await,
            ProblemType::LoginFailed,
            "failure 5, after the wait",
        );
        s.system.clock.set(t0 + 5);
        assert_eq!(wait_of(&login("203.0.113.9", None, "Right-PW").await).1, json!(1), "4 s from the fifth");
        s.system.clock.set(t0 + 6);
        let good = login("203.0.113.9", None, "Right-PW").await;
        assert_eq!(good.status, StatusCode::OK);
        assert_eq!(s.system.auth.failures.len(), 1, "cleared; the IPv6 /64's stays");

        for _ in 0..4 {
            assert_eq!(
                login("127.0.0.1", Some("198.51.100.7, 192.0.2.1"), "Wrong-PW").await.status,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_kind(
            &doc,
            &login("127.0.0.1", Some("192.0.2.1"), "Right-PW").await,
            ProblemType::TooManyLogins,
            "the same client",
        );
        assert_eq!(
            login("127.0.0.1", Some("192.0.2.2"), "Right-PW").await.status,
            StatusCode::OK,
            "another behind the same proxy"
        );
        assert_eq!(
            login("192.0.2.200", Some("192.0.2.1"), "Right-PW").await.status,
            StatusCode::OK,
            "a proxy elsewhere is the client itself"
        );

        let cookie = cookie_of(&good);
        let csrf = good.body["csrf"].as_str().expect("csrf").to_string();
        let change = |current: &'static str| {
            let (cookie, csrf) = (cookie.clone(), csrf.clone());
            async move {
                send_from(
                    s,
                    Some("203.0.113.9"),
                    "PUT",
                    "/dredgr/v1/auth",
                    &[("cookie", &cookie), ("x-dredgr-csrf", &csrf)],
                    Some((
                        "application/json",
                        Bytes::from(json!({ "username": "admin", "currentPassword": current }).to_string()),
                    )),
                )
                .await
            }
        };
        for _ in 0..4 {
            assert_eq!(change("Wrong-PW").await.status, StatusCode::FORBIDDEN);
        }
        assert_kind(&doc, &change("Right-PW").await, ProblemType::TooManyLogins, "blocked from changing the login too");

        let mut lines = Vec::new();
        while let Ok(next) = tokio::time::timeout(Duration::from_millis(50), tail.next()).await {
            if let Ok(l) = next {
                lines.push(l.message.to_string());
            }
        }
        let failed: Vec<&String> = lines.iter().filter(|l| l.starts_with("a failed login to the GUI from ")).collect();
        assert!(
            failed.iter().any(|l| l.contains("from 203.0.113.9 (4 in a row; logins from it wait 2 s)")),
            "{failed:?}"
        );
        assert!(
            failed.iter().any(|l| l.contains("from 2001:db8:1:2::/64 (1 in a row)"))
                && failed.iter().any(|l| l.contains("from 192.0.2.1 ")),
            "{failed:?}"
        );
        for secret in ["Wrong-PW", "Right-PW", "ADMIN"] {
            assert!(!lines.iter().any(|l| l.contains(secret)), "{secret} in the log");
        }
        fx.done().await;
    }

    /// The GUI's login sessions: a login takes JSON only and this host's
    /// `Origin`, and fails as `login-failed`; its cookie (`HttpOnly; SameSite=Strict`, `Secure`
    /// behind a proxy saying `https`, 7 days with "remember me") opens this API, `/events`
    /// included; a change signed in with it needs the session's CSRF token and this host's
    /// `Origin`, the key neither; a change of the password (which then needs the current one)
    /// or of the method ends every session, the changer's getting a new one; logout ends it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_login_opens_a_session_that_guards_its_changes_and_ends() {
        let fx = Stored::new("", "logins").await;
        let s = &fx.state;
        let doc = document("");
        let good = json!({ "username": "ADMIN", "password": "pw-1" });
        assert_problem(&doc, &post_login(s, good.clone(), &[]).await, StatusCode::BAD_REQUEST, "no login under none");
        let set = send_json(
            s,
            "PUT",
            "/dredgr/v1/auth",
            json!({ "method": "forms", "username": "Admin", "password": "pw-1" }),
        )
        .await;
        assert_eq!(set.status, StatusCode::OK);
        assert_eq!(
            send(s, "POST", "/dredgr/v1/auth/login", None, Some(("text/plain", good.to_string()))).await.status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        for origin in ["http://evil.example", "null", "http://localhost:9697", "https://localhost:9696/x"] {
            let got = post_login(s, good.clone(), &[("origin", origin)]).await;
            assert_problem(&doc, &got, StatusCode::FORBIDDEN, origin);
            assert!(set_cookie_of(&got).is_empty(), "{origin}");
        }
        for wrong in
            [json!({ "username": "admin", "password": "pw-2" }), json!({ "username": "root", "password": "pw-1" })]
        {
            let got = post_login(s, wrong.clone(), &[]).await;
            assert_kind(&doc, &got, ProblemType::LoginFailed, &wrong.to_string());
            assert!(set_cookie_of(&got).is_empty());
        }
        assert!(login_rows(&fx).await.is_empty());

        let a = post_login(s, good.clone(), &[("origin", "http://localhost:9696")]).await;
        assert_eq!(a.status, StatusCode::OK, "{}", a.body);
        let flags = set_cookie_of(&a);
        let value = cookie_of(&a).strip_prefix("DredgrAuth=").expect("the cookie").to_string();
        assert_eq!(
            (value.len(), flags.strip_prefix(&format!("DredgrAuth={value}"))),
            (43, Some("; Path=/; HttpOnly; SameSite=Strict")),
            "{flags}"
        );
        assert_eq!(a.headers.get(CACHE_CONTROL).map(|v| v.to_str().expect("text")), Some("no-store"));
        let csrf_a = a.body["csrf"].as_str().expect("csrf").to_string();
        assert_eq!(
            (csrf_a.len(), a.body["signedIn"].clone(), a.body["username"].clone(), a.body["passwordSet"].clone()),
            (43, json!(true), json!("admin"), json!(true))
        );
        let b = post_login(
            s,
            json!({ "username": "admin", "password": "pw-1", "rememberMe": true }),
            &[("x-forwarded-proto", "https")],
        )
        .await;
        assert!(
            set_cookie_of(&b).ends_with("; Path=/; HttpOnly; SameSite=Strict; Secure; Max-Age=604800"),
            "{}",
            set_cookie_of(&b)
        );
        let c = post_login(
            s,
            good.clone(),
            &[("forwarded", "for=192.0.2.1;proto=https;host=dredgr.example"), ("origin", "https://dredgr.example")],
        )
        .await;
        assert!(set_cookie_of(&c).ends_with("SameSite=Strict; Secure"), "{}", set_cookie_of(&c));
        let (a, b) = (cookie_of(&a), cookie_of(&b));
        let again = send_with(
            s,
            "POST",
            "/dredgr/v1/auth/login",
            &[("cookie", &a)],
            Some(("application/json", Bytes::from(good.to_string()))),
        )
        .await;
        assert_eq!(again.status, StatusCode::OK, "signing in again while signed in: {}", again.body);
        assert_eq!(
            as_login(
                s,
                "POST",
                "/dredgr/v1/auth/logout",
                &cookie_of(&again),
                &[("x-dredgr-csrf", again.body["csrf"].as_str().expect("csrf"))],
                None
            )
            .await
            .status,
            StatusCode::OK
        );
        let rows = login_rows(&fx).await;
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter().any(|r| Some(r.key) == crate::auth::logins::key_of(&value) && r.csrf == csrf_a && !r.remember),
            "kept by the cookie's hash"
        );

        assert_eq!(as_login(s, "GET", "/dredgr/v1/indexers", &a, &[], None).await.status, StatusCode::OK);
        let auth = as_login(s, "GET", "/dredgr/v1/auth", &a, &[], None).await.body;
        assert_eq!((auth["signedIn"].clone(), auth["csrf"].clone()), (json!(true), json!(csrf_a)));
        for other in ["DredgrAuth=x", &format!("DredgrAuth={}", "A".repeat(43)), &format!("Other={value}")] {
            assert_eq!(
                as_login(s, "GET", "/dredgr/v1/indexers", other, &[], None).await.status,
                StatusCode::UNAUTHORIZED,
                "{other}"
            );
        }
        assert_eq!(
            as_login(s, "GET", "/dredgr/v1/indexers", &format!("theme=dark; {a}"), &[], None).await.status,
            StatusCode::OK,
            "among other cookies"
        );
        let req = Request::builder()
            .uri("/dredgr/v1/events")
            .header("host", "localhost:9696")
            .header("cookie", &a)
            .body(Full::new(Bytes::new()))
            .expect("request");
        let r = serve(Arc::clone(s), req).await;
        assert_eq!(
            (r.status(), r.headers().get(CONTENT_TYPE).map(|v| v.to_str().expect("text"))),
            (StatusCode::OK, Some("text/event-stream"))
        );
        drop(r);

        let tag = |label: &str| json!({ "label": label });
        let refused = [
            ("POST", "/dredgr/v1/tags", vec![], "missing"),
            ("POST", "/dredgr/v1/tags", vec![("x-dredgr-csrf", "wrong")], "wrong"),
            ("POST", "/dredgr/v1/tags", vec![("x-dredgr-csrf", b.as_str())], "the cookie, not the token"),
            (
                "POST",
                "/dredgr/v1/tags",
                vec![("x-dredgr-csrf", csrf_a.as_str()), ("origin", "http://evil.example")],
                "cross-origin",
            ),
            ("PUT", "/dredgr/v1/tags/1", vec![], "PUT"),
            ("PATCH", "/dredgr/v1/settings", vec![], "PATCH"),
            ("DELETE", "/dredgr/v1/tags/1", vec![], "DELETE"),
        ];
        for (method, uri, headers, what) in refused {
            let got = as_login(s, method, uri, &a, &headers, Some(tag("csrf-no"))).await;
            assert_kind(&doc, &got, ProblemType::Csrf, what);
        }
        let ok = as_login(
            s,
            "POST",
            "/dredgr/v1/tags",
            &a,
            &[("x-dredgr-csrf", &csrf_a), ("origin", "http://localhost:9696")],
            Some(tag("csrf-a")),
        )
        .await;
        assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
        assert_eq!(
            as_login(s, "POST", "/dredgr/v1/tags", &a, &[("x-dredgr-csrf", &csrf_a)], Some(tag("csrf-b"))).await.status,
            StatusCode::CREATED,
            "no Origin"
        );
        assert_eq!(
            send_json(s, "POST", "/dredgr/v1/tags", tag("csrf-key")).await.status,
            StatusCode::CREATED,
            "the key needs no token"
        );
        let labels: Vec<Value> = ask(s, "GET", "/dredgr/v1/tags", Some("k/y+1"))
            .await
            .body
            .as_array()
            .expect("tags")
            .iter()
            .map(|t| t["label"].clone())
            .collect();
        assert!(!labels.contains(&json!("csrf-no")) && labels.contains(&json!("csrf-a")), "{labels:?}");

        for (body, what) in [
            (json!({ "password": "pw-2" }), "missing"),
            (json!({ "password": "pw-2", "currentPassword": "nope" }), "wrong"),
        ] {
            let got = as_login(s, "PUT", "/dredgr/v1/auth", &a, &[("x-dredgr-csrf", &csrf_a)], Some(body)).await;
            assert_problem(&doc, &got, StatusCode::FORBIDDEN, what);
        }
        assert!(s.system.auth.check("admin", "pw-1").await.is_some(), "unchanged");
        let rule = json!({ "required": "disabledForLocalAddresses", "allowedHosts": ["Dredgr.LAN"], "trustCgnatIpAddresses": true });
        assert_problem(
            &doc,
            &as_login(s, "PUT", "/dredgr/v1/auth", &a, &[("x-dredgr-csrf", &csrf_a)], Some(rule.clone())).await,
            StatusCode::FORBIDDEN,
            "currentPassword",
        );
        let mut bad = rule.clone();
        bad["allowedHosts"] = json!(["no space"]);
        bad["currentPassword"] = json!("pw-1");
        assert_problem(
            &doc,
            &as_login(s, "PUT", "/dredgr/v1/auth", &a, &[("x-dredgr-csrf", &csrf_a)], Some(bad)).await,
            StatusCode::BAD_REQUEST,
            "allowedHosts",
        );
        let mut good = rule;
        good["currentPassword"] = json!("pw-1");
        let set = as_login(s, "PUT", "/dredgr/v1/auth", &a, &[("x-dredgr-csrf", &csrf_a)], Some(good)).await;
        assert_eq!(
            (set.status, set.body["required"].clone(), set.headers.get(SET_COOKIE).is_none()),
            (StatusCode::OK, json!("disabledForLocalAddresses"), true),
            "{}",
            set.body
        );
        let after = ask(s, "GET", "/dredgr/v1/settings", Some("k/y+1")).await.body;
        assert_eq!(
            (
                after["allowedHosts"].clone(),
                after["trustCgnatIpAddresses"].clone(),
                after["sources"]["allowedHosts"].clone()
            ),
            (json!(["dredgr.lan"]), json!(true), json!("api"))
        );
        let back = json!({ "required": "enabled", "allowedHosts": [], "trustCgnatIpAddresses": false, "currentPassword": "pw-1" });
        assert_eq!(
            as_login(s, "PUT", "/dredgr/v1/auth", &a, &[("x-dredgr-csrf", &csrf_a)], Some(back)).await.status,
            StatusCode::OK
        );
        let changed = as_login(
            s,
            "PUT",
            "/dredgr/v1/auth",
            &a,
            &[("x-dredgr-csrf", &csrf_a)],
            Some(json!({ "password": "pw-2", "currentPassword": "pw-1" })),
        )
        .await;
        assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
        let fresh = cookie_of(&changed);
        let csrf_fresh = changed.body["csrf"].as_str().expect("csrf").to_string();
        assert!(fresh.starts_with("DredgrAuth=") && fresh != a && csrf_fresh != csrf_a, "{fresh}");
        assert!(!set_cookie_of(&changed).contains("Max-Age"), "a browser-session cookie as before");
        for (old, what) in [(&a, "the changer's"), (&b, "another")] {
            assert_eq!(
                as_login(s, "GET", "/dredgr/v1/indexers", old, &[], None).await.status,
                StatusCode::UNAUTHORIZED,
                "{what}"
            );
        }
        assert_eq!(as_login(s, "GET", "/dredgr/v1/indexers", &fresh, &[], None).await.status, StatusCode::OK);
        assert_eq!(login_rows(&fx).await.len(), 1);

        assert_kind(
            &doc,
            &as_login(s, "POST", "/dredgr/v1/auth/logout", &fresh, &[], None).await,
            ProblemType::Csrf,
            "logout",
        );
        let out = as_login(s, "POST", "/dredgr/v1/auth/logout", &fresh, &[("x-dredgr-csrf", &csrf_fresh)], None).await;
        assert_eq!(
            (out.status, set_cookie_of(&out), out.body["signedIn"].clone()),
            (StatusCode::OK, "DredgrAuth=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0".to_string(), json!(false))
        );
        assert_eq!(as_login(s, "GET", "/dredgr/v1/indexers", &fresh, &[], None).await.status, StatusCode::UNAUTHORIZED);
        assert!(login_rows(&fx).await.is_empty());

        let d = cookie_of(&post_login(s, json!({ "username": "admin", "password": "pw-2" }), &[]).await);
        assert_eq!(as_login(s, "GET", "/dredgr/v1/indexers", &d, &[], None).await.status, StatusCode::OK);
        assert_eq!(
            send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "authenticationMethod": "external" })).await.status,
            StatusCode::OK
        );
        assert_eq!(
            send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "authenticationMethod": "forms" })).await.status,
            StatusCode::OK
        );
        assert_eq!(as_login(s, "GET", "/dredgr/v1/indexers", &d, &[], None).await.status, StatusCode::UNAUTHORIZED);
        assert!(
            login_rows(&fx).await.is_empty() && s.system.auth.logins.is_empty(),
            "a change of the method ends every session"
        );
        let e = cookie_of(&post_login(s, json!({ "username": "admin", "password": "pw-2" }), &[]).await);
        assert_eq!(
            send_json(s, "PUT", "/dredgr/v1/auth", json!({ "required": "disabledForLocalAddresses" })).await.status,
            StatusCode::OK
        );
        assert_eq!(
            as_login(s, "GET", "/dredgr/v1/indexers", &e, &[], None).await.status,
            StatusCode::OK,
            "`required` is no change of the login"
        );
        fx.done().await;
    }

    /// A session ends 7 days unused (sliding with use, a "remember me" cookie sent again so the
    /// browser's slides too) and 30 days after its login however used, by the request path's
    /// clock; an imported (10,000-iteration) hash is made stronger at the first login
    /// without ending a session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_ends_unused_or_old_and_an_old_hash_is_upgraded() {
        use crate::auth::logins::{IDLE, LIFETIME};
        let fx = Stored::new("", "logins-clock").await;
        let s = &fx.state;
        let (salt, mut out) = ([7u8; 16], [0u8; 32]);
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA512,
            std::num::NonZeroU32::new(10_000).expect("n"),
            &salt,
            b"pw",
            &mut out,
        );
        let imported = format!(
            "pbkdf2-sha512$10000${}${}",
            dredgr_engine::filter::base64_encode(&salt),
            dredgr_engine::filter::base64_encode(&out)
        );
        s.system.auth.set(Some(crate::auth::User::from_rows("me".into(), &imported).expect("user")));
        s.system
            .settings
            .lock()
            .expect("settings")
            .set(crate::settings::Name::AuthenticationMethod, "forms", crate::settings::Source::Api)
            .expect("forms");
        let t0 = 2_000_000_000;
        s.system.clock.set(t0);
        let kept = post_login(s, json!({ "username": "me", "password": "pw", "rememberMe": true }), &[]).await;
        let unused = post_login(s, json!({ "username": "me", "password": "pw" }), &[]).await;
        assert_eq!((kept.status, unused.status), (StatusCode::OK, StatusCode::OK));
        let (kept, unused) = (cookie_of(&kept), cookie_of(&unused));
        let (_, hash) = fx.store.call(|c| crate::store::settings::user(c)).await.expect("user").expect("stored");
        assert!(
            hash.starts_with("pbkdf2-sha512$210000$") && !s.system.auth.user().expect("user").hash.outdated(),
            "{hash}"
        );
        let get = |cookie: String| async move { as_login(s, "GET", "/dredgr/v1/indexers", &cookie, &[], None).await };
        s.system.clock.set(t0 + 30);
        assert!(set_cookie_of(&get(kept.clone()).await).is_empty(), "within a minute nothing is sent again");
        s.system.clock.set(t0 + IDLE - 1);
        let used = get(kept.clone()).await;
        assert_eq!(used.status, StatusCode::OK);
        assert_eq!(set_cookie_of(&used), format!("{kept}; Path=/; HttpOnly; SameSite=Strict; Max-Age={IDLE}"));
        let rows = login_rows(&fx).await;
        assert!(
            rows.iter().any(|r| r.remember && r.last_used == t0 + IDLE - 1),
            "written through: {:?}",
            rows.iter().map(|r| r.last_used).collect::<Vec<_>>()
        );
        s.system.clock.set(t0 + IDLE);
        assert_eq!(get(unused.clone()).await.status, StatusCode::UNAUTHORIZED, "7 days unused");
        for day in [13, 19, 25, 29] {
            s.system.clock.set(t0 + day * 86_400);
            let got = get(kept.clone()).await;
            assert_eq!(got.status, StatusCode::OK, "day {day}");
            if day == 29 {
                assert!(
                    set_cookie_of(&got).ends_with("; Max-Age=86400"),
                    "never past the 30 days: {}",
                    set_cookie_of(&got)
                );
            }
        }
        s.system.clock.set(t0 + LIFETIME);
        assert_eq!(get(kept.clone()).await.status, StatusCode::UNAUTHORIZED, "30 days after the login");
        assert!(login_rows(&fx).await.is_empty(), "both rows deleted");
        fx.done().await;
    }

    /// The GUI's login: anyone reads how it signs in, the username only with
    /// the key; `PUT /auth` refuses `basic`, `forms` without a user, a first user without a
    /// password and values out of bounds, changing nothing; a user set is kept in the store
    /// (lower case, hashed) and checked; nothing secret is in an answer or the log.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_login_is_set_and_kept_and_never_shown() {
        use crate::settings::{Name, Settings, Source};
        let fx = Stored::new("", "auth").await;
        let s = &fx.state;
        let doc = document("");
        let mut tail = crate::log::tail();
        let refused = |doc: &Value, got: &Got, status: StatusCode, why: &str| {
            assert_problem(doc, got, status, why);
            let detail = got.body["detail"].as_str().unwrap_or("");
            assert!(
                detail.contains(why)
                    && (detail.starts_with("The body is not") || detail.ends_with("Nothing was changed.")),
                "{why}: {detail}"
            );
        };
        let open = json!({ "method": "none", "required": "enabled", "loginSet": false, "signedIn": false, "username": null, "passwordSet": false, "csrf": null });
        let got = ask(s, "GET", "/dredgr/v1/auth", None).await;
        assert_eq!((got.status, got.body.clone()), (StatusCode::OK, open.clone()));
        let got = ask(s, "GET", "/dredgr/v1/auth", Some("k/y+1")).await;
        assert_eq!(
            got.body,
            json!({ "method": "none", "required": "enabled", "loginSet": false, "signedIn": true, "username": null, "passwordSet": false, "csrf": null })
        );
        let got = send(
            s,
            "PUT",
            "/dredgr/v1/auth",
            None,
            Some(("application/json", json!({ "method": "external" }).to_string())),
        )
        .await;
        assert_eq!(got.status, StatusCode::UNAUTHORIZED, "a change needs the key");

        for (body, why) in [
            (json!({ "method": "forms" }), "forms needs a login"),
            (json!({ "method": "basic", "username": "me", "password": "pw" }), "basic is no longer supported"),
            (json!({ "username": "me" }), "a first login needs both"),
            (json!({ "password": "pw" }), "a first login needs both"),
            (json!({ "username": " me", "password": "pw" }), "username: "),
            (json!({ "username": "me", "password": "" }), "password: a password is 1 to 1024 bytes"),
            (json!({ "username": "me", "password": "x".repeat(1025) }), "password: a password is 1 to 1024 bytes"),
            (json!({ "required": "always" }), "always"),
        ] {
            let got = send_json(s, "PUT", "/dredgr/v1/auth", body.clone()).await;
            refused(&doc, &got, StatusCode::BAD_REQUEST, why);
        }
        let got = send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "authenticationMethod": "forms" })).await;
        refused(&doc, &got, StatusCode::BAD_REQUEST, "forms needs a login");
        assert_eq!(ask(s, "GET", "/dredgr/v1/auth", None).await.body, open, "nothing changed");
        assert_eq!(fx.store.call(|c| crate::store::settings::user(c)).await.expect("user"), None);

        let got = send_json(s, "PUT", "/dredgr/v1/auth", json!({ "method": "forms", "required": "disabledForLocalAddresses", "username": "Admin", "password": "s3cret-PW" })).await;
        assert_eq!(
            (got.status, got.body.clone()),
            (
                StatusCode::OK,
                json!({ "method": "forms", "required": "disabledForLocalAddresses", "loginSet": true, "signedIn": true, "username": "admin", "passwordSet": true, "csrf": null })
            )
        );
        let got = ask(s, "GET", "/dredgr/v1/auth", None).await;
        assert_eq!(
            got.body,
            json!({ "method": "forms", "required": "disabledForLocalAddresses", "loginSet": true, "signedIn": false, "username": null, "passwordSet": false, "csrf": null }),
            "no username without the key"
        );
        let (name, hash) = fx.store.call(|c| crate::store::settings::user(c)).await.expect("user").expect("stored");
        assert_eq!(name, "admin");
        let stored = crate::auth::Hash::parse(&hash).expect("a hash");
        assert!(hash.starts_with("pbkdf2-sha512$210000$") && stored.verify("s3cret-PW") && !hash.contains("s3cret"));
        assert!(s.system.auth.check("ADMIN", "s3cret-PW").await.is_some());
        let rows = fx.store.call(|c| crate::store::settings::load(c)).await.expect("rows");
        assert!(
            rows.contains(&("authenticationMethod".into(), "forms".into()))
                && !rows.iter().any(|(n, _)| n.starts_with("authU") || n.starts_with("authP")),
            "{rows:?}"
        );
        let settings = ask(s, "GET", "/dredgr/v1/settings", Some("k/y+1")).await.body;
        assert_eq!(
            (
                settings["authenticationMethod"].clone(),
                settings["sources"]["authenticationMethod"].clone(),
                settings["authenticationRequired"].clone()
            ),
            (json!("forms"), json!("api"), json!("disabledForLocalAddresses"))
        );

        let got = send_json(s, "PUT", "/dredgr/v1/auth", json!({ "password": "n3w-PW" })).await;
        assert_eq!((got.status, got.body["username"].clone()), (StatusCode::OK, json!("admin")));
        assert!(
            s.system.auth.check("admin", "s3cret-PW").await.is_none()
                && s.system.auth.check("admin", "n3w-PW").await.is_some()
        );
        let got = send_json(s, "PUT", "/dredgr/v1/auth", json!({ "username": "Root" })).await;
        assert_eq!(got.body["username"], "root");
        assert!(
            s.system.auth.check("root", "n3w-PW").await.is_some()
                && s.system.auth.check("admin", "n3w-PW").await.is_none()
        );
        let got = send_json(
            s,
            "PATCH",
            "/dredgr/v1/settings",
            json!({ "authenticationMethod": "external", "allowedHosts": ["NAS.lan"], "trustCgnatIpAddresses": true }),
        )
        .await;
        assert_eq!(
            (got.status, got.body["allowedHosts"].clone(), got.body["trustCgnatIpAddresses"].clone()),
            (StatusCode::OK, json!(["nas.lan"]), json!(true))
        );
        assert_eq!(ask(s, "GET", "/dredgr/v1/auth", None).await.body["loginSet"], true, "external: a proxy signs in");

        let env = vec![(Name::AuthenticationMethod, "external".to_string(), Source::Environment)];
        *s.system.settings.lock().expect("lock") = Settings::resolve(&env, &[]).expect("env");
        let got = send_json(s, "PUT", "/dredgr/v1/auth", json!({ "method": "forms", "password": "other-PW" })).await;
        refused(&doc, &got, StatusCode::CONFLICT, "DREDGR_AUTHENTICATION_METHOD");
        assert!(s.system.auth.check("root", "n3w-PW").await.is_some(), "nothing changed");
        assert_eq!(
            send_json(s, "PUT", "/dredgr/v1/auth", json!({ "password": "other-PW" })).await.status,
            StatusCode::OK
        );

        let mut lines = Vec::new();
        while let Ok(next) = tokio::time::timeout(Duration::from_millis(50), tail.next()).await {
            if let Ok(l) = next {
                lines.push(l.message.to_string());
            }
        }
        let debug = format!("{:?}", s.system.auth);
        for secret in ["s3cret", "n3w-PW", "other-PW", &hash[21..40]] {
            assert!(
                !lines.iter().any(|l| l.contains(secret))
                    && !debug.contains(secret)
                    && !settings.to_string().contains(secret),
                "{secret} shown"
            );
        }
        assert!(debug.contains("root"), "{debug}");
        fx.done().await;
    }

    /// The settings: the file's are the file's (409, nothing changed); the others
    /// are checked whole, saved, and the live ones used at once; the address and URL base wait
    /// for the next start, which reads them from the store; the API key is never shown.
    #[tokio::test]
    async fn settings_are_kept_and_used_as_they_say() {
        use crate::settings::{Name, Settings};
        let fx = Stored::new("", "settings").await;
        let s = &fx.state;
        let doc = document("");
        let file = vec![(Name::CertificateValidation, "disabled".to_string(), crate::settings::Source::File)];
        *s.system.settings.lock().expect("lock") = Settings::resolve(&file, &[]).expect("file");
        s.deadline.set(Duration::from_secs(95));
        s.system.validation.set(crate::tls::Validation::Disabled);
        let rows = || async { fx.store.call(|c| crate::store::settings::load(c)).await.expect("rows") };

        let got = ask(s, "GET", "/dredgr/v1/settings", Some("k/y+1")).await;
        assert_eq!(
            got.body,
            json!({
                "deadlineSeconds": 95, "certificateValidation": "disabled", "listen": "127.0.0.1:9696", "urlBase": "",
                "sources": { "deadlineSeconds": "default", "certificateValidation": "file", "listen": "default", "urlBase": "default", "globalProxy": "default", "definitionsUrl": "default", "historyDays": "default", "logLevel": "default", "backupFolder": "default", "backupIntervalDays": "default", "backupRetentionDays": "default", "authenticationMethod": "default", "authenticationRequired": "default", "allowedHosts": "default", "trustCgnatIpAddresses": "default", "offerBlocklistedDefinitions": "default" },
                "defaults": {
                    "deadlineSeconds": 95, "certificateValidation": "enabled", "listen": "127.0.0.1:9696", "urlBase": "", "globalProxy": null,
                    "definitionsUrl": crate::upstream::DEFAULT_URL, "historyDays": 30, "logLevel": "info",
                    "backupFolder": "", "backupIntervalDays": 7, "backupRetentionDays": 28, "authenticationMethod": "none", "authenticationRequired": "enabled", "allowedHosts": [], "trustCgnatIpAddresses": false, "offerBlocklistedDefinitions": false,
                },
                "listenInUse": "127.0.0.1:9696", "urlBaseInUse": "", "globalProxy": null,
                "definitionsUrl": crate::upstream::DEFAULT_URL, "historyDays": 30, "logLevel": "info",
                "backupFolder": "", "backupFolderInUse": s.system.data_dir.join("backups").to_string_lossy(), "backupIntervalDays": 7, "backupRetentionDays": 28, "authenticationMethod": "none", "authenticationRequired": "enabled", "allowedHosts": [], "trustCgnatIpAddresses": false, "offerBlocklistedDefinitions": false,
            })
        );
        assert!(!got.body.to_string().contains("k/y+1"));

        let got = send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "deadlineSeconds": 30, "listen": "0.0.0.0:9697", "urlBase": "dredgr/", "historyDays": 0, "backupFolder": "elsewhere", "backupIntervalDays": 1 })).await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_eq!(
            (
                got.body["deadlineSeconds"].clone(),
                got.body["listen"].clone(),
                got.body["urlBase"].clone(),
                got.body["historyDays"].clone()
            ),
            (json!(30), json!("0.0.0.0:9697"), json!("/dredgr"), json!(0))
        );
        assert_eq!(
            (got.body["listenInUse"].clone(), got.body["urlBaseInUse"].clone()),
            (json!("127.0.0.1:9696"), json!(""))
        );
        assert_eq!(
            got.body["sources"],
            json!({ "deadlineSeconds": "api", "certificateValidation": "file", "listen": "api", "urlBase": "api", "globalProxy": "default", "definitionsUrl": "default", "historyDays": "api", "logLevel": "default", "backupFolder": "api", "backupIntervalDays": "api", "backupRetentionDays": "default", "authenticationMethod": "default", "authenticationRequired": "default", "allowedHosts": "default", "trustCgnatIpAddresses": "default", "offerBlocklistedDefinitions": "default" })
        );
        assert_eq!(
            (got.body["backupFolderInUse"].clone(), got.body["backupIntervalDays"].clone()),
            (json!(s.system.data_dir.join("elsewhere").to_string_lossy()), json!(1)),
            "the scheduled backups' folder and interval in use from the next check"
        );
        assert_eq!(s.deadline.get(), Duration::from_secs(30), "in use at once");
        assert_eq!(s.system.settings.lock().expect("lock").values.history_days, 0, "in use at once");
        assert_eq!(s.url_base, "", "the URL base waits for the next start");
        let saved = vec![
            ("backupFolder".to_string(), "elsewhere".to_string()),
            ("backupIntervalDays".into(), "1".into()),
            ("deadlineSeconds".into(), "30".into()),
            ("historyDays".into(), "0".into()),
            ("listen".into(), "0.0.0.0:9697".into()),
            ("urlBase".into(), "/dredgr".into()),
        ];
        assert_eq!(rows().await, saved);

        for (body, status, says) in [
            (
                json!({ "certificateValidation": "enabled" }),
                StatusCode::CONFLICT,
                "Set at start by the config file's certificate_validation",
            ),
            (
                json!({ "deadlineSeconds": 40, "certificateValidation": "disabled" }),
                StatusCode::CONFLICT,
                "certificate_validation",
            ),
            (
                json!({ "deadlineSeconds": 0 }),
                StatusCode::BAD_REQUEST,
                "deadlineSeconds: 0 s is not between 1 and 600 s",
            ),
            (json!({ "deadlineSeconds": 50, "listen": "nowhere" }), StatusCode::BAD_REQUEST, "listen: "),
            (json!({ "deadlineSeconds": 50, "urlBase": "/a b" }), StatusCode::BAD_REQUEST, "urlBase: "),
            (
                json!({ "deadlineSeconds": 50, "definitionsUrl": "ftp://a/p.zip" }),
                StatusCode::BAD_REQUEST,
                "definitionsUrl: \"ftp://a/p.zip\" is not an http or https URL",
            ),
            (
                json!({ "deadlineSeconds": 50, "historyDays": 36_501 }),
                StatusCode::BAD_REQUEST,
                "historyDays: 36501 days is not between 0 and 36500",
            ),
            (json!({ "deadlineSeconds": -1 }), StatusCode::BAD_REQUEST, "expected u64"),
            (json!({ "deadline": 50 }), StatusCode::BAD_REQUEST, "unknown field `deadline`"),
            (json!({ "apiKey": "new" }), StatusCode::BAD_REQUEST, "unknown field `apiKey`"),
        ] {
            let got = send_json(s, "PATCH", "/dredgr/v1/settings", body.clone()).await;
            assert_problem(&doc, &got, status, &body.to_string());
            assert!(got.body["detail"].as_str().expect("detail").contains(says), "{body}: {}", got.body);
        }
        assert_eq!(s.deadline.get(), Duration::from_secs(30), "nothing changed");
        assert_eq!(rows().await, saved, "nothing saved");
        assert_eq!(send_json(s, "PATCH", "/dredgr/v1/settings", json!({})).await.status, StatusCode::OK);
        assert_eq!(rows().await, saved);

        let got = send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "logLevel": "warn" })).await;
        assert_eq!(
            (got.status, got.body["logLevel"].clone(), got.body["sources"]["logLevel"].clone()),
            (StatusCode::OK, json!("warn"), json!("api"))
        );
        assert_eq!(crate::log::level(), crate::log::Level::Warn, "in use at once");
        assert_problem(
            &doc,
            &send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "logLevel": "trace" })).await,
            StatusCode::BAD_REQUEST,
            "trace",
        );
        let got = ask(s, "DELETE", "/dredgr/v1/settings/logLevel", Some("k/y+1")).await;
        assert_eq!((got.status, got.body["logLevel"].clone()), (StatusCode::OK, json!("info")));
        assert_eq!(crate::log::level(), crate::log::Level::Info);
        assert_eq!(rows().await, saved);

        let got = send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "definitionsUrl": "" })).await;
        assert_eq!(
            (got.status, got.body["definitionsUrl"].clone(), got.body["sources"]["definitionsUrl"].clone()),
            (StatusCode::OK, json!(""), json!("api"))
        );
        assert_eq!(s.system.settings.lock().expect("lock").values.definitions_url, "");
        let got = ask(s, "DELETE", "/dredgr/v1/settings/definitionsUrl", Some("k/y+1")).await;
        assert_eq!(
            (got.status, got.body["definitionsUrl"].clone()),
            (StatusCode::OK, json!(crate::upstream::DEFAULT_URL))
        );
        assert_eq!(rows().await, saved);

        let got = ask(s, "DELETE", "/dredgr/v1/settings/deadlineSeconds", Some("k/y+1")).await;
        assert_eq!(
            (got.status, got.body["deadlineSeconds"].clone(), got.body["sources"]["deadlineSeconds"].clone()),
            (StatusCode::OK, json!(95), json!("default"))
        );
        assert_eq!(s.deadline.get(), Duration::from_secs(95));
        assert_problem(
            &doc,
            &ask(s, "DELETE", "/dredgr/v1/settings/certificateValidation", Some("k/y+1")).await,
            StatusCode::CONFLICT,
            "file's",
        );
        assert_problem(
            &doc,
            &ask(s, "DELETE", "/dredgr/v1/settings/deadline_s", Some("k/y+1")).await,
            StatusCode::NOT_FOUND,
            "unknown",
        );
        let saved = rows().await;
        assert_eq!(
            saved,
            vec![
                ("backupFolder".to_string(), "elsewhere".to_string()),
                ("backupIntervalDays".into(), "1".into()),
                ("historyDays".into(), "0".into()),
                ("listen".into(), "0.0.0.0:9697".into()),
                ("urlBase".into(), "/dredgr".into())
            ]
        );

        let next = Settings::resolve(&file, &saved).expect("next start");
        assert_eq!(
            (
                next.values.listen.to_string(),
                next.values.url_base.as_str(),
                next.values.certificate_validation,
                next.values.history_days
            ),
            ("0.0.0.0:9697".to_string(), "/dredgr", crate::tls::Validation::Disabled, 0)
        );
        assert_eq!(
            (next.values.backup_folder.as_str(), next.values.backup_interval_days, next.values.backup_retention_days),
            ("elsewhere", 1, 28)
        );
        let next = Settings::resolve(&[(Name::UrlBase, "/f".into(), crate::settings::Source::File)], &saved)
            .expect("the file wins");
        assert_eq!((next.values.url_base.as_str(), next.source(Name::UrlBase)), ("/f", crate::settings::Source::File));

        let given = [
            (Name::LogLevel, "warn".to_string(), crate::settings::Source::Environment),
            (Name::HistoryDays, "7".to_string(), crate::settings::Source::Flag),
        ];
        *s.system.settings.lock().expect("lock") = Settings::resolve(&given, &saved).expect("given");
        assert_problem(
            &doc,
            &ask(s, "DELETE", "/dredgr/v1/settings/logLevel", Some("k/y+1")).await,
            StatusCode::CONFLICT,
            "Set at start by DREDGR_LOG_LEVEL:",
        );
        let got =
            send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "deadlineSeconds": 20, "historyDays": 3 })).await;
        assert_problem(&doc, &got, StatusCode::CONFLICT, "Set at start by --history-days:");
        let got = ask(s, "GET", "/dredgr/v1/settings", Some("k/y+1")).await.body;
        assert_eq!(
            (
                got["sources"]["logLevel"].as_str(),
                got["sources"]["historyDays"].as_str(),
                got["historyDays"].as_u64(),
                got["deadlineSeconds"].as_u64()
            ),
            (Some("environment"), Some("flag"), Some(7), Some(95)),
            "nothing changed"
        );

        *s.system.settings.lock().expect("lock") = Settings::default();
        let got = send_json(
            s,
            "PATCH",
            "/dredgr/v1/settings",
            json!({ "certificateValidation": "disabledForLocalAddresses" }),
        )
        .await;
        assert_eq!((got.status, got.body["sources"]["certificateValidation"].clone()), (StatusCode::OK, json!("api")));
        assert_eq!(s.system.validation.get(), crate::tls::Validation::DisabledForLocalAddresses);

        let given = json!({ "globalProxy": { "kind": "socks5", "host": "[::1]", "port": 1080, "username": "gu", "password": "gp/9", "bypass": [" *.example.org ", "192.168.1.*"] } });
        let got = send_json(s, "PATCH", "/dredgr/v1/settings", given).await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        let unseen = json!({ "failingSince": null, "lastFailure": null, "lastFailureReason": null, "lastCheck": null, "lastCheckOk": null });
        assert_eq!(
            got.body["globalProxy"],
            json!({ "kind": "socks5", "host": "::1", "port": 1080, "username": "gu", "passwordSet": true, "bypass": ["*.example.org", "192.168.1.*"], "bypassLocal": true, "status": unseen })
        );
        assert_eq!(got.body["sources"]["globalProxy"], "api");
        assert!(!got.body.to_string().contains("gp/9"));
        let live = s.system.global_proxy.get().expect("in use at once");
        assert_eq!((live.proxy.address().as_str(), live.proxy.password.as_str()), ("[::1]:1080", "gp/9"));
        assert!(!live.carries("a.example.org") && !live.carries("localhost") && live.carries("tracker.example"));
        let kept = json!({ "globalProxy": { "kind": "socks5", "host": "::1", "port": 1081, "username": "gu", "bypassLocal": false } });
        let got = send_json(s, "PATCH", "/dredgr/v1/settings", kept).await;
        assert_eq!(
            (got.status, got.body["globalProxy"]["bypass"].clone(), got.body["globalProxy"]["passwordSet"].clone()),
            (StatusCode::OK, json!([]), json!(true))
        );
        let live = s.system.global_proxy.get().expect("in use");
        assert_eq!((live.proxy.port, live.proxy.password.as_str(), live.carries("localhost")), (1081, "gp/9", true));
        s.system.global_proxy.failed(&live.proxy, 20, "refused".into());
        let at = |t: i64| json!(crate::native::indexers::at(t));
        let shown = ask(s, "GET", "/dredgr/v1/settings", Some("k/y+1")).await.body;
        assert_eq!(
            shown["globalProxy"]["status"],
            json!({ "failingSince": at(20), "lastFailure": at(20), "lastFailureReason": "refused", "lastCheck": at(20), "lastCheckOk": false }),
            "{shown}"
        );
        s.system.global_proxy.worked(&live.proxy, 21);
        let shown = ask(s, "GET", "/dredgr/v1/settings", Some("k/y+1")).await.body;
        assert_eq!(
            (
                shown["globalProxy"]["status"]["failingSince"].clone(),
                shown["globalProxy"]["status"]["lastCheck"].clone(),
                shown["globalProxy"]["status"]["lastCheckOk"].clone()
            ),
            (Value::Null, at(21), json!(true)),
            "{shown}"
        );
        let stored = rows().await.into_iter().find(|r| r.0 == "globalProxy").expect("stored").1;
        assert_eq!(
            Settings::resolve(&[], &[("globalProxy".into(), stored)])
                .expect("the next start")
                .values
                .global_proxy
                .as_ref(),
            Some(&*live)
        );
        for (body, says) in [
            (
                json!({ "globalProxy": { "kind": "socks5", "host": "p", "port": 1080, "username": "u", "password": "" } }),
                "globalProxy: SOCKS5 takes a user name and a password together",
            ),
            (
                json!({ "globalProxy": { "kind": "http", "host": "p", "port": 0 } }),
                "globalProxy: give the proxy's host and port",
            ),
            (
                json!({ "globalProxy": { "kind": "http", "host": "p", "port": 1, "bypass": ["http://x/"] } }),
                "globalProxy: the bypass entry",
            ),
            (json!({ "globalProxy": { "kind": "ftp", "host": "p", "port": 1 } }), "unknown variant"),
        ] {
            let got = send_json(s, "PATCH", "/dredgr/v1/settings", body.clone()).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, &body.to_string());
            assert!(got.body["detail"].as_str().expect("detail").contains(says), "{body}: {}", got.body);
        }
        assert_eq!(s.system.global_proxy.get().map(|g| g.proxy.port), Some(1081), "nothing changed");
        let got = send_json(
            s,
            "PATCH",
            "/dredgr/v1/settings",
            json!({ "globalProxy": { "kind": "http", "host": "proxy.lan", "port": 3128 } }),
        )
        .await;
        assert_eq!(
            (got.status, got.body["globalProxy"]["passwordSet"].clone()),
            (StatusCode::OK, json!(false)),
            "{}",
            got.body
        );
        assert_eq!(s.system.global_proxy.get().map(|g| g.proxy.password.clone()), Some(String::new()));
        let got = ask(s, "DELETE", "/dredgr/v1/settings/globalProxy", Some("k/y+1")).await;
        assert_eq!(
            (got.status, got.body["globalProxy"].clone(), got.body["sources"]["globalProxy"].clone()),
            (StatusCode::OK, Value::Null, json!("default"))
        );
        assert!(s.system.global_proxy.get().is_none(), "off at once");
        assert!(!rows().await.iter().any(|r| r.0 == "globalProxy"));

        fx.store.close().await;
        let got = send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "deadlineSeconds": 20 })).await;
        assert_problem(&doc, &got, StatusCode::SERVICE_UNAVAILABLE, "stopped");
        assert_eq!(s.deadline.get(), Duration::from_secs(95), "a stopped store changes nothing");
        let _ = std::fs::remove_dir_all(&fx.dir);
    }

    /// Two patterns one path reaches are the same pattern (another method), or one is the other
    /// with words for some of its parameters: the router takes the one with the fewest. Never two
    /// each with a word where the other has a parameter (`/a/{x}`, `/{y}/b`): neither would be
    /// the path's.
    #[test]
    fn no_two_routes_overlap() {
        for a in ROUTES {
            for b in ROUTES {
                let (pa, pb): (Vec<&str>, Vec<&str>) = (a.op.path.split('/').collect(), b.op.path.split('/').collect());
                let word = |s: &str| !s.starts_with('{');
                let apart = pa.len() != pb.len() || pa.iter().zip(&pb).any(|(x, y)| word(x) && word(y) && x != y);
                let a_more = pa.iter().zip(&pb).any(|(x, y)| word(x) && !word(y));
                let b_more = pa.iter().zip(&pb).any(|(x, y)| !word(x) && word(y));
                assert!(
                    apart || !(a_more && b_more),
                    "{} and {} reach the same paths, neither before the other",
                    a.op.path,
                    b.op.path
                );
                assert!(
                    !pa.iter().any(|x| x.is_empty() && !std::ptr::eq(x, &pa[0])),
                    "{}: an empty segment",
                    a.op.path
                );
            }
            let names: Vec<&str> =
                a.op.path.split('/').filter_map(|x| x.strip_prefix('{').and_then(|n| n.strip_suffix('}'))).collect();
            assert_eq!(
                a.op.params.iter().map(|p| p.0).collect::<Vec<_>>(),
                names,
                "{}: the documented parameters, in the path's order",
                a.op.path
            );
        }
    }

    #[test]
    fn path_parameters_are_matched_and_decoded() {
        let m = |pattern, path| matches(pattern, path);
        assert_eq!(m("/indexers/{id}", "/indexers/12"), Some(vec![("id", "12".to_string())]));
        assert_eq!(m("/indexers/{id}", "/indexers/a%2Fb%20c+d"), Some(vec![("id", "a/b c+d".to_string())]));
        assert_eq!(m("/indexers/{id}", "/indexers/%C3%A9%zz%4"), Some(vec![("id", "é%zz%4".to_string())]));
        for path in ["/indexers/", "/indexers", "/indexers/1/", "/indexers/1/x", "/Indexers/1", "/indexers/%FF"] {
            assert_eq!(m("/indexers/{id}", path), None, "{path}");
        }
        assert_eq!(m("/system/status", "/system/status"), Some(Vec::new()));
    }

    /// The definitions of the folders, each with the settings an indexer of it takes: types,
    /// labels, defaults as the engine reads an unset one, options in order, which are secrets.
    #[tokio::test]
    async fn definitions_are_listed_with_their_settings() {
        let s = fixture("");
        let all = ask(&s, "GET", "/dredgr/v1/definitions", Some("k/y+1")).await;
        let files = std::fs::read_dir(RIG_DEFS)
            .expect("rig")
            .filter(|e| e.as_ref().is_ok_and(|e| e.path().extension().is_some_and(|x| x == "yml")))
            .count();
        let list = all.body.as_array().expect("array");
        assert_eq!(list.len(), files + dredgr_native::TRACKERS.len(), "the files and the native trackers");
        assert_eq!(list.iter().filter(|d| d["kind"] == "definition").count(), files);
        let probe = list.iter().find(|d| d["id"] == "dredgrprobejson").expect("probe listed");
        let one = ask(&s, "GET", "/dredgr/v1/definitions/dredgrprobejson", Some("k/y+1")).await;
        assert_eq!(&one.body, probe);
        let setting = |name: &str| {
            probe["settings"].as_array().expect("settings").iter().find(|x| x["name"] == name).cloned().expect(name)
        };
        assert_eq!(
            setting("flag"),
            json!({ "name": "flag", "type": "checkbox", "label": "A checkbox that is ticked by default", "default": "true", "options": [], "secret": false, "required": false, "help": null })
        );
        assert_eq!(setting("unflag")["default"], "false");
        assert_eq!(
            setting("word"),
            json!({ "name": "word", "type": "text", "label": "A text setting", "default": "hello world", "options": [], "secret": true, "required": false, "help": null })
        );
        assert_eq!(
            setting("mode")["options"],
            json!([{ "value": "main", "label": "main" }, { "value": "failfield", "label": "failfield" }])
        );
        assert_eq!(setting("mode")["secret"], false);
        let login = ask(&s, "GET", "/dredgr/v1/definitions/dredgrbenchlogin", Some("k/y+1")).await.body;
        assert_eq!(
            (login["name"].as_str(), login["privacy"].as_str(), login["language"].as_str()),
            (Some("dredgr bench login"), Some("private"), Some("en-US"))
        );
        assert_eq!(login["links"], json!(["http://127.0.0.1:18100/site/benchlogin/"]));

        // As Cardigann reads them: a multi-select's defaults joined by commas, a checkbox without
        // a default unticked, no `settings` key a user name and a password.
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-defs", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let base = std::fs::read_to_string(rig_def("dredgrbenchlogin")).expect("rig definition");
        let (head, tail) = base.split_once("settings:").expect("settings");
        let rest = &tail[tail.find("\nlogin:").expect("login")..];
        std::fs::write(dir.join("multi.yml"), format!("{head}settings:\n  - {{name: cats, type: multi-select, label: Cats, defaults: [b, a], options: {{a: A, b: B, c: C}}}}\n  - {{name: box, type: checkbox, label: Box}}\n  - {{name: note, type: info, label: Note, default: Read this}}\n{rest}")).expect("write");
        std::fs::write(dir.join("bare.yml"), format!("{head}{rest}")).expect("write");
        let s = state(
            "",
            System { catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![dir.clone()])), ..System::default() },
        );
        let multi = ask(&s, "GET", "/dredgr/v1/definitions/multi", Some("k/y+1")).await.body;
        assert_eq!(multi["settings"][0]["default"], "b,a");
        assert_eq!(multi["settings"][0]["options"][2], json!({ "value": "c", "label": "C" }));
        assert_eq!(
            (&multi["settings"][0]["secret"], &multi["settings"][1]["default"]),
            (&json!(false), &json!("false"))
        );
        assert_eq!(
            multi["settings"][2],
            json!({ "name": "note", "type": "info", "label": "Note", "default": "Read this", "options": [], "secret": true, "required": false, "help": null })
        );
        let bare = ask(&s, "GET", "/dredgr/v1/definitions/bare", Some("k/y+1")).await.body;
        assert_eq!(
            bare["settings"]
                .as_array()
                .expect("settings")
                .iter()
                .map(|x| (x["name"].as_str(), x["type"].as_str(), x["secret"].as_bool()))
                .collect::<Vec<_>>(),
            [(Some("username"), Some("text"), Some(true)), (Some("password"), Some("password"), Some(true))]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each definition says how far its file is verified: an upstream file as the corpus run
    /// recorded it (by its text, under any name), a file the run never saw at L0, compared with
    /// nothing.
    #[tokio::test]
    async fn definitions_say_how_far_they_are_verified() {
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-verified", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let upstream = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/indexers/definitions/v11");
        for (from, to) in [("1337x", "1337x"), ("aftershock", "renamed"), ("coastalcrew", "coastalcrew")] {
            std::fs::copy(format!("{upstream}/{from}.yml"), dir.join(format!("{to}.yml")))
                .unwrap_or_else(|e| panic!("{upstream}/{from}.yml: {e}; run rig/fetch.sh"));
        }
        let changed = std::fs::read_to_string(format!("{upstream}/1337x.yml")).expect("1337x") + "# changed\n";
        std::fs::write(dir.join("changed.yml"), changed).expect("write");
        let s = state(
            "",
            System {
                catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![dir.clone(), RIG_DEFS.into()])),
                ..System::default()
            },
        );
        let doc = document("");
        let all = ask(&s, "GET", "/dredgr/v1/definitions", Some("k/y+1")).await.body;
        assert_valid(
            &doc,
            &doc["paths"]["/definitions"]["get"]["responses"]["200"]["content"]["application/json"]["schema"],
            &all,
            "definitions",
        );
        let of = |id: &str| {
            all.as_array().expect("list").iter().find(|d| d["id"] == id).map(|d| d["verification"].clone()).expect(id)
        };
        let prowlarr =
            crate::coverage::of(&dredgr_engine::sha1::sha1(&std::fs::read(dir.join("1337x.yml")).expect("read")))
                .compared_with
                .expect("in the record");
        assert_eq!(
            of("1337x"),
            json!({ "level": "L3", "comparedWith": prowlarr, "declaredDifferences": [], "stoppedBy": null })
        );
        assert_eq!(
            of("renamed"),
            json!({ "level": "L3", "comparedWith": prowlarr, "declaredDifferences": ["custom category order"], "stoppedBy": null })
        );
        assert_eq!(
            of("coastalcrew"),
            json!({ "level": "L2", "comparedWith": prowlarr, "declaredDifferences": [], "stoppedBy": "L3 page generated, but neither dredgr nor Prowlarr keeps a row of it" })
        );
        let never = json!({ "level": "L0", "comparedWith": null, "declaredDifferences": [], "stoppedBy": null });
        assert_eq!((of("changed"), of("dredgrbenchlogin")), (never.clone(), never));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every file of the folders and what became of it: offered, refused and why, hidden by an
    /// earlier folder's file of the same id.
    #[tokio::test]
    async fn definition_files_say_what_became_of_each() {
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-files", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::copy(rig_def("dredgrbenchlogin"), dir.join("dredgrbenchlogin.yml")).expect("copy");
        std::fs::write(dir.join("broken.yml"), "id: broken\nname: [").expect("write");
        let s = state(
            "",
            System {
                catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![dir.clone(), RIG_DEFS.into()])),
                ..System::default()
            },
        );
        let doc = document("");
        let got = ask(&s, "GET", "/dredgr/v1/definition-files", Some("k/y+1")).await;
        assert_eq!(got.status, StatusCode::OK);
        assert_valid(
            &doc,
            &doc["paths"]["/definition-files"]["get"]["responses"]["200"]["content"]["application/json"]["schema"],
            &got.body,
            "definition files",
        );
        let list = got.body.as_array().expect("array");
        let rig = std::fs::read_dir(RIG_DEFS)
            .expect("rig")
            .filter(|e| e.as_ref().is_ok_and(|e| e.path().extension().is_some_and(|x| x == "yml")))
            .count();
        assert_eq!(list.len(), rig + 2);
        assert_eq!(list[0]["id"], "broken");
        assert_eq!(
            (&list[0]["state"], &list[0]["file"]),
            (&json!("refused"), &json!(dir.join("broken.yml").display().to_string()))
        );
        assert!(list[0]["reason"].as_str().expect("reason").contains("line "), "{}", list[0]);
        let login: Vec<&Value> = list.iter().filter(|f| f["id"] == "dredgrbenchlogin").collect();
        assert_eq!(
            login[0],
            &json!({ "id": "dredgrbenchlogin", "file": dir.join("dredgrbenchlogin.yml").display().to_string(), "state": "offered", "reason": null, "source": null })
        );
        assert_eq!(
            login[1],
            &json!({ "id": "dredgrbenchlogin", "file": rig_def("dredgrbenchlogin").display().to_string(), "state": "hidden", "reason": dir.join("dredgrbenchlogin.yml").display().to_string(), "source": null })
        );
        assert_eq!(list.iter().filter(|f| f["state"] == "offered").count(), rig);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The health checks: none while all is well; then an indexer whose definition is gone, one
    /// failing, one failing for over 6 hours, a refused definition file and a stopped store, most
    /// severe first; every indexer failing is an error; indexers switched off are left out, and
    /// all of them off is an error of its own.
    #[tokio::test]
    async fn health_checks_name_what_does_not_work() {
        let doc = document("");
        let schema =
            doc["paths"]["/health/checks"]["get"]["responses"]["200"]["content"]["application/json"]["schema"].clone();
        let checks = |s: Arc<State>| async move {
            let got = ask(&s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await;
            assert_eq!(got.status, StatusCode::OK, "{}", got.body);
            got.body
        };
        let healthy: Vec<IndexerConfig> = fixture_indexers().into_iter().filter(|c| c.id != 9).collect();
        let s = state_with(
            "",
            System {
                catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])),
                ..System::default()
            },
            healthy.clone(),
        );
        assert_eq!(checks(Arc::clone(&s)).await, json!([]));

        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-checks", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).expect("store");
        std::fs::write(dir.join("broken.yml"), "id: broken\nname: [").expect("write");
        let system = System {
            catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![dir.clone(), RIG_DEFS.into()])),
            store: Some(store.clone()),
            ..System::default()
        };
        let s = state_with("", system, fixture_indexers());
        let now = crate::indexer::unix_now();
        let fail = |id: u32, at: i64| {
            s.indexer(id).expect("indexer").record(
                &Err(crate::indexer::Failure {
                    message: "refused".into(),
                    upstream_429: None,
                    unsupported: false,
                    local: false,
                    status: None,
                    no_backoff: false,
                    login_rejected: false,
                }),
                crate::indexer::UnixMs::from_s(at),
            )
        };
        fail(7, now - 60);
        fail(2, now - health::FAILING_LONG_S - 1);
        fail(9, now);
        store.close().await;
        let got = checks(Arc::clone(&s)).await;
        assert_valid(&doc, &schema, &got, "health checks");
        assert_eq!(
            got,
            json!([
                { "check": "storeStopped", "level": "error", "message": "The store has stopped: changes are not saved. dredgr's log says why; restart dredgr.", "indexers": [], "definitions": [], "apps": [], "proxies": [], "webhooks": [] },
                { "check": "indexerDefinitionUnusable", "level": "error", "message": "Indexers that cannot search, their definition file missing or refused: gone.", "indexers": [9], "definitions": [], "apps": [], "proxies": [], "webhooks": [] },
                { "check": "indexersFailingLong", "level": "error", "message": "Indexers failing for 6 hours or more: probe.", "indexers": [2], "definitions": [], "apps": [], "proxies": [], "webhooks": [] },
                { "check": "indexersFailing", "level": "warning", "message": "Indexers failing: tz.", "indexers": [7], "definitions": [], "apps": [], "proxies": [], "webhooks": [] },
                { "check": "definitionsRefused", "level": "notice", "message": "Definition files dredgr cannot load in the folders its config lists, so their sites cannot be added: broken. Settings, Definitions says why for each.", "indexers": [], "definitions": ["broken"], "apps": [], "proxies": [], "webhooks": [] },
            ])
        );
        s.indexer(7).expect("indexer 7").record(&Ok(Default::default()), crate::indexer::UnixMs::from_s(now));
        let got = checks(Arc::clone(&s)).await;
        assert!(
            !got.as_array().expect("array").iter().any(|i| i["check"] == "indexersFailing"),
            "a site that answers again is no longer failing: {got}"
        );

        let s = state_with(
            "",
            System {
                catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])),
                ..System::default()
            },
            healthy.clone(),
        );
        for id in [1, 2, 7] {
            s.indexer(id).expect("indexer").record(
                &Err(crate::indexer::Failure {
                    message: "refused".into(),
                    upstream_429: None,
                    unsupported: false,
                    local: false,
                    status: None,
                    no_backoff: false,
                    login_rejected: false,
                }),
                crate::indexer::UnixMs::from_s(now),
            );
        }
        assert_eq!(
            checks(s).await,
            json!([{ "check": "indexersFailing", "level": "error", "message": "Indexers failing: login, probe, tz; no indexer works.", "indexers": [1, 2, 7], "definitions": [], "apps": [], "proxies": [], "webhooks": [] }])
        );

        let off = |ids: &[u32]| -> Vec<IndexerConfig> {
            healthy
                .iter()
                .cloned()
                .map(|mut c| {
                    c.options.enable = !ids.contains(&c.id);
                    c
                })
                .collect()
        };
        let catalogue = || System {
            catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])),
            ..System::default()
        };
        let failing = |s: &Arc<State>, ids: &[u32]| {
            for &id in ids {
                s.indexer(id).expect("indexer").record(
                    &Err(crate::indexer::Failure {
                        message: "refused".into(),
                        upstream_429: None,
                        unsupported: false,
                        local: false,
                        status: None,
                        no_backoff: false,
                        login_rejected: false,
                    }),
                    crate::indexer::UnixMs::from_s(now),
                );
            }
        };
        let s = state_with("", catalogue(), off(&[1]));
        failing(&s, &[1, 2]);
        assert_eq!(
            checks(Arc::clone(&s)).await,
            json!([{ "check": "indexersFailing", "level": "warning", "message": "Indexers failing: probe.", "indexers": [2], "definitions": [], "apps": [], "proxies": [], "webhooks": [] }])
        );
        failing(&s, &[7]);
        assert_eq!(
            checks(s).await,
            json!([{ "check": "indexersFailing", "level": "error", "message": "Indexers failing: probe, tz; no indexer works.", "indexers": [2, 7], "definitions": [], "apps": [], "proxies": [], "webhooks": [] }])
        );
        // Prowlarr's "No indexers enabled" error, failures or not.
        let s = state_with("", catalogue(), off(&[1, 2, 7]));
        failing(&s, &[2]);
        assert_eq!(
            checks(s).await,
            json!([{ "check": "noIndexersEnabled", "level": "error", "message": "No indexer is enabled: searches find nothing.", "indexers": [], "definitions": [], "apps": [], "proxies": [], "webhooks": [] }])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Settings waiting for a restart are a notice naming both values; refused
    /// downloaded definitions are a notice with nothing to do, ones in a folder the config
    /// lists a notice of their own, the user's own a warning saying what to do; one issue for
    /// the check.
    #[tokio::test]
    async fn health_says_what_waits_and_what_to_do() {
        let checks = |s: Arc<State>| async move {
            let got = ask(&s, "GET", &format!("{}/dredgr/v1/health/checks", s.url_base), Some("k/y+1")).await;
            assert_eq!(got.status, StatusCode::OK, "{}", got.body);
            got.body
                .as_array()
                .expect("array")
                .iter()
                .map(|i| {
                    (
                        i["check"].as_str().unwrap().to_string(),
                        i["level"].as_str().unwrap().to_string(),
                        i["message"].as_str().unwrap().to_string(),
                        i["definitions"].clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let data = std::env::temp_dir().join(format!("dredgr-native-{}-truth", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let (custom, downloads, listed) = (
            crate::config::custom_dir(&data),
            crate::upstream::dir(&data, crate::upstream::PROWLARR),
            data.join("listed"),
        );
        for d in [&custom, &downloads, &listed] {
            std::fs::create_dir_all(d).expect("dir");
        }
        crate::upstream::claim(&downloads).expect("a download folder");
        let broken = "name: [";
        let system = |dirs: Vec<std::path::PathBuf>| System {
            data_dir: data.clone(),
            catalogue: Arc::new(crate::catalogue::Catalogue::new(dirs)),
            ..System::default()
        };
        assert_eq!(checks(state("", system(vec![custom.clone(), downloads.clone()]))).await, []);
        std::fs::write(downloads.join("newly.yml"), format!("id: newly\n{broken}")).expect("write");
        let got = checks(state("", system(vec![custom.clone(), downloads.clone()]))).await;
        assert_eq!(got, [("definitionsRefused".into(), "notice".into(), "Downloaded definition files dredgr cannot load, so their sites cannot be added: newly. Nothing to do on your side: a later download or dredgr version may load them (Settings, Definitions says why).".into(), json!(["newly"]))]);
        std::fs::write(custom.join("mine.yml"), format!("id: mine\n{broken}")).expect("write");
        let got = checks(state("", system(vec![custom.clone(), downloads.clone()]))).await;
        assert_eq!(got, [("definitionsRefused".into(), "warning".into(), "Definition files of your own dredgr cannot load, so they are not offered: mine. Settings, Definitions says why for each: correct the file (dredgr reads it again) or remove it. Downloaded definition files dredgr cannot load, so their sites cannot be added: newly. Nothing to do on your side: a later download or dredgr version may load them (Settings, Definitions says why).".into(), json!(["mine", "newly"]))]);
        std::fs::remove_file(custom.join("mine.yml")).expect("remove");
        std::fs::write(listed.join("shipped.yml"), format!("id: shipped\n{broken}")).expect("write");
        let got = checks(state("", system(vec![custom.clone(), downloads.clone(), listed.clone()]))).await;
        assert_eq!(got, [("definitionsRefused".into(), "notice".into(), "Downloaded definition files dredgr cannot load, so their sites cannot be added: newly. Nothing to do on your side: a later download or dredgr version may load them (Settings, Definitions says why). Definition files dredgr cannot load in the folders its config lists, so their sites cannot be added: shipped. Settings, Definitions says why for each.".into(), json!(["newly", "shipped"]))]);
        let s = state("/old", System { data_dir: data.clone(), ..System::default() });
        let got = checks(Arc::clone(&s)).await;
        assert_eq!(got, [("restartPending".into(), "notice".into(), "Saved settings wait for a restart: URL base none (now /old). Restart dredgr to use them; if the apps then reach dredgr at another address, change each app's dredgr address in Apps.".into(), json!([]))]);
        {
            let mut set = s.system.settings.lock().expect("settings");
            set.values.listen = "0.0.0.0:9797".parse().expect("addr");
            set.values.url_base = "/old".into();
        }
        let got = checks(Arc::clone(&s)).await;
        assert_eq!(
            got[0].2,
            "Saved settings wait for a restart: listen on 0.0.0.0:9797 (now 127.0.0.1:9696). Restart dredgr to use them; if the apps then reach dredgr at another address, change each app's dredgr address in Apps."
        );
        s.system.settings.lock().expect("settings").values.url_base = "/new".into();
        let got = checks(Arc::clone(&s)).await;
        assert!(got[0].2.starts_with("Saved settings wait for a restart: listen on 0.0.0.0:9797 (now 127.0.0.1:9696), URL base /new (now /old). "), "{got:?}");
        s.system.settings.lock().expect("settings").values =
            crate::settings::Values { url_base: "/old".into(), ..Default::default() };
        assert_eq!(checks(s).await, []);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// Prowlarr's VIP checks replayed (golden `vip/vip.json`, `cargo xt compare vip`):
    /// its Generic Torznab and Newznab indexers left after the values its checks cannot read
    /// were deleted, each VIP value as Prowlarr stored it and as dredgr's import takes it,
    /// asked at each of the recording's later points of its clock in its zone; the indexers
    /// dredgr names expired and expiring are the ones Prowlarr named, but those whose value has
    /// a time of day, which the import drops (EXPLAINED `vip-expiration-values`).
    #[tokio::test]
    async fn vip_checks_as_prowlarr() {
        let pins = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/pins.env")).expect("pins");
        let version = pins.lines().find_map(|l| l.strip_prefix("PROWLARR_VERSION=")).expect("pin").trim_matches('"');
        let path = format!("{}/../../verify/golden/prowlarr-{version}/vip/vip.json", env!("CARGO_MANIFEST_DIR"));
        let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("golden")).expect("json");
        let offset = i32::try_from(g["utc_offset_s"].as_i64().expect("offset")).expect("offset");
        let any_day = dredgr_engine::date::days_from_civil(2027, 2, 25);
        let expand = |v: &str| {
            let mut out = v.to_string();
            for n in -1..=30 {
                let (y, m, d) = dredgr_engine::date::civil_from_days(any_day + n);
                out = out.replace(&format!("{{D{n:+}}}"), &format!("{y:04}-{m:02}-{d:02}"));
                out = out.replace(&format!("{{M/D/Y{n:+}}}"), &format!("{m:02}/{d:02}/{y:04}"));
                out = out.replace(&format!("{{D.M.Y{n:+}}}"), &format!("{d:02}.{m:02}.{y:04}"));
            }
            out
        };
        let mut indexers = Vec::new();
        let mut names = std::collections::HashMap::new();
        let deleted: Vec<&str> = g["deleted"].as_array().expect("deleted").iter().filter_map(Value::as_str).collect();
        let mut dropped = BTreeSet::new();
        for add in g["adds"].as_array().expect("adds") {
            let (Some(id), Some(stored)) = (add["id"].as_u64(), add["stored"].as_str()) else { continue };
            let name = add["name"].as_str().expect("name").to_string();
            if deleted.contains(&name.as_str()) {
                continue;
            }
            let generic =
                crate::config::TorznabConfig { api_path: "/api".into(), api_key: None, additional_parameters: None };
            let mut cfg = IndexerConfig {
                id: id as u32,
                name: name.clone(),
                definition: None,
                torznab: None,
                native: None,
                newznab: None,
                base_url: "http://127.0.0.1:9/vip/".into(),
                settings: Vec::new(),
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: Default::default(),
            };
            if add["kind"] == "Newznab" {
                cfg.newznab = Some(generic);
            } else {
                cfg.torznab = Some(generic);
            }
            cfg.options.vip_expiration =
                crate::import::plan::vip_expiration(Some(&json!(expand(stored))), &mut Vec::new());
            if cfg.options.vip_expiration.is_none() && !stored.trim().is_empty() {
                dropped.insert(name.clone());
            }
            names.insert(id as u32, name);
            indexers.push(cfg);
        }
        assert!(indexers.len() >= 12, "{} indexers", indexers.len());
        assert_eq!(dropped.len(), 2, "the two values with a time of day: {dropped:?}");
        let s = Arc::new(State {
            api_key: "k/y+1".into(),
            url_base: String::new(),
            deadline: Duration::from_secs(10).into(),
            config: Current::new(Snapshot {
                indexers: indexers.into_iter().map(|c| (c.id, Arc::new(crate::indexer::Indexer::new(c)))).collect(),
            }),
            hosts: HostQueue::default(),
            zone: LocalZone::fixed(offset),
            links: LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system: System::default(),
        });
        // Prowlarr's message lists names after the colon, joined by ", ", which a name may hold
        // too: read as the longest known names.
        let known: BTreeSet<&str> =
            g["adds"].as_array().expect("adds").iter().filter_map(|a| a["name"].as_str()).collect();
        let listed = |health: &Value, source: &str| -> BTreeSet<String> {
            let mut out = BTreeSet::new();
            for h in health.as_array().expect("health").iter().filter(|h| h["source"] == source) {
                let parts: Vec<&str> =
                    h["message"].as_str().expect("message").split_once(": ").expect("names").1.split(", ").collect();
                let mut i = 0;
                while i < parts.len() {
                    let j = (i + 1..=parts.len())
                        .rev()
                        .find(|&j| known.contains(parts[i..j].join(", ").as_str()))
                        .unwrap_or_else(|| panic!("an unknown name in {}", h["message"]));
                    out.insert(parts[i..j].join(", "));
                    i = j;
                }
            }
            out
        };
        let steps = g["health"].as_array().expect("health steps");
        let last_delete =
            steps.iter().rposition(|st| st["step"].as_str().is_some_and(|l| l.ends_with(" deleted"))).expect("deletes");
        assert!(steps.len() - last_delete >= 6, "the clock's points follow");
        let mut seen = BTreeSet::new();
        for step in &steps[last_delete..] {
            let local =
                (any_day + step["day"].as_i64().expect("day")) * 86_400 + step["local_s"].as_i64().expect("local_s");
            s.system.clock.set(local - i64::from(offset));
            let got = ask(&s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
            let ours = |check: &str| -> BTreeSet<String> {
                got.as_array()
                    .expect("issues")
                    .iter()
                    .filter(|i| i["check"] == check)
                    .flat_map(|i| {
                        i["indexers"]
                            .as_array()
                            .expect("ids")
                            .iter()
                            .map(|id| names[&(id.as_u64().expect("id") as u32)].clone())
                            .collect::<Vec<_>>()
                    })
                    .collect()
            };
            let theirs = |source: &str| -> BTreeSet<String> {
                listed(&step["health"], source).difference(&dropped).cloned().collect()
            };
            let (expired, expiring) = (theirs("IndexerVIPExpiredCheck"), theirs("IndexerVIPCheck"));
            assert_eq!(
                (ours("indexersVipExpired"), ours("indexersVipExpiring")),
                (expired.clone(), expiring.clone()),
                "{}",
                step["step"]
            );
            seen.extend(expired.into_iter().chain(expiring).map(|n| format!("{n} at {}", step["step"])));
        }
        assert!(seen.len() > 10, "the recording exercises the checks: {seen:?}");
    }

    /// The VIP issues as the API gives them: most severe first, each indexer named with
    /// its date; an indexer switched off left out, as Prowlarr's checks leave it out.
    #[tokio::test]
    async fn vip_issues_name_the_indexers_and_dates() {
        let doc = document("");
        let schema =
            doc["paths"]["/health/checks"]["get"]["responses"]["200"]["content"]["application/json"]["schema"].clone();
        let mut all: Vec<IndexerConfig> = fixture_indexers().into_iter().filter(|c| c.id != 9).collect();
        for (c, date, on) in all
            .iter_mut()
            .zip([("2027-03-01", true), ("2027-03-08", true), ("2027-02-20", false)])
            .map(|(c, (d, on))| (c, d, on))
        {
            c.options.vip_expiration = Some(date.into());
            c.options.enable = on;
        }
        let s = state_with(
            "",
            System {
                catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])),
                ..System::default()
            },
            all,
        );
        s.system.clock.set(dredgr_engine::date::days_from_civil(2027, 3, 1) * 86_400 + 60);
        let got = ask(&s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
        assert_valid(&doc, &schema, &got, "vip issues");
        assert_eq!(
            got,
            json!([
                { "check": "indexersVipExpired", "level": "error", "message": "Indexers whose VIP has expired: login (2027-03-01).", "indexers": [1], "definitions": [], "apps": [], "proxies": [], "webhooks": [] },
                { "check": "indexersVipExpiring", "level": "warning", "message": "Indexers whose VIP expires within a week: probe (2027-03-08).", "indexers": [2], "definitions": [], "apps": [], "proxies": [], "webhooks": [] },
            ])
        );
        s.system.clock.set(dredgr_engine::date::days_from_civil(2027, 3, 1) * 86_400 - 60);
        let got = ask(&s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
        assert_eq!(
            got.as_array().map(|a| a.iter().map(|i| (i["check"].clone(), i["indexers"].clone())).collect::<Vec<_>>()),
            Some(vec![(json!("indexersVipExpiring"), json!([1]))])
        );
    }

    /// A local webhook receiver: every request's method, path, headers and body, answered 200,
    /// or 500 on a path starting `/down`.
    async fn receiver() -> (u16, Arc<std::sync::Mutex<Vec<(String, String, Vec<(String, String)>, Value)>>>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let got = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = Arc::clone(&got);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                            match sock.read(&mut chunk).await {
                                Ok(n @ 1..) => buf.extend_from_slice(&chunk[..n]),
                                _ => return,
                            }
                            continue;
                        };
                        let head = String::from_utf8_lossy(&buf[..end]).to_string();
                        let mut lines = head.split("\r\n");
                        let mut first = lines.next().unwrap_or("").split(' ');
                        let (method, path) =
                            (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                        let headers: Vec<(String, String)> = lines
                            .filter_map(|l| l.split_once(':'))
                            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                            .collect();
                        let len: usize = headers
                            .iter()
                            .find(|h| h.0 == "content-length")
                            .and_then(|h| h.1.parse().ok())
                            .unwrap_or(0);
                        while buf.len() < end + 4 + len {
                            match sock.read(&mut chunk).await {
                                Ok(n @ 1..) => buf.extend_from_slice(&chunk[..n]),
                                _ => return,
                            }
                        }
                        let body = serde_json::from_slice(&buf[end + 4..end + 4 + len]).unwrap_or(Value::Null);
                        buf.drain(..end + 4 + len);
                        let status = if path.starts_with("/down") { "500 Internal Server Error" } else { "200 OK" };
                        log.lock().expect("log").push((method, path, headers, body));
                        if sock
                            .write_all(format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\n\r\n").as_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                });
            }
        });
        (port, got)
    }

    /// Webhooks through the API and the watch (`webhook::tick`): a test event on save (a
    /// receiver answering 500 refused unless `forceSave`), the method, Basic credentials and
    /// the password kept unshown, nothing in the start-up grace, then an event per check as it
    /// starts and stops, by level, in Prowlarr's bodies (golden `webhook/webhook.json`).
    #[tokio::test]
    async fn webhooks_are_sent_health_events() {
        let fx = Stored::empty("webhooks").await;
        let s = &fx.state;
        let doc = document("");
        let (port, got) = receiver().await;
        let take = || std::mem::take(&mut *got.lock().expect("log"));
        let url = |p: &str| format!("http://127.0.0.1:{port}{p}");
        let all = send_json(
            s,
            "POST",
            "/dredgr/v1/webhooks",
            json!({ "name": "all", "url": url("/all?k=1"), "includeHealthWarnings": true }),
        )
        .await;
        assert_eq!(all.status, StatusCode::CREATED, "{}", all.body);
        let passed = all.body["status"]["lastCheck"].clone();
        assert!(passed.is_string(), "the save's passing test is its first check: {}", all.body);
        assert_eq!(
            all.body,
            json!({ "id": 1, "name": "all", "url": url("/all?k=1"), "method": "POST", "username": "", "passwordSet": false, "onHealthIssue": true, "onHealthRestored": true, "includeHealthWarnings": true, "onGrab": false, "tags": [], "status": { "failingSince": null, "lastFailure": null, "lastFailureReason": null, "lastCheck": passed, "lastCheckOk": true } })
        );
        let test = json!({ "applicationUrl": "", "eventType": "Test", "instanceName": "dredgr" });
        let sent = take();
        assert_eq!(
            sent.iter().map(|r| (r.0.as_str(), r.1.as_str(), &r.3)).collect::<Vec<_>>(),
            [("POST", "/all?k=1", &test)]
        );
        let h = |name: &str| sent[0].2.iter().find(|h| h.0 == name).map(|h| h.1.as_str());
        assert_eq!(
            (h("content-type"), h("accept"), h("authorization")),
            (Some("application/json"), Some("application/json"), None)
        );
        let errors = send_json(s, "POST", "/dredgr/v1/webhooks", json!({ "name": "errors", "url": url("/err"), "method": "PUT", "username": "hookuser", "password": "hookpass" })).await;
        assert_eq!(errors.status, StatusCode::CREATED, "{}", errors.body);
        assert!(
            errors.body.get("password").is_none()
                && errors.body["passwordSet"] == true
                && errors.body["includeHealthWarnings"] == false,
            "{}",
            errors.body
        );
        let sent = take();
        // Prowlarr's header for the same user and password (golden `webhook/webhook.json`).
        assert_eq!(
            (sent[0].0.as_str(), sent[0].2.iter().find(|h| h.0 == "authorization").map(|h| h.1.as_str())),
            ("PUT", Some("Basic aG9va3VzZXI6aG9va3Bhc3M="))
        );
        let down = json!({ "name": "down", "url": url("/down") });
        let refused = send_json(s, "POST", "/dredgr/v1/webhooks", down.clone()).await;
        assert_typed(&doc, &refused, ProblemType::TestFailed, "a receiver answering 500");
        assert!(
            refused.body["detail"].as_str().is_some_and(|d| d.contains("answered 500") && d.contains("forceSave")),
            "{}",
            refused.body
        );
        assert_eq!(send_json(s, "POST", "/dredgr/v1/webhooks?forceSave=true", down).await.status, StatusCode::CREATED);
        for (body, why) in [
            (json!({ "name": "x", "url": "http://u:p@h/" }), "credentials in the URL"),
            (json!({ "name": "x", "url": "ftp://h/" }), "not HTTP"),
            (json!({ "name": "All", "url": url("/") }), "a name taken"),
        ] {
            let r = send_json(s, "POST", "/dredgr/v1/webhooks?forceSave=true", body).await;
            assert!(
                r.status == StatusCode::BAD_REQUEST || r.status == StatusCode::CONFLICT,
                "{why}: {} {}",
                r.status,
                r.body
            );
        }
        let tested = send_json(s, "POST", "/dredgr/v1/webhooks/3/test", json!(null)).await;
        assert_eq!(
            (tested.body["ok"].clone(), tested.body["reason"].as_str().is_some_and(|r| r.contains("500"))),
            (json!(false), true),
            "{}",
            tested.body
        );
        let checks = || async { ask(s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body };
        let failing = json!({ "check": "webhooksFailing", "level": "warning", "message": "Webhooks failing: down (the webhook answered 500); the events that failed are not sent again.", "indexers": [], "definitions": [], "apps": [], "proxies": [], "webhooks": [3] });
        let got = checks().await;
        assert_valid(
            &doc,
            &doc["paths"]["/health/checks"]["get"]["responses"]["200"]["content"]["application/json"]["schema"],
            &got,
            "webhooks failing",
        );
        assert_eq!(got, json!([failing.clone()]));
        let changed = send_json(
            s,
            "PUT",
            "/dredgr/v1/webhooks/2",
            json!({ "name": "errors", "url": url("/err"), "method": "PUT", "username": "hookuser" }),
        )
        .await;
        assert_eq!(
            (changed.status, changed.body["passwordSet"].clone()),
            (StatusCode::OK, json!(true)),
            "{}",
            changed.body
        );
        assert_eq!(
            take().last().and_then(|r| r.2.iter().find(|h| h.0 == "authorization").map(|h| h.1.clone())).as_deref(),
            Some("Basic aG9va3VzZXI6aG9va3Bhc3M=")
        );

        let started = s.system.started.duration_since(std::time::UNIX_EPOCH).expect("started").as_secs() as i64;
        let day = |t: i64| {
            let (y, m, d) = dredgr_engine::date::civil_from_days(t.div_euclid(86_400));
            format!("{y:04}-{m:02}-{d:02}")
        };
        s.system.clock.set(started + 60);
        let ix = json!({ "name": "vip", "kind": "torznab", "baseUrl": "http://127.0.0.1:9/", "vipExpiration": day(started + 3 * 86_400) });
        assert_eq!(
            send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", ix.clone()).await.status,
            StatusCode::CREATED
        );
        crate::webhook::tick(s).await;
        assert!(take().is_empty(), "nothing in the first 15 minutes");
        s.system.clock.set(started + 15 * 60 + 1);
        crate::webhook::tick(s).await;
        let soon = format!("Indexers whose VIP expires within a week: vip ({}).", day(started + 3 * 86_400));
        let warning = json!({ "applicationUrl": "", "eventType": "Health", "instanceName": "dredgr", "level": "warning", "message": soon, "type": "IndexerVIPCheck" });
        let hook_warning = json!({ "applicationUrl": "", "eventType": "Health", "instanceName": "dredgr", "level": "warning", "message": failing["message"], "type": "NotificationStatusCheck" });
        assert_eq!(
            take().into_iter().map(|r| (r.1, r.3)).collect::<Vec<_>>(),
            [("/all?k=1".to_string(), warning.clone()), ("/all?k=1".to_string(), hook_warning)]
        );
        crate::webhook::tick(s).await;
        assert!(take().is_empty(), "nothing while it stands");
        let mut gone = ix.clone();
        gone["vipExpiration"] = json!(day(started - 86_400));
        assert_eq!(send_json(s, "PUT", "/dredgr/v1/indexers/1?forceSave=true", gone).await.status, StatusCode::OK);
        crate::webhook::tick(s).await;
        let expired = format!("Indexers whose VIP has expired: vip ({}).", day(started - 86_400));
        let error = json!({ "applicationUrl": "", "eventType": "Health", "instanceName": "dredgr", "level": "error", "message": expired, "type": "IndexerVIPExpiredCheck" });
        let mut restored = warning.clone();
        restored["eventType"] = json!("HealthRestored");
        restored.as_object_mut().expect("object").remove("applicationUrl");
        let mut sent: Vec<(String, String, Value)> = take().into_iter().map(|r| (r.1, r.0, r.3)).collect();
        sent.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.to_string().cmp(&b.2.to_string())));
        assert_eq!(
            sent,
            [
                ("/all?k=1".into(), "POST".into(), error.clone()),
                ("/all?k=1".into(), "POST".into(), restored),
                ("/down".into(), "POST".into(), error.clone()),
                ("/err".into(), "PUT".into(), error.clone())
            ]
        );
        assert_eq!(ask(s, "DELETE", "/dredgr/v1/indexers/1", Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        crate::webhook::tick(s).await;
        let mut end = error.clone();
        end["eventType"] = json!("HealthRestored");
        end.as_object_mut().expect("object").remove("applicationUrl");
        let sent = take();
        assert_eq!(sent.len(), 3);
        assert!(sent.iter().all(|r| r.3 == end), "{sent:?}");
        assert_eq!(
            send_json(
                s,
                "PUT",
                "/dredgr/v1/webhooks/1?forceSave=true",
                json!({ "name": "all", "url": url("/all"), "onHealthIssue": false, "onHealthRestored": false })
            )
            .await
            .status,
            StatusCode::OK
        );
        assert_eq!(ask(s, "DELETE", "/dredgr/v1/webhooks/2", Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_eq!(ask(s, "DELETE", "/dredgr/v1/webhooks/2", Some("k/y+1")).await.status, StatusCode::NOT_FOUND);
        let listed = ask(s, "GET", "/dredgr/v1/webhooks", Some("k/y+1")).await.body;
        assert_eq!(
            listed.as_array().map(|a| a.iter().map(|w| w["id"].clone()).collect::<Vec<_>>()),
            Some(vec![json!(1), json!(3)])
        );
        let (all, down) = (&listed[0]["status"], &listed[1]["status"]);
        assert_eq!(
            (all["failingSince"].clone(), all["lastCheck"].clone(), all["lastFailure"].clone()),
            (Value::Null, Value::Null, Value::Null),
            "{listed}"
        );
        assert_eq!(
            (down["lastCheckOk"].clone(), down["lastFailureReason"].clone()),
            (json!(false), json!("the webhook answered 500")),
            "{listed}"
        );
        assert!(
            down["failingSince"].is_string() && down["failingSince"].as_str() <= down["lastCheck"].as_str(),
            "{listed}"
        );
        let mut every = failing.clone();
        every["level"] = json!("error");
        every["message"] =
            json!("Webhooks failing: down (the webhook answered 500); no webhook receives dredgr's events.");
        assert_eq!(checks().await, json!([every.clone()]));
        assert_eq!(
            send_json(
                s,
                "PUT",
                "/dredgr/v1/webhooks/3?forceSave=true",
                json!({ "name": "down2", "url": url("/down") })
            )
            .await
            .status,
            StatusCode::OK
        );
        every["message"] =
            json!("Webhooks failing: down2 (the webhook answered 500); no webhook receives dredgr's events.");
        assert_eq!(checks().await, json!([every]));
        let tested = send_json(s, "PUT", "/dredgr/v1/webhooks/3", json!({ "name": "down2", "url": url("/up") })).await;
        assert_eq!(tested.status, StatusCode::OK);
        assert_eq!(
            (
                tested.body["status"]["failingSince"].clone(),
                tested.body["status"]["lastCheckOk"].clone(),
                tested.body["status"]["lastFailureReason"].clone()
            ),
            (Value::Null, json!(true), json!("the webhook answered 500")),
            "the save's passing test counts; the failure kept"
        );
        assert_eq!(checks().await, json!([]));
        assert_eq!(
            send_json(
                s,
                "PUT",
                "/dredgr/v1/webhooks/3?forceSave=true",
                json!({ "name": "down2", "url": url("/down") })
            )
            .await
            .status,
            StatusCode::OK
        );
        assert_eq!(checks().await, json!([]), "sent elsewhere untested: nothing known yet");
        assert_eq!(
            ask(s, "GET", "/dredgr/v1/webhooks/3", Some("k/y+1")).await.body["status"]["lastCheck"],
            Value::Null,
            "nothing known of the new target"
        );
        crate::webhook::record(s, 3, &Err("the webhook answered 500".into()));
        assert_eq!(checks().await.as_array().map(Vec::len), Some(1));
        assert_eq!(ask(s, "DELETE", "/dredgr/v1/webhooks/3", Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_eq!(checks().await, json!([]));
        fx.done().await;
    }

    /// Grab events (golden `webhook/grab.json`, replayed by `webhook::tests`): after a
    /// grab through an indexer's download link, a failed one and a magnet too, a `Grab` event to
    /// each webhook that wants grabs and has no tags or shares one with the indexer; none for a
    /// grab refused before the site. Tags of webhooks must exist and keep the tag from deletion.
    #[tokio::test]
    async fn webhooks_are_sent_grabs() {
        let fx = Stored::empty("webhookgrabs").await;
        let s = &fx.state;
        let doc = document("");
        let (port, got) = receiver().await;
        let take = || std::mem::take(&mut *got.lock().expect("log"));
        let url = |p: &str| format!("http://127.0.0.1:{port}{p}");
        let tag = send_json(s, "POST", "/dredgr/v1/tags", json!({ "label": "hooktag" })).await.body["id"].clone();
        let mut ids = Vec::new();
        for (name, tags) in [("tz", json!([])), ("tztag", json!([tag]))] {
            let r = send_json(
                s,
                "POST",
                "/dredgr/v1/indexers?forceSave=true",
                json!({ "name": name, "kind": "torznab", "baseUrl": url("/site/"), "tags": tags }),
            )
            .await;
            assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
            ids.push(r.body["id"].as_u64().expect("id") as u32);
        }
        let unknown = send_json(
            s,
            "POST",
            "/dredgr/v1/webhooks?forceSave=true",
            json!({ "name": "x", "url": url("/x"), "onGrab": true, "tags": [99] }),
        )
        .await;
        assert_problem(&doc, &unknown, StatusCode::BAD_REQUEST, "an unknown tag");
        for (name, path, grabs, tags) in [
            ("grabs", "/grabs", true, json!([])),
            ("tagged", "/tagged", true, json!([tag])),
            ("health", "/health", false, json!([])),
            ("down", "/down", true, json!([])),
        ] {
            let r = send_json(
                s,
                "POST",
                "/dredgr/v1/webhooks?forceSave=true",
                json!({ "name": name, "url": url(path), "onGrab": grabs, "tags": tags }),
            )
            .await;
            assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
            assert_eq!((r.body["onGrab"].clone(), r.body["tags"].clone()), (json!(grabs), tags));
        }
        let held = ask(s, "GET", &format!("/dredgr/v1/tags/{tag}"), Some("k/y+1")).await;
        assert_eq!(held.body["webhookIds"], json!([2]), "{}", held.body);
        let refused = ask(s, "DELETE", &format!("/dredgr/v1/tags/{tag}"), Some("k/y+1")).await;
        assert_eq!(refused.status, StatusCode::CONFLICT);
        assert!(refused.body["detail"].as_str().is_some_and(|d| d.contains("webhook(s) 2")), "{}", refused.body);
        let got2 = Arc::clone(&got);
        let events = move |n: usize| {
            let got = Arc::clone(&got2);
            async move {
                for _ in 0..500 {
                    if got.lock().expect("log").len() >= n {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                let mut sent: Vec<(String, Value)> =
                    std::mem::take(&mut *got.lock().expect("log")).into_iter().map(|r| (r.1, r.3)).collect();
                sent.sort_by(|a, b| a.0.cmp(&b.0));
                sent
            }
        };
        let body = |indexer: &str, title: &str, source: &str| json!({ "applicationUrl": "", "eventType": "Grab", "host": "", "instanceName": "dredgr", "release": { "categories": [], "genres": [], "indexer": indexer, "indexerFlags": [], "publishDate": "0001-01-01T00:00:00Z", "releaseTitle": title }, "source": source, "trigger": "api" });
        let grab = |ix: u32, link: &str, file: &str, agent: &str| {
            let token = s.links.seal(ix, "", link);
            let req = Request::builder()
                .uri(format!("/{ix}/download?link={token}&file={file}"))
                .header("user-agent", agent.to_string())
                .body(Full::new(Bytes::new()))
                .expect("request");
            serve(Arc::clone(s), req)
        };
        let _ = take();
        let r = grab(ids[0], &url("/site/dl/1.torrent"), "Show.S01E01", "Sonarr/4.0.9.2244 (ubuntu 22.04)").await;
        assert_ne!(r.status(), StatusCode::OK);
        let sent = events(3).await;
        let site: Vec<&(String, Value)> = sent.iter().filter(|r| r.0.starts_with("/site/")).collect();
        assert_eq!(site.len(), 1, "the site asked once: {sent:?}");
        let hooks: Vec<(String, Value)> = sent.into_iter().filter(|r| !r.0.starts_with("/site/")).collect();
        let e = body("tz", "Show.S01E01", "Sonarr");
        assert_eq!(hooks, [("/down".to_string(), e.clone()), ("/grabs".to_string(), e)]);
        let r = grab(
            ids[1],
            "magnet:?xt=urn:btih:3333333333333333333333333333333333333333",
            "Film+(2024)",
            "Mozilla/5.0 (X11) Firefox/131.0",
        )
        .await;
        assert_eq!(r.status(), StatusCode::MOVED_PERMANENTLY);
        let e = body("tztag", "Film (2024)", "Other");
        assert_eq!(
            events(3).await,
            [("/down".to_string(), e.clone()), ("/grabs".to_string(), e.clone()), ("/tagged".to_string(), e)]
        );
        let checks = ask(s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
        assert_eq!(
            checks
                .as_array()
                .and_then(|a| a.iter().find(|c| c["check"] == "webhooksFailing"))
                .map(|c| c["webhooks"].clone()),
            Some(json!([4])),
            "{checks}"
        );
        assert_eq!(
            send_json(
                s,
                "PUT",
                &format!("/dredgr/v1/indexers/{}?forceSave=true", ids[0]),
                json!({ "name": "tz", "kind": "torznab", "baseUrl": url("/site/"), "enable": false })
            )
            .await
            .status,
            StatusCode::OK
        );
        let _ = grab(ids[0], "magnet:?xt=urn:btih:3333333333333333333333333333333333333333", "Off", "Sonarr/4").await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(take().is_empty(), "no event for a refused grab");
        assert_eq!(
            send_json(
                s,
                "PUT",
                "/dredgr/v1/webhooks/2?forceSave=true",
                json!({ "name": "tagged", "url": url("/tagged") })
            )
            .await
            .status,
            StatusCode::OK
        );
        assert_eq!(ask(s, "GET", &format!("/dredgr/v1/tags/{tag}"), Some("k/y+1")).await.body["webhookIds"], json!([]));
        let _ = grab(ids[1], "magnet:?xt=urn:btih:3333333333333333333333333333333333333333", "Again", "Radarr/5").await;
        assert_eq!(events(2).await.into_iter().map(|r| r.0).collect::<Vec<_>>(), ["/down", "/grabs"]);
        let imported = crate::store::webhooks::Webhook {
            id: 9,
            name: "imported".into(),
            url: url("/imported"),
            put: false,
            username: String::new(),
            password: String::new(),
            on_health_issue: false,
            include_health_warnings: false,
            on_health_restored: false,
            on_grab: true,
            tags: Vec::new(),
        };
        s.system
            .store
            .clone()
            .expect("store")
            .call(move |c| crate::store::webhooks::import(c, &imported))
            .await
            .expect("import");
        let _ = grab(ids[1], "magnet:?xt=urn:btih:3333333333333333333333333333333333333333", "Third", "Radarr/5").await;
        assert_eq!(events(3).await.into_iter().map(|r| r.0).collect::<Vec<_>>(), ["/down", "/grabs", "/imported"]);
        fx.done().await;
    }

    /// The proxies failing, from what dredgr's connections saw of each: named with why,
    /// by id, the global proxy last and without one; a proxy changed since (other credentials)
    /// or working again is not failing.
    #[tokio::test]
    async fn health_checks_name_the_proxies_failing() {
        use crate::proxy::{Configured, Global, Kind, Proxies, Proxy};
        let p = |port: u16, user: &str| Proxy {
            kind: Kind::Http,
            host: "127.0.0.3".into(),
            port,
            username: user.into(),
            password: String::new(),
        };
        let configured = |id: u32, name: &str, proxy: Proxy| Configured {
            id,
            name: name.into(),
            via: crate::proxy::Via::Proxy(proxy),
            tags: vec![1],
            indexers: Vec::new(),
            source: crate::config::Source::Api,
        };
        let all = Proxies::new(vec![
            configured(3, "pdown", p(1, "")),
            configured(5, "pbadauth", p(2, "pu")),
            configured(8, "pfine", p(3, "")),
        ]);
        let system = System {
            catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])),
            proxies: std::sync::Mutex::new(all),
            ..System::default()
        };
        let healthy: Vec<IndexerConfig> = fixture_indexers().into_iter().filter(|c| c.id != 9).collect();
        let s = state_with("", system, healthy);
        let seen = &s.system.global_proxy;
        let checks = || async { ask(&s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body };
        assert_eq!(checks().await, json!([]));
        seen.failed(&p(1, ""), 10, "cannot connect to the http proxy 127.0.0.3:1: refused".into());
        seen.failed(&p(2, "pu"), 11, "the http proxy 127.0.0.3:2 refused the credentials (407)".into());
        seen.failed(&p(2, "other"), 11, "an older one".into());
        seen.failed(&p(3, ""), 12, "once".into());
        seen.worked(&p(3, ""), 12);
        let global = Global { proxy: Arc::new(p(4, "")), bypass: Vec::new(), bypass_local: true };
        seen.set(Some(global));
        seen.failed(&p(4, ""), 13, "cannot connect to the http proxy 127.0.0.3:4: refused".into());
        assert_eq!(
            checks().await,
            json!([{ "check": "proxiesFailing", "level": "warning", "message": "Proxies failing: pdown (cannot connect to the http proxy 127.0.0.3:1: refused), pbadauth (the http proxy 127.0.0.3:2 refused the credentials (407)), the global proxy (cannot connect to the http proxy 127.0.0.3:4: refused).", "indexers": [], "definitions": [], "apps": [], "proxies": [3, 5], "webhooks": [] }])
        );
        let listed = ask(&s, "GET", "/dredgr/v1/proxies", Some("k/y+1")).await.body;
        let status =
            |id: u64| listed.as_array().and_then(|a| a.iter().find(|p| p["id"] == id)).map(|p| p["status"].clone());
        let at = |t: i64| json!(crate::native::indexers::at(t));
        assert_eq!(
            status(3),
            Some(
                json!({ "failingSince": at(10), "lastFailure": at(10), "lastFailureReason": "cannot connect to the http proxy 127.0.0.3:1: refused", "lastCheck": at(10), "lastCheckOk": false })
            )
        );
        assert_eq!(
            status(8),
            Some(
                json!({ "failingSince": null, "lastFailure": at(12), "lastFailureReason": "once", "lastCheck": at(12), "lastCheckOk": true })
            )
        );
        seen.set(Some(Global { proxy: Arc::new(p(6, "")), bypass: Vec::new(), bypass_local: true }));
        seen.worked(&p(1, ""), 14);
        assert_eq!(checks().await[0]["proxies"], json!([5]));
        assert!(
            checks().await[0]["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("Proxies failing: pbadauth (") && !m.contains("global"))
        );
    }

    /// Indexers as dredgr serves them; no secret is in any answer, only whether it is set.
    #[tokio::test]
    async fn indexers_never_show_secrets() {
        let s = fixture("");
        let doc = document("");
        let all = ask(&s, "GET", "/dredgr/v1/indexers", Some("k/y+1")).await;
        let text = all.body.to_string();
        assert!(!text.contains("SECRET"), "a secret in {text}");
        let list = all.body.as_array().expect("array");
        assert_eq!(list.iter().map(|i| i["id"].as_u64().expect("id")).collect::<Vec<_>>(), [1, 2, 7, 9]);
        assert_eq!(
            list[0],
            json!({
                "id": 1, "name": "login", "kind": "definition", "definition": "dredgrbenchlogin",
                "definitionFile": rig_def("dredgrbenchlogin").display().to_string(),
                "baseUrl": "http://127.0.0.1:9/login/",
                "settings": [
                    { "name": "username", "value": null, "secret": true, "set": true },
                    { "name": "password", "value": null, "secret": true, "set": true },
                    { "name": "unknown", "value": null, "secret": true, "set": true },
                ],
                "generic": null, "requestTimeoutSeconds": null, "tags": [], "syncProfileId": 1,
                "enable": true, "priority": 25, "torrent": { "minimumSeeders": null, "seedRatio": null, "seedTimeMinutes": null, "packSeedTimeMinutes": null, "preferMagnetUrl": false },
                "queryLimit": null, "grabLimit": null, "limitsUnit": "day", "redirect": false, "supportsRedirect": false, "vipExpiration": null,
                "source": "file",
                "status": { "disabledUntil": null, "failingSince": null, "lastFailure": null, "lastFailureReason": null, "lastSuccess": null, "captchaWaiting": false },
            })
        );
        assert_eq!(
            list[1]["settings"],
            json!([
                { "name": "flag", "value": "false", "secret": false, "set": true },
                { "name": "mode", "value": "failfield", "secret": false, "set": true },
                { "name": "word", "value": null, "secret": true, "set": true },
                { "name": "countstr", "value": null, "secret": true, "set": false },
            ])
        );
        assert_eq!(
            (&list[2]["kind"], &list[2]["source"], &list[2]["requestTimeoutSeconds"], &list[2]["definition"]),
            (&json!("torznab"), &json!("api"), &json!(20), &json!(null))
        );
        assert_eq!(
            list[2]["generic"],
            json!({ "apiPath": "/api", "apiKeySet": true, "additionalParameters": "&extended=1" })
        );
        assert_eq!(list[3]["settings"], json!([{ "name": "mode", "value": null, "secret": true, "set": true }]));
        let one = ask(&s, "GET", "/dredgr/v1/indexers/2", Some("k/y+1")).await;
        assert_eq!(&one.body, &list[1]);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &one.body, "indexer 2");

        let now = crate::indexer::unix_now();
        s.indexer(7).expect("indexer 7").record(
            &Err(crate::indexer::Failure {
                message: "500 for /api?apikey=tzk3y-SECRET".into(),
                upstream_429: None,
                unsupported: false,
                local: false,
                status: None,
                no_backoff: false,
                login_rejected: false,
            }),
            crate::indexer::UnixMs::from_s(now),
        );
        let failed = ask(&s, "GET", "/dredgr/v1/indexers/7", Some("k/y+1")).await.body;
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &failed, "indexer 7 failed");
        let time = |t: i64| crate::openapi::DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t as u64));
        let (at, until) =
            (serde_json::to_value(time(now)).expect("time"), serde_json::to_value(time(now + 60)).expect("time"));
        assert_eq!(
            failed["status"],
            json!({ "disabledUntil": until, "failingSince": at, "lastFailure": at, "lastFailureReason": "500 for /api?apikey=<redacted>", "lastSuccess": null, "captchaWaiting": false })
        );

        s.indexer(7)
            .expect("indexer 7")
            .record(&Ok(dredgr_engine::release::Releases::default()), crate::indexer::UnixMs::from_s(now + 1));
        let answered = ask(&s, "GET", "/dredgr/v1/indexers/7", Some("k/y+1")).await.body;
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &answered, "indexer 7 answered");
        assert_eq!(
            (
                answered["status"]["lastSuccess"].clone(),
                answered["status"]["failingSince"].clone(),
                answered["status"]["lastFailure"].clone()
            ),
            (serde_json::to_value(time(now + 1)).expect("time"), Value::Null, at)
        );
    }

    #[tokio::test]
    async fn unknown_ids_are_404() {
        let s = fixture("");
        let doc = document("");
        for path in [
            "/indexers/3",
            "/indexers/x",
            "/indexers/+1",
            "/indexers/-1",
            "/indexers/4294967297",
            "/definitions/nothing",
            "/definitions/..%2Fdefs%2Fdredgrbenchlogin",
            "/definitions/.hidden",
        ] {
            let got = ask(&s, "GET", &format!("/dredgr/v1{path}"), Some("k/y+1")).await;
            assert_problem(&doc, &got, StatusCode::NOT_FOUND, path);
            assert!(
                doc["paths"][if path.starts_with("/indexers") { "/indexers/{id}" } else { "/definitions/{id}" }]["get"]
                    ["responses"]["404"]
                    .is_object()
            );
        }
        assert_eq!(
            ask(&s, "GET", "/dredgr/v1/definitions/dredgr%62enchlogin", Some("k/y+1")).await.status,
            StatusCode::OK
        );
        assert_eq!(ask(&s, "GET", "/dredgr/v1/indexers/3", None).await.status, StatusCode::UNAUTHORIZED);
    }

    /// An indexer made, changed and deleted through the API: in the store and served at once,
    /// its secrets kept when left out, never shown; an unchanged PUT changes nothing; a deleted
    /// id is not given again.
    #[tokio::test]
    async fn indexers_are_made_changed_and_deleted() {
        let fx = Stored::new("", "lifecycle").await;
        let s = &fx.state;
        let doc = document("");
        let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", json!({
            "name": "  probe two ", "kind": "definition", "definition": "dredgrprobejson",
            "settings": [{ "name": "word", "value": "w-SECRET" }, { "name": "mode", "value": "failfield" }, { "name": "flag", "value": "FALSE" }],
        }))
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        assert!(!made.body.to_string().contains("SECRET"), "{}", made.body);
        let id = made.body["id"].as_u64().expect("id") as u32;
        assert_eq!(id, 10, "above the fixture's 1, 2, 7 and 9");
        assert_eq!(
            made.body,
            json!({
                "id": 10, "name": "probe two", "kind": "definition", "definition": "dredgrprobejson",
                "definitionFile": rig_def("dredgrprobejson").display().to_string(),
                "baseUrl": "http://127.0.0.1:18100/site/probejson/",
                "settings": [
                    { "name": "flag", "value": "false", "secret": false, "set": true },
                    { "name": "word", "value": null, "secret": true, "set": true },
                    { "name": "mode", "value": "failfield", "secret": false, "set": true },
                ],
                "generic": null, "requestTimeoutSeconds": null, "tags": [], "syncProfileId": 1,
                "enable": true, "priority": 25, "torrent": { "minimumSeeders": null, "seedRatio": null, "seedTimeMinutes": null, "packSeedTimeMinutes": null, "preferMagnetUrl": false },
                "queryLimit": null, "grabLimit": null, "limitsUnit": "day", "redirect": false, "supportsRedirect": false, "vipExpiration": null,
                "source": "api",
                "status": { "disabledUntil": null, "failingSince": null, "lastFailure": null, "lastFailureReason": null, "lastSuccess": null, "captchaWaiting": false },
            })
        );
        assert_eq!(ask(s, "GET", "/dredgr/v1/indexers/10", Some("k/y+1")).await.body, made.body);
        let ix = s.indexer(10).expect("served");
        assert!(ix.ready().await.is_ok());
        let stored = fx.stored().await;
        assert_eq!(stored.last(), Some(&ix.cfg));
        assert_eq!(
            ix.cfg.settings,
            [
                ("flag".to_string(), "false".to_string()),
                ("word".into(), "w-SECRET".into()),
                ("mode".into(), "failfield".into())
            ]
        );

        let changed = send_json(s, "PUT", "/dredgr/v1/indexers/10?forceSave=true", json!({ "name": "probe 2", "kind": "definition", "definition": "dredgrprobejson", "baseUrl": "http://127.0.0.1:18100/site/probejson/", "settings": [{ "name": "flag", "value": "true" }] })).await;
        assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &changed.body, "changed");
        let now = s.indexer(10).expect("served");
        assert_eq!(
            (now.name.as_str(), &now.cfg.settings[..]),
            ("probe 2", &[("flag".to_string(), "true".to_string()), ("word".into(), "w-SECRET".into())][..])
        );
        assert_eq!(fx.stored().await.last(), Some(&now.cfg));
        let put = |settings: Value| {
            send_json(
                s,
                "PUT",
                "/dredgr/v1/indexers/10?forceSave=true",
                json!({ "name": "probe 2", "kind": "definition", "definition": "dredgrprobejson", "settings": settings }),
            )
        };
        assert_eq!(
            put(json!([{ "name": "flag", "value": "true" }, { "name": "word", "value": null }])).await.status,
            StatusCode::OK
        );
        let same = s.indexer(10).expect("served");
        assert!(Arc::ptr_eq(&same, &now), "an unchanged indexer is not rebuilt");
        assert_eq!(
            put(json!([{ "name": "flag", "value": "true" }, { "name": "word", "value": "" }])).await.body["settings"]
                [1],
            json!({ "name": "word", "value": null, "secret": true, "set": false })
        );

        let tz = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", json!({ "name": "nz", "kind": "newznab", "baseUrl": "https://nz.example:8443", "generic": { "apiKey": "nzk3y-SECRET" }, "requestTimeoutSeconds": 15 })).await;
        assert_eq!(tz.status, StatusCode::CREATED, "{}", tz.body);
        assert_eq!(
            (&tz.body["id"], &tz.body["kind"], &tz.body["generic"]),
            (
                &json!(11),
                &json!("newznab"),
                &json!({ "apiPath": "/api", "apiKeySet": true, "additionalParameters": null })
            )
        );
        let put_nz = |generic: Value| {
            send_json(
                s,
                "PUT",
                "/dredgr/v1/indexers/11?forceSave=true",
                json!({ "name": "nz", "kind": "newznab", "baseUrl": "https://nz.example:8443", "generic": generic }),
            )
        };
        assert_eq!(
            put_nz(json!({ "additionalParameters": "&extended=1" })).await.body["generic"],
            json!({ "apiPath": "/api", "apiKeySet": true, "additionalParameters": "&extended=1" })
        );
        assert_eq!(
            s.indexer(11).expect("nz").cfg.newznab.as_ref().and_then(|g| g.api_key.as_deref()),
            Some("nzk3y-SECRET")
        );
        assert_eq!(s.indexer(11).expect("nz").cfg.request_timeout_s, None, "left out: none");
        assert_eq!(put_nz(json!({ "apiKey": "" })).await.body["generic"]["apiKeySet"], false);
        let geek = json!({ "name": "nzb planet", "kind": "newznab", "baseUrl": "https://api.nzbplanet.net", "generic": { "apiKey": "pl4net-SECRET" } });
        assert_eq!(send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", geek).await.status, StatusCode::CREATED);
        let put_planet = |generic: Value| {
            send_json(
                s,
                "PUT",
                "/dredgr/v1/indexers/12?forceSave=true",
                json!({ "name": "nzb planet", "kind": "newznab", "baseUrl": "https://api.nzbplanet.net", "generic": generic }),
            )
        };
        assert_eq!(put_planet(json!({})).await.body["generic"]["apiKeySet"], true);
        assert_eq!(put_planet(json!({ "apiKey": "" })).await.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            send(s, "DELETE", "/dredgr/v1/indexers/12", Some("k/y+1"), None).await.status,
            StatusCode::NO_CONTENT
        );

        let gone = send(s, "DELETE", "/dredgr/v1/indexers/10", Some("k/y+1"), None).await;
        assert_eq!((gone.status, gone.body), (StatusCode::NO_CONTENT, Value::Null));
        assert!(s.indexer(10).is_none());
        assert_problem(
            &doc,
            &ask(s, "GET", "/dredgr/v1/indexers/10", Some("k/y+1")).await,
            StatusCode::NOT_FOUND,
            "deleted",
        );
        assert_problem(
            &doc,
            &send(s, "DELETE", "/dredgr/v1/indexers/10", Some("k/y+1"), None).await,
            StatusCode::NOT_FOUND,
            "deleted twice",
        );
        assert!(fx.stored().await.iter().all(|i| i.id != 10));
        let again = send_json(
            s,
            "POST",
            "/dredgr/v1/indexers?forceSave=true",
            json!({ "name": "probe two", "kind": "definition", "definition": "dredgrprobejson" }),
        )
        .await;
        assert_eq!(again.body["id"], 13, "{}", again.body);
        let feed = crate::api::handle(
            Arc::clone(s),
            Request::builder()
                .uri("/10/api?t=caps&apikey=k%2Fy%2B1")
                .body(http_body_util::Empty::<Bytes>::new())
                .expect("request"),
        )
        .await;
        assert_eq!(feed.status(), StatusCode::NOT_FOUND);
        fx.done().await;
    }

    /// A patch changes only what it gives: settings it does not name keep their
    /// values (a secret too), null takes the default, objects merge; an empty patch changes
    /// nothing; a change made while the patch waits is kept; bad patches change nothing.
    #[tokio::test]
    async fn a_patch_changes_only_what_it_gives() {
        let fx = Stored::new("", "patch").await;
        let s = &fx.state;
        let doc = document("");
        let patch = |id: u32, body: Value| async move {
            send_json(s, "PATCH", &format!("/dredgr/v1/indexers/{id}?forceSave=true"), body).await
        };
        let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", json!({
            "name": "patched", "kind": "definition", "definition": "dredgrprobejson", "tags": [2],
            "settings": [{ "name": "word", "value": "w-SECRET" }, { "name": "mode", "value": "failfield" }, { "name": "flag", "value": "false" }],
        }))
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let before = s.indexer(10).expect("served");

        let same = send_json(s, "PATCH", "/dredgr/v1/indexers/10", json!({})).await;
        assert_eq!((same.status, &same.body), (StatusCode::OK, &made.body));
        assert!(Arc::ptr_eq(&s.indexer(10).expect("served"), &before), "an empty patch rebuilds nothing");

        let got = patch(10, json!({ "settings": [{ "name": "flag", "value": "true" }], "priority": 10 })).await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &got.body, "patched");
        let now = s.indexer(10).expect("served");
        assert_eq!(
            now.cfg.settings,
            [
                ("flag".to_string(), "true".to_string()),
                ("word".into(), "w-SECRET".into()),
                ("mode".into(), "failfield".into())
            ]
        );
        assert_eq!((now.cfg.options.priority, &now.cfg.tags[..], now.name.as_str()), (10, &[2][..], "patched"));
        assert_eq!(fx.stored().await.last(), Some(&now.cfg));
        let got =
            patch(10, json!({ "settings": [{ "name": "word", "value": null }, { "name": "mode", "value": "main" }] }))
                .await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_eq!(
            s.indexer(10).expect("served").cfg.settings,
            [
                ("flag".to_string(), "true".to_string()),
                ("word".into(), "w-SECRET".into()),
                ("mode".into(), "main".into())
            ]
        );

        assert_eq!(patch(10, json!({ "priority": null, "tags": null })).await.body["priority"], 25);
        assert_eq!(s.indexer(10).expect("served").cfg.tags, Vec::<u32>::new());
        assert_eq!(patch(10, json!({ "torrent": { "minimumSeeders": 3 } })).await.status, StatusCode::OK);
        let got = patch(10, json!({ "torrent": { "seedRatio": 1.5 } })).await;
        assert_eq!(
            (&got.body["torrent"]["minimumSeeders"], &got.body["torrent"]["seedRatio"]),
            (&json!(3), &json!(1.5)),
            "{}",
            got.body
        );
        let got = patch(10, json!({ "torrent": null, "name": "patched 2" })).await;
        assert_eq!(
            (&got.body["torrent"]["minimumSeeders"], &got.body["name"]),
            (&Value::Null, &json!("patched 2")),
            "{}",
            got.body
        );

        let nz = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", json!({ "name": "nz", "kind": "newznab", "baseUrl": "https://nz.example", "generic": { "apiPath": "/nz/api", "apiKey": "nzk3y-SECRET" }, "requestTimeoutSeconds": 15 })).await;
        assert_eq!(nz.status, StatusCode::CREATED, "{}", nz.body);
        let got = patch(11, json!({ "generic": { "additionalParameters": "&extended=1" }, "enable": false })).await;
        assert_eq!(
            (&got.body["generic"], &got.body["requestTimeoutSeconds"], &got.body["enable"]),
            (
                &json!({ "apiPath": "/nz/api", "apiKeySet": true, "additionalParameters": "&extended=1" }),
                &json!(15),
                &json!(false)
            ),
            "{}",
            got.body
        );
        assert_eq!(
            s.indexer(11).expect("nz").cfg.newznab.as_ref().and_then(|g| g.api_key.as_deref()),
            Some("nzk3y-SECRET")
        );
        assert_eq!(patch(11, json!({ "generic": { "apiKey": "" } })).await.body["generic"]["apiKeySet"], false);

        let edit = s.system.edit.lock().await;
        let task = tokio::spawn({
            let s = Arc::clone(s);
            async move { send_json(&s, "PATCH", "/dredgr/v1/indexers/11?forceSave=true", json!({ "priority": 5 })).await }
        });
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        let old = s.indexer(11).expect("nz");
        let mut cfg = old.cfg.clone();
        cfg.name = "nz renamed".into();
        crate::native::indexers::swap(s, 11, Some(crate::native::indexers::build(s, cfg, Some(&old))));
        drop(edit);
        let got = task.await.expect("patch");
        assert_eq!(
            (got.status, &got.body["name"], &got.body["priority"]),
            (StatusCode::OK, &json!("nz renamed"), &json!(5)),
            "{}",
            got.body
        );

        let stored = fx.stored().await;
        for (body, word) in [
            (json!({ "priorty": 3 }), "priorty"),
            (json!({ "kind": "torznab" }), "kind"),
            (json!([1]), "body"),
            (json!({ "priority": 0 }), "priority"),
            (json!({ "settings": [{ "name": "nope", "value": "1" }] }), "nope"),
        ] {
            let got = patch(10, body.clone()).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, &body.to_string());
            assert!(got.body["detail"].as_str().expect("detail").contains(word), "{body}: {}", got.body);
        }
        assert_problem(&doc, &patch(99, json!({})).await, StatusCode::NOT_FOUND, "unknown");
        assert_problem(&doc, &patch(1, json!({ "priority": 3 })).await, StatusCode::CONFLICT, "the file's");
        assert_problem(&doc, &patch(11, json!({ "name": "PATCHED 2" })).await, StatusCode::CONFLICT, "name taken");
        let text = send(s, "PATCH", "/dredgr/v1/indexers/10", Some("k/y+1"), Some(("text/plain", "{}".into()))).await;
        assert_problem(&doc, &text, StatusCode::UNSUPPORTED_MEDIA_TYPE, "not JSON");
        let merge = send(
            s,
            "PATCH",
            "/dredgr/v1/indexers/10?forceSave=true",
            Some("k/y+1"),
            Some(("application/merge-patch+json", r#"{"priority":7}"#.into())),
        )
        .await;
        assert_eq!((merge.status, &merge.body["priority"]), (StatusCode::OK, &json!(7)), "{}", merge.body);
        assert_eq!(fx.stored().await.len(), stored.len());
        fx.done().await;
    }

    /// Several indexers at once: each named answered in order, changed, tested or
    /// deleted or why not, one refused leaving the others done; bad bodies refused whole, nothing
    /// written; `/indexers/test` is its own route beside `/indexers/{id}`.
    #[tokio::test]
    async fn several_indexers_change_test_and_go_at_once() {
        let fx = Stored::new("", "bulk").await;
        let s = &fx.state;
        let doc = document("");
        let site = crate::transport::tests::server(|head, _| {
            let body = if head.contains("t=caps") {
                "<caps><searching><search available=\"yes\"/></searching><categories><category id=\"5000\" name=\"TV\"/></categories></caps>".to_string()
            } else {
                "<rss version=\"2.0\"><channel><item><title>Show S01E01</title><guid>g1</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"http://127.0.0.1:9/1.torrent\" length=\"5\" type=\"application/x-bittorrent\"/><category>5000</category></item></channel></rss>".to_string()
            };
            (200, Vec::new(), body.into_bytes(), Duration::ZERO)
        })
        .await;
        for (name, url, tags) in [
            ("down", "http://127.0.0.1:9/down/".to_string(), json!([2])),
            ("up", format!("{}/up/", site.trim_end_matches('/')), json!([])),
        ] {
            let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", json!({ "name": name, "kind": "torznab", "baseUrl": url, "generic": { "apiPath": "/api" }, "enable": false, "tags": tags })).await;
            assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        }
        let bulk = |method: &'static str, path: &'static str, body: Value| async move {
            send_json(s, method, &format!("/dredgr/v1/indexers{path}"), body).await
        };
        let ids = |got: &Got| {
            got.body.as_array().expect("a list").iter().map(|d| d["id"].as_u64().expect("id")).collect::<Vec<_>>()
        };
        let status = |got: &Got, i: usize| got.body[i]["problem"]["status"].as_u64();

        let got = bulk(
            "PATCH",
            "?forceSave=true",
            json!({ "ids": [7, 10, 1, 99], "priority": 5, "tagsAdded": [1], "tagsRemoved": [2] }),
        )
        .await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_valid(
            &doc,
            &json!({ "type": "array", "items": { "$ref": "#/components/schemas/IndexerChanged" } }),
            &got.body,
            "changed",
        );
        assert_eq!(ids(&got), [7, 10, 1, 99]);
        assert_eq!(
            (status(&got, 0), status(&got, 1), status(&got, 2), status(&got, 3)),
            (None, None, Some(409), Some(404)),
            "{}",
            got.body
        );
        assert_eq!(
            (&got.body[0]["indexer"]["priority"], &got.body[1]["indexer"]["tags"], &got.body[2]["indexer"]),
            (&json!(5), &json!([1]), &Value::Null)
        );
        let stored = fx.stored().await;
        for id in [7, 10] {
            let ix = s.indexer(id).expect("served");
            assert_eq!((ix.cfg.options.priority, &ix.cfg.tags[..]), (5, &[1][..]), "{id}");
            assert!(stored.iter().any(|c| *c == ix.cfg), "{id} stored as served");
        }
        assert_eq!(
            s.indexer(7).expect("tz").cfg.torznab.as_ref().and_then(|g| g.api_key.as_deref()),
            Some("tzk3y-SECRET"),
            "the rest kept"
        );
        let before = s.indexer(7).expect("tz");
        let got = bulk("PATCH", "", json!({ "ids": [7], "priority": 5, "tagsRemoved": [2] })).await;
        assert_eq!(
            (got.status, &got.body[0]["indexer"]["priority"], &got.body[0]["problem"]),
            (StatusCode::OK, &json!(5), &Value::Null),
            "{}",
            got.body
        );
        assert!(Arc::ptr_eq(&s.indexer(7).expect("tz"), &before));
        let got = bulk("PATCH", "?forceSave=true", json!({ "ids": [7], "tagsAdded": [2] })).await;
        assert_eq!(got.body[0]["indexer"]["tags"], json!([1, 2]), "the tag it had kept: {}", got.body);

        let got = bulk("PATCH", "", json!({ "ids": [10, 11], "enable": true })).await;
        assert_eq!(
            (status(&got, 0), status(&got, 1), &got.body[1]["indexer"]["enable"]),
            (Some(400), None, &json!(true)),
            "{}",
            got.body
        );
        assert!(got.body[0]["problem"]["detail"].as_str().expect("detail").contains("test failed"), "{}", got.body);
        assert_eq!(
            (got.body[0]["problem"]["type"].as_str(), got.body[0]["problem"]["reason"].is_string()),
            (Some(format!("{PROBLEM_TYPES}test-failed").as_str()), true),
            "{}",
            got.body
        );
        assert!(!s.indexer(10).expect("down").cfg.options.enable && s.indexer(11).expect("up").cfg.options.enable);
        let got = bulk("PATCH", "?forceSave=true", json!({ "ids": [10], "enable": true })).await;
        assert_eq!((status(&got, 0), &got.body[0]["indexer"]["enable"]), (None, &json!(true)), "{}", got.body);

        let stored = fx.stored().await;
        for (body, word) in [
            (json!({ "ids": [], "priority": 3 }), "at least one"),
            (json!({ "ids": [7, 10, 7], "priority": 3 }), "7 is named twice"),
            (json!({ "ids": [7] }), "Give a change"),
            (json!({ "ids": [7], "tagsAdded": [], "tagsRemoved": [] }), "Give a change"),
            (json!({ "ids": [7], "tagsAdded": [1], "tagsRemoved": [1] }), "in both"),
            (json!({ "ids": [7], "priority": 0 }), "priority"),
            (json!({ "ids": [7], "priority": 51 }), "priority"),
            (json!({ "ids": [7], "tagsAdded": [99] }), "no tag has the id 99"),
            (json!({ "ids": [7], "name": "x" }), "name"),
        ] {
            let got = bulk("PATCH", "?forceSave=true", body.clone()).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, &body.to_string());
            assert!(got.body["detail"].as_str().expect("detail").contains(word), "{body}: {}", got.body);
        }
        for method in ["POST", "DELETE"] {
            let path = if method == "POST" { "/test" } else { "" };
            assert_problem(&doc, &bulk(method, path, json!({ "ids": [] })).await, StatusCode::BAD_REQUEST, method);
            assert_problem(&doc, &bulk(method, path, json!({ "ids": [2, 2] })).await, StatusCode::BAD_REQUEST, method);
        }
        assert_eq!(fx.stored().await, stored);

        let got = bulk("POST", "/test", json!({ "ids": [11, 10, 99] })).await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_valid(
            &doc,
            &json!({ "type": "array", "items": { "$ref": "#/components/schemas/IndexerTested" } }),
            &got.body,
            "tested",
        );
        assert_eq!(
            (&got.body[0]["test"]["ok"], &got.body[1]["test"]["ok"], status(&got, 2), &got.body[2]["test"]),
            (&json!(true), &json!(false), Some(404), &Value::Null),
            "{}",
            got.body
        );
        let other = send(s, "GET", "/dredgr/v1/indexers/test", Some("k/y+1"), None).await;
        assert_problem(&doc, &other, StatusCode::METHOD_NOT_ALLOWED, "GET /indexers/test");
        assert_eq!(other.headers.get(ALLOW).and_then(|v| v.to_str().ok()), Some("POST"));
        assert_eq!(send(s, "GET", "/dredgr/v1/indexers/11", Some("k/y+1"), None).await.status, StatusCode::OK);

        let got = bulk("DELETE", "", json!({ "ids": [10, 2, 99, 11] })).await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_valid(
            &doc,
            &json!({ "type": "array", "items": { "$ref": "#/components/schemas/IndexerDeleted" } }),
            &got.body,
            "deleted",
        );
        assert_eq!(ids(&got), [10, 2, 99, 11]);
        assert_eq!(
            (status(&got, 0), status(&got, 1), status(&got, 2), status(&got, 3)),
            (None, Some(409), Some(404), None),
            "{}",
            got.body
        );
        assert!(s.indexer(10).is_none() && s.indexer(11).is_none() && s.indexer(2).is_some() && s.indexer(7).is_some());
        assert_eq!(fx.stored().await.iter().map(|c| c.id).filter(|id| [10, 11].contains(id)).count(), 0);
        let none = bulk("DELETE", "", json!({ "ids": [10] })).await;
        assert_eq!((none.status, status(&none, 0)), (StatusCode::OK, Some(404)), "{}", none.body);
        fx.done().await;
    }

    /// An indexer's options: Prowlarr's defaults when left out; set ones kept, shown,
    /// stored and served; values the apps or Prowlarr refuse, and torrent options on a Newznab
    /// site, refused with the field named and nothing written; a change of options alone keeps
    /// the indexer's back-off.
    #[tokio::test]
    async fn indexer_options_are_kept_and_checked() {
        let fx = Stored::new("", "options").await;
        let s = &fx.state;
        let doc = document("");
        let tz = |extra: Value| {
            let mut body = json!({ "name": "opts", "kind": "torznab", "baseUrl": "http://127.0.0.1:9/opts/" });
            body.as_object_mut().expect("object").extend(extra.as_object().expect("object").clone());
            body
        };
        let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", tz(json!({}))).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        assert_eq!((&made.body["enable"], &made.body["priority"]), (&json!(true), &json!(25)));
        assert_eq!(
            made.body["torrent"],
            json!({ "minimumSeeders": null, "seedRatio": null, "seedTimeMinutes": null, "packSeedTimeMinutes": null, "preferMagnetUrl": false })
        );
        let id = made.body["id"].as_u64().expect("id") as u32;
        let path = format!("/dredgr/v1/indexers/{id}?forceSave=true");
        let now = crate::indexer::unix_now();
        s.indexer(id).expect("served").record(
            &Err(crate::indexer::Failure {
                message: "down".into(),
                upstream_429: None,
                unsupported: false,
                local: false,
                status: None,
                no_backoff: false,
                login_rejected: false,
            }),
            crate::indexer::UnixMs::from_s(now),
        );
        assert_eq!(
            (&made.body["queryLimit"], &made.body["grabLimit"], &made.body["limitsUnit"]),
            (&Value::Null, &Value::Null, &json!("day")),
            "no limits, a day"
        );
        assert_eq!(
            (&made.body["redirect"], &made.body["supportsRedirect"]),
            (&json!(false), &json!(true)),
            "redirect off, honoured"
        );
        let set = json!({ "enable": false, "priority": 1, "torrent": { "minimumSeeders": 0, "seedRatio": 2.5, "seedTimeMinutes": 60, "packSeedTimeMinutes": 2147483647, "preferMagnetUrl": true }, "queryLimit": 3, "grabLimit": 2147483647, "limitsUnit": "hour", "redirect": true, "vipExpiration": "2027-02-28" });
        let changed = send_json(s, "PUT", &path, tz(set.clone())).await;
        assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &changed.body, "changed");
        for k in ["enable", "priority", "torrent", "queryLimit", "grabLimit", "limitsUnit", "redirect", "vipExpiration"]
        {
            assert_eq!(changed.body[k], set[k], "{k}");
        }
        let now = s.indexer(id).expect("served");
        let want = crate::config::IndexerOptions {
            enable: false,
            priority: 1,
            minimum_seeders: Some(0),
            seed_ratio: Some(2.5),
            seed_time_minutes: Some(60),
            pack_seed_time_minutes: Some(2_147_483_647),
            prefer_magnet_url: true,
            query_limit: Some(3),
            grab_limit: Some(2_147_483_647),
            limits_unit: crate::config::LimitsUnit::Hour,
            redirect: Some(true),
            vip_expiration: Some("2027-02-28".into()),
        };
        assert_eq!(now.cfg.options, want);
        assert_eq!(fx.stored().await.last().map(|c| c.options.clone()), Some(want));
        assert!(now.status(crate::indexer::UnixMs::now()).disabled_until.is_some(), "the back-off is kept");
        assert_eq!(
            send_json(s, "PUT", &path, tz(json!({ "vipExpiration": "" }))).await.body["vipExpiration"],
            Value::Null
        );
        assert_eq!(send_json(s, "PUT", &path, tz(json!({}))).await.body["torrent"]["seedRatio"], Value::Null);
        assert_eq!(s.indexer(id).expect("served").cfg.options, crate::config::IndexerOptions::default());

        let before = fx.stored().await;
        for (extra, field) in [
            (json!({ "priority": 0 }), "priority"),
            (json!({ "priority": 51 }), "priority"),
            (json!({ "torrent": { "seedRatio": 0 } }), "torrent.seedRatio"),
            (json!({ "torrent": { "seedRatio": -2 } }), "torrent.seedRatio"),
            (json!({ "torrent": { "seedTimeMinutes": 0 } }), "torrent.seedTimeMinutes"),
            (json!({ "torrent": { "packSeedTimeMinutes": 2147483648u64 } }), "torrent.packSeedTimeMinutes"),
            (json!({ "torrent": { "minimumSeeders": 2147483648u64 } }), "torrent.minimumSeeders"),
            (json!({ "queryLimit": 0 }), "queryLimit"),
            (json!({ "grabLimit": 0 }), "grabLimit"),
            (json!({ "grabLimit": 2147483648u64 }), "grabLimit"),
            (json!({ "vipExpiration": "2027-02-29" }), "vipExpiration"),
            (json!({ "vipExpiration": " 2027-02-28" }), "vipExpiration"),
            (json!({ "vipExpiration": "2027-02-28T00:00:00Z" }), "vipExpiration"),
            (json!({ "vipExpiration": "02/28/2027" }), "vipExpiration"),
        ] {
            let got = send_json(s, "PUT", &path, tz(extra.clone())).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, &extra.to_string());
            assert!(got.body["detail"].as_str().expect("detail").starts_with(field), "{extra}: {}", got.body);
        }
        assert_problem(
            &doc,
            &send_json(s, "PUT", &path, tz(json!({ "torrent": { "seeds": 1 } }))).await,
            StatusCode::BAD_REQUEST,
            "unknown field",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &path, tz(json!({ "limitsUnit": "week" }))).await,
            StatusCode::BAD_REQUEST,
            "unknown unit",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &path, tz(json!({ "queryLimit": -1 }))).await,
            StatusCode::BAD_REQUEST,
            "negative limit",
        );
        let nz = json!({ "name": "nz opts", "kind": "newznab", "baseUrl": "http://127.0.0.1:9/nz/", "torrent": { "preferMagnetUrl": false } });
        let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", nz.clone()).await;
        assert_eq!(got.status, StatusCode::CREATED, "an empty set is no option: {}", got.body);
        assert_eq!(
            (&got.body["torrent"], &got.body["priority"]),
            (&Value::Null, &json!(25)),
            "a newznab indexer has none"
        );
        assert_eq!(
            (&got.body["redirect"], &got.body["supportsRedirect"]),
            (&json!(true), &json!(true)),
            "a newznab indexer redirects"
        );
        // A Usenet indexer cannot have redirect off (Prowlarr's rule).
        let mut off = nz.clone();
        (off["name"], off["redirect"]) = (json!("nz off"), json!(false));
        let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", off).await;
        assert_problem(&doc, &got, StatusCode::BAD_REQUEST, "newznab redirect off");
        assert!(
            got.body["detail"]
                .as_str()
                .expect("detail")
                .starts_with("redirect: redirect must be enabled for Usenet indexers"),
            "{}",
            got.body
        );
        let def = send_json(
            s,
            "POST",
            "/dredgr/v1/indexers?forceSave=true",
            json!({ "name": "def redirect", "kind": "definition", "definition": "dredgrprobejson", "redirect": true }),
        )
        .await;
        assert_eq!(def.status, StatusCode::CREATED, "{}", def.body);
        assert_eq!(
            (&def.body["redirect"], &def.body["supportsRedirect"]),
            (&json!(true), &json!(false)),
            "kept, not honoured"
        );
        let mut seeded = nz;
        seeded["name"] = json!("nz seeded");
        seeded["torrent"] = json!({ "seedRatio": 1 });
        let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", seeded).await;
        assert_problem(&doc, &got, StatusCode::BAD_REQUEST, "torrent options on newznab");
        assert!(got.body["detail"].as_str().expect("detail").starts_with("torrent:"), "{}", got.body);
        // A native Usenet tracker (NZBIndex): no torrent options, its redirect Prowlarr's
        // schema's (off; its grabs are sent to the site whatever it says).
        let nzbindex = json!({ "name": "nzbindex opts", "kind": "native", "definition": "nzbindex", "baseUrl": "http://127.0.0.1:9/", "torrent": { "seedRatio": 1 } });
        let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", nzbindex.clone()).await;
        assert_problem(&doc, &got, StatusCode::BAD_REQUEST, "torrent options on nzbindex");
        assert!(got.body["detail"].as_str().expect("detail").starts_with("torrent:"), "{}", got.body);
        let mut plain = nzbindex;
        plain.as_object_mut().expect("object").remove("torrent");
        let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", plain).await;
        assert_eq!(got.status, StatusCode::CREATED, "{}", got.body);
        assert_eq!(
            (&got.body["torrent"], &got.body["redirect"], &got.body["supportsRedirect"]),
            (&Value::Null, &json!(false), &json!(false)),
            "a Usenet tracker has no torrent options"
        );
        let after = fx.stored().await;
        assert_eq!(after[..before.len()], before[..], "nothing refused was written");
        fx.done().await;
    }

    /// The config file's indexers are changed only in the file; a name another indexer has is
    /// refused, letter case aside; nothing is written.
    #[tokio::test]
    async fn file_indexers_and_taken_names_are_refused() {
        let fx = Stored::new("", "refused").await;
        let s = &fx.state;
        let doc = document("");
        let before = fx.stored().await;
        let body = json!({ "name": "x", "kind": "definition", "definition": "dredgrbenchlogin" });
        for (method, path) in [("PUT", "/indexers/1"), ("DELETE", "/indexers/1"), ("PUT", "/indexers/9")] {
            let got = send(
                s,
                method,
                &format!("/dredgr/v1{path}"),
                Some("k/y+1"),
                Some(("application/json", body.to_string())),
            )
            .await;
            assert_problem(&doc, &got, StatusCode::CONFLICT, path);
            assert!(got.body["detail"].as_str().expect("detail").contains("config file"), "{}", got.body);
        }
        for (method, path, name) in
            [("POST", "/indexers?forceSave=true", " LOGIN "), ("PUT", "/indexers/7?forceSave=true", "Probe")]
        {
            let got = send_json(s, method, &format!("/dredgr/v1{path}"), json!({ "name": name, "kind": if method == "PUT" { "torznab" } else { "definition" }, "definition": if method == "PUT" { Value::Null } else { json!("dredgrbenchlogin") }, "baseUrl": "http://127.0.0.1:9/" })).await;
            assert_problem(&doc, &got, StatusCode::CONFLICT, name);
        }
        assert_eq!(
            send_json(
                s,
                "PUT",
                "/dredgr/v1/indexers/7?forceSave=true",
                json!({ "name": "TZ", "kind": "torznab", "baseUrl": "http://127.0.0.1:9/tz/" })
            )
            .await
            .status,
            StatusCode::OK
        );
        let after = fx.stored().await;
        assert_eq!(after[..2], before[..2]);
        assert_eq!(after[3], before[3]);
        fx.done().await;
    }

    /// Proxies: an indexer goes through the proxy of lowest id sharing a tag
    /// with it, from the request after the change on (its requests reach that proxy), keeping
    /// its back-off; a proxy without a shared tag carries nothing; deleting proxies hands the
    /// indexer to the next, then straight; a password is kept unless given and never shown; a
    /// tag a proxy holds is not deleted; what a proxy cannot take is refused.
    #[tokio::test]
    async fn proxies_carry_the_indexers_sharing_their_tags() {
        use crate::proxy::testing;
        let fx = Stored::empty("proxies").await;
        let s = &fx.state;
        let doc = document("");
        for label in ["a", "b"] {
            assert_eq!(
                send_json(s, "POST", "/dredgr/v1/tags", json!({ "label": label })).await.status,
                StatusCode::CREATED
            );
        }
        let made = send_json(
            s,
            "POST",
            "/dredgr/v1/indexers?forceSave=true",
            json!({ "name": "tz", "kind": "torznab", "baseUrl": "http://127.0.0.1:9/", "tags": [1] }),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let ix = u32::try_from(made.body["id"].as_u64().expect("id")).expect("u32");
        let (http_port, http_log, _) = testing::start(testing::Rules::default()).await;
        let (socks_port, socks_log, _) = testing::start(testing::Rules::default()).await;
        let p1 = send_json(s, "POST", "/dredgr/v1/proxies", json!({ "name": "One", "kind": "http", "host": "127.0.0.3", "port": http_port, "username": "pu", "password": "pp-SECRET", "tags": [2] })).await;
        assert_eq!(
            (p1.status, &p1.body["id"], &p1.body["indexerIds"], &p1.body["passwordSet"]),
            (StatusCode::CREATED, &json!(1), &json!([]), &json!(true)),
            "{}",
            p1.body
        );
        let p2 = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies?forceSave=true",
            json!({ "name": "Two", "kind": "socks5", "host": "127.0.0.3", "port": socks_port, "tags": [1] }),
        )
        .await;
        assert_eq!(
            (p2.status, &p2.body["id"], &p2.body["indexerIds"]),
            (StatusCode::CREATED, &json!(2), &json!([ix])),
            "{}",
            p2.body
        );
        let via = |s: &Arc<State>| s.indexer(ix).expect("indexer").proxy().map(|p| p.port);
        assert_eq!(via(s), Some(socks_port));
        assert_eq!(
            ask(s, "POST", &format!("/dredgr/v1/indexers/{ix}/test"), Some("k/y+1")).await.status,
            StatusCode::OK
        );
        assert!(
            socks_log.lock().expect("log").iter().any(|l| l.starts_with("socks5 [0] 127.0.0.1:9")),
            "{:?}",
            socks_log.lock().expect("log")
        );
        let backed_off = s.indexer(ix).expect("indexer").status(crate::indexer::UnixMs::now()).disabled_until;
        assert!(backed_off.is_some(), "the site is closed: the test backs it off");

        let changed = send_json(s, "PUT", "/dredgr/v1/proxies/1?forceSave=true", json!({ "name": "One", "kind": "http", "host": "127.0.0.3", "port": http_port, "username": "pu", "tags": [1, 2] })).await;
        assert_eq!(
            (changed.status, &changed.body["indexerIds"], &changed.body["passwordSet"]),
            (StatusCode::OK, &json!([ix]), &json!(true)),
            "{}",
            changed.body
        );
        assert_eq!(ask(s, "GET", "/dredgr/v1/proxies/2", Some("k/y+1")).await.body["indexerIds"], json!([]));
        assert_eq!(via(s), Some(http_port));
        assert_eq!(s.indexer(ix).expect("indexer").status(crate::indexer::UnixMs::now()).disabled_until, backed_off);
        assert_eq!(
            ask(s, "POST", &format!("/dredgr/v1/indexers/{ix}/test"), Some("k/y+1")).await.status,
            StatusCode::OK
        );
        let seen = http_log.lock().expect("log").clone();
        assert!(
            seen.iter()
                .any(|l| l.starts_with("http GET http://127.0.0.1:9/api?t=caps")
                    && l.ends_with(" Basic cHU6cHAtU0VDUkVU")),
            "the kept password sent: {seen:?}"
        );
        let listed = ask(s, "GET", "/dredgr/v1/proxies", Some("k/y+1")).await;
        assert_valid(
            &doc,
            &json!({ "type": "array", "items": { "$ref": "#/components/schemas/Proxy" } }),
            &listed.body,
            "list",
        );
        assert!(!listed.body.to_string().contains("SECRET"), "{}", listed.body);
        let tag = ask(s, "DELETE", "/dredgr/v1/tags/1", Some("k/y+1")).await;
        assert!(
            tag.status == StatusCode::CONFLICT
                && tag.body["detail"].as_str().is_some_and(|d| d.contains("proxy(ies) 1, 2")),
            "{}",
            tag.body
        );
        assert_eq!(ask(s, "GET", "/dredgr/v1/tags/1", Some("k/y+1")).await.body["proxyIds"], json!([1, 2]));

        for (body, status) in [
            (
                json!({ "name": "x", "kind": "socks4", "host": "127.0.0.3", "port": 1, "password": "p" }),
                StatusCode::BAD_REQUEST,
            ),
            (
                json!({ "name": "x", "kind": "socks5", "host": "127.0.0.3", "port": 1, "username": "u" }),
                StatusCode::BAD_REQUEST,
            ),
            (json!({ "name": "x", "kind": "http", "host": "http://proxy", "port": 1 }), StatusCode::BAD_REQUEST),
            (json!({ "name": "x", "kind": "http", "host": "proxy", "port": 0 }), StatusCode::BAD_REQUEST),
            (json!({ "name": "x", "kind": "http", "host": "proxy", "port": 1, "tags": [9] }), StatusCode::BAD_REQUEST),
            (json!({ "name": " ", "kind": "http", "host": "proxy", "port": 1 }), StatusCode::BAD_REQUEST),
            (json!({ "name": "TWO", "kind": "http", "host": "proxy", "port": 1 }), StatusCode::CONFLICT),
        ] {
            let got = send_json(s, "POST", "/dredgr/v1/proxies", body.clone()).await;
            assert_problem(&doc, &got, status, &body.to_string());
        }
        assert_eq!(ask(s, "GET", "/dredgr/v1/proxies", Some("k/y+1")).await.body.as_array().map(Vec::len), Some(2));

        assert_eq!(ask(s, "DELETE", "/dredgr/v1/proxies/1", Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_eq!(via(s), Some(socks_port));
        assert_eq!(ask(s, "DELETE", "/dredgr/v1/proxies/2", Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_eq!(via(s), None);
        assert_problem(
            &doc,
            &ask(s, "GET", "/dredgr/v1/proxies/2", Some("k/y+1")).await,
            StatusCode::NOT_FOUND,
            "deleted",
        );
        assert_eq!(
            send_json(
                s,
                "POST",
                "/dredgr/v1/proxies?forceSave=true",
                json!({ "name": "Three", "kind": "http", "host": "proxy.example", "port": 8080 })
            )
            .await
            .body["id"],
            json!(3),
            "ids are not given again"
        );
        fx.done().await;
    }

    /// A site's Torznab answers behind a Cloudflare-style check (`Solver/1` with the cookie
    /// `cf_clearance=ok` let through) and a FlareSolverr that hands them out; the site's log
    /// (target, agent) and the solver's (commands).
    async fn site_behind_a_check()
    -> (String, String, Arc<std::sync::Mutex<Vec<String>>>, Arc<std::sync::Mutex<Vec<Value>>>) {
        use std::time::Duration;
        let (site_log, solver_log) =
            (Arc::new(std::sync::Mutex::new(Vec::new())), Arc::new(std::sync::Mutex::new(Vec::new())));
        let log = Arc::clone(&site_log);
        let site = crate::transport::tests::server(move |head, _| {
            let target = head.split(' ').nth(1).unwrap_or("").to_string();
            let value = |name: &str| head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())).unwrap_or_default();
            let passed = value("user-agent") == "Solver/1" && value("cookie").split("; ").any(|c| c == "cf_clearance=ok");
            log.lock().expect("log").push(format!("{target} {}", value("user-agent")));
            if !passed {
                return (403, vec![("Server".into(), "cloudflare".into())], b"<html><head><title>Just a moment...</title></head></html>".to_vec(), Duration::ZERO);
            }
            let body = if target.contains("t=caps") {
                "<caps><searching><search available=\"yes\"/></searching><categories><category id=\"5000\" name=\"TV\"/></categories></caps>".to_string()
            } else {
                "<rss version=\"2.0\"><channel><item><title>Show S01E01</title><guid>g1</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"http://127.0.0.1:9/1.torrent\" length=\"5\" type=\"application/x-bittorrent\"/><category>5000</category></item></channel></rss>".to_string()
            };
            (200, Vec::new(), body.into_bytes(), Duration::ZERO)
        })
        .await;
        let log = Arc::clone(&solver_log);
        let solver = crate::transport::tests::server(move |_, body| {
            log.lock().expect("log").push(serde_json::from_slice(body).unwrap_or(Value::Null));
            let answer = json!({"status": "ok", "message": "Challenge solved!", "solution": {"userAgent": "Solver/1", "cookies": [{"name": "cf_clearance", "value": "ok"}]}});
            (200, Vec::new(), answer.to_string().into_bytes(), Duration::ZERO)
        })
        .await;
        (site, solver, site_log, solver_log)
    }

    /// FlareSolverr among the proxies: kind `flaresolverr` with its URL and
    /// timeout (60 s when left out), no host or credentials; bound by tags as a proxy, the
    /// lowest id of its kind: an indexer it carries passes the site's check (its test
    /// action too, as its searches will run), through the proxy that carries it too, if any;
    /// values of the other kind refused; tested before each save.
    #[tokio::test]
    async fn a_flaresolverr_carries_the_indexers_sharing_its_tags() {
        let fx = Stored::empty("solvers").await;
        let s = &fx.state;
        let doc = document("");
        for label in ["a", "b"] {
            assert_eq!(
                send_json(s, "POST", "/dredgr/v1/tags", json!({ "label": label })).await.status,
                StatusCode::CREATED
            );
        }
        let (site, solver, site_log, solver_log) = site_behind_a_check().await;
        let made = send_json(
            s,
            "POST",
            "/dredgr/v1/indexers?forceSave=true",
            json!({ "name": "tz", "kind": "torznab", "baseUrl": site, "tags": [1] }),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let ix = u32::try_from(made.body["id"].as_u64().expect("id")).expect("u32");
        let tested = || async { ask(s, "POST", &format!("/dredgr/v1/indexers/{ix}/test"), Some("k/y+1")).await.body };
        let without = tested().await;
        assert_eq!(without["ok"], false, "no solver: the check stops it: {without}");
        assert!(solver_log.lock().expect("log").is_empty());

        let fs = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies",
            json!({ "name": "fs", "kind": "flaresolverr", "url": solver, "tags": [1] }),
        )
        .await;
        assert_eq!(fs.status, StatusCode::CREATED, "{}", fs.body);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Proxy" }), &fs.body, "solver");
        let passed = fs.body["status"]["lastCheck"].clone();
        assert!(passed.is_string(), "its test before the save is its first check: {}", fs.body);
        assert_eq!(
            fs.body,
            json!({ "id": 1, "name": "fs", "kind": "flaresolverr", "host": null, "port": null, "username": "", "passwordSet": false, "url": solver, "timeoutSeconds": 60, "tags": [1], "namedIndexerIds": [], "indexerIds": [ix], "source": "api", "status": { "failingSince": null, "lastFailure": null, "lastFailureReason": null, "lastCheck": passed, "lastCheckOk": true } })
        );
        assert_eq!(
            std::mem::take(&mut *solver_log.lock().expect("log")),
            [json!({ "cmd": "sessions.list" })],
            "its test before the save"
        );
        let carried = s.indexer(ix).expect("indexer");
        assert_eq!((carried.solver().map(|x| x.url.as_str()), carried.proxy()), (Some(solver.as_str()), None));
        let with = tested().await;
        assert_eq!(with["ok"], true, "{with}");
        let calls = std::mem::take(&mut *solver_log.lock().expect("log"));
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!((calls[0]["cmd"].as_str(), calls[0]["maxTimeout"].as_u64()), (Some("request.get"), Some(60_000)));
        assert!(site_log.lock().expect("log").iter().any(|l| l.ends_with(" Solver/1")));

        let p2 = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies?forceSave=true",
            json!({ "name": "web", "kind": "http", "host": "127.0.0.3", "port": 3128, "tags": [1] }),
        )
        .await;
        assert_eq!(
            (p2.status, &p2.body["id"], &p2.body["indexerIds"], &p2.body["url"]),
            (StatusCode::CREATED, &json!(2), &json!([ix]), &Value::Null),
            "{}",
            p2.body
        );
        let carried = s.indexer(ix).expect("indexer");
        assert_eq!(
            (carried.solver().map(|x| x.url.as_str()), carried.proxy().map(|p| p.port)),
            (Some(solver.as_str()), Some(3128))
        );
        let p3 = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies?forceSave=true",
            json!({ "name": "web2", "kind": "socks5", "host": "127.0.0.4", "port": 1080, "tags": [1] }),
        )
        .await;
        assert_eq!(
            (p3.status, &p3.body["id"], &p3.body["indexerIds"]),
            (StatusCode::CREATED, &json!(3), &json!([])),
            "{}",
            p3.body
        );
        let moved = send_json(
            s,
            "PUT",
            "/dredgr/v1/proxies/1",
            json!({ "name": "fs", "kind": "flaresolverr", "url": solver, "timeoutSeconds": 5, "tags": [2] }),
        )
        .await;
        assert_eq!(
            (moved.status, &moved.body["timeoutSeconds"], &moved.body["indexerIds"]),
            (StatusCode::OK, &json!(5), &json!([])),
            "{}",
            moved.body
        );
        let carried = s.indexer(ix).expect("indexer");
        assert_eq!((carried.solver(), carried.proxy().map(|p| p.port)), (None, Some(3128)));
        let changed = send_json(
            s,
            "PUT",
            "/dredgr/v1/proxies/2",
            json!({ "name": "web", "kind": "flaresolverr", "url": solver, "tags": [1] }),
        )
        .await;
        assert_eq!(
            (changed.status, &changed.body["host"], &changed.body["indexerIds"]),
            (StatusCode::OK, &Value::Null, &json!([ix])),
            "{}",
            changed.body
        );
        let carried = s.indexer(ix).expect("indexer");
        assert_eq!((carried.solver().is_some(), carried.proxy().map(|p| p.port)), (true, Some(1080)));
        let back = send_json(
            s,
            "PUT",
            "/dredgr/v1/proxies/1",
            json!({ "name": "fs", "kind": "flaresolverr", "url": solver, "timeoutSeconds": 5, "tags": [1] }),
        )
        .await;
        assert_eq!((back.status, &back.body["indexerIds"]), (StatusCode::OK, &json!([ix])), "{}", back.body);
        let all = send_json(s, "GET", "/dredgr/v1/proxies", Value::Null).await;
        assert_eq!(
            all.body
                .as_array()
                .expect("proxies")
                .iter()
                .map(|p| (p["id"].as_u64(), p["indexerIds"].clone()))
                .collect::<Vec<_>>(),
            [(Some(1), json!([ix])), (Some(2), json!([])), (Some(3), json!([ix]))],
            "{}",
            all.body
        );
        assert_eq!(s.indexer(ix).expect("indexer").solver().map(|x| x.timeout.as_secs()), Some(5));
        let stored = fx.store.call(|c| crate::store::proxies::load(c)).await.expect("load");
        assert_eq!(stored.iter().map(|p| p.via.word()).collect::<Vec<_>>(), ["flaresolverr", "flaresolverr", "socks5"]);

        for body in [
            json!({ "name": "x", "kind": "flaresolverr", "url": solver, "host": "h", "port": 1 }),
            json!({ "name": "x", "kind": "flaresolverr", "url": solver, "username": "u" }),
            json!({ "name": "x", "kind": "flaresolverr" }),
            json!({ "name": "x", "kind": "flaresolverr", "url": "localhost:8191" }),
            json!({ "name": "x", "kind": "flaresolverr", "url": solver, "timeoutSeconds": 0 }),
            json!({ "name": "x", "kind": "flaresolverr", "url": solver, "timeoutSeconds": 601 }),
            json!({ "name": "x", "kind": "http", "host": "h", "port": 1, "url": solver }),
            json!({ "name": "x", "kind": "http", "host": "h", "port": 1, "timeoutSeconds": 60 }),
            json!({ "name": "x", "kind": "http", "host": "h" }),
        ] {
            let got = send_json(s, "POST", "/dredgr/v1/proxies?forceSave=true", body.clone()).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, &body.to_string());
        }
        let tested = ask(s, "POST", "/dredgr/v1/proxies/1/test", Some("k/y+1")).await;
        assert_eq!(
            (tested.status, &tested.body),
            (StatusCode::OK, &json!({ "ok": true, "reason": null, "sites": [] }))
        );
        let listed = ask(s, "GET", "/dredgr/v1/proxies", Some("k/y+1")).await;
        assert_valid(
            &doc,
            &json!({ "type": "array", "items": { "$ref": "#/components/schemas/Proxy" } }),
            &listed.body,
            "list",
        );
        assert_eq!(listed.body.as_array().map(Vec::len), Some(3));
        for id in [3, 2, 1] {
            assert_eq!(
                ask(s, "DELETE", &format!("/dredgr/v1/proxies/{id}"), Some("k/y+1")).await.status,
                StatusCode::NO_CONTENT
            );
        }
        assert!(
            s.indexer(ix).expect("indexer").solver().is_none() && s.indexer(ix).expect("indexer").proxy().is_none()
        );
        fx.done().await;
    }

    /// A FlareSolverr's test: its API asked `sessions.list`, nothing else (no
    /// page, no site, no third party), before a save and on demand; a failing one is not saved
    /// (400, why) unless `forceSave`, and its test says why; the health check names the
    /// solvers failing their test or calls, by id, until one answers as FlareSolverr again.
    #[tokio::test]
    async fn a_flaresolverr_is_tested_by_its_api_and_named_while_failing() {
        use std::time::Duration;
        let fx = Stored::empty("solvertest").await;
        let s = &fx.state;
        let doc = document("");
        assert_eq!(send_json(s, "POST", "/dredgr/v1/tags", json!({ "label": "a" })).await.status, StatusCode::CREATED);
        let (_, solver, _, solver_log) = site_behind_a_check().await;
        let erring = crate::transport::tests::server(|_, _| {
            (
                500,
                Vec::new(),
                br#"{"status":"error","message":"Error: Unable to start the browser."}"#.to_vec(),
                Duration::ZERO,
            )
        })
        .await;
        let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let down = format!("http://{}/", gone.local_addr().expect("addr"));
        drop(gone);
        let fs = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies",
            json!({ "name": "fs", "kind": "flaresolverr", "url": solver, "tags": [1] }),
        )
        .await;
        assert_eq!(fs.status, StatusCode::CREATED, "{}", fs.body);
        assert_eq!(
            std::mem::take(&mut *solver_log.lock().expect("log")),
            [json!({ "cmd": "sessions.list" })],
            "its test before the save"
        );
        for (name, url, why) in [
            ("fserr", &erring, "answered 500: Error: Unable to start the browser."),
            ("fsdown", &down, "could not be asked: "),
        ] {
            let item = json!({ "name": name, "kind": "flaresolverr", "url": url, "tags": [1] });
            let refused = send_json(s, "POST", "/dredgr/v1/proxies", item.clone()).await;
            let reason = assert_typed(&doc, &refused, ProblemType::TestFailed, name);
            assert!(reason.starts_with(&format!("the FlareSolverr at {url} {why}")), "{reason}");
            assert!(refused.body["detail"].as_str().is_some_and(|d| d.contains(&format!("the FlareSolverr at {url} {why}")) && d.contains("forceSave")), "{}", refused.body);
            let forced = send_json(s, "POST", "/dredgr/v1/proxies?forceSave=true", item).await;
            assert_eq!(forced.status, StatusCode::CREATED, "{}", forced.body);
            let id = forced.body["id"].as_u64().expect("id");
            let tested = ask(s, "POST", &format!("/dredgr/v1/proxies/{id}/test"), Some("k/y+1")).await;
            assert_eq!(
                (tested.status, &tested.body["ok"], &tested.body["sites"]),
                (StatusCode::OK, &json!(false), &json!([])),
                "{}",
                tested.body
            );
            assert!(
                tested.body["reason"]
                    .as_str()
                    .is_some_and(|r| r.starts_with(&format!("the FlareSolverr at {url} {why}"))),
                "{}",
                tested.body
            );
            assert_valid(&doc, &json!({ "$ref": "#/components/schemas/ProxyTest" }), &tested.body, name);
        }
        let checks = ask(s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
        let failing =
            checks.as_array().and_then(|c| c.iter().find(|c| c["check"] == "proxiesFailing")).expect("proxiesFailing");
        assert_eq!(failing["proxies"], json!([2, 3]), "{checks}");
        let m = failing["message"].as_str().expect("message");
        assert!(
            m.starts_with(&format!("Proxies failing: fserr (the FlareSolverr at {erring} answered 500: "))
                && m.contains("fsdown (the FlareSolverr at ")
                && !m.contains("fs ("),
            "{m}"
        );
        let tested = ask(s, "POST", "/dredgr/v1/proxies/1/test", Some("k/y+1")).await;
        assert_eq!(tested.body["ok"], true, "{}", tested.body);
        let moved = send_json(
            s,
            "PUT",
            "/dredgr/v1/proxies/2",
            json!({ "name": "fserr", "kind": "flaresolverr", "url": solver, "tags": [1] }),
        )
        .await;
        assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
        let checks = ask(s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
        assert_eq!(
            checks
                .as_array()
                .and_then(|c| c.iter().find(|c| c["check"] == "proxiesFailing"))
                .map(|c| c["proxies"].clone()),
            Some(json!([3])),
            "{checks}"
        );
        fx.done().await;
    }

    /// The proxy test: before a save, and on demand, the proxy reaches the site
    /// of each enabled indexer it would carry (one try a site; a disabled indexer's site is not
    /// tried); a failing test saves nothing (400, the reason, `forceSave` named), unless
    /// `forceSave`; a proxy carrying nothing is tried alone; a missing tag or a taken name is
    /// refused before any test; nothing is recorded for the indexers.
    #[tokio::test]
    async fn a_proxy_is_tested_on_the_sites_it_carries() {
        use crate::proxy::testing;
        use std::sync::atomic::Ordering::SeqCst;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let fx = Stored::empty("proxytest").await;
        let s = &fx.state;
        let doc = document("");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let site_port = listener.local_addr().expect("addr").port();
        let (connections, requests) =
            (Arc::new(std::sync::atomic::AtomicUsize::new(0)), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let (c, r) = (Arc::clone(&connections), Arc::clone(&requests));
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                c.fetch_add(1, SeqCst);
                let r = Arc::clone(&r);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while let Ok(n @ 1..) = sock.read(&mut chunk).await {
                        buf.extend_from_slice(&chunk[..n]);
                        while let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            buf.drain(..i + 4);
                            r.fetch_add(1, SeqCst);
                            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n").await;
                        }
                    }
                });
            }
        });
        assert_eq!(
            send_json(s, "POST", "/dredgr/v1/tags", json!({ "label": "vpn" })).await.status,
            StatusCode::CREATED
        );
        let mut ids = Vec::new();
        for (name, url, enable) in [
            ("one", format!("http://127.0.0.1:{site_port}/a/"), true),
            ("two", format!("http://127.0.0.1:{site_port}/b/"), true),
            ("off", "http://127.0.0.1:9/".to_string(), false),
        ] {
            let made = send_json(
                s,
                "POST",
                "/dredgr/v1/indexers?forceSave=true",
                json!({ "name": name, "kind": "torznab", "baseUrl": url, "tags": [1], "enable": enable }),
            )
            .await;
            assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
            ids.push(made.body["id"].as_u64().expect("id"));
        }
        let site = format!("http://127.0.0.1:{site_port}");
        let rules = testing::Rules { username: Some("pu".into()), password: Some("pp".into()), refuse: false };
        let (socks_port, socks_log, _) = testing::start(rules.clone()).await;
        let (http_port, http_log, _) = testing::start(rules).await;

        let body = |kind: &str, port: u16, pass: &str| json!({ "name": "vpn", "kind": kind, "host": "127.0.0.3", "port": port, "username": "pu", "password": pass, "tags": [1] });
        let refused = send_json(s, "POST", "/dredgr/v1/proxies", body("socks5", socks_port, "wrong")).await;
        assert_typed(&doc, &refused, ProblemType::TestFailed, "wrong password");
        let detail = refused.body["detail"].as_str().expect("detail");
        assert!(detail.starts_with(&format!("The proxy's test failed, so it was not saved: {site}: the socks5 proxy 127.0.0.3:{socks_port} refused the credentials.")) && detail.contains("?forceSave=true"), "{detail}");
        assert_eq!(ask(s, "GET", "/dredgr/v1/proxies", Some("k/y+1")).await.body, json!([]));
        assert_eq!(
            socks_log.lock().expect("log").clone(),
            ["socks5 [0, 2] refused pu:wrong"],
            "one try for the two indexers on one site"
        );
        assert_eq!(connections.load(SeqCst), 0);
        for ix in &ids {
            assert_eq!(
                s.indexer(u32::try_from(*ix).expect("u32"))
                    .expect("indexer")
                    .status(crate::indexer::UnixMs::now())
                    .disabled_until,
                None,
                "nothing recorded for indexer {ix}"
            );
        }

        let saved = send_json(s, "POST", "/dredgr/v1/proxies", body("socks5", socks_port, "pp")).await;
        assert_eq!(
            (saved.status, &saved.body["indexerIds"]),
            (StatusCode::CREATED, &json!(ids)),
            "it carries the disabled one too: {}",
            saved.body
        );
        assert_eq!(socks_log.lock().expect("log")[1], format!("socks5 [0, 2] 127.0.0.1:{site_port} pu:pp"));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!((connections.load(SeqCst), requests.load(SeqCst)), (1, 0));

        let tested = ask(s, "POST", "/dredgr/v1/proxies/1/test", Some("k/y+1")).await;
        assert_eq!(tested.status, StatusCode::OK);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/ProxyTest" }), &tested.body, "test");
        assert_eq!(
            tested.body,
            json!({ "ok": true, "reason": null, "sites": [{ "site": site, "indexerIds": [ids[0], ids[1]], "ok": true, "detail": "a tunnel to the site opened through the proxy" }] })
        );
        assert_problem(
            &doc,
            &ask(s, "POST", "/dredgr/v1/proxies/7/test", Some("k/y+1")).await,
            StatusCode::NOT_FOUND,
            "no proxy 7",
        );

        let changed = send_json(s, "PUT", "/dredgr/v1/proxies/1", body("http", http_port, "pp")).await;
        assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
        assert_eq!(
            http_log.lock().expect("log").clone(),
            [format!("http HEAD http://127.0.0.1:{site_port}/a/ HTTP/1.1 Basic cHU6cHA=")],
            "the lowest indexer of the site"
        );
        let wrong = send_json(s, "PUT", "/dredgr/v1/proxies/1", body("http", http_port, "wrong")).await;
        assert_typed(&doc, &wrong, ProblemType::TestFailed, "wrong HTTP password");
        assert!(wrong.body["detail"].as_str().is_some_and(|d| d.contains("the http proxy 127.0.0.3:") && d.contains("refused the credentials (407)")), "{}", wrong.body);
        let forced = send_json(s, "PUT", "/dredgr/v1/proxies/1?forceSave=true", body("http", http_port, "wrong")).await;
        assert_eq!(forced.status, StatusCode::OK, "{}", forced.body);
        let failing = ask(s, "POST", "/dredgr/v1/proxies/1/test", Some("k/y+1")).await;
        assert_eq!(
            (failing.status, &failing.body["ok"], &failing.body["sites"][0]["ok"]),
            (StatusCode::OK, &json!(false), &json!(false)),
            "{}",
            failing.body
        );
        assert!(
            failing.body["reason"].as_str().is_some_and(|r| r.starts_with(&format!("{site}: the http proxy"))),
            "{}",
            failing.body
        );

        let closed_port = crate::REFUSING_PORT;
        let alone = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies",
            json!({ "name": "alone", "kind": "http", "host": "127.0.0.3", "port": closed_port }),
        )
        .await;
        assert_typed(&doc, &alone, ProblemType::TestFailed, "unreachable");
        assert!(
            alone.body["detail"].as_str().is_some_and(
                |d| d.contains("cannot connect to the http proxy") && d.contains("it carries no enabled indexer")
            ),
            "{}",
            alone.body
        );
        let tag = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies",
            json!({ "name": "x", "kind": "http", "host": "127.0.0.3", "port": closed_port, "tags": [9] }),
        )
        .await;
        assert_problem(&doc, &tag, StatusCode::BAD_REQUEST, "tag");
        assert!(
            tag.body["detail"].as_str().is_some_and(|d| d.starts_with("tags: no tag has the id 9")),
            "{}",
            tag.body
        );
        let taken = send_json(
            s,
            "POST",
            "/dredgr/v1/proxies",
            json!({ "name": "VPN", "kind": "http", "host": "127.0.0.3", "port": closed_port }),
        )
        .await;
        assert_problem(&doc, &taken, StatusCode::CONFLICT, "name");
        assert_eq!(send_json(s, "POST", "/dredgr/v1/proxies", json!({ "name": "alone", "kind": "socks5", "host": "127.0.0.3", "port": socks_port, "username": "pu", "password": "pp" })).await.status, StatusCode::CREATED, "reached alone, its credentials taken");
        fx.done().await;
    }

    /// Tags as Prowlarr keeps them: labels of letters, digits and `-` in lower case, a
    /// label that exists gives its tag (in any letter case), a rename onto another's label and
    /// the delete of a held tag refused, ids never given again; an indexer holds tags that exist,
    /// each once, in the store and served as saved; a tag-only change keeps the indexer's
    /// back-off and session.
    #[tokio::test]
    async fn tags_are_kept_and_bound_to_indexers() {
        let fx = Stored::new("", "tags").await;
        let s = &fx.state;
        let doc = document("");
        let tags = |path: &str| format!("/dredgr/v1/tags{path}");
        let list = |v: &Value| {
            v.as_array()
                .expect("list")
                .iter()
                .map(|t| {
                    (
                        t["id"].as_u64().expect("id"),
                        t["label"].as_str().expect("label").to_string(),
                        t["indexerIds"].clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            list(&ask(s, "GET", &tags(""), Some("k/y+1")).await.body),
            [(1, "unheld".into(), json!([])), (2, "held".into(), json!([7]))]
        );

        let movies = send_json(s, "POST", &tags(""), json!({ "label": "Movies" })).await;
        assert_eq!(
            (movies.status, &movies.body),
            (
                StatusCode::CREATED,
                &json!({ "id": 3, "label": "movies", "indexerIds": [], "appIds": [], "proxyIds": [], "webhookIds": [] })
            )
        );
        for again in ["movies", "MOVIES"] {
            assert_eq!(send_json(s, "POST", &tags(""), json!({ "label": again })).await.body, movies.body, "{again}");
        }
        for bad in ["", "tv shows", "a_b", "a.b", " padded ", "ünïcode"] {
            assert_problem(
                &doc,
                &send_json(s, "POST", &tags(""), json!({ "label": bad })).await,
                StatusCode::BAD_REQUEST,
                bad,
            );
        }
        assert_problem(
            &doc,
            &send_json(s, "POST", &tags(""), json!({ "id": 77, "label": "given-id" })).await,
            StatusCode::BAD_REQUEST,
            "an id",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &tags("/3"), json!({ "label": "Held" })).await,
            StatusCode::CONFLICT,
            "onto another",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &tags("/3"), json!({ "label": "bad label" })).await,
            StatusCode::BAD_REQUEST,
            "bad rename",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &tags("/99"), json!({ "label": "x" })).await,
            StatusCode::NOT_FOUND,
            "rename missing",
        );
        assert_eq!(
            send_json(s, "PUT", &tags("/3"), json!({ "label": "Films" })).await.body,
            json!({ "id": 3, "label": "films", "indexerIds": [], "appIds": [], "proxyIds": [], "webhookIds": [] })
        );
        for missing in ["/99", "/x", "/+3", "/-1"] {
            assert_problem(&doc, &ask(s, "GET", &tags(missing), Some("k/y+1")).await, StatusCode::NOT_FOUND, missing);
        }

        let before = fx.stored().await;
        let tz = |tags: Value| json!({ "name": "tagged", "kind": "torznab", "baseUrl": "http://127.0.0.1:9/tagged/", "tags": tags });
        let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", tz(json!([3, 99]))).await;
        assert_problem(&doc, &got, StatusCode::BAD_REQUEST, "unknown tag");
        assert!(got.body["detail"].as_str().expect("detail").contains("99"), "{}", got.body);
        assert_eq!(fx.stored().await, before);
        let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", tz(json!([3, 1, 3]))).await;
        assert_eq!((made.status, &made.body["tags"]), (StatusCode::CREATED, &json!([1, 3])), "{}", made.body);
        let id = made.body["id"].as_u64().expect("id") as u32;
        assert_eq!(fx.stored().await.last().map(|c| (c.id, c.tags.clone())), Some((id, vec![1, 3])));
        assert_eq!(ask(s, "GET", &tags("/3"), Some("k/y+1")).await.body["indexerIds"], json!([id]));

        let held = ask(s, "DELETE", &tags("/3"), Some("k/y+1")).await;
        assert_problem(&doc, &held, StatusCode::CONFLICT, "held");
        assert!(held.body["detail"].as_str().expect("detail").contains(&id.to_string()), "{}", held.body);
        let ix = s.indexer(id).expect("served");
        ix.record(
            &Err(crate::indexer::Failure {
                message: "down".into(),
                upstream_429: None,
                unsupported: false,
                local: false,
                status: None,
                no_backoff: false,
                login_rejected: false,
            }),
            crate::indexer::UnixMs::now(),
        );
        assert!(ix.disabled(crate::indexer::UnixMs::now()).is_some());
        let changed = send_json(s, "PUT", &format!("/dredgr/v1/indexers/{id}?forceSave=true"), tz(json!([2]))).await;
        assert_eq!((changed.status, &changed.body["tags"]), (StatusCode::OK, &json!([2])), "{}", changed.body);
        assert!(s.indexer(id).expect("served").disabled(crate::indexer::UnixMs::now()).is_some(), "back-off kept");
        assert_eq!(
            list(&ask(s, "GET", &tags(""), Some("k/y+1")).await.body),
            [(1, "unheld".into(), json!([])), (2, "held".into(), json!([7, id])), (3, "films".into(), json!([]))]
        );
        assert_eq!(
            send_json(s, "PUT", &format!("/dredgr/v1/indexers/{id}?forceSave=true"), tz(Value::Null)).await.body["tags"],
            json!([])
        );
        assert_eq!(ask(s, "DELETE", &tags("/3"), Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_problem(&doc, &ask(s, "DELETE", &tags("/3"), Some("k/y+1")).await, StatusCode::NOT_FOUND, "deleted");
        assert_eq!(ask(s, "DELETE", "/dredgr/v1/indexers/7", Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_eq!(ask(s, "GET", &tags("/2"), Some("k/y+1")).await.body["indexerIds"], json!([]));
        assert_eq!(send_json(s, "POST", &tags(""), json!({ "label": "after" })).await.body["id"], 4);
        fx.done().await;
    }

    /// Apps: Prowlarr's defaults for each kind, the key never shown and kept when
    /// left out, the kind fixed, names unique, Sonarr's own fields refused for Radarr, tags held
    /// as indexers hold them; every refusal writes nothing.
    #[tokio::test]
    async fn apps_are_kept_with_prowlarrs_defaults() {
        let fx = Stored::new("/base", "apps").await;
        let s = &fx.state;
        let doc = document("/base");
        let apps = |path: &str| format!("/base/dredgr/v1/apps{path}");
        let stored = || async { fx.store.call(|c| crate::store::apps::apps(c)).await.expect("apps") };
        let listed = ask(s, "GET", &apps(""), Some("k/y+1")).await;
        assert!(!listed.body.to_string().contains("SECRET"), "{}", listed.body);
        assert_eq!(listed.body.as_array().map(Vec::len), Some(1));

        // Left out: Prowlarr's schema defaults.
        let port = s.system.listen.port();
        let made = send_json(
            s,
            "POST",
            &apps("?forceSave=true"),
            json!({ "name": "  Sonarr anime ", "kind": "sonarr", "apiKey": " anime-SECRET " }),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let mut made = made;
        let status = made.body.as_object_mut().expect("app").remove("status").expect("status");
        let next = crate::sync::run::health(s).next_sync(2);
        let started = s.system.started.duration_since(std::time::UNIX_EPOCH).expect("time").as_secs() as i64;
        assert!(
            (next - started - crate::sync::status::SCHEDULE_S).abs() <= 1,
            "6 h after the start: {next}, started {started}"
        );
        let next =
            serde_json::to_value(crate::openapi::DateTime(std::time::UNIX_EPOCH + Duration::from_secs(next as u64)))
                .expect("time");
        assert_eq!(
            status,
            json!({ "disabledUntil": null, "failingSince": null, "lastFailure": null, "lastFailureReason": null, "lastSync": null, "nextSync": next, "lastCheck": null, "lastCheckOk": null })
        );
        assert_eq!(
            made.body,
            json!({
                "id": 2, "name": "Sonarr anime", "kind": "sonarr", "syncLevel": "fullSync", "baseUrl": "http://localhost:8989",
                "dredgrUrl": format!("http://localhost:{port}/base"), "syncCategories": [5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090],
                "animeSyncCategories": [5070], "animeStandardFormatSearch": true, "rejectBlocklistedTorrentHashes": false, "tags": []
            })
        );
        let radarr = send_json(s, "POST", &apps(""), json!({ "name": "Radarr", "kind": "radarr", "syncLevel": "disabled", "apiKey": "r-SECRET", "baseUrl": "https://radarr.lan/radarr/", "dredgrUrl": "http://dredgr.lan:9696/", "syncCategories": [2040, 2000, 2040], "rejectBlocklistedTorrentHashes": true, "tags": [2, 1] })).await;
        assert_eq!(
            (
                radarr.status,
                radarr.body["baseUrl"].clone(),
                radarr.body["dredgrUrl"].clone(),
                radarr.body["syncCategories"].clone(),
                radarr.body["animeSyncCategories"].clone(),
                radarr.body["animeStandardFormatSearch"].clone(),
                radarr.body["tags"].clone()
            ),
            (
                StatusCode::CREATED,
                json!("https://radarr.lan/radarr"),
                json!("http://dredgr.lan:9696"),
                json!([2000, 2040]),
                Value::Null,
                Value::Null,
                json!([1, 2])
            ),
            "{}",
            radarr.body
        );
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/App" }), &radarr.body, "radarr");

        let before = stored().await;
        for (body, status, names) in [
            (
                json!({ "name": "x", "kind": "radarr", "apiKey": "k", "animeSyncCategories": [5070] }),
                StatusCode::BAD_REQUEST,
                "animeSyncCategories",
            ),
            (
                json!({ "name": "x", "kind": "radarr", "apiKey": "k", "animeStandardFormatSearch": false }),
                StatusCode::BAD_REQUEST,
                "animeStandardFormatSearch",
            ),
            (json!({ "name": "x", "kind": "radarr" }), StatusCode::BAD_REQUEST, "apiKey"),
            (json!({ "name": "x", "kind": "radarr", "apiKey": "  " }), StatusCode::BAD_REQUEST, "apiKey"),
            (
                json!({ "name": "x", "kind": "radarr", "apiKey": "k", "baseUrl": "radarr:7878" }),
                StatusCode::BAD_REQUEST,
                "baseUrl",
            ),
            (
                json!({ "name": "x", "kind": "radarr", "apiKey": "k", "dredgrUrl": "http://u:p@dredgr/" }),
                StatusCode::BAD_REQUEST,
                "dredgrUrl",
            ),
            (json!({ "name": "x", "kind": "radarr", "apiKey": "k", "tags": [1, 99] }), StatusCode::BAD_REQUEST, "99"),
            (json!({ "name": " ", "kind": "radarr", "apiKey": "k" }), StatusCode::BAD_REQUEST, "name"),
            (json!({ "name": "x", "kind": "readarr", "apiKey": "k" }), StatusCode::BAD_REQUEST, "readarr"),
            (json!({ "name": "SONARR", "kind": "radarr", "apiKey": "k" }), StatusCode::CONFLICT, "app 1"),
        ] {
            let got = send_json(s, "POST", &apps("?forceSave=true"), body.clone()).await;
            assert_problem(&doc, &got, status, &body.to_string());
            assert!(got.body["detail"].as_str().expect("detail").contains(names), "{body}: {}", got.body);
        }
        assert_eq!(stored().await, before, "a refused app writes nothing");

        let changed =
            send_json(s, "PUT", &apps("/3"), json!({ "name": "Radarr 4K", "kind": "radarr", "syncLevel": "disabled" }))
                .await;
        assert_eq!(
            (changed.status, &changed.body["syncLevel"], &changed.body["baseUrl"], &changed.body["tags"]),
            (StatusCode::OK, &json!("disabled"), &json!("http://localhost:7878"), &json!([])),
            "{}",
            changed.body
        );
        let held = stored().await;
        assert_eq!(
            held.iter().map(|a| (a.id, a.api_key.as_str())).collect::<Vec<_>>(),
            [(1, "sonarr-SECRET"), (2, "anime-SECRET"), (3, "r-SECRET")]
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &apps("/3"), json!({ "name": "Radarr 4K", "kind": "sonarr" })).await,
            StatusCode::BAD_REQUEST,
            "kind changed",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &apps("/3?forceSave=true"), json!({ "name": "sonarr anime", "kind": "radarr" })).await,
            StatusCode::CONFLICT,
            "name taken",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &apps("/9"), json!({ "name": "Sonarr", "kind": "radarr" })).await,
            StatusCode::NOT_FOUND,
            "missing",
        );
        let rekeyed = send_json(
            s,
            "PUT",
            &apps("/3?forceSave=true"),
            json!({ "name": "Radarr 4K", "kind": "radarr", "apiKey": "new-SECRET", "tags": [1] }),
        )
        .await;
        assert!(!rekeyed.body.to_string().contains("SECRET"), "{}", rekeyed.body);
        assert_eq!(stored().await.last().map(|a| a.api_key.clone()), Some("new-SECRET".into()));
        assert_eq!(
            stored().await.iter().filter(|a| a.id != 3).cloned().collect::<Vec<_>>(),
            held.iter().filter(|a| a.id != 3).cloned().collect::<Vec<_>>(),
            "the others untouched"
        );

        let tag = ask(s, "GET", "/base/dredgr/v1/tags/1", Some("k/y+1")).await;
        assert_eq!((&tag.body["indexerIds"], &tag.body["appIds"]), (&json!([]), &json!([3])));
        let refused = ask(s, "DELETE", "/base/dredgr/v1/tags/1", Some("k/y+1")).await;
        assert_problem(&doc, &refused, StatusCode::CONFLICT, "held by an app");
        assert!(refused.body["detail"].as_str().expect("detail").contains("app(s) 3"), "{}", refused.body);

        for missing in ["/9", "/x", "/+1", "/-1"] {
            assert_problem(&doc, &ask(s, "GET", &apps(missing), Some("k/y+1")).await, StatusCode::NOT_FOUND, missing);
        }
        assert_eq!(ask(s, "DELETE", &apps("/3"), Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_problem(&doc, &ask(s, "DELETE", &apps("/3"), Some("k/y+1")).await, StatusCode::NOT_FOUND, "deleted");
        assert_eq!(
            ask(s, "DELETE", "/base/dredgr/v1/tags/1", Some("k/y+1")).await.status,
            StatusCode::NO_CONTENT,
            "freed by the app's delete"
        );
        assert_eq!(
            send_json(s, "POST", &apps("?forceSave=true"), json!({ "name": "after", "kind": "radarr", "apiKey": "k" }))
                .await
                .body["id"],
            4,
            "an id is not given again"
        );

        let unmoved = stored().await;
        for (query, says) in [
            ("", "The app's test failed, so it was not saved: GET /api/v3/indexer/schema: connection failed"),
            ("?forceSave=maybe", "forceSave: \"maybe\" is neither true nor false"),
        ] {
            let refused = send_json(
                s,
                "PUT",
                &apps(&format!("/1{query}")),
                json!({ "name": "Sonarr", "kind": "sonarr", "baseUrl": "http://127.0.0.1:9" }),
            )
            .await;
            if query.is_empty() {
                assert!(
                    assert_typed(&doc, &refused, ProblemType::TestFailed, "app")
                        .starts_with("GET /api/v3/indexer/schema: connection failed"),
                    "{}",
                    refused.body
                );
            } else {
                assert_problem(&doc, &refused, StatusCode::BAD_REQUEST, query);
            }
            assert!(refused.body["detail"].as_str().expect("detail").starts_with(says), "{}", refused.body);
        }
        assert_eq!(stored().await, unmoved, "a failed test saves nothing");
        let moved = send_json(
            s,
            "PUT",
            &apps("/1?FORCESAVE=True"),
            json!({ "name": "Sonarr", "kind": "sonarr", "baseUrl": "http://127.0.0.1:9" }),
        )
        .await;
        assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
        let tested = ask(s, "POST", &apps("/1/test"), Some("k/y+1")).await;
        assert_eq!(
            (tested.status, &tested.body["ok"], &tested.body["version"]),
            (StatusCode::OK, &json!(false), &Value::Null),
            "{}",
            tested.body
        );
        assert!(tested.body["reason"].as_str().expect("reason").contains("connection failed"), "{}", tested.body);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/AppTest" }), &tested.body, "test");
        let synced = ask(s, "POST", &apps("/1/sync"), Some("k/y+1")).await;
        assert_problem(&doc, &synced, StatusCode::BAD_GATEWAY, "unreachable");
        assert!(synced.body["detail"].as_str().expect("detail").contains("nothing was written"), "{}", synced.body);
        for path in ["/9/test", "/9/sync"] {
            assert_problem(&doc, &ask(s, "POST", &apps(path), Some("k/y+1")).await, StatusCode::NOT_FOUND, path);
        }
        fx.done().await;
    }

    /// Where indexers go: `/sync/targets` by the sync's rules, unknown categories
    /// left out (Generic `tz` before its caps, `gone` without its definition), and the notice
    /// naming the enabled indexers no app gets while an app syncs.
    #[tokio::test]
    async fn sync_targets_say_where_indexers_go() {
        let fx = Stored::new("", "targets").await;
        let s = &fx.state;
        let doc = document("");
        let targets = || async { ask(s, "GET", "/dredgr/v1/sync/targets", Some("k/y+1")).await };
        let notice = || async {
            let got = ask(s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
            got.as_array().expect("issues").iter().find(|i| i["check"] == "indexersNotSynced").cloned()
        };
        let got = targets().await;
        assert_eq!(
            (got.status, &got.body),
            (StatusCode::OK, &json!({ "1": [1], "2": [1] })),
            "both TV definitions go to Sonarr"
        );
        assert_valid(
            &doc,
            &doc["paths"]["/sync/targets"]["get"]["responses"]["200"]["content"]["application/json"]["schema"],
            &got.body,
            "targets",
        );
        assert_eq!(notice().await, None);

        let radarr = send_json(
            s,
            "POST",
            "/dredgr/v1/apps?forceSave=true",
            json!({ "name": "Radarr", "kind": "radarr", "apiKey": "r-SECRET", "tags": [1] }),
        )
        .await;
        assert_eq!(radarr.status, StatusCode::CREATED, "{}", radarr.body);
        assert_eq!(targets().await.body, json!({ "1": [1], "2": [1] }));
        let sonarr = send_json(
            s,
            "PUT",
            "/dredgr/v1/apps/1?forceSave=true",
            json!({ "name": "Sonarr", "kind": "sonarr", "tags": [1] }),
        )
        .await;
        assert_eq!(sonarr.status, StatusCode::OK, "{}", sonarr.body);
        assert_eq!(targets().await.body, json!({ "1": [], "2": [] }));
        let n = notice().await.expect("the notice");
        assert_eq!((&n["level"], &n["indexers"]), (&json!("notice"), &json!([1, 2])), "{n}");
        assert!(n["message"].as_str().expect("message").starts_with("Indexers sent to no app: login, probe."), "{n}");
        let untagged = send_json(
            s,
            "PUT",
            "/dredgr/v1/apps/2?forceSave=true",
            json!({ "name": "Radarr", "kind": "radarr", "tags": [] }),
        )
        .await;
        assert_eq!(untagged.status, StatusCode::OK, "{}", untagged.body);
        assert_eq!(targets().await.body, json!({ "1": [2], "2": [2] }));
        assert_eq!(notice().await, None);
        for (id, kind) in [(1, "sonarr"), (2, "radarr")] {
            let off = send_json(
                s,
                "PUT",
                &format!("/dredgr/v1/apps/{id}"),
                json!({ "name": kind, "kind": kind, "syncLevel": "disabled" }),
            )
            .await;
            assert_eq!(off.status, StatusCode::OK, "{}", off.body);
        }
        assert_eq!(targets().await.body, json!({ "1": [], "2": [], "7": [], "9": [] }));
        assert_eq!(notice().await, None);
        fx.done().await;
    }

    /// Sync profiles: the default is there and never deleted, an indexer names
    /// one (left out: the default), a held profile is kept, an unknown one refuses the indexer;
    /// Prowlarr's `/api/v1/appprofile` reads them with the ids `appProfileId` names.
    #[tokio::test]
    async fn sync_profiles_are_kept_and_held_by_indexers() {
        let fx = Stored::new("", "profiles").await;
        let s = &fx.state;
        let doc = document("");
        let profiles = |path: &str| format!("/dredgr/v1/syncprofiles{path}");
        let list = ask(s, "GET", &profiles(""), Some("k/y+1")).await.body;
        assert_eq!(
            list,
            json!([
                { "id": 1, "name": "Standard", "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true, "minimumSeeders": 1, "indexerIds": [1, 2, 7, 9] },
                { "id": 2, "name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7, "indexerIds": [] },
            ])
        );
        let made = send_json(s, "POST", &profiles(""), json!({ "name": "Seeded", "minimumSeeders": 20 })).await;
        assert_eq!(
            (made.status, &made.body),
            (
                StatusCode::CREATED,
                &json!({ "id": 3, "name": "Seeded", "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true, "minimumSeeders": 20, "indexerIds": [] })
            )
        );
        assert_problem(
            &doc,
            &send_json(s, "POST", &profiles(""), json!({ "name": "STANDARD" })).await,
            StatusCode::CONFLICT,
            "name taken",
        );
        assert_problem(
            &doc,
            &send_json(s, "POST", &profiles(""), json!({ "name": "" })).await,
            StatusCode::BAD_REQUEST,
            "no name",
        );
        assert_problem(
            &doc,
            &send_json(s, "POST", &profiles(""), json!({ "name": "x", "minimumSeeders": -1 })).await,
            StatusCode::BAD_REQUEST,
            "negative",
        );
        assert_problem(
            &doc,
            &send_json(s, "PUT", &profiles("/9"), json!({ "name": "Standard" })).await,
            StatusCode::NOT_FOUND,
            "missing, its name taken",
        );

        let tz = |profile: Value| json!({ "name": "tz", "kind": "torznab", "baseUrl": "http://127.0.0.1:9/tz/", "generic": { "additionalParameters": "&extended=1" }, "requestTimeoutSeconds": 20, "tags": [2], "syncProfileId": profile });
        let ix = s.indexer(7).expect("served");
        ix.record(
            &Err(crate::indexer::Failure {
                message: "down".into(),
                upstream_429: None,
                unsupported: false,
                local: false,
                status: None,
                no_backoff: false,
                login_rejected: false,
            }),
            crate::indexer::UnixMs::now(),
        );
        let before = fx.stored().await;
        let got = send_json(s, "PUT", "/dredgr/v1/indexers/7?forceSave=true", tz(json!(99))).await;
        assert_problem(&doc, &got, StatusCode::BAD_REQUEST, "unknown profile");
        assert!(got.body["detail"].as_str().expect("detail").contains("syncProfileId"), "{}", got.body);
        assert_eq!(fx.stored().await, before);
        let changed = send_json(s, "PUT", "/dredgr/v1/indexers/7?forceSave=true", tz(json!(3))).await;
        assert_eq!((changed.status, &changed.body["syncProfileId"]), (StatusCode::OK, &json!(3)), "{}", changed.body);
        assert_eq!(s.indexer(7).map(|ix| ix.cfg.sync_profile), Some(3));
        assert!(s.indexer(7).expect("served").disabled(crate::indexer::UnixMs::now()).is_some(), "back-off kept");
        assert_eq!(
            fx.stored().await.iter().map(|c| (c.id, c.sync_profile)).collect::<Vec<_>>(),
            [(1, 1), (2, 1), (7, 3), (9, 1)]
        );
        assert_eq!(ask(s, "GET", &profiles("/3"), Some("k/y+1")).await.body["indexerIds"], json!([7]));
        let prowlarrs = |path: &str| format!("/api/v1/appprofile{path}");
        assert_eq!(
            ask(s, "GET", &prowlarrs(""), Some("k/y+1")).await.body,
            json!([
                { "id": 1, "name": "Standard", "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true, "minimumSeeders": 1 },
                { "id": 2, "name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7 },
                { "id": 3, "name": "Seeded", "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true, "minimumSeeders": 20 },
            ])
        );
        let listed = ask(s, "GET", "/api/v1/indexer", Some("k/y+1")).await.body;
        let seven = listed.as_array().and_then(|l| l.iter().find(|ix| ix["id"] == 7)).expect("indexer 7");
        assert_eq!(seven["appProfileId"], 3, "the id /api/v1/appprofile gives");
        assert_eq!(ask(s, "GET", &prowlarrs("/3"), Some("k/y+1")).await.body["name"], "Seeded");
        for (id, message) in [
            ("9", Some("AppSyncProfile with ID 9 does not exist")),
            ("-1", Some("AppSyncProfile with ID -1 does not exist")),
            ("x", None),
        ] {
            let got = ask(s, "GET", &prowlarrs(&format!("/{id}")), Some("k/y+1")).await;
            assert_eq!((got.status, got.body["message"].as_str()), (StatusCode::NOT_FOUND, message), "{id}");
            assert_eq!(got.bytes.is_empty(), message.is_none(), "{id}: no body when the id is not a number");
        }
        assert_eq!(ask(s, "GET", &prowlarrs(""), None).await.status, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(s, "PUT", &prowlarrs("/3"), Some("k/y+1")).await.status, StatusCode::METHOD_NOT_ALLOWED);

        let held = ask(s, "DELETE", &profiles("/3"), Some("k/y+1")).await;
        assert_problem(&doc, &held, StatusCode::CONFLICT, "held");
        assert!(held.body["detail"].as_str().expect("detail").contains('7'), "{}", held.body);
        assert_problem(
            &doc,
            &ask(s, "DELETE", &profiles("/1"), Some("k/y+1")).await,
            StatusCode::CONFLICT,
            "the default",
        );
        let renamed = send_json(s, "PUT", &profiles("/1"), json!({ "name": "Everything", "minimumSeeders": 2 })).await;
        assert_eq!(
            (&renamed.body["name"], &renamed.body["indexerIds"]),
            (&json!("Everything"), &json!([1, 2, 9])),
            "{}",
            renamed.body
        );
        assert_eq!(
            send_json(s, "PUT", "/dredgr/v1/indexers/7?forceSave=true", tz(Value::Null)).await.body["syncProfileId"],
            1
        );
        assert_eq!(ask(s, "DELETE", &profiles("/3"), Some("k/y+1")).await.status, StatusCode::NO_CONTENT);
        assert_problem(&doc, &ask(s, "GET", &profiles("/3"), Some("k/y+1")).await, StatusCode::NOT_FOUND, "deleted");
        assert_eq!(
            send_json(s, "POST", &profiles(""), json!({ "name": "after" })).await.body["id"],
            4,
            "an id is not given again"
        );
        fx.done().await;
    }

    /// Every value an indexer cannot take is refused with 400 and a detail naming it; nothing is
    /// written. A body that is not JSON, or too large, is refused before.
    #[tokio::test]
    async fn bad_indexers_are_refused() {
        let fx = Stored::new("", "bad").await;
        let s = &fx.state;
        let doc = document("");
        let before = fx.stored().await;
        let def = |extra: Value| {
            let mut b = json!({ "name": "new", "kind": "definition", "definition": "dredgrprobejson" });
            b.as_object_mut().expect("object").extend(extra.as_object().expect("object").clone());
            b
        };
        let cases = [
            (
                json!({ "name": "new", "kind": "definition", "definition": "dredgrprobejson", "baseURL": "http://x/" }),
                "baseURL",
            ),
            (json!({ "name": "new", "definition": "dredgrprobejson" }), "kind"),
            (json!({ "name": "new", "kind": "cardigann" }), "cardigann"),
            (def(json!({ "definition": "nothing" })), "definition"),
            (json!({ "name": "new", "kind": "definition" }), "definition"),
            (def(json!({ "name": " " })), "name"),
            (def(json!({ "name": "a\u{7}b" })), "name"),
            (def(json!({ "settings": [{ "name": "nosuch", "value": "1" }] })), "nosuch"),
            (
                def(json!({ "settings": [{ "name": "mode", "value": "main" }, { "name": "mode", "value": "main" }] })),
                "twice",
            ),
            (def(json!({ "settings": [{ "name": "flag", "value": "yes" }] })), "checkbox"),
            (def(json!({ "settings": [{ "name": "mode", "value": "Main" }] })), "\"main\", \"failfield\""),
            (def(json!({ "settings": [{ "name": "mode", "value": "" }] })), "mode"),
            (def(json!({ "baseUrl": "ftp://127.0.0.1/" })), "baseUrl"),
            (def(json!({ "baseUrl": "http://user:pw@127.0.0.1/" })), "user name"),
            (def(json!({ "baseUrl": "http://127.0.0.1/?a=1" })), "query"),
            (def(json!({ "baseUrl": "http:///path" })), "host"),
            (def(json!({ "baseUrl": "http://127.0.0.1:99999999/" })), "port"),
            (def(json!({ "baseUrl": "http://a b/" })), "space"),
            (def(json!({ "baseUrl": "127.0.0.1" })), "absolute"),
            (def(json!({ "requestTimeoutSeconds": 0 })), "requestTimeoutSeconds"),
            (def(json!({ "requestTimeoutSeconds": 86401 })), "requestTimeoutSeconds"),
            (def(json!({ "generic": {} })), "generic"),
            (json!({ "name": "new", "kind": "torznab" }), "baseUrl"),
            (
                json!({ "name": "new", "kind": "torznab", "baseUrl": "http://x/", "definition": "dredgrprobejson" }),
                "definition",
            ),
            (
                json!({ "name": "new", "kind": "torznab", "baseUrl": "http://x/", "settings": [{ "name": "a", "value": "b" }] }),
                "settings",
            ),
            (
                json!({ "name": "new", "kind": "torznab", "baseUrl": "http://x/", "generic": { "apiPath": "api" } }),
                "apiPath",
            ),
            (
                json!({ "name": "new", "kind": "newznab", "baseUrl": "http://x/", "generic": { "apiPath": "/api?t=x" } }),
                "apiPath",
            ),
            // Prowlarr's key rule: these Newznab sites need an API key.
            (json!({ "name": "new", "kind": "newznab", "baseUrl": "https://API.DogNZB.CR" }), "apiKey"),
            (
                json!({ "name": "new", "kind": "newznab", "baseUrl": "https://api.nzb.life", "generic": { "apiKey": "" } }),
                "apiKey",
            ),
        ];
        for (body, says) in &cases {
            let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", body.clone()).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, &body.to_string());
            assert!(
                got.body["detail"].as_str().expect("detail").contains(says),
                "{body}: {} does not name {says}",
                got.body["detail"]
            );
        }
        let kinds = send_json(
            s,
            "PUT",
            "/dredgr/v1/indexers/7?forceSave=true",
            json!({ "name": "tz", "kind": "newznab", "baseUrl": "http://127.0.0.1:9/tz/" }),
        )
        .await;
        assert_problem(&doc, &kinds, StatusCode::BAD_REQUEST, "kind change");
        assert!(kinds.body["detail"].as_str().expect("detail").contains("kind"));
        let not_json = send(
            s,
            "POST",
            "/dredgr/v1/indexers?forceSave=true",
            Some("k/y+1"),
            Some(("application/json", "{\"name\": ".into())),
        )
        .await;
        assert_problem(&doc, &not_json, StatusCode::BAD_REQUEST, "not JSON");
        let form = send(
            s,
            "POST",
            "/dredgr/v1/indexers?forceSave=true",
            Some("k/y+1"),
            Some(("application/x-www-form-urlencoded", def(json!({})).to_string())),
        )
        .await;
        assert_problem(&doc, &form, StatusCode::UNSUPPORTED_MEDIA_TYPE, "form");
        let none = send(s, "POST", "/dredgr/v1/indexers?forceSave=true", Some("k/y+1"), None).await;
        assert_problem(&doc, &none, StatusCode::UNSUPPORTED_MEDIA_TYPE, "no body");
        let huge = format!("{{\"name\": \"{}\"}}", "x".repeat(BODY_LIMIT));
        assert_problem(
            &doc,
            &send(s, "POST", "/dredgr/v1/indexers?forceSave=true", Some("k/y+1"), Some(("application/json", huge)))
                .await,
            StatusCode::PAYLOAD_TOO_LARGE,
            "huge",
        );
        for ct in ["application/json; charset=utf-8", "application/vnd.dredgr+json", "Application/JSON"] {
            let got = send(
                s,
                "POST",
                "/dredgr/v1/indexers?forceSave=true",
                Some("k/y+1"),
                Some((ct, def(json!({ "name": ct })).to_string())),
            )
            .await;
            assert_eq!(got.status, StatusCode::CREATED, "{ct}: {}", got.body);
        }
        assert_eq!(fx.stored().await.len(), before.len() + 3, "only the three good ones written");
        for (path, method, status) in [
            ("/indexers", "post", "400"),
            ("/indexers", "post", "413"),
            ("/indexers", "post", "415"),
            ("/indexers/{id}", "put", "409"),
            ("/indexers/{id}", "delete", "409"),
        ] {
            assert!(doc["paths"][path][method]["responses"][status].is_object(), "{method} {path} {status}");
        }
        fx.done().await;
    }

    /// A select whose definition's default is not one of its options (upstream: korsar's `sort`,
    /// rousi-pro's `type`) is listed without a default and must be set; a multi-select's values
    /// must be its options; an info text takes no value.
    #[tokio::test]
    async fn a_select_without_a_usable_default_must_be_set() {
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-select-defs", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let base = std::fs::read_to_string(rig_def("dredgrbenchlogin")).expect("rig definition");
        let (head, tail) = base.split_once("settings:").expect("settings");
        let rest = &tail[tail.find("\nlogin:").expect("login")..];
        std::fs::write(dir.join("odd.yml"), format!("{head}settings:\n  - {{name: sort, type: select, label: Sort, default: t, options: {{nt: created, ts: seeders}}}}\n  - {{name: cats, type: multi-select, label: Cats, defaults: [a], options: {{a: A, b: B}}}}\n  - {{name: note, type: info, label: Note, default: Read this}}\n{rest}")).expect("write");
        let fx = Stored::with("", "select", vec![dir.clone()]).await;
        let s = &fx.state;
        let doc = document("");
        let listed = ask(s, "GET", "/dredgr/v1/definitions/odd", Some("k/y+1")).await.body;
        assert_eq!((&listed["settings"][0]["default"], &listed["settings"][1]["default"]), (&Value::Null, &json!("a")));
        let make = |settings: Value| {
            send_json(
                s,
                "POST",
                "/dredgr/v1/indexers?forceSave=true",
                json!({ "name": settings.to_string(), "kind": "definition", "definition": "odd", "settings": settings }),
            )
        };
        let unset = make(json!([])).await;
        assert_problem(&doc, &unset, StatusCode::BAD_REQUEST, "unset");
        assert!(unset.body["detail"].as_str().expect("detail").contains("\"sort\" must be set"), "{}", unset.body);
        assert_problem(&doc, &make(json!([{ "name": "sort", "value": "t" }])).await, StatusCode::BAD_REQUEST, "t");
        assert_problem(
            &doc,
            &make(json!([{ "name": "sort", "value": "ts" }, { "name": "cats", "value": "a,c" }])).await,
            StatusCode::BAD_REQUEST,
            "c",
        );
        assert_problem(
            &doc,
            &make(json!([{ "name": "sort", "value": "ts" }, { "name": "note", "value": "x" }])).await,
            StatusCode::BAD_REQUEST,
            "info",
        );
        for cats in ["b,a", ""] {
            let got = make(json!([{ "name": "sort", "value": "ts" }, { "name": "cats", "value": cats }])).await;
            assert_eq!(got.status, StatusCode::CREATED, "{cats}: {}", got.body);
        }
        fx.done().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What an AvistaZ-shaped site does now and what it was asked.
    #[derive(Default)]
    struct TrackerSite {
        /// Tokens handed out (`t<n>`); a search needs the last.
        logins: std::sync::atomic::AtomicUsize,
        searches: std::sync::atomic::AtomicUsize,
        /// The login answers 401 with the site's message.
        refuse: std::sync::atomic::AtomicBool,
        /// Searches answer 500.
        fail: std::sync::atomic::AtomicBool,
        /// Searches answer no rows.
        empty: std::sync::atomic::AtomicBool,
    }

    async fn tracker_site() -> (String, Arc<TrackerSite>) {
        use std::sync::atomic::Ordering::SeqCst;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        const ROW: &str = r#"{"url":"https://a.test/torrents/1","download":"https://a.test/dl/1.torrent","created_at_iso":"2026-11-10T12:00:00+00:00","file_name":"Row One 1080p","file_size":1073741824,"seed":5,"leech":1,"type":"Movie","video_quality":"1080p"}"#;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("addr"));
        let site = Arc::new(TrackerSite::default());
        let shared = Arc::clone(&site);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.expect("accept");
                let site = Arc::clone(&shared);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).to_string();
                            let length = head
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if buf.len() < end + 4 + length {
                                break;
                            }
                            buf.drain(..end + 4 + length);
                            let line = head.lines().next().unwrap_or_default().to_string();
                            let token = format!("authorization: bearer t{}", site.logins.load(SeqCst));
                            let (status, body) = if line.starts_with("POST /api/v1/jackett/auth") {
                                if site.refuse.load(SeqCst) {
                                    (401, r#"{"message":"Invalid username or password."}"#.to_string())
                                } else {
                                    let n = site.logins.fetch_add(1, SeqCst) + 1;
                                    (200, format!("{{\"token\":\"t{n}\"}}"))
                                }
                            } else if line.starts_with("GET /api/v1/jackett/torrents?") {
                                site.searches.fetch_add(1, SeqCst);
                                if !head.lines().any(|l| l.to_ascii_lowercase() == token) {
                                    (401, r#"{"message":"Unauthenticated."}"#.to_string())
                                } else if site.fail.load(SeqCst) {
                                    (500, r#"{"message":"Server Error"}"#.to_string())
                                } else {
                                    (200, format!("{{\"data\":[{}]}}", if site.empty.load(SeqCst) { "" } else { ROW }))
                                }
                            } else {
                                (404, String::new())
                            };
                            let answer = format!(
                                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                                body.len()
                            );
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        (base, site)
    }

    /// Every enabled indexer, not only a native tracker, is tested before an add or a change is
    /// saved (as Prowlarr tests every enabled indexer it saves): a definition whose login
    /// the site refuses or whose search fails, a Generic site that fails, are refused with the
    /// reason (secrets redacted) and nothing stored; the login of a passing test is the saved
    /// indexer's session (its first search logs in no more); a Generic site's test asks the caps
    /// and a search; no releases is no failure; a login with a captcha is refused with the
    /// way to answer it; `forceSave` and a disabled indexer are saved untested.
    #[tokio::test]
    async fn every_enabled_indexer_is_tested_before_it_is_saved() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let fx = Stored::empty_with("tested-before-saved", |s| {
            s.limits = crate::transport::Limits {
                spacing: Duration::from_millis(5),
                tracker_spacing: false,
                ..Default::default()
            }
        })
        .await;
        let s = &fx.state;
        let doc = document("");
        let mode = Arc::new(std::sync::Mutex::new("ok"));
        let (logins, searches) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (m, l, n) = (Arc::clone(&mode), Arc::clone(&logins), Arc::clone(&searches));
        let site = crate::transport::tests::server(move |head, body| {
            let target = head.split(' ').nth(1).unwrap_or("").trim_start_matches("/lp/").to_string();
            let session = head.lines().any(|l| l.to_ascii_lowercase().starts_with("cookie:") && l.contains("sid=good"));
            let html = |b: &str| (200, vec![("Content-Type".into(), "text/html".into())], b.as_bytes().to_vec(), Duration::ZERO);
            match target.split('?').next().unwrap_or("") {
                "takelogin.php" if String::from_utf8_lossy(body).contains("password=s3cret") => {
                    l.fetch_add(1, SeqCst);
                    (302, vec![("Location".into(), "index.php".into()), ("Set-Cookie".into(), "sid=good; path=/".into())], Vec::new(), Duration::ZERO)
                }
                "takelogin.php" => html("<html><body><div class=\"error\">Wrong password</div></body></html>"),
                "index.php" if session => html("<html><body><a href=\"logout.php\">Logout</a></body></html>"),
                "api/torrents" if session => {
                    n.fetch_add(1, SeqCst);
                    match *m.lock().expect("mode") {
                        "fail" => (500, Vec::new(), b"down".to_vec(), Duration::ZERO),
                        "empty" => (200, vec![("Content-Type".into(), "application/json".into())], br#"{"data":[]}"#.to_vec(), Duration::ZERO),
                        _ => (200, vec![("Content-Type".into(), "application/json".into())], br#"{"data":[{"id":1,"name":"Some.Show.S01E01.1080p","category_id":2,"size":1000,"seeders":3,"leechers":0,"created_unix":1700000000}]}"#.to_vec(), Duration::ZERO),
                    }
                }
                "login.php" => html("<html><body><form action=\"takelogin.php\" method=\"post\"></form></body></html>"),
                _ => (302, vec![("Location".into(), "login.php".into())], Vec::new(), Duration::ZERO),
            }
        })
        .await;
        let site = site.trim_end_matches('/');
        let tz_asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (m, asked) = (Arc::clone(&mode), Arc::clone(&tz_asked));
        let tz_site = crate::transport::tests::server(move |head, _| {
            let target = head.split(' ').nth(1).unwrap_or("").to_string();
            asked.lock().expect("asked").push(target.clone());
            let item = "<item><title>Show S01E01</title><guid>g1</guid><pubDate>Tue, 10 Nov 2026 10:00:00 +0000</pubDate><enclosure url=\"http://127.0.0.1:9/1.torrent\" length=\"5\" type=\"application/x-bittorrent\"/><category>5000</category></item>";
            let body = match *m.lock().expect("mode") {
                "fail" => return (500, Vec::new(), b"down".to_vec(), Duration::ZERO),
                _ if target.contains("t=caps") => "<caps><searching><search available=\"yes\"/></searching><categories><category id=\"5000\" name=\"TV\"/></categories></caps>".to_string(),
                "empty" => "<rss version=\"2.0\"><channel></channel></rss>".to_string(),
                _ => format!("<rss version=\"2.0\"><channel>{item}</channel></rss>"),
            };
            (200, Vec::new(), body.into_bytes(), Duration::ZERO)
        })
        .await;
        let tz_site = tz_site.trim_end_matches('/');
        let set = |m: &'static str| *mode.lock().expect("mode") = m;
        let asked = || (logins.load(SeqCst), searches.load(SeqCst));
        let def = |name: &str, password: &str| json!({ "name": name, "kind": "definition", "definition": "dredgrloginpost", "baseUrl": format!("{site}/lp/"), "settings": [{ "name": "username", "value": "bob" }, { "name": "password", "value": password }] });

        let got = send_json(s, "POST", "/dredgr/v1/indexers", def("lp", "wrong-SECRET")).await;
        let reason = assert_typed(&doc, &got, ProblemType::TestFailed, "refused login");
        let detail = got.body["detail"].as_str().unwrap_or_default();
        assert!(reason.contains("Wrong password") && !reason.contains("SECRET") && detail.contains(reason), "{reason}");
        assert!(
            detail.contains("test failed")
                && detail.contains("Wrong password")
                && detail.contains("forceSave")
                && !detail.contains("SECRET"),
            "{detail}"
        );
        set("fail");
        let got = send_json(s, "POST", "/dredgr/v1/indexers", def("lp", "s3cret")).await;
        assert_typed(&doc, &got, ProblemType::TestFailed, "failing search");
        assert!(got.body["detail"].as_str().unwrap_or_default().contains("500"), "{}", got.body);
        assert!(fx.stored().await.is_empty(), "nothing saved");
        let before = asked();
        assert_eq!(
            send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", def("lp forced", "wrong")).await.status,
            StatusCode::CREATED
        );
        let mut off = def("lp off", "wrong");
        off["enable"] = json!(false);
        assert_eq!(send_json(s, "POST", "/dredgr/v1/indexers", off).await.status, StatusCode::CREATED);
        assert_eq!(asked(), before, "neither tested");

        set("ok");
        let before = asked();
        let made = send_json(s, "POST", "/dredgr/v1/indexers", def("lp", "s3cret")).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        assert_eq!(asked(), (before.0 + 1, before.1 + 1), "the test: one login, one search");
        let id = made.body["id"].as_u64().expect("id");
        let feed = serve(
            Arc::clone(s),
            Request::builder()
                .uri(format!("/{id}/api?t=search&q=show&apikey=k/y%2B1"))
                .header("host", "localhost:9696")
                .body(Full::new(Bytes::new()))
                .expect("request"),
        )
        .await;
        assert_eq!(feed.status(), StatusCode::OK);
        let feed =
            String::from_utf8(feed.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8");
        assert!(feed.contains("<title>Some.Show.S01E01.1080p</title>"), "{feed}");
        assert_eq!(asked(), (before.0 + 1, before.1 + 2), "the add's session used");
        fx.state.system.saver.as_ref().expect("saver").flush().await;
        let saved: Vec<u32> = fx
            .store
            .call(|c| c.prepare("SELECT indexer FROM session")?.query_map([], |r| r.get(0))?.collect())
            .await
            .expect("sessions");
        assert_eq!(saved, vec![id as u32], "the add's session saved");
        set("empty");
        let path = format!("/dredgr/v1/indexers/{id}");
        let mut renamed = def("lp renamed", "s3cret");
        renamed["settings"] = json!([{ "name": "username", "value": "bob" }]);
        let changed = send_json(s, "PUT", &path, renamed).await;
        assert_eq!(changed.status, StatusCode::OK, "no releases is not a failure: {}", changed.body);
        assert_eq!(asked(), (before.0 + 1, before.1 + 3), "tested again, no new login");
        set("fail");
        let mut broken = def("lp renamed", "s3cret");
        broken["baseUrl"] = json!(format!("{site}/lp/?x"));
        assert_eq!(
            send_json(s, "PUT", &path, broken).await.status,
            StatusCode::BAD_REQUEST,
            "a base URL with a query: refused before any test"
        );
        let failing = send_json(s, "PUT", &path, def("lp failing", "s3cret")).await;
        assert_typed(&doc, &failing, ProblemType::TestFailed, "a change whose test fails");
        assert_eq!(s.indexer(id as u32).expect("served").name, "lp renamed", "not changed");

        set("fail");
        let tz = |name: &str| json!({ "name": name, "kind": "torznab", "baseUrl": format!("{tz_site}/tz/") });
        assert_typed(
            &doc,
            &send_json(s, "POST", "/dredgr/v1/indexers", tz("tz")).await,
            ProblemType::TestFailed,
            "a failing Generic site",
        );
        set("ok");
        tz_asked.lock().expect("asked").clear();
        assert_eq!(send_json(s, "POST", "/dredgr/v1/indexers", tz("tz")).await.status, StatusCode::CREATED);
        let seen: Vec<String> = tz_asked
            .lock()
            .expect("asked")
            .drain(..)
            .map(|t| t.split("t=").nth(1).unwrap_or("").chars().take_while(|c| c.is_alphabetic()).collect())
            .collect();
        assert_eq!(seen, ["caps", "search"]);
        set("empty");
        assert_eq!(
            send_json(s, "POST", "/dredgr/v1/indexers", tz("tz empty")).await.status,
            StatusCode::CREATED,
            "no releases is not a failure"
        );

        let captcha = CaptchaSite::start().await;
        let body = json!({ "name": "cap", "kind": "definition", "definition": "dredgrlogincaptcha", "baseUrl": format!("http://127.0.0.1:{}/site/", captcha.port), "settings": [{ "name": "username", "value": "bob" }, { "name": "password", "value": "s3cret" }] });
        let got = send_json(s, "POST", "/dredgr/v1/indexers", body.clone()).await;
        assert!(assert_typed(&doc, &got, ProblemType::Captcha, "captcha").contains("captcha"), "{}", got.body);
        let detail = got.body["detail"].as_str().unwrap_or_default();
        assert!(
            detail.contains("captcha") && detail.contains("forceSave") && detail.contains("/captcha/answer"),
            "{detail}"
        );
        let forced = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", body).await;
        assert_eq!(forced.status, StatusCode::CREATED, "{}", forced.body);
        let fetched =
            ask(s, "POST", &format!("/dredgr/v1/indexers/{}/captcha", forced.body["id"]), Some("k/y+1")).await;
        assert_eq!(
            (fetched.status, fetched.body["captcha"]["contentType"].as_str()),
            (StatusCode::OK, Some("image/gif")),
            "{}",
            fetched.body
        );
        assert_eq!(
            fx.stored().await.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["lp forced", "lp off", "lp renamed", "tz", "tz empty", "cap"]
        );
        fx.done().await;
    }

    /// `POST /indexer-test` tests an indexer that is not saved, as an add would, and keeps
    /// nothing: a definition whose login the site refuses, whose search fails or gives nothing
    /// is answered 200 with the reason (secrets redacted); one that works gives its releases;
    /// each test logs in anew (no session kept, none saved), a disabled one is tested too, a
    /// name another indexer has is no matter, and no indexer appears. A captcha is told in
    /// the reason (nothing could answer it); bad values are refused as for an add.
    #[tokio::test]
    async fn an_unsaved_indexer_is_tested_and_nothing_kept() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let fx = Stored::empty_with("tested-unsaved", |s| {
            s.limits = crate::transport::Limits {
                spacing: Duration::from_millis(5),
                tracker_spacing: false,
                ..Default::default()
            }
        })
        .await;
        let s = &fx.state;
        let doc = document("");
        let mode = Arc::new(std::sync::Mutex::new("ok"));
        let (logins, searches) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (m, l, n) = (Arc::clone(&mode), Arc::clone(&logins), Arc::clone(&searches));
        let site = crate::transport::tests::server(move |head, body| {
            let target = head.split(' ').nth(1).unwrap_or("").trim_start_matches("/lp/").to_string();
            let session = head.lines().any(|l| l.to_ascii_lowercase().starts_with("cookie:") && l.contains("sid=good"));
            let html = |b: &str| (200, vec![("Content-Type".into(), "text/html".into())], b.as_bytes().to_vec(), Duration::ZERO);
            match target.split('?').next().unwrap_or("") {
                "takelogin.php" if String::from_utf8_lossy(body).contains("password=s3cret") => {
                    l.fetch_add(1, SeqCst);
                    (302, vec![("Location".into(), "index.php".into()), ("Set-Cookie".into(), "sid=good; path=/".into())], Vec::new(), Duration::ZERO)
                }
                "takelogin.php" => html("<html><body><div class=\"error\">Wrong password</div></body></html>"),
                "index.php" if session => html("<html><body><a href=\"logout.php\">Logout</a></body></html>"),
                "api/torrents" if session => {
                    n.fetch_add(1, SeqCst);
                    match *m.lock().expect("mode") {
                        "fail" => (500, Vec::new(), b"down".to_vec(), Duration::ZERO),
                        "empty" => (200, vec![("Content-Type".into(), "application/json".into())], br#"{"data":[]}"#.to_vec(), Duration::ZERO),
                        _ => (200, vec![("Content-Type".into(), "application/json".into())], br#"{"data":[{"id":1,"name":"Some.Show.S01E01.1080p","category_id":2,"size":1000,"seeders":3,"leechers":0,"created_unix":1700000000}]}"#.to_vec(), Duration::ZERO),
                    }
                }
                "login.php" => html("<html><body><form action=\"takelogin.php\" method=\"post\"></form></body></html>"),
                _ => (302, vec![("Location".into(), "login.php".into())], Vec::new(), Duration::ZERO),
            }
        })
        .await;
        let site = site.trim_end_matches('/');
        let set = |m: &'static str| *mode.lock().expect("mode") = m;
        let asked = || (logins.load(SeqCst), searches.load(SeqCst));
        let def = |name: &str, password: &str| json!({ "name": name, "kind": "definition", "definition": "dredgrloginpost", "baseUrl": format!("{site}/lp/"), "settings": [{ "name": "username", "value": "bob" }, { "name": "password", "value": password }] });
        let test = |body: Value| async move {
            let got = send_json(s, "POST", "/dredgr/v1/indexer-test", body).await;
            assert_eq!(got.status, StatusCode::OK, "{}", got.body);
            assert!(
                got.body["disabledUntil"].is_null() && got.body["captcha"].is_null(),
                "nothing kept to act on: {}",
                got.body
            );
            got.body
        };

        let got = test(def("lp", "wrong-SECRET")).await;
        let reason = got["reason"].as_str().unwrap_or_default();
        assert!(got["ok"] == json!(false) && reason.contains("Wrong password") && !reason.contains("SECRET"), "{got}");
        set("fail");
        let got = test(def("lp", "s3cret")).await;
        assert!(got["ok"] == json!(false) && got["reason"].as_str().unwrap_or_default().contains("500"), "{got}");
        set("empty");
        let got = test(def("lp", "s3cret")).await;
        assert!(
            got["ok"] == json!(false)
                && got["releases"] == json!(0)
                && got["reason"].as_str().unwrap_or_default().contains("no releases"),
            "{got}"
        );

        set("ok");
        let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", def("lp", "s3cret")).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let before = asked();
        let mut off = def("LP", "s3cret");
        off["enable"] = json!(false);
        for body in [def("new", "s3cret"), off] {
            let got = test(body).await;
            assert_eq!(
                (&got["ok"], &got["releases"], &got["reason"]),
                (&json!(true), &json!(1), &Value::Null),
                "{got}"
            );
        }
        assert_eq!(asked(), (before.0 + 2, before.1 + 2), "a login and a search each: no session kept");
        fx.state.system.saver.as_ref().expect("saver").flush().await;
        let sessions: Vec<u32> = fx
            .store
            .call(|c| c.prepare("SELECT indexer FROM session")?.query_map([], |r| r.get(0))?.collect())
            .await
            .expect("sessions");
        assert!(sessions.is_empty(), "no session saved: {sessions:?}");
        assert_eq!(fx.stored().await.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["lp"], "nothing saved");
        assert_eq!(s.config.with(|c| c.indexers.len()), 1, "nothing served");

        let before = asked();
        let mut no_url = def("lp", "s3cret");
        no_url["baseUrl"] = json!(format!("{site}/lp/?x"));
        let mut unknown = def("lp", "s3cret");
        unknown["definition"] = json!("dredgr-no-such-definition");
        for (body, says) in [
            (def(" ", "s3cret"), "name:"),
            (no_url, "baseUrl:"),
            (unknown, "definition:"),
            (json!({ "name": "x" }), "kind"),
        ] {
            let got = send_json(s, "POST", "/dredgr/v1/indexer-test", body).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, "POST /indexer-test");
            assert!(got.body["detail"].as_str().unwrap_or_default().contains(says), "{says}: {}", got.body);
        }
        assert_eq!(asked(), before, "no site asked");

        let captcha = CaptchaSite::start().await;
        let got = test(json!({ "name": "cap", "kind": "definition", "definition": "dredgrlogincaptcha", "baseUrl": format!("http://127.0.0.1:{}/site/", captcha.port), "settings": [{ "name": "username", "value": "bob" }, { "name": "password", "value": "s3cret" }] })).await;
        let reason = got["reason"].as_str().unwrap_or_default();
        assert!(
            got["ok"] == json!(false) && reason.contains("captcha") && reason.contains("once the indexer is saved"),
            "{got}"
        );
        fx.done().await;
    }

    /// A native tracker through the API: listed among the definitions at `prowlarrOnly` (one
    /// Prowlarr lacks at `jackettOnly`) with its schema; made only with its required settings (all named), tested first unless
    /// `forceSave` (a failing test saves nothing and says why, the site's own words kept), the
    /// token of the test's login kept and saved, so the first search does not log in; the user
    /// name shown, the password and PID never; a change tested again, an unchanged one not.
    #[tokio::test]
    async fn native_trackers_are_listed_made_and_tested() {
        use std::sync::atomic::Ordering::SeqCst;
        let fx = Stored::empty_with("native-tracker", |s| {
            s.limits = crate::transport::Limits {
                spacing: Duration::from_millis(5),
                tracker_spacing: false,
                ..Default::default()
            }
        })
        .await;
        let s = &fx.state;
        let (base, site) = tracker_site().await;
        let doc = document("");

        let all = ask(s, "GET", "/dredgr/v1/definitions", Some("k/y+1")).await;
        assert_valid(
            &doc,
            &json!({ "type": "array", "items": { "$ref": "#/components/schemas/Definition" } }),
            &all.body,
            "definitions",
        );
        let az =
            all.body.as_array().expect("list").iter().find(|d| d["id"] == "avistaz").expect("avistaz listed").clone();
        assert_eq!(
            (az["kind"].as_str(), az["name"].as_str(), az["privacy"].as_str(), az["links"].clone()),
            (Some("native"), Some("AvistaZ"), Some("private"), json!(["https://avistaz.to/"]))
        );
        assert_eq!(
            az["verification"],
            json!({ "level": "prowlarrOnly", "comparedWith": "3.1.0.5799", "declaredDifferences": ["native-login-first", "native-5xx-asked-again", "native-force-save", "native-add-empty", "rows-left-out"], "stoppedBy": null })
        );
        let shape: Vec<(String, String, bool, bool, Option<String>)> = az["settings"]
            .as_array()
            .expect("settings")
            .iter()
            .map(|d| {
                (
                    d["name"].as_str().unwrap().into(),
                    d["type"].as_str().unwrap().into(),
                    d["secret"] == true,
                    d["required"] == true,
                    d["default"].as_str().map(str::to_string),
                )
            })
            .collect();
        let want = [
            ("username", "text", false, true, None),
            ("password", "password", true, true, None),
            ("pid", "password", true, true, None),
            ("freeleechOnly", "checkbox", false, false, Some("false")),
        ];
        assert_eq!(shape, want.map(|(n, t, s, r, d)| (n.to_string(), t.to_string(), s, r, d.map(str::to_string))));
        assert_eq!(ask(s, "GET", "/dredgr/v1/definitions/avistaz", Some("k/y+1")).await.body, az);
        let simurg = all.body.as_array().unwrap().iter().find(|d| d["id"] == "simurg").expect("simurg listed");
        assert_eq!(
            (simurg["verification"]["level"].as_str(), simurg["verification"]["comparedWith"].as_str()),
            (Some("jackettOnly"), Some("0.25.103"))
        );
        let ids: Vec<&str> = all.body.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert!(ids.is_sorted(), "{ids:?}");
        for (id, name) in
            [("cinemaz", "CinemaZ"), ("privatehd", "PrivateHD"), ("exoticaz", "ExoticaZ"), ("animez", "AnimeZ")]
        {
            let d =
                all.body.as_array().unwrap().iter().find(|d| d["id"] == id).unwrap_or_else(|| panic!("{id} listed"));
            assert_eq!(
                (
                    d["kind"].as_str(),
                    d["name"].as_str(),
                    d["links"].clone(),
                    d["settings"].clone(),
                    d["verification"]["level"].as_str()
                ),
                (
                    Some("native"),
                    Some(name),
                    json!([format!("https://{id}.to/")]),
                    az["settings"].clone(),
                    Some("prowlarrOnly")
                )
            );
        }

        let input = |settings: Value| json!({ "name": "az", "kind": "native", "definition": "avistaz", "baseUrl": base, "settings": settings });
        let creds = json!([{ "name": "username", "value": "me" }, { "name": "password", "value": "pw-SECRET" }, { "name": "pid", "value": " pid-SECRET " }]);
        for (body, words) in [
            (input(json!([])), vec!["username, password, pid are required"]),
            (
                input(
                    json!([{ "name": "username", "value": " " }, { "name": "password", "value": "p" }, { "name": "pid", "value": "x" }]),
                ),
                vec!["setting username is required"],
            ),
            (
                input(
                    json!([{ "name": "username", "value": "u" }, { "name": "password", "value": "p" }, { "name": "pid", "value": "x" }, { "name": "freeleechOnly", "value": "yes" }]),
                ),
                vec!["\"freeleechOnly\" is a checkbox"],
            ),
            (input(json!([{ "name": "passkey", "value": "x" }])), vec!["\"passkey\" is not a setting of AvistaZ"]),
            (json!({ "name": "az", "kind": "native", "definition": "nosuch" }), vec!["native tracker", "avistaz"]),
            (
                json!({ "name": "az", "kind": "native", "definition": "avistaz", "settings": creds, "generic": {} }),
                vec!["generic"],
            ),
        ] {
            let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", body).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, "refused");
            let detail = got.body["detail"].as_str().unwrap_or_default();
            assert!(words.iter().all(|w| detail.contains(w)), "{detail}");
        }
        assert_eq!(site.logins.load(SeqCst) + site.searches.load(SeqCst), 0, "nothing asked");
        site.refuse.store(true, SeqCst);
        let got = send_json(s, "POST", "/dredgr/v1/indexers", input(creds.clone())).await;
        let reason = assert_typed(&doc, &got, ProblemType::TestFailed, "refused login");
        let detail = got.body["detail"].as_str().unwrap_or_default();
        assert!(
            reason.contains("Invalid username or password.") && !reason.contains("SECRET") && detail.contains(reason),
            "{reason}"
        );
        assert!(
            detail.contains("test failed")
                && detail.contains("Invalid username or password.")
                && detail.contains("forceSave")
                && !detail.contains("SECRET"),
            "{detail}"
        );
        site.refuse.store(false, SeqCst);
        site.fail.store(true, SeqCst);
        let got = send_json(s, "POST", "/dredgr/v1/indexers", input(creds.clone())).await;
        assert_typed(&doc, &got, ProblemType::TestFailed, "failing search");
        assert!(got.body["detail"].as_str().unwrap_or_default().contains("500"), "{}", got.body);
        assert_eq!(
            (site.logins.load(SeqCst), site.searches.load(SeqCst)),
            (1, 3),
            "one login, the failing search asked three times"
        );
        assert!(fx.stored().await.is_empty(), "nothing saved");
        let forced = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", input(creds.clone())).await;
        assert_eq!(forced.status, StatusCode::CREATED, "{}", forced.body);
        let mut off = input(creds.clone());
        off["name"] = json!("az off");
        off["enable"] = json!(false);
        assert_eq!(send_json(s, "POST", "/dredgr/v1/indexers", off).await.status, StatusCode::CREATED);
        assert_eq!((site.logins.load(SeqCst), site.searches.load(SeqCst)), (1, 3), "neither tested");
        site.fail.store(false, SeqCst);

        let mut good = input(creds.clone());
        good["name"] = json!("az good");
        let made = send_json(s, "POST", "/dredgr/v1/indexers", good.clone()).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &made.body, "native indexer");
        assert!(!made.body.to_string().contains("SECRET"), "{}", made.body);
        assert_eq!(
            (made.body["kind"].as_str(), made.body["definition"].as_str(), made.body["definitionFile"].clone()),
            (Some("native"), Some("avistaz"), Value::Null)
        );
        assert_eq!(
            made.body["settings"],
            json!([{ "name": "username", "value": "me", "secret": false, "set": true }, { "name": "password", "value": null, "secret": true, "set": true }, { "name": "pid", "value": null, "secret": true, "set": true }])
        );
        assert_eq!((site.logins.load(SeqCst), site.searches.load(SeqCst)), (2, 4), "the test: one login, one search");
        let id = made.body["id"].as_u64().expect("id");
        let feed = serve(
            Arc::clone(s),
            Request::builder()
                .uri(format!("/{id}/api?t=search&q=row&apikey=k/y%2B1"))
                .header("host", "localhost:9696")
                .body(Full::new(Bytes::new()))
                .expect("request"),
        )
        .await;
        assert_eq!(feed.status(), StatusCode::OK);
        let feed =
            String::from_utf8(feed.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8");
        assert!(feed.contains("<title>Row One 1080p</title>"), "{feed}");
        assert_eq!((site.logins.load(SeqCst), site.searches.load(SeqCst)), (2, 5), "the add's token used");
        fx.state.system.saver.as_ref().expect("saver").flush().await;
        let saved: Vec<u32> = fx
            .store
            .call(|c| c.prepare("SELECT indexer FROM session")?.query_map([], |r| r.get(0))?.collect())
            .await
            .expect("sessions");
        assert_eq!(saved, vec![id as u32], "the add's session saved");
        let path = format!("/dredgr/v1/indexers/{id}");
        let same = send_json(s, "PUT", &path, good.clone()).await;
        assert_eq!(same.status, StatusCode::OK, "{}", same.body);
        assert_eq!(site.logins.load(SeqCst) + site.searches.load(SeqCst), 7, "unchanged: not tested");
        let mut freeleech = good.clone();
        freeleech["settings"] =
            json!([{ "name": "username", "value": "me" }, { "name": "freeleechOnly", "value": "TRUE" }]);
        site.empty.store(true, SeqCst);
        let changed = send_json(s, "PUT", &path, freeleech).await;
        assert_eq!(changed.status, StatusCode::OK, "no releases is not a failure: {}", changed.body);
        assert_eq!(
            changed.body["settings"][3],
            json!({ "name": "freeleechOnly", "value": "true", "secret": false, "set": true })
        );
        assert_eq!(changed.body["settings"][2]["set"], true, "the PID kept");
        assert_eq!(
            (site.logins.load(SeqCst), site.searches.load(SeqCst)),
            (3, 6),
            "tested again: other settings, a new login"
        );
        let tested = ask(s, "POST", &format!("{path}/test"), Some("k/y+1")).await;
        assert_eq!((tested.status, tested.body["ok"].clone()), (StatusCode::OK, json!(false)), "{}", tested.body);
        fx.done().await;
    }

    /// A Torrent RSS Feed through the API: listed with no site of its own and a number
    /// setting; its address the feed's full URL, a query kept; refused before any request: no
    /// URL, one with a space, a cookie part without `=`, a default size that is not a number.
    #[tokio::test]
    async fn a_torrent_rss_feed_is_made_with_its_full_url() {
        let fx = Stored::empty_with("torrent-rss", |_| {}).await;
        let s = &fx.state;
        let doc = document("");
        let def = ask(s, "GET", "/dredgr/v1/definitions/torrentrss", Some("k/y+1")).await;
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Definition" }), &def.body, "definition");
        assert_eq!(
            (def.body["kind"].as_str(), def.body["links"].clone(), def.body["privacy"].as_str()),
            (Some("native"), json!([]), Some("public"))
        );
        let kinds: Vec<(&str, &str)> = def.body["settings"]
            .as_array()
            .expect("settings")
            .iter()
            .map(|d| (d["name"].as_str().unwrap(), d["type"].as_str().unwrap()))
            .collect();
        assert_eq!(kinds, [("cookie", "password"), ("allowZeroSize", "checkbox"), ("defaultReleaseSize", "number")]);
        let input = |url: Option<&str>, settings: Value| {
            let mut v = json!({ "name": "feed", "kind": "native", "definition": "torrentrss", "settings": settings });
            if let Some(u) = url {
                v["baseUrl"] = json!(u);
            }
            v
        };
        for (body, words) in [
            (input(None, json!([])), "baseUrl"),
            (input(Some("http://feed.test/ feed.rss"), json!([])), "baseUrl"),
            (input(Some("http://feed.test/rss"), json!([{ "name": "cookie", "value": "garbage" }])), "cookie"),
            (
                input(Some("http://feed.test/rss"), json!([{ "name": "defaultReleaseSize", "value": "lots" }])),
                "defaultReleaseSize",
            ),
        ] {
            let got = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", body).await;
            assert_problem(&doc, &got, StatusCode::BAD_REQUEST, words);
            assert!(got.body["detail"].as_str().unwrap_or_default().contains(words), "{}", got.body);
        }
        let url = "http://feed.test/rss.php?passkey=abc&cat=1,2";
        let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", input(Some(url), json!([{ "name": "cookie", "value": "uid=1; pass=x" }, { "name": "defaultReleaseSize", "value": "512" }]))).await;
        assert_eq!((made.status, made.body["baseUrl"].as_str()), (StatusCode::CREATED, Some(url)), "{}", made.body);
        // The cookie is the user's login at the site: never shown (EXPLAINED
        // `torrentrss-cookie-secret`).
        let cookie = made.body["settings"].as_array().and_then(|s| s.iter().find(|s| s["name"] == "cookie")).cloned();
        assert_eq!(
            cookie,
            Some(json!({ "name": "cookie", "value": null, "secret": true, "set": true })),
            "{}",
            made.body
        );
        fx.done().await;
    }

    /// A feed Prowlarr refuses to add: the add is refused with Prowlarr's reason
    /// after one fetch; `forceSave` saves it untested; its test action says why without backing
    /// it off, while a search answers what the feed has; once the feed has sizes the test works.
    #[tokio::test]
    async fn a_torrent_rss_feed_prowlarr_refuses_is_explained_not_backed_off() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        let fx = Stored::empty_with("torrent-rss-refused", |s| {
            s.limits = crate::transport::Limits {
                spacing: Duration::from_millis(5),
                tracker_spacing: false,
                ..Default::default()
            }
        })
        .await;
        let s = &fx.state;
        let sized = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let asked = Arc::new(AtomicU32::new(0));
        let (feed_sized, feed_asked) = (Arc::clone(&sized), Arc::clone(&asked));
        let base = crate::transport::tests::server(move |_, _| {
            feed_asked.fetch_add(1, SeqCst);
            let item = |i: u32| {
                let file = if feed_sized.load(SeqCst) { format!(r#"<enclosure url="/dl/{i}.torrent" type="application/x-bittorrent" length="1468006400"/>"#) } else { format!("<link>/dl/{i}.torrent</link>") };
                format!("<item><title>Show.S01E0{i}</title><guid>g{i}</guid><pubDate>Mon, 10 Nov 2025 12:00:00 +0000</pubDate>{file}</item>")
            };
            let body = format!(r#"<?xml version="1.0"?><rss version="2.0"><channel><title>f</title>{}{}</channel></rss>"#, item(1), item(2));
            (200, vec![("Content-Type".into(), "application/rss+xml".into())], body.into_bytes(), Duration::ZERO)
        })
        .await;
        let input = json!({ "name": "feed", "kind": "native", "definition": "torrentrss", "baseUrl": format!("{}/rss.php", base.trim_end_matches('/')), "settings": [] });
        let why = "Indexer feed is not supported: Feed doesn't contain the release content size.";
        let got = send_json(s, "POST", "/dredgr/v1/indexers", input.clone()).await;
        let detail = got.body["detail"].as_str().unwrap_or_default();
        assert!(
            got.status == StatusCode::BAD_REQUEST && detail.contains(why) && detail.contains("forceSave"),
            "{}",
            got.body
        );
        assert_eq!(asked.load(SeqCst), 1, "the add's test: one fetch");
        let made = send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", input).await;
        assert_eq!((made.status, asked.load(SeqCst)), (StatusCode::CREATED, 1), "saved untested: {}", made.body);
        let id = made.body["id"].as_u64().expect("id");
        let test = ask(s, "POST", &format!("/dredgr/v1/indexers/{id}/test"), Some("k/y+1")).await;
        assert_eq!(
            (test.body["ok"].as_bool(), test.body["reason"].as_str(), test.body["disabledUntil"].clone()),
            (Some(false), Some(why), Value::Null),
            "{}",
            test.body
        );
        let feed = serve(
            Arc::clone(s),
            Request::builder()
                .uri(format!("/{id}/api?t=search&apikey=k/y%2B1"))
                .header("host", "localhost:9696")
                .body(Full::new(Bytes::new()))
                .expect("request"),
        )
        .await;
        assert_eq!(feed.status(), StatusCode::OK, "not in back-off");
        let feed =
            String::from_utf8(feed.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8");
        assert_eq!(feed.matches("<item>").count(), 2, "{feed}");
        sized.store(true, SeqCst);
        let test = ask(s, "POST", &format!("/dredgr/v1/indexers/{id}/test"), Some("k/y+1")).await;
        assert_eq!((test.body["ok"].as_bool(), test.body["releases"].as_u64()), (Some(true), Some(2)), "{}", test.body);
        fx.done().await;
    }

    /// Changes at once each get their own id and all end in the snapshot (the edit lock: without
    /// it, one change's snapshot would replace another's).
    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn changes_at_once_are_all_kept() {
        let fx = Stored::new("", "racing").await;
        let s = &fx.state;
        let (rounds, at_once) = (4, 32);
        for round in 0..rounds {
            let tasks: Vec<_> = (0..at_once)
                .map(|i| {
                    let s = Arc::clone(s);
                    tokio::spawn(async move { send_json(&s, "POST", "/dredgr/v1/indexers?forceSave=true", json!({ "name": format!("racer {round}.{i}"), "kind": "torznab", "baseUrl": "http://127.0.0.1:9/" })).await })
                })
                .collect();
            for t in tasks {
                let got = t.await.expect("task");
                assert_eq!(got.status, StatusCode::CREATED, "{}", got.body);
            }
        }
        let made = rounds * at_once;
        let served: BTreeSet<u32> = s.config.with(|c| c.indexers.keys().copied().filter(|id| *id >= 10).collect());
        assert_eq!(served, (10..10 + made).collect::<BTreeSet<u32>>(), "every one served, each its own id");
        assert_eq!(fx.stored().await.len() as u32, 4 + made);
        fx.done().await;
    }

    /// The Prowlarr backup `cargo xt compare backup` recorded.
    fn backup() -> Bytes {
        let pins = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/pins.env")).expect("pins");
        let version = pins
            .lines()
            .find_map(|l| l.strip_prefix("PROWLARR_VERSION="))
            .expect("pinned")
            .trim()
            .trim_matches('"')
            .to_string();
        let path = format!("{}/../../verify/golden/prowlarr-{version}/import/backup.zip", env!("CARGO_MANIFEST_DIR"));
        Bytes::from(std::fs::read(&path).unwrap_or_else(|_| panic!("{path} is missing: run `cargo xt compare backup`")))
    }

    /// `GET /backup` sends the archive with its length and a file name; `POST
    /// /restore` of it into another dredgr answers what it brings, stages it and rings the
    /// restart once the answer is sent; the next start puts it in place: the indexers, apps, tags,
    /// proxies and settings set through the API as they were, the download-link key and the
    /// custom definitions with them. A Prowlarr backup is refused (it is imported), nothing staged.
    #[tokio::test]
    async fn a_backup_restores_through_the_api() {
        let from = Stored::new("", "backup-from").await;
        crate::links::LinkKey::load_or_create(&from.dir.join("link.key")).expect("key");
        let custom = crate::config::custom_dir(&from.dir);
        std::fs::create_dir_all(&custom).expect("dir");
        std::fs::write(custom.join("mine.yml"), "id: mine").expect("custom");
        assert_eq!(
            send_json(&from.state, "PATCH", "/dredgr/v1/settings", json!({ "deadlineSeconds": 30 })).await.status,
            StatusCode::OK
        );
        let got = ask(&from.state, "GET", "/dredgr/v1/backup", Some("k/y+1")).await;
        assert_eq!((got.status, got.content_type.as_str()), (StatusCode::OK, "application/zip"));
        assert_eq!(got.headers[hyper::header::CONTENT_LENGTH].to_str().expect("length"), got.bytes.len().to_string());
        let disposition = got.headers[hyper::header::CONTENT_DISPOSITION].to_str().expect("disposition");
        assert!(
            disposition.starts_with("attachment; filename=\"dredgr_backup_v") && disposition.ends_with(".zip\""),
            "{disposition}"
        );
        let names: Vec<String> =
            crate::import::zip::entries(&got.bytes).expect("zip").into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["dredgr-backup.json", "dredgr.db", "link.key", "definitions/custom/mine.yml"]);

        let to = Stored::empty("backup-to").await;
        let refused =
            send_bytes(&to.state, "POST", "/dredgr/v1/restore", Some("k/y+1"), Some(("application/zip", backup())))
                .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
        assert!(refused.body["detail"].as_str().expect("detail").contains("POST /import"), "{}", refused.body);
        assert!(!to.dir.join("restore").exists());
        let restored = send_bytes(
            &to.state,
            "POST",
            "/dredgr/v1/restore",
            Some("k/y+1"),
            Some(("application/zip", got.bytes.clone())),
        )
        .await;
        assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
        let api: Vec<IndexerConfig> =
            from.stored().await.into_iter().filter(|i| i.source == crate::config::Source::Api).collect();
        assert_eq!(
            restored.body,
            json!({ "made": restored.body["made"], "madeBy": env!("CARGO_PKG_VERSION"), "indexers": api.len(), "apps": 1, "tags": 2, "proxies": 1, "linkKey": true, "customDefinitions": 1, "upstreamDefinitions": 0, "configFile": "absent", "urlBase": "", "listen": "127.0.0.1:9696" })
        );
        tokio::time::timeout(Duration::from_secs(5), to.state.system.restart.notified())
            .await
            .expect("the restart rung once the answer was sent");

        to.store.close().await;
        assert!(crate::backup::apply_staged(&to.dir).expect("applied").is_some());
        let store = Store::open(&to.dir).expect("restored store");
        assert_eq!(store.call(|c| crate::store::indexers::load(c)).await.expect("load"), api);
        let settings = store.call(|c| crate::store::settings::load(c)).await.expect("settings");
        assert!(settings.iter().any(|(n, v)| n == "deadlineSeconds" && v == "30"), "{settings:?}");
        let counted = store
            .call(|c| {
                c.query_row("SELECT (SELECT count(*) FROM app) || ',' || (SELECT count(*) FROM proxy)", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .await
            .expect("counts");
        assert_eq!(counted, "1,1");
        store.close().await;
        assert_eq!(
            std::fs::read(to.dir.join("link.key")).expect("key"),
            std::fs::read(from.dir.join("link.key")).expect("key")
        );
        assert_eq!(std::fs::read(crate::config::custom_dir(&to.dir).join("mine.yml")).expect("custom"), b"id: mine");
        let _ = std::fs::remove_dir_all(&to.dir);
        from.done().await;
    }

    /// Scheduled backups. Due with none in the folder: written whole (the archive
    /// `GET /backup` sends, under its name, owner-only), a crash's `.partial` removed; not due
    /// again within the interval; once it has passed, the next one written and those past the
    /// retention removed, the newest kept and nothing else in the folder touched; with backups
    /// off nothing is written or removed. The written file restores.
    #[tokio::test]
    async fn scheduled_backups_are_written_and_expire() {
        use crate::backup::scheduled::{self, made_s};
        const DAY: i64 = 86_400;
        let fx = Stored::new("", "scheduled").await;
        let s = &fx.state;
        let t0 = 1_763_469_296;
        s.system.clock.set(t0);
        let dir = fx.dir.join("backups");
        let names = || -> Vec<String> {
            let mut n: Vec<String> = std::fs::read_dir(&dir)
                .map(|r| r.map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            n.sort();
            n
        };
        let stale = format!("{}.partial", crate::backup::Archive::name_at(t0 - DAY));
        std::fs::create_dir_all(&dir).expect("dir");
        for other in ["notes.txt", "prowlarr_backup_v2.7.0.5723_2026.11.18_13.48.48.zip", &stale] {
            std::fs::write(dir.join(other), "x").expect("file");
        }
        let old = crate::backup::Archive::name_at(t0 - 40 * DAY);
        std::fs::write(dir.join(&old), "old").expect("old");

        let done = scheduled::check(s).await.expect("check");
        let first = done.written.clone().expect("due: none within the interval");
        assert_eq!(first.parent(), Some(dir.as_path()));
        let first_name = first.file_name().expect("name").to_string_lossy().into_owned();
        assert_eq!(made_s(&first_name), Some(t0));
        assert_eq!(done.removed, std::slice::from_ref(&old), "past 28 days, and not the newest");
        assert_eq!(names(), {
            let mut n = vec![
                first_name.clone(),
                "notes.txt".into(),
                "prowlarr_backup_v2.7.0.5723_2026.11.18_13.48.48.zip".into(),
            ];
            n.sort();
            n
        });
        let older = crate::backup::Archive::name_at(t0 - 2 * DAY);
        std::fs::write(dir.join(&older), "older").expect("older");
        let got = ask(s, "GET", "/dredgr/v1/backups", Some("k/y+1")).await;
        let made = |at: i64| {
            serde_json::to_value(crate::openapi::DateTime(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(at as u64),
            ))
            .expect("time")
        };
        let size = std::fs::metadata(&first).expect("meta").len();
        assert_eq!(
            (got.status, got.body),
            (
                StatusCode::OK,
                json!([{ "name": first_name, "made": made(t0), "size": size }, { "name": older, "made": made(t0 - 2 * DAY), "size": 5 }])
            )
        );
        let got = ask(s, "GET", &format!("/dredgr/v1/backups/{first_name}"), Some("k/y+1")).await;
        assert_eq!(
            (got.status, got.content_type.as_str(), got.bytes.len() as u64),
            (StatusCode::OK, "application/zip", size)
        );
        assert_eq!(got.bytes, std::fs::read(&first).expect("backup"));
        assert_eq!(got.headers[hyper::header::CONTENT_DISPOSITION], format!("attachment; filename=\"{first_name}\""));
        assert_eq!(got.headers[hyper::header::CONTENT_LENGTH], size.to_string());
        for name in [
            "notes.txt",
            "prowlarr_backup_v2.7.0.5723_2026.11.18_13.48.48.zip",
            &stale,
            &format!("..%2Fbackups%2F{first_name}"),
            &format!("{first_name}x"),
        ] {
            assert_eq!(
                ask(s, "GET", &format!("/dredgr/v1/backups/{name}"), Some("k/y+1")).await.status,
                StatusCode::NOT_FOUND,
                "{name}"
            );
        }
        std::fs::remove_file(dir.join(&older)).expect("older");
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&first).expect("meta").permissions()) & 0o777,
            0o600
        );
        let zip = std::fs::read(&first).expect("backup");
        let members: Vec<String> =
            crate::import::zip::entries(&zip).expect("a whole zip").into_iter().map(|e| e.name).collect();
        assert_eq!(&members[..2], ["dredgr-backup.json", "dredgr.db"]);

        s.system.clock.set(t0 + 7 * DAY - 1);
        assert_eq!(
            scheduled::check(s).await.expect("check"),
            scheduled::Done::default(),
            "not due within the interval"
        );
        s.system.clock.set(t0 + 30 * DAY);
        let done = scheduled::check(s).await.expect("check");
        let second = done.written.expect("due again");
        assert_eq!(done.removed, std::slice::from_ref(&first_name), "past 28 days; the new one is the newest");
        assert_eq!(names().len(), 3);

        assert_eq!(
            send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "backupIntervalDays": 0, "backupRetentionDays": 1 }))
                .await
                .status,
            StatusCode::OK
        );
        s.system.clock.set(t0 + 400 * DAY);
        assert_eq!(scheduled::check(s).await.expect("check"), scheduled::Done::default());
        assert!(second.exists());

        assert_eq!(
            send_json(
                s,
                "PATCH",
                "/dredgr/v1/settings",
                json!({ "backupIntervalDays": 1, "backupFolder": "elsewhere/deeper" })
            )
            .await
            .status,
            StatusCode::OK
        );
        let third = scheduled::check(s).await.expect("check").written.expect("written");
        assert_eq!(third.parent(), Some(fx.dir.join("elsewhere/deeper").as_path()));
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(third.parent().expect("dir")).expect("meta").permissions()
            ) & 0o777,
            0o700
        );
        assert!(second.exists(), "the old folder is left alone");

        let to = Stored::empty("scheduled-to").await;
        let restored = send_bytes(
            &to.state,
            "POST",
            "/dredgr/v1/restore",
            Some("k/y+1"),
            Some(("application/zip", std::fs::read(&third).expect("read").into())),
        )
        .await;
        assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
        assert_eq!(restored.body["apps"], 1);
        to.store.close().await;
        let _ = std::fs::remove_dir_all(&to.dir);
        fx.done().await;
    }

    /// The backups' folder through the API. A backup made on request is written
    /// to the folder, listed, counts as the schedule's last; `GET /backups/schedule` says so; one
    /// deleted is gone, other files untouched; no name but a listed backup's is taken (paths out
    /// of the folder refused, native and Prowlarr's routes); a failing folder is the health
    /// issue `backupFailing` and the schedule's `failure` until a check works; a listed backup
    /// restores and dredgr starts again.
    #[tokio::test]
    async fn the_backups_folder_through_the_api() {
        use crate::backup::scheduled;
        const DAY: i64 = 86_400;
        let fx = Stored::new("", "backupsapi").await;
        let s = &fx.state;
        let t0 = 1_796_000_000;
        s.system.clock.set(t0);
        let dir = fx.dir.join("backups");
        let at = |t: i64| {
            serde_json::to_value(crate::openapi::DateTime(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(t as u64),
            ))
            .expect("time")
        };
        let schedule = ask(s, "GET", "/dredgr/v1/backups/schedule", Some("k/y+1")).await;
        let start = s.system.started.duration_since(std::time::UNIX_EPOCH).expect("time").as_secs() as i64;
        assert_eq!(
            (schedule.status, schedule.body),
            (
                StatusCode::OK,
                json!({ "intervalDays": 7, "retentionDays": 28, "folder": dir.display().to_string(), "lastBackup": null, "lastRun": null, "failure": null, "nextDue": at(start) })
            )
        );

        let made = ask(s, "POST", "/dredgr/v1/backups", Some("k/y+1")).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let name = crate::backup::Archive::name_at(t0);
        assert_eq!((&made.body["name"], &made.body["made"]), (&json!(name), &at(t0)));
        assert_eq!(made.body["size"], std::fs::metadata(dir.join(&name)).expect("written").len());
        assert_eq!(ask(s, "GET", "/dredgr/v1/backups", Some("k/y+1")).await.body, json!([made.body]));
        s.system.clock.set(t0 + DAY);
        assert_eq!(scheduled::check(s).await.expect("check"), scheduled::Done::default());
        let schedule = ask(s, "GET", "/dredgr/v1/backups/schedule", Some("k/y+1")).await.body;
        assert_eq!(
            (&schedule["lastBackup"], &schedule["lastRun"], &schedule["failure"], &schedule["nextDue"]),
            (&at(t0), &at(t0 + DAY), &Value::Null, &at(t0 + 7 * DAY))
        );

        std::fs::write(dir.join("notes.txt"), "x").expect("file");
        std::fs::write(fx.dir.join("outside.zip"), "x").expect("file");
        for bad in [
            "notes.txt",
            "..%2Foutside.zip",
            "..%2F..%2Fbackupsapi%2Foutside.zip",
            "%2E%2E%2Fdredgr.db",
            &format!("{name}%00"),
        ] {
            assert_eq!(
                ask(s, "DELETE", &format!("/dredgr/v1/backups/{bad}"), Some("k/y+1")).await.status,
                StatusCode::NOT_FOUND,
                "{bad}"
            );
            assert_eq!(
                ask(s, "POST", &format!("/dredgr/v1/backups/{bad}/restore"), Some("k/y+1")).await.status,
                StatusCode::NOT_FOUND,
                "{bad}"
            );
            let prowlarr =
                send_with(s, "GET", &format!("/backup/scheduled/{bad}"), &[("x-api-key", "k/y+1")], None).await;
            assert_eq!(prowlarr.status, StatusCode::NOT_FOUND, "{bad}");
        }
        assert!(
            dir.join("notes.txt").exists() && fx.dir.join("outside.zip").exists() && fx.dir.join("dredgr.db").exists()
        );
        // Prowlarr's routes: the file with the key only; listed with an id that deletes it.
        assert_eq!(
            send_with(s, "GET", &format!("/backup/scheduled/{name}"), &[], None).await.status,
            StatusCode::UNAUTHORIZED
        );
        let file = send_with(s, "GET", &format!("/backup/scheduled/{name}?apikey=k%2Fy%2B1"), &[], None).await;
        assert_eq!((file.status, file.bytes), (StatusCode::OK, std::fs::read(dir.join(&name)).expect("backup").into()));
        let listed = send_with(s, "GET", "/api/v1/system/backup", &[("x-api-key", "k/y+1")], None).await.body;
        assert_eq!(
            (&listed[0]["name"], &listed[0]["path"], &listed[0]["type"]),
            (&json!(name), &json!(format!("/backup/scheduled/{name}")), &json!("scheduled"))
        );

        s.system.clock.set(t0 + 2 * DAY);
        let second =
            ask(s, "POST", "/dredgr/v1/backups", Some("k/y+1")).await.body["name"].as_str().expect("name").to_string();
        assert_eq!(
            ask(s, "DELETE", &format!("/dredgr/v1/backups/{name}"), Some("k/y+1")).await.status,
            StatusCode::NO_CONTENT
        );
        assert!(!dir.join(&name).exists() && dir.join(&second).exists() && dir.join("notes.txt").exists());
        assert_eq!(
            ask(s, "DELETE", &format!("/dredgr/v1/backups/{name}"), Some("k/y+1")).await.status,
            StatusCode::NOT_FOUND
        );

        std::fs::write(fx.dir.join("blocked"), "a file").expect("file");
        assert_eq!(
            send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "backupFolder": "blocked/backups" })).await.status,
            StatusCode::OK
        );
        s.system.clock.set(t0 + 3 * DAY);
        let why = scheduled::check(s).await.expect_err("the folder cannot be made");
        assert!(why.contains("blocked"), "{why}");
        let checks = ask(s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
        let issue = checks
            .as_array()
            .and_then(|a| a.iter().find(|c| c["check"] == "backupFailing"))
            .cloned()
            .unwrap_or_else(|| panic!("{checks}"));
        assert_eq!(issue["level"], "warning");
        assert!(issue["message"].as_str().is_some_and(|m| m.contains(&why)), "{issue}");
        let schedule = ask(s, "GET", "/dredgr/v1/backups/schedule", Some("k/y+1")).await.body;
        assert_eq!((&schedule["failure"], &schedule["lastRun"]), (&json!(why), &at(t0 + 3 * DAY)));
        let refused = ask(s, "POST", "/dredgr/v1/backups", Some("k/y+1")).await;
        assert_eq!(refused.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", refused.body);
        assert_eq!(
            send_json(s, "PATCH", "/dredgr/v1/settings", json!({ "backupFolder": "" })).await.status,
            StatusCode::OK
        );
        scheduled::check(s).await.expect("check");
        let checks = ask(s, "GET", "/dredgr/v1/health/checks", Some("k/y+1")).await.body;
        assert!(!checks.as_array().expect("checks").iter().any(|c| c["check"] == "backupFailing"), "{checks}");
        assert_eq!(ask(s, "GET", "/dredgr/v1/backups/schedule", Some("k/y+1")).await.body["failure"], Value::Null);

        let restored = ask(s, "POST", &format!("/dredgr/v1/backups/{second}/restore"), Some("k/y+1")).await;
        assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
        assert_eq!(restored.body["madeBy"], env!("CARGO_PKG_VERSION"));
        tokio::time::timeout(std::time::Duration::from_secs(10), s.system.restart.notified())
            .await
            .expect("dredgr starts again");
        fx.done().await;
    }

    /// A backup whose definition indexers lack their definitions (none downloaded
    /// yet) has the source asked first, through the global proxy the import runs with (here the
    /// config file's, an HTTP proxy, which wins over the backup's). A failing source refuses the
    /// import (502, the indexers named, nothing written); one that serves three of the four has
    /// those imported and the fourth noted, why.
    #[tokio::test]
    async fn an_import_downloads_the_definitions_it_lacks_first() {
        use crate::upstream::tests::{DAY1, ok, source, status};
        let (_, now) = backup_plan();
        let def = std::fs::read(format!("{RIG_DEFS}/dredgrbenchhtml.yml")).expect("rig definition");
        let package = crate::import::zip::tests::archive(&[
            ("1337x.yml", &def),
            ("torrentleech.yml", &def),
            ("13city.yml", &def),
        ]);
        let src =
            source(move |n, _| if n == 0 { status("503 Service Unavailable", "") } else { ok(DAY1, &package) }).await;
        let port = src.url.trim_start_matches("http://127.0.0.1:").split('/').next().expect("port").to_string();
        let proxy = format!(r#"{{"kind":"http","host":"127.0.0.1","port":{port},"bypass_local":false}}"#);
        let url = src.url.clone();
        let fx = Stored::empty_with("import-lacking", move |sys| {
            sys.catalogue = Arc::new(crate::catalogue::Catalogue::new(vec![
                crate::config::custom_dir(&sys.data_dir),
                crate::upstream::dir(&sys.data_dir, &url),
            ]));
            let file = [
                (crate::settings::Name::DefinitionsUrl, url, crate::settings::Source::File),
                (crate::settings::Name::GlobalProxy, proxy, crate::settings::Source::File),
            ];
            sys.settings = std::sync::Mutex::new(crate::settings::Settings::resolve(&file, &[]).expect("settings"));
        })
        .await;
        let s = &fx.state;
        s.system.clock.set(now);
        let post = || send_bytes(s, "POST", "/dredgr/v1/import", Some("k/y+1"), Some(("application/zip", backup())));

        let refused = post().await;
        assert_eq!(refused.status, StatusCode::BAD_GATEWAY, "{}", refused.body);
        let detail = refused.body["detail"].as_str().expect("detail");
        let named = "4 indexer(s) of the backup run on definitions dredgr does not have yet (indexer 1 (1337x): 1337x, indexer 2 (TorrentLeech): torrentleech, indexer 3 (13City): 13city, indexer 4 (0DayFiles): 0dayfiles-api), and downloading the definitions failed: ";
        assert!(
            detail.starts_with(named)
                && detail.contains(": answered 503. Nothing was imported: ")
                && detail.ends_with("set definitionsUrl to \"\" to import without those indexers."),
            "{detail}"
        );
        assert!(fx.stored().await.is_empty());
        assert_eq!(s.system.definitions.status(&src.url).failures, 1);

        let got = post().await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        let ids: Vec<u32> = fx.stored().await.iter().map(|c| c.id).collect();
        assert!(ids.starts_with(&[1, 2, 3]) && !ids.contains(&4), "{ids:?}");
        let notes = got.body["notes"].as_array().expect("notes");
        let of = |subject: &str| {
            notes.iter().find(|n| n["subject"] == subject).map(|n| n["why"].as_str().expect("why").to_string())
        };
        assert_eq!(
            of("indexer 4 (0DayFiles)").as_deref(),
            Some("Prowlarr's definition \"0dayfiles-api\" is not among dredgr's definitions")
        );
        let custom = crate::config::custom_dir(&s.system.data_dir);
        assert_eq!(
            of("definitions"),
            Some(format!(
                "{}, asked just now, holds none for the 1 indexer(s) that lack theirs (Prowlarr ran a definition its source has since dropped, or one of its own): put their files into {} and add those indexers through the API",
                src.url,
                custom.display()
            ))
        );
        let refused: Vec<&str> = notes
            .iter()
            .filter(|n| n["outcome"] == "notImported")
            .filter_map(|n| n["subject"].as_str())
            .filter(|s| s.starts_with("indexer "))
            .collect();
        assert_eq!(refused, ["indexer 4 (0DayFiles)"]);
        assert!(ids.contains(&7) && ids.contains(&8), "{ids:?}");
        let heads = src.heads.lock().expect("heads").clone();
        assert_eq!(heads.len(), 2, "{heads:?}");
        assert!(heads.iter().all(|h| h.starts_with(&format!("GET {} HTTP/1.1\r\n", src.url))), "{heads:?}");
        let mut files: Vec<String> = std::fs::read_dir(crate::upstream::dir(&s.system.data_dir, &src.url))
            .expect("folder")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files, ["1337x.yml", "13city.yml", "torrentleech.yml"]);
        let st = s.system.definitions.status(&src.url);
        assert_eq!(
            (st.failures, st.last_done),
            (
                0,
                Some(crate::upstream::Done::Installed(crate::upstream::Installed {
                    files: 3,
                    written: 3,
                    removed: 0,
                    kept: 0,
                    skipped: 0,
                    blocked: 0
                }))
            )
        );
        assert_eq!(files.len(), 3);
        fx.done().await;
    }

    /// The recorded backup as `import::plan` makes it with the rig's definitions, at a time
    /// its history's last day holds (`now`), with that time.
    fn backup_plan() -> (crate::import::plan::Plan, i64) {
        let dir = std::env::temp_dir().join(format!(
            "dredgr-native-{}-plan-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let read = crate::import::read(&backup(), &dir.join("scratch.db")).expect("the backup reads");
        let now = read.history.iter().map(|e| e.at).max().expect("history") + 60;
        let catalogue = crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()]);
        let plan = crate::import::plan::plan(&read, |id| catalogue.find(id), now);
        let _ = std::fs::remove_dir_all(&dir);
        (plan, now)
    }

    /// A session Prowlarr's backup holds for a definition indexer it imports is that
    /// indexer's at once when imported through the API (and stored, for the next start); the
    /// report counts it. The recorded backup with indexer 2 moved to a rig login definition and
    /// a session for it and for a Generic feed (5), as Prowlarr writes them.
    #[tokio::test]
    async fn an_imported_session_is_served_at_once() {
        let golden = backup();
        let entries = crate::import::zip::entries(&golden).expect("zip");
        let file = |name: &str| {
            crate::import::zip::read(&golden, entries.iter().find(|e| e.name == name).expect(name), 1 << 30)
                .expect(name)
        };
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-session", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let db = dir.join("prowlarr.db");
        std::fs::write(&db, file("prowlarr.db")).expect("db");
        {
            let c = rusqlite::Connection::open(&db).expect("open");
            c.execute_batch(
                r#"UPDATE Indexers SET Settings = '{"definitionFile": "dredgrbenchlogin", "extraFieldData": {"username": "me", "password": "pw"}}' WHERE Id = 2;
                   DELETE FROM IndexerStatus WHERE ProviderId IN (2, 5);
                   INSERT INTO IndexerStatus (ProviderId, InitialFailure, MostRecentFailure, EscalationLevel, Cookies, CookiesExpirationDate) VALUES
                     (2, NULL, NULL, 0, '{
  "uid": "7",
  "pass": "s3ss10n"
}', '2099-01-01 00:00:00Z'),
                     (5, NULL, NULL, 0, '{"feed": "1"}', '2099-01-01 00:00:00Z');"#,
            )
            .expect("changed");
        }
        let changed = crate::import::zip::tests::archive(&[
            ("INFO", file("INFO")),
            ("config.xml", file("config.xml")),
            ("prowlarr.db", std::fs::read(&db).expect("db")),
        ]);
        let _ = std::fs::remove_dir_all(&dir);
        let fx = Stored::empty("import-session").await;
        let s = &fx.state;
        let got =
            send_bytes(s, "POST", "/dredgr/v1/import", Some("k/y+1"), Some(("application/zip", Bytes::from(changed))))
                .await;
        assert_eq!((got.status, &got.body["sessions"]), (StatusCode::OK, &json!(1)), "{}", got.body);
        let want = vec![("pass".to_string(), "s3ss10n".to_string()), ("uid".into(), "7".into())];
        let served = |id: u32| s.config.with(|c| c.indexers.get(&id).map(|ix| ix.session_cookies()));
        assert_eq!(served(2), Some(want.clone()));
        assert_eq!(served(5), Some(Vec::new()), "a Generic site keeps no session");
        let stored = fx
            .store
            .call(|c| {
                c.query_row("SELECT indexer, cookies FROM session", [], |r| {
                    Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?))
                })
            })
            .await
            .expect("stored");
        assert_eq!(stored, (2, serde_json::to_string(&want).expect("json")));
        fx.done().await;
    }

    /// The token Prowlarr kept in an AvistaZ indexer's stored settings (golden
    /// `native/avistaz.json` group `kept`) is the imported indexer's session at once, and
    /// stored; its `IndexerStatus` row, empty as Prowlarr leaves it, adds nothing. The recorded
    /// backup with indexer 7 made an AvistaZ one (on a closed local port: nothing is asked).
    #[tokio::test]
    async fn an_imported_avistaz_token_is_its_session() {
        let golden = backup();
        let entries = crate::import::zip::entries(&golden).expect("zip");
        let file = |name: &str| {
            crate::import::zip::read(&golden, entries.iter().find(|e| e.name == name).expect(name), 1 << 30)
                .expect(name)
        };
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-avistaz-session", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let db = dir.join("prowlarr.db");
        std::fs::write(&db, file("prowlarr.db")).expect("db");
        {
            let c = rusqlite::Connection::open(&db).expect("open");
            c.execute_batch(
                r#"UPDATE Indexers SET Implementation = 'AvistaZ', ConfigContract = 'AvistazSettings', Settings = '{"token": "tokk2", "username": "me", "password": "pw", "pid": "p1d", "freeleechOnly": false, "baseUrl": "http://127.0.0.1:9/"}' WHERE Id = 7;
                   DELETE FROM IndexerStatus WHERE ProviderId = 7;
                   INSERT INTO IndexerStatus (ProviderId, InitialFailure, MostRecentFailure, EscalationLevel, Cookies, CookiesExpirationDate) VALUES (7, NULL, NULL, 0, '{}', NULL);"#,
            )
            .expect("changed");
        }
        let changed = crate::import::zip::tests::archive(&[
            ("INFO", file("INFO")),
            ("config.xml", file("config.xml")),
            ("prowlarr.db", std::fs::read(&db).expect("db")),
        ]);
        let _ = std::fs::remove_dir_all(&dir);
        let fx = Stored::empty("import-avistaz-session").await;
        let s = &fx.state;
        let got =
            send_bytes(s, "POST", "/dredgr/v1/import", Some("k/y+1"), Some(("application/zip", Bytes::from(changed))))
                .await;
        assert_eq!((got.status, &got.body["sessions"]), (StatusCode::OK, &json!(1)), "{}", got.body);
        let want = vec![("token".to_string(), "tokk2".to_string())];
        assert_eq!(
            s.config.with(|c| c.indexers.get(&7).map(|ix| (ix.cfg.native.clone(), ix.session_cookies()))),
            Some((Some("avistaz".into()), want.clone()))
        );
        let stored = fx
            .store
            .call(|c| {
                c.query_row("SELECT indexer, cookies FROM session", [], |r| {
                    Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?))
                })
            })
            .await
            .expect("stored");
        assert_eq!(stored, (7, serde_json::to_string(&want).expect("json")));
        assert!(!got.body.to_string().contains("\\\"token\\\""), "the token is not reported dropped: {}", got.body);
        fx.done().await;
    }

    /// A backup posted to a dredgr holding nothing is in the store and served at once: the
    /// indexers in the snapshot as a start reads them (their uses counted), the apps, tags and
    /// profiles listed, the live settings in use where the file does not set them, the key of
    /// Prowlarr's download links, its webhook; the API key at the next start, said so. A body that is no backup, a dredgr that holds something and a
    /// second import at the same time are refused, nothing written.
    #[tokio::test]
    async fn a_prowlarr_backup_is_imported_and_served() {
        let (plan, now) = backup_plan();
        let fx = Stored::empty("import").await;
        let s = &fx.state;
        s.system.clock.set(now);
        let post =
            |body: Bytes| send_bytes(s, "POST", "/dredgr/v1/import", Some("k/y+1"), Some(("application/zip", body)));
        let junk = post(Bytes::from(vec![b'x'; BODY_LIMIT + 1])).await;
        assert_eq!(junk.status, StatusCode::BAD_REQUEST, "{}", junk.body);
        assert!(
            junk.body["detail"].as_str().expect("detail").starts_with("The backup could not be read: "),
            "{}",
            junk.body
        );
        assert!(fx.stored().await.is_empty());

        let (a, b) = tokio::join!(post(backup()), post(backup()));
        let (got, other) = if a.status == StatusCode::OK { (a, b) } else { (b, a) };
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        assert_eq!(other.status, StatusCode::CONFLICT, "{}", other.body);
        assert!(
            other.body["detail"].as_str().expect("detail").starts_with("dredgr already holds indexers "),
            "{}",
            other.body
        );

        let r = &got.body;
        let entries: usize = plan.entries.iter().map(|(_, e)| e.len()).sum();
        assert_eq!(
            [
                &r["indexers"],
                &r["apps"],
                &r["appEntries"],
                &r["tags"],
                &r["syncProfiles"],
                &r["proxies"],
                &r["webhooks"],
                &r["uses"],
                &r["apiKey"]
            ],
            [
                &json!(plan.indexers.len()),
                &json!(plan.apps.len()),
                &json!(entries),
                &json!(plan.tags.len()),
                &json!(plan.profiles.len()),
                &json!(plan.proxies.len()),
                &json!(plan.webhooks.len()),
                &json!(plan.uses.len()),
                &json!(true)
            ]
        );
        let hooks = send(s, "GET", "/dredgr/v1/webhooks", Some("k/y+1"), None).await;
        assert_eq!(
            hooks.body.as_array().map(|a| a
                .iter()
                .map(|w| (w["id"].clone(), w["name"].clone(), w["method"].clone(), w["onHealthIssue"].clone()))
                .collect::<Vec<_>>()),
            Some(vec![(json!(1), json!("Webhook"), json!("POST"), json!(false))]),
            "{}",
            hooks.body
        );
        assert!(!plan.proxies.is_empty(), "the recorded backup brings proxies");
        assert!(
            !plan.indexers.is_empty() && !plan.apps.is_empty() && !plan.uses.is_empty() && entries > 0,
            "the recorded backup brings each kind"
        );
        let mut want: Vec<Value> = plan.notes.iter().map(|n| json!({ "subject": n.subject, "outcome": if n.outcome == crate::import::plan::Outcome::Changed { "changed" } else { "notImported" }, "why": n.why })).collect();
        let lacking = plan.notes.iter().filter(|n| n.why.starts_with("Prowlarr's definition ")).count();
        assert_eq!(lacking, 4, "{:?}", plan.notes);
        let custom = crate::config::custom_dir(&s.system.data_dir);
        want.push(json!({ "subject": "definitions", "outcome": "notImported", "why": format!("no source of definitions is set (definitionsUrl is empty), so none were downloaded for the 4 indexer(s) that lack theirs: put their files into {} and add those indexers through the API, or set a source before importing", custom.display()) }));
        let key_note = r["notes"].as_array().expect("notes").last().cloned().expect("a note");
        assert_eq!(
            (key_note["subject"].as_str(), key_note["why"].as_str().is_some_and(|w| w.ends_with("restart dredgr"))),
            (Some("API key"), true),
            "{key_note}"
        );
        want.push(key_note);
        assert_eq!(r["notes"], Value::Array(want));
        let settings: Vec<(String, String, bool)> =
            plan.settings.iter().map(|(n, v)| (n.key().to_string(), v.clone(), n.live())).collect();
        let shown = |n: &str, v: &str| crate::settings::Name::from_key(n).expect("a setting").shown(v);
        assert_eq!(
            r["settings"],
            json!(
                settings
                    .iter()
                    .map(|(n, v, l)| json!({ "name": n, "value": shown(n, v), "inUse": l }))
                    .collect::<Vec<_>>()
            )
        );
        assert!(settings.iter().any(|s| s.2) && settings.iter().any(|s| !s.2), "{settings:?}");
        assert!(!r.to_string().contains(plan.api_key.as_deref().expect("key")), "the key is never shown");
        let global = plan
            .settings
            .iter()
            .find(|(n, _)| *n == crate::settings::Name::GlobalProxy)
            .map(|(_, v)| crate::proxy::Global::from_text(v).expect("a proxy"))
            .expect("the recorded backup's global proxy");
        assert!(
            !global.proxy.password.is_empty() && !r.to_string().contains(&global.proxy.password),
            "the global proxy's password is never shown"
        );
        let link_key = plan.prowlarr_link_key.clone().expect("the recorded backup's download-link key");
        assert!(!r.to_string().contains(&link_key), "the link key is never shown");
        assert_eq!(
            fx.store.call(|c| crate::store::settings::prowlarr_link_key(c)).await.expect("read").as_deref(),
            Some(link_key.as_str())
        );
        let site = "http://site.invalid/dl/1.torrent";
        let link = crate::links::ProwlarrLinks::new(&link_key).expect("key").seal([1; 16], site);
        assert_eq!(
            s.system.prowlarr_links.read().expect("lock").as_ref().and_then(|k| k.open(&link)).as_deref(),
            Some(site)
        );

        assert_eq!(fx.stored().await, plan.indexers);
        let served: Vec<(IndexerConfig, crate::limits::Uses)> = s.config.with(|c| {
            let mut v: Vec<_> = c.indexers.values().map(|ix| (ix.cfg.clone(), ix.uses())).collect();
            v.sort_by_key(|(c, _)| c.id);
            v
        });
        assert_eq!(served.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>(), plan.indexers);
        for (cfg, uses) in &served {
            let mut counted: Vec<(crate::limits::Use, i64)> = uses
                .queries
                .iter()
                .map(|&t| (crate::limits::Use::Query, t))
                .chain(uses.grabs.iter().map(|&t| (crate::limits::Use::Grab, t)))
                .collect();
            counted.sort_by_key(|u| u.1);
            let mut want: Vec<(crate::limits::Use, i64)> =
                plan.uses.iter().filter(|u| u.0 == cfg.id).map(|u| (u.1, u.2)).collect();
            want.sort_by_key(|u| u.1);
            assert_eq!(counted, want, "indexer {}", cfg.id);
        }
        let ids =
            |v: &Value| v.as_array().expect("list").iter().map(|x| x["id"].as_u64().expect("id")).collect::<Vec<_>>();
        let listed = ask(s, "GET", "/dredgr/v1/indexers", Some("k/y+1")).await;
        assert_eq!(ids(&listed.body), plan.indexers.iter().map(|i| u64::from(i.id)).collect::<Vec<_>>());
        assert_eq!(
            ids(&ask(s, "GET", "/dredgr/v1/apps", Some("k/y+1")).await.body),
            plan.apps.iter().map(|a| u64::from(a.id)).collect::<Vec<_>>()
        );
        assert_eq!(
            ids(&ask(s, "GET", "/dredgr/v1/tags", Some("k/y+1")).await.body),
            plan.tags.iter().map(|t| u64::from(t.0)).collect::<Vec<_>>()
        );
        let mut profiles: Vec<u64> = plan.profiles.iter().map(|p| u64::from(p.id)).collect();
        if !profiles.contains(&1) {
            profiles.insert(0, 1);
        }
        assert_eq!(ids(&ask(s, "GET", "/dredgr/v1/syncprofiles", Some("k/y+1")).await.body), profiles);
        let set = ask(s, "GET", "/dredgr/v1/settings", Some("k/y+1")).await.body;
        for (name, value, live) in settings.iter().filter(|s| s.0 != "globalProxy") {
            let shown = match &set[name.as_str()] {
                Value::String(t) => Some(t.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            assert_eq!(
                (shown.as_deref(), set["sources"][name.as_str()].as_str()),
                (Some(value.as_str()), Some("api")),
                "{name}: {set}"
            );
            if !live {
                assert_ne!(set[format!("{name}InUse")].as_str(), Some(value.as_str()), "{name}: {set}");
            }
        }
        assert_eq!(s.system.validation.get().word(), set["certificateValidation"].as_str().expect("validation"));
        assert_eq!(
            (
                set["globalProxy"]["host"].as_str(),
                set["globalProxy"]["passwordSet"].as_bool(),
                set["sources"]["globalProxy"].as_str()
            ),
            (Some(global.proxy.host.as_str()), Some(true), Some("api")),
            "{set}"
        );
        assert_eq!(s.system.global_proxy.get().as_deref(), Some(&global));
        let listed = ask(s, "GET", "/dredgr/v1/proxies", Some("k/y+1")).await.body;
        assert_eq!(ids(&listed), plan.proxies.iter().map(|p| u64::from(p.id)).collect::<Vec<_>>());
        assert_eq!(s.system.proxies.lock().expect("proxies").all(), &plan.proxies[..]);
        let mut carried = 0;
        s.config.with(|c| {
            for ix in c.indexers.values() {
                let want = crate::proxy::Proxies::new(plan.proxies.clone()).carriage(ix.id, &ix.cfg.tags);
                carried += usize::from(want != crate::proxy::Carriage::default());
                assert_eq!((ix.proxy(), ix.solver()), (want.proxy.as_ref(), want.solver.as_ref()), "indexer {}", ix.id);
            }
        });
        assert!(carried > 0, "the recorded backup's proxies carry indexers");
        let id = plan.indexers[0].id;
        assert_eq!(
            send(s, "DELETE", &format!("/dredgr/v1/indexers/{id}"), Some("k/y+1"), None).await.status,
            StatusCode::NO_CONTENT
        );
        fx.done().await;

        let file_value = if settings.iter().any(|(n, v, _)| n == "certificateValidation" && v == "enabled") {
            "disabled"
        } else {
            "enabled"
        };
        let fx = Stored::empty_with("import-file", |sys| {
            sys.settings = std::sync::Mutex::new(
                crate::settings::Settings::resolve(
                    &[(
                        crate::settings::Name::CertificateValidation,
                        file_value.into(),
                        crate::settings::Source::Environment,
                    )],
                    &[],
                )
                .expect("settings"),
            );
            sys.api_key_given = Some(crate::settings::Source::Environment);
        })
        .await;
        fx.state.system.validation.set(fx.state.system.settings.lock().expect("lock").values.certificate_validation);
        fx.state.system.clock.set(now);
        let got =
            send_bytes(&fx.state, "POST", "/dredgr/v1/import", Some("k/y+1"), Some(("application/zip", backup())))
                .await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
        let notes: Vec<&str> =
            got.body["notes"].as_array().expect("notes").iter().filter_map(|n| n["subject"].as_str()).collect();
        assert!(notes.ends_with(&["setting certificateValidation", "API key"]), "{notes:?}");
        let whys: Vec<&str> =
            got.body["notes"].as_array().expect("notes").iter().filter_map(|n| n["why"].as_str()).collect();
        assert!(
            whys.iter().any(|w| w.contains("but DREDGR_CERTIFICATE_VALIDATION "))
                && whys.iter().any(|w| w.contains("but DREDGR_API_KEY wins")),
            "{whys:?}"
        );
        let validation = got.body["settings"]
            .as_array()
            .expect("settings")
            .iter()
            .find(|v| v["name"] == "certificateValidation")
            .cloned()
            .expect("imported");
        assert_eq!(validation["inUse"], false);
        let set = ask(&fx.state, "GET", "/dredgr/v1/settings", Some("k/y+1")).await.body;
        assert_eq!(
            (set["certificateValidation"].as_str(), set["sources"]["certificateValidation"].as_str()),
            (Some(file_value), Some("environment"))
        );
        assert_eq!(fx.state.system.validation.get().word(), file_value);
        fx.done().await;
    }

    /// A site for `dredgrlogincaptcha`: the login page with a captcha that is a
    /// new image at each fetch (numbered, with a cookie of its own), a login that takes `XK7P2`
    /// only for the last image shown, a search answered with one release with the session's
    /// cookie and sent to the login page without it.
    struct CaptchaSite {
        port: u16,
        images: Arc<std::sync::atomic::AtomicUsize>,
        logins: Arc<std::sync::atomic::AtomicUsize>,
        asked: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl CaptchaSite {
        async fn start() -> CaptchaSite {
            use std::sync::atomic::Ordering::SeqCst;
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            const PAGE: &str = "<html><body><form id=\"loginform\" action=\"takelogin.php\" method=\"post\"><input type=\"text\" name=\"username\"><input type=\"password\" name=\"password\"><img class=\"captcha\" src=\"captcha.php?r=1\"><input type=\"text\" name=\"code\" value=\"\"></form></body></html>";
            const ROWS: &str = r#"{"data":[{"id":1,"name":"Some.Show.S01E01.1080p","category_id":2,"size":1000,"seeders":3,"leechers":0,"created_unix":1700000000}]}"#;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let port = listener.local_addr().expect("addr").port();
            let site =
                CaptchaSite { port, images: Default::default(), logins: Default::default(), asked: Default::default() };
            let (images, logins, asked) = (Arc::clone(&site.images), Arc::clone(&site.logins), Arc::clone(&site.asked));
            tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    let (images, logins, asked) = (Arc::clone(&images), Arc::clone(&logins), Arc::clone(&asked));
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        loop {
                            while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                                let length = head
                                    .lines()
                                    .find_map(|l| {
                                        l.to_ascii_lowercase()
                                            .strip_prefix("content-length:")
                                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                    })
                                    .unwrap_or(0);
                                if buf.len() < end + 4 + length {
                                    break;
                                }
                                let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + length]).to_string();
                                buf.drain(..end + 4 + length);
                                let target = head.split(' ').nth(1).unwrap_or("").to_string();
                                let cookie = head
                                    .lines()
                                    .find_map(|l| {
                                        l.get(..7)
                                            .filter(|h| h.eq_ignore_ascii_case("cookie:"))
                                            .map(|_| l[7..].trim().to_string())
                                    })
                                    .unwrap_or_default();
                                asked.lock().expect("asked").push(target.clone());
                                let path =
                                    target.trim_start_matches("/site/").split('?').next().unwrap_or("").to_string();
                                let session = cookie.contains("sid=good");
                                let (status, headers, body): (u16, String, Vec<u8>) = match path.as_str() {
                                    "login.php" => (200, "set-cookie: pre=1; path=/\r\ncontent-type: text/html\r\n".into(), PAGE.into()),
                                    "captcha.php" => {
                                        let n = images.fetch_add(1, SeqCst) + 1;
                                        (200, format!("set-cookie: capsess=c{n}; path=/\r\ncontent-type: image/gif\r\n"), [b"GIF89a".as_slice(), &[n as u8]].concat())
                                    }
                                    "takelogin.php" if body.contains("code=XK7P2") && cookie.contains(&format!("capsess=c{}", images.load(SeqCst))) => {
                                        logins.fetch_add(1, SeqCst);
                                        (302, "location: index.php\r\nset-cookie: sid=good; path=/\r\n".into(), Vec::new())
                                    }
                                    "takelogin.php" => (200, "content-type: text/html\r\n".into(), b"<html><body><div class=\"error\"><span class=\"reason\">Wrong captcha</span></div></body></html>".to_vec()),
                                    "index.php" if session => (200, "content-type: text/html\r\n".into(), b"<html><body><a href=\"logout.php\">Logout</a></body></html>".to_vec()),
                                    "api/torrents" if session => (200, "content-type: application/json\r\n".into(), ROWS.into()),
                                    _ => (302, "location: login.php\r\n".into(), Vec::new()),
                                };
                                let mut out =
                                    format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n{headers}\r\n", body.len())
                                        .into_bytes();
                                out.extend_from_slice(&body);
                                if sock.write_all(&out).await.is_err() {
                                    return;
                                }
                            }
                            match sock.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                    });
                }
            });
            site
        }

        /// The indexer of `dredgrlogincaptcha` on this site, its requests 1 ms apart.
        fn indexer(&self, id: u32) -> Arc<crate::indexer::Indexer> {
            let cfg = IndexerConfig {
                id,
                name: format!("captcha{id}"),
                definition: Some(rig_def("dredgrlogincaptcha")),
                torznab: None,
                native: None,
                newznab: None,
                base_url: format!("http://127.0.0.1:{}/site/", self.port),
                settings: setting_pairs(&[("username", "bob"), ("password", "s3cret")]),
                request_timeout_s: None,
                tags: Vec::new(),
                sync_profile: 1,
                options: Default::default(),
                source: crate::config::Source::Api,
            };
            let limits =
                crate::transport::Limits { spacing: Duration::from_millis(1), ..crate::transport::Limits::default() };
            Arc::new(crate::indexer::Indexer::with_limits(cfg, limits))
        }

        fn asked(&self) -> Vec<String> {
            std::mem::take(&mut *self.asked.lock().expect("asked"))
        }
    }

    /// The captcha offered by a test that met it and by a fetch, an answer taken
    /// only for the image still waiting, the login it makes kept for the searches after it.
    #[tokio::test]
    async fn a_captcha_is_offered_answered_and_its_session_kept() {
        use std::sync::atomic::Ordering::SeqCst;
        let site = CaptchaSite::start().await;
        let s = fixture("");
        crate::native::indexers::swap(&s, 3, Some(site.indexer(3)));
        let doc = document("");
        let check = |got: &Got, path: &str, method: &str| {
            assert_eq!(got.status, StatusCode::OK, "{method} {path}: {}", got.body);
            let route = ROUTES.iter().find(|r| r.op.path == path && r.op.method == method).expect("route");
            assert_valid(
                &doc,
                &doc["paths"][route.op.path][method.to_ascii_lowercase()]["responses"]["200"]["content"]["application/json"]
                    ["schema"],
                &got.body,
                path,
            );
        };
        let answer = |id: &Value, text: &str| json!({ "captchaId": id, "answer": text });

        let got = ask(&s, "GET", "/dredgr/v1/indexers/3/captcha", Some("k/y+1")).await;
        check(&got, "/indexers/{id}/captcha", "GET");
        assert_eq!(got.body["captcha"], Value::Null);
        assert!(site.asked().is_empty());

        let test = ask(&s, "POST", "/dredgr/v1/indexers/3/test", Some("k/y+1")).await;
        check(&test, "/indexers/{id}/test", "POST");
        assert_eq!(test.body["ok"], false);
        assert!(test.body["reason"].as_str().is_some_and(|r| r.contains("captcha")), "{}", test.body);
        assert_eq!(
            (test.body["captcha"]["contentType"].as_str(), test.body["captcha"]["imageData"].as_str()),
            (Some("image/gif"), Some("R0lGODlhAQ=="))
        );
        assert_eq!(site.asked(), ["/site/api/torrents", "/site/login.php", "/site/captcha.php?r=1"]);
        let first = test.body["captcha"]["id"].clone();
        let got = ask(&s, "GET", "/dredgr/v1/indexers/3/captcha", Some("k/y+1")).await;
        assert_eq!(got.body["captcha"], test.body["captcha"]);
        let waiting = |s: Arc<State>| async move {
            (
                ask(&s, "GET", "/dredgr/v1/indexers/3", Some("k/y+1")).await.body["status"]["captchaWaiting"].clone(),
                ask(&s, "GET", "/dredgr/v1/indexers", Some("k/y+1"))
                    .await
                    .body
                    .as_array()
                    .and_then(|l| l.iter().find(|i| i["id"] == 3))
                    .map(|i| i["status"]["captchaWaiting"].clone()),
            )
        };
        assert_eq!(waiting(s.clone()).await, (json!(true), Some(json!(true))));
        assert!(site.asked().is_empty());

        let fetched = ask(&s, "POST", "/dredgr/v1/indexers/3/captcha", Some("k/y+1")).await;
        check(&fetched, "/indexers/{id}/captcha", "POST");
        assert_eq!(site.asked(), ["/site/login.php", "/site/captcha.php?r=1"]);
        let second = fetched.body["captcha"]["id"].clone();
        assert!(second.is_string() && second != first, "{first} {second}");
        assert_eq!(fetched.body["captcha"]["imageData"], "R0lGODlhAg==");
        let stale = send_json(&s, "POST", "/dredgr/v1/indexers/3/captcha/answer", answer(&first, "XK7P2")).await;
        assert_problem(&doc, &stale, StatusCode::CONFLICT, "a stale captcha");
        assert!(stale.body["detail"].as_str().is_some_and(|d| d.contains("Another captcha")), "{}", stale.body);
        let empty = send_json(&s, "POST", "/dredgr/v1/indexers/3/captcha/answer", answer(&second, "")).await;
        assert_problem(&doc, &empty, StatusCode::BAD_REQUEST, "an empty answer");
        assert!(site.asked().is_empty());

        let wrong = send_json(&s, "POST", "/dredgr/v1/indexers/3/captcha/answer", answer(&second, "WRONG")).await;
        check(&wrong, "/indexers/{id}/captcha/answer", "POST");
        assert_eq!(wrong.body["ok"], false);
        assert!(wrong.body["reason"].as_str().is_some_and(|r| r.contains("Wrong captcha")), "{}", wrong.body);
        assert_eq!(wrong.body["captcha"], Value::Null);
        assert_eq!(waiting(s.clone()).await, (json!(false), Some(json!(false))), "used once: none waits");
        assert_eq!(site.asked(), ["/site/api/torrents", "/site/takelogin.php"]);
        let none = send_json(&s, "POST", "/dredgr/v1/indexers/3/captcha/answer", answer(&second, "XK7P2")).await;
        assert_problem(&doc, &none, StatusCode::CONFLICT, "no captcha waiting");
        assert!(none.body["detail"].as_str().is_some_and(|d| d.contains("No captcha waits")), "{}", none.body);

        let third = ask(&s, "POST", "/dredgr/v1/indexers/3/captcha", Some("k/y+1")).await.body["captcha"]["id"].clone();
        site.asked();
        let right = send_json(&s, "POST", "/dredgr/v1/indexers/3/captcha/answer", answer(&third, "XK7P2")).await;
        check(&right, "/indexers/{id}/captcha/answer", "POST");
        assert_eq!(
            (right.body["ok"].as_bool(), right.body["releases"].as_u64(), &right.body["captcha"]),
            (Some(true), Some(1), &Value::Null),
            "{}",
            right.body
        );
        assert_eq!(
            site.asked(),
            ["/site/api/torrents", "/site/takelogin.php", "/site/index.php", "/site/api/torrents"]
        );
        assert_eq!(site.logins.load(SeqCst), 1);

        let req = hyper::Request::builder()
            .uri("/3/api?t=search&q=show&apikey=k%2Fy%2B1")
            .body(Full::new(Bytes::new()))
            .expect("request");
        let feed = serve(Arc::clone(&s), req).await;
        assert_eq!(feed.status(), StatusCode::OK);
        let feed = feed.into_body().collect().await.expect("body").to_bytes();
        assert!(String::from_utf8_lossy(&feed).contains("Some.Show.S01E01.1080p"));
        assert_eq!(site.asked(), ["/site/api/torrents?q=show"]);
        assert_eq!(ask(&s, "GET", "/dredgr/v1/indexers/3/captcha", Some("k/y+1")).await.body["captcha"], Value::Null);

        for (id, status) in [
            (2, StatusCode::BAD_REQUEST),
            (7, StatusCode::BAD_REQUEST),
            (1, StatusCode::BAD_REQUEST),
            (99, StatusCode::NOT_FOUND),
        ] {
            for method in ["GET", "POST"] {
                assert_problem(
                    &doc,
                    &ask(&s, method, &format!("/dredgr/v1/indexers/{id}/captcha"), Some("k/y+1")).await,
                    status,
                    &format!("{method} indexer {id}"),
                );
            }
        }
    }

    /// Known secrets and the forms a line could carry them in: as written, and URL-encoded (a
    /// space as `+` or `%20`, hex in either case).
    fn leak_forms(value: &str) -> Vec<String> {
        let mut plus = String::new();
        for b in value.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => plus.push(char::from(b)),
                b' ' => plus.push('+'),
                _ => plus.push_str(&format!("%{b:02X}")),
            }
        }
        let space = plus.replace('+', "%20");
        let mut out = Vec::new();
        for v in [value.to_string(), plus.clone(), space.clone(), plus.to_lowercase(), space.to_lowercase()] {
            if !out.contains(&v) {
                out.push(v);
            }
        }
        out
    }

    /// Whether `line` holds `value` as the log must not: anywhere for a value of
    /// [`crate::log::hide::WHOLE_MIN`] bytes or more, standing alone (no letter, digit or
    /// non-ASCII byte right before or after) for a shorter one.
    fn leaks(line: &str, value: &str) -> bool {
        if value.len() >= crate::log::hide::WHOLE_MIN {
            return line.contains(value);
        }
        let word = |c: u8| c.is_ascii_alphanumeric() || c >= 0x80;
        let b = line.as_bytes();
        line.match_indices(value)
            .any(|(i, _)| (i == 0 || !word(b[i - 1])) && !b.get(i + value.len()).is_some_and(|&c| word(c)))
    }

    /// With the log at `debug`, an indexer on a login site (a short user name, a password that
    /// URL encoding changes, a session cookie, download links carrying a passkey nobody
    /// configured) is added, tested, searched and grabbed from while its login is refused and
    /// then works, an app refuses dredgr's sync (an address carrying a user and password is
    /// refused when saved, its values logged nowhere), a
    /// proxy with credentials fails a test and a search, and a webhook with a token in its path
    /// and credentials fails: every site, app, proxy and webhook echoes the secrets it was sent
    /// in its errors, and no line written shows any of them in any form.
    #[tokio::test]
    async fn no_secret_reaches_the_log() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        const USER: &str = "u7";
        const PASSWORD: &str = "Pw3 Xq+Rz/vK8n";
        const SITE_PASSKEY: &str = "sk9f3QwLeakPasskey7Z";
        const SESSION: &str = "ss5Kq2LeakSession8Wd";
        const REFUSED_COOKIE: &str = "rf7Hq4LeakRefusedCk";
        const APP_KEY: &str = "ak4Rt9LeakAppKey2Mx";
        const APP_USER: &str = "a8";
        const APP_PASS: &str = "ap6 Lk+Vz/LeakUrlPw";
        const DREDGR_KEY: &str = "k/y+1";
        const PROXY_USER: &str = "q9";
        const PROXY_PASS: &str = "pp2 Hy+Ux/LeakProxy";
        const HOOK_USER: &str = "h5";
        const HOOK_PASS: &str = "hp8 Jw+Tc/LeakHook";
        const HOOK_TOKEN: &str = "Tk3LeakHookToken9Qw2Ze7R";
        const UNREACHED_TOKEN: &str = "Uh6LeakUnreachedTokenP4x";
        let proxy_basic = crate::proxy::base64(format!("{PROXY_USER}:{PROXY_PASS}").as_bytes());
        let hook_basic = crate::proxy::base64(format!("{HOOK_USER}:{HOOK_PASS}").as_bytes());

        let fx = Stored::empty_with("no-secret-in-log", |s| {
            s.limits = crate::transport::Limits {
                spacing: Duration::from_millis(5),
                tracker_spacing: false,
                ..Default::default()
            }
        })
        .await;
        let s = &fx.state;
        crate::log::hide::keep("api key", [DREDGR_KEY]);
        crate::log::set_level(crate::log::Level::Debug);
        let capture = crate::log::Capture::start();

        let refuse = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&refuse);
        let site = crate::transport::tests::server(move |head, body| {
            let target = head.split(' ').nth(1).unwrap_or("").trim_start_matches('/').to_string();
            let cookie = head.lines().find(|l| l.to_ascii_lowercase().starts_with("cookie:")).unwrap_or("").to_string();
            let session = cookie.contains(&format!("sid={SESSION}"));
            let html = |status: u16, b: String| {
                (status, vec![("Content-Type".to_string(), "text/html".to_string())], b.into_bytes(), Duration::ZERO)
            };
            let logout = "<a href=\"logout.php\">Logout</a>";
            match target.split('?').next().unwrap_or("") {
                "takelogin.php" if r.load(SeqCst) => {
                    let form = String::from_utf8_lossy(body);
                    let mut a = html(
                        200,
                        format!("<html><body><div class=\"error\">Wrong password {PASSWORD} for {USER}; you sent {form}</div></body></html>"),
                    );
                    a.1.push(("Set-Cookie".into(), format!("sid={REFUSED_COOKIE}; path=/")));
                    a
                }
                "takelogin.php" => (
                    302,
                    vec![
                        ("Location".into(), "index.php".into()),
                        ("Set-Cookie".into(), format!("sid={SESSION}; path=/")),
                    ],
                    Vec::new(),
                    Duration::ZERO,
                ),
                "index.php" if session => html(200, format!("<html><body>{logout}</body></html>")),
                "browse.php" if session => html(
                    200,
                    format!(
                        "<html><body>{logout}<table id=\"torrents\"><tbody>\
<tr class=\"torrent\"><td><a href=\"browse.php?cat=1\">Movies</a></td><td><a href=\"details.php?id=7\" title=\"Row One 2024 1080p\">Row One</a></td>\
<td><a href=\"download.php?id=7&amp;passkey={SITE_PASSKEY}\">DL</a></td><td class=\"files\">3</td><td class=\"added\"><span title=\"2024-05-06 07:08:09\">x</span></td>\
<td class=\"size\">1.5 GB</td><td class=\"snatched\">4</td><td class=\"seeders\">5</td><td class=\"leechers\">6</td></tr></tbody></table></body></html>"
                    ),
                ),
                "download.php" if session && target.contains("id=7&") => (
                    200,
                    vec![("Content-Type".into(), "application/x-bittorrent".into())],
                    b"d8:announce23:http://tracker.invalid/4:infod6:lengthi1e4:name4:file12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee".to_vec(),
                    Duration::ZERO,
                ),
                "download.php" if session && target.contains("id=8&") => {
                    html(500, format!("no torrent for passkey {SITE_PASSKEY}, user {USER} ({PASSWORD}), {cookie}"))
                }
                "download.php" if session => (
                    302,
                    vec![("Location".into(), format!("gone.php?returnto=download.php%3Fid%3D9%26passkey%3D{SITE_PASSKEY}"))],
                    Vec::new(),
                    Duration::ZERO,
                ),
                "gone.php" => html(404, format!("<html><body>{logout} gone: {target} for {USER}</body></html>")),
                "login.php" => html(200, "<html><body><form action=\"takelogin.php\" method=\"post\"></form></body></html>".into()),
                _ => (302, vec![("Location".into(), "login.php".into())], Vec::new(), Duration::ZERO),
            }
        })
        .await;
        let indexer = |name: &str, base: &str, tags: Value| json!({ "name": name, "kind": "definition", "definition": "dredgrbenchlogin", "baseUrl": base, "tags": tags, "settings": [{ "name": "username", "value": USER }, { "name": "password", "value": PASSWORD }] });
        let feed = |id: u64, q: &str| {
            let req = Request::builder()
                .uri(format!("/{id}/api?t=search&q={q}&apikey=k/y%2B1"))
                .header("host", "localhost:9696")
                .body(Full::new(Bytes::new()))
                .expect("request");
            serve(Arc::clone(s), req)
        };
        let grab = |id: u64, link: String| {
            let token = s.links.seal(u32::try_from(id).expect("u32"), "", &link);
            let req = Request::builder()
                .uri(format!("/{id}/download?link={token}&file=Row+One"))
                .header("user-agent", "Sonarr/4.0.9.2244")
                .body(Full::new(Bytes::new()))
                .expect("request");
            serve(Arc::clone(s), req)
        };

        let hook_got = Arc::new(std::sync::Mutex::new(0usize));
        let g = Arc::clone(&hook_got);
        let hook_site = crate::transport::tests::server(move |head, _| {
            *g.lock().expect("hook") += 1;
            let auth = head.lines().find(|l| l.to_ascii_lowercase().starts_with("authorization:")).unwrap_or("");
            let target = head.split(' ').nth(1).unwrap_or("");
            let body = format!("refused {target} with {auth} ({HOOK_USER}:{HOOK_PASS})");
            (500, Vec::new(), body.into_bytes(), Duration::ZERO)
        })
        .await;
        let hook = json!({ "name": "leakhook", "url": format!("{hook_site}hooks/{HOOK_TOKEN}/post"), "username": HOOK_USER, "password": HOOK_PASS, "onGrab": true });
        let refused = send_json(s, "POST", "/dredgr/v1/webhooks", hook.clone()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
        let saved = send_json(s, "POST", "/dredgr/v1/webhooks?forceSave=true", hook).await;
        assert_eq!(saved.status, StatusCode::CREATED, "{}", saved.body);
        let unreached = json!({ "name": "leakunreached", "url": format!("http://127.0.0.1:{}/hooks/{UNREACHED_TOKEN}/post", crate::REFUSING_PORT), "username": HOOK_USER, "password": HOOK_PASS, "onGrab": true });
        let saved = send_json(s, "POST", "/dredgr/v1/webhooks?forceSave=true", unreached).await;
        assert_eq!(saved.status, StatusCode::CREATED, "{}", saved.body);

        let refused = send_json(s, "POST", "/dredgr/v1/indexers", indexer("leakcheck", &site, json!([]))).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "the login refused: {}", refused.body);
        let made =
            send_json(s, "POST", "/dredgr/v1/indexers?forceSave=true", indexer("leakcheck", &site, json!([]))).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let id = made.body["id"].as_u64().expect("id");
        assert_ne!(feed(id, "Row").await.status(), StatusCode::OK, "the login refused");
        let tested = ask(s, "POST", &format!("/dredgr/v1/indexers/{id}/test"), Some(DREDGR_KEY)).await;
        assert_eq!((tested.status, &tested.body["ok"]), (StatusCode::OK, &json!(false)), "{}", tested.body);

        refuse.store(false, SeqCst);
        let tested = ask(s, "POST", &format!("/dredgr/v1/indexers/{id}/test"), Some(DREDGR_KEY)).await;
        assert_eq!((tested.status, &tested.body["ok"]), (StatusCode::OK, &json!(true)), "{}", tested.body);
        let found = feed(id, "Row").await;
        assert_eq!(found.status(), StatusCode::OK);
        let found =
            String::from_utf8(found.into_body().collect().await.expect("body").to_bytes().to_vec()).expect("UTF-8");
        assert!(found.contains("Row One 2024 1080p"), "{found}");
        let grabbed = grab(id, format!("{site}download.php?id=7&passkey={SITE_PASSKEY}")).await;
        assert_eq!(grabbed.status(), StatusCode::OK);
        for n in [8, 9] {
            let failed = grab(id, format!("{site}download.php?id={n}&passkey={SITE_PASSKEY}")).await;
            assert_ne!(failed.status(), StatusCode::OK, "grab {n}");
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.3:0").await.expect("bind");
        let proxy_port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(n @ 1..) => buf.extend_from_slice(&chunk[..n]),
                            _ => return,
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).to_string();
                    let auth = head
                        .lines()
                        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("proxy-authorization")))
                        .map_or("", |(_, v)| v.trim());
                    let why = format!("Refused {PROXY_USER}:{PROXY_PASS} {auth}");
                    let answer = format!(
                        "HTTP/1.1 502 {why}\r\ncontent-type: text/plain\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{why}",
                        why.len()
                    );
                    let _ = sock.write_all(answer.as_bytes()).await;
                });
            }
        });
        let tag = send_json(s, "POST", "/dredgr/v1/tags", json!({ "label": "leakvpn" })).await.body["id"].clone();
        let proxy = json!({ "name": "leakproxy", "kind": "http", "host": "127.0.0.3", "port": proxy_port, "username": PROXY_USER, "password": PROXY_PASS, "tags": [tag] });
        let saved = send_json(s, "POST", "/dredgr/v1/proxies?forceSave=true", proxy).await;
        assert_eq!(saved.status, StatusCode::CREATED, "{}", saved.body);
        let proxy_id = saved.body["id"].as_u64().expect("id");
        let behind = send_json(
            s,
            "POST",
            "/dredgr/v1/indexers?forceSave=true",
            indexer("leakproxied", &site.replace("http://", "https://"), json!([tag])),
        )
        .await;
        assert_eq!(behind.status, StatusCode::CREATED, "{}", behind.body);
        let behind = behind.body["id"].as_u64().expect("id");
        let tested = ask(s, "POST", &format!("/dredgr/v1/proxies/{proxy_id}/test"), Some(DREDGR_KEY)).await;
        assert_eq!((tested.status, &tested.body["ok"]), (StatusCode::OK, &json!(false)), "{}", tested.body);
        assert_ne!(feed(behind, "Row").await.status(), StatusCode::OK, "the proxy fails");

        let app_site = crate::transport::tests::server(move |head, body| {
            let target = head.split(' ').nth(1).unwrap_or("").to_string();
            let key = head
                .lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("x-api-key")))
                .map_or("", |(_, v)| v.trim())
                .to_string();
            let entry: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let entry_key = entry["fields"]
                .as_array()
                .and_then(|f| f.iter().find(|f| f["name"] == "apiKey"))
                .and_then(|f| f["value"].as_str())
                .unwrap_or_default()
                .to_string();
            let headers = vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("X-Application-Version".to_string(), "4.0.9.2244".to_string()),
            ];
            let field = |name: &str, value: Value| json!({ "name": name, "value": value, "label": name });
            let schema = |protocol: &str, implementation: &str| {
                json!({ "configContract": format!("{implementation}Settings"), "enableAutomaticSearch": true, "enableInteractiveSearch": true, "enableRss": true, "id": 0, "implementation": implementation, "implementationName": implementation, "name": "", "priority": 25, "protocol": protocol, "supportsRss": true, "supportsSearch": true, "tags": [],
                    "fields": [field("baseUrl", json!("")), field("apiPath", json!("/api")), field("apiKey", Value::Null), field("categories", json!([5030, 5040])), field("animeCategories", json!([])), field("animeStandardFormatSearch", json!(false)), field("additionalParameters", Value::Null), field("minimumSeeders", json!(1)), field("seedCriteria.seedRatio", Value::Null), field("seedCriteria.seedTime", Value::Null), field("seedCriteria.seasonPackSeedTime", Value::Null)] })
            };
            let refusal = json!([{ "propertyName": "", "errorMessage": format!("Unable to connect with key {key}: the indexer refused key {entry_key}"), "isWarning": false }]);
            let method = head.split(' ').next().unwrap_or("");
            let (status, answer) = match (method, target.split('?').next().unwrap_or("")) {
                ("GET", "/api/v3/indexer/schema") => {
                    (200, json!([schema("usenet", "Newznab"), schema("torrent", "Torznab")]))
                }
                ("GET", "/api/v3/indexer") => (200, json!([])),
                ("POST" | "PUT", p) if p.starts_with("/api/v3/indexer") => (400, refusal),
                _ => (404, json!({ "message": format!("NotFound with key {key}") })),
            };
            (status, headers, answer.to_string().into_bytes(), Duration::ZERO)
        })
        .await;
        let with_user = app_site
            .trim_end_matches('/')
            .replace("http://", &format!("http://{APP_USER}:{}@", leak_forms(APP_PASS)[2]));
        let app = |url: &str| json!({ "name": "leakapp", "kind": "sonarr", "baseUrl": url, "apiKey": APP_KEY, "dredgrUrl": "http://127.0.0.1:9696" });
        let refused = send_json(s, "POST", "/dredgr/v1/apps?forceSave=true", app(&with_user)).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "a user and password in the address: {}", refused.body);
        let app = app(app_site.trim_end_matches('/'));
        let refused = send_json(s, "POST", "/dredgr/v1/apps", app.clone()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "the app's test fails: {}", refused.body);
        let saved = send_json(s, "POST", "/dredgr/v1/apps?forceSave=true", app).await;
        assert_eq!(saved.status, StatusCode::CREATED, "{}", saved.body);
        let app_id = saved.body["id"].as_u64().expect("id");
        let synced = send_json(s, "POST", &format!("/dredgr/v1/apps/{app_id}/sync"), json!(null)).await;
        assert!(!synced.status.is_server_error(), "{}", synced.body);
        let tested = send_json(s, "POST", &format!("/dredgr/v1/apps/{app_id}/test"), json!(null)).await;
        assert_eq!(tested.status, StatusCode::OK, "{}", tested.body);

        for _ in 0..500 {
            if capture.lines().iter().any(|l| l.contains("leakunreached") && l.contains("not sent")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let lines = capture.lines();
        drop(capture);
        let mine = |l: &&String| ["leak", "app 1"].iter().any(|n| l.contains(n));
        let seen = |what: &str, all: &[&str]| {
            assert!(
                lines.iter().any(|l| all.iter().all(|w| l.contains(w))),
                "no line of {what} ({all:?}) among:\n{}",
                lines.iter().filter(mine).cloned().collect::<String>()
            );
        };
        seen("the add's failed test", &["leakcheck", "not added", "test failed"]);
        seen("the failed test", &["leakcheck", "tested through the API: does not work"]);
        seen("the failed search", &["leakcheck", "search failed"]);
        seen("the search's debug line", &["leakcheck", "q=Row", "release(s)"]);
        seen("the failed login", &["leakcheck", "search failed: login failed"]);
        seen("the failed grab", &["leakcheck", "grab failed"]);
        seen("the proxy's failed test", &["leakproxy", "tested through the API"]);
        seen("the search through the proxy", &["leakproxied", "search failed"]);
        seen("the app's failed test", &["leakapp", "test failed"]);
        seen("the app's failed sync", &[&format!("app {app_id}: indexer {id}: Not added")]);
        seen("the webhook's failed test", &["leakhook", "test failed"]);
        seen("the webhook's failed grab event", &["leakhook", "not sent"]);
        seen("the unreached webhook's grab event", &["leakunreached", "not sent"]);
        assert!(*hook_got.lock().expect("hook") >= 2, "the webhook was sent its test and the grab");

        let mut secrets: Vec<(&str, String)> = Vec::new();
        for (what, value) in [
            ("user name", USER),
            ("password", PASSWORD),
            ("site passkey", SITE_PASSKEY),
            ("session cookie", SESSION),
            ("refused login's cookie", REFUSED_COOKIE),
            ("app key", APP_KEY),
            ("app URL user", APP_USER),
            ("app URL password", APP_PASS),
            ("dredgr's key", DREDGR_KEY),
            ("proxy user", PROXY_USER),
            ("proxy password", PROXY_PASS),
            ("webhook user", HOOK_USER),
            ("webhook password", HOOK_PASS),
            ("webhook token", HOOK_TOKEN),
            ("unreached webhook's token", UNREACHED_TOKEN),
        ] {
            secrets.extend(leak_forms(value).into_iter().map(|v| (what, v)));
        }
        secrets.push(("proxy Basic", proxy_basic));
        secrets.push(("webhook Basic", hook_basic));
        let found: Vec<String> = lines
            .iter()
            .flat_map(|l| {
                secrets.iter().filter(|(_, v)| leaks(l, v)).map(move |(what, v)| format!("{what} ({v}) in: {l}"))
            })
            .collect();
        assert!(found.is_empty(), "secrets in the log:\n{}", found.join(""));
        fx.done().await;
    }
}
