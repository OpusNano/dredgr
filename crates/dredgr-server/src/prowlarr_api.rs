//! Prowlarr's own REST API, its main read routes (FEATURES: status, health, indexers, stats,
//! search, app profiles), so that tools reading Prowlarr's API (dashboards such as Homarr and Homepage, mobile
//! apps) work with dredgr: `/api` and the routes under `/api/v1` in Prowlarr's shapes, from the
//! same data as dredgr's own API (`crate::native`). The feed (`/api/v1/indexer/{id}/newznab`)
//! is not here: it is on the search path (`crate::api`).
//!
//! As Prowlarr: the API key in the `X-Api-Key` header or the `apikey` query parameter, asked
//! before anything else, a 401 with an empty body without it (never a login's cookie or the local
//! rule: those open only the GUI's API); JSON in camelCase, values dredgr does not
//! have left out as Prowlarr leaves out its nulls. A route of Prowlarr's that dredgr does not
//! serve (its providers' editing, out of scope) is a JSON 404 naming those it does.

use std::sync::Arc;

use hyper::header::{ALLOW, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use serde::Serialize;
use serde_json::json;

use crate::api::{Answer, Reply, State};

pub(crate) mod backups;
mod indexers;
mod profiles;
mod search;
mod stats;

/// The routes served under `/api`, after it, as (method, path); `{id}` takes one segment.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", ""),
    ("GET", "/v1/system/status"),
    ("GET", "/v1/indexer"),
    ("GET", "/v1/indexerstatus"),
    ("POST", "/v1/indexer/testall"),
    ("GET", "/v1/appprofile"),
    ("GET", "/v1/appprofile/{id}"),
    ("GET", "/v1/health"),
    ("GET", "/v1/indexerstats"),
    ("GET", "/v1/search"),
    ("POST", "/v1/search"),
    ("GET", "/v1/system/backup"),
    ("DELETE", "/v1/system/backup/{id}"),
    ("POST", "/v1/system/backup/restore/{id}"),
];

/// Whether `route` is `pattern` (ASCII case aside), and the segment its `{id}` takes.
fn fits<'a>(pattern: &str, route: &'a str) -> Option<Option<&'a str>> {
    let (mut p, mut r) = (pattern.split('/'), route.split('/'));
    let mut id = None;
    loop {
        match (p.next(), r.next()) {
            (None, None) => return Some(id),
            (Some("{id}"), Some(seg)) if !seg.is_empty() => id = Some(seg),
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => {}
            _ => return None,
        }
    }
}

/// Answer a request whose path, after the URL base, is `/api` or starts with `/api/`.
pub(crate) async fn handle<B>(state: Arc<State>, req: Request<B>, path: &str) -> Answer {
    let p = crate::api::params(req.uri().query());
    if !crate::api::key_given(&state, &p, req.headers()) {
        let mut r = Response::new(Reply::whole(""));
        *r.status_mut() = StatusCode::UNAUTHORIZED;
        return r;
    }
    let route = path.strip_prefix("/api").unwrap_or(path).trim_end_matches('/');
    let found: Vec<(&str, &str, Option<&str>)> =
        ROUTES.iter().filter_map(|(m, r)| fits(r, route).map(|id| (*m, *r, id))).collect();
    let at: Vec<&str> = found.iter().map(|f| f.0).collect();
    if at.is_empty() {
        let served: Vec<String> = ROUTES.iter().map(|(m, r)| format!("{m} /api{r}")).collect();
        let message = format!(
            "dredgr does not serve /api{route}. Of Prowlarr's API it serves {}; its own API is under {}/dredgr/v1 (openapi.json lists it).",
            served.join(", "),
            state.url_base
        );
        return reply(StatusCode::NOT_FOUND, &json!({ "message": message }));
    }
    // HEAD is GET without the body, which hyper leaves out of the answer.
    let method = if req.method() == Method::HEAD { Method::GET } else { req.method().clone() };
    if !at.contains(&method.as_str()) {
        let allow = at.join(", ");
        let mut r = reply(
            StatusCode::METHOD_NOT_ALLOWED,
            &json!({ "message": format!("/api{route} answers {allow}, not {}: dredgr does not serve Prowlarr's editing routes; its own API is under {}/dredgr/v1 (openapi.json lists it).", req.method(), state.url_base) }),
        );
        if let Ok(v) = HeaderValue::from_str(&allow) {
            r.headers_mut().insert(ALLOW, v);
        }
        return r;
    }
    let gzip = crate::gui::accepts_gzip(req.headers());
    let (pattern, id) =
        found.iter().find(|f| f.0 == method.as_str()).map(|f| (f.1, f.2.unwrap_or_default())).unwrap_or_default();
    let answer = match pattern {
        "" => reply(StatusCode::OK, &json!({ "current": "v1", "deprecated": [] })),
        "/v1/system/status" => reply(StatusCode::OK, &system_status(&state)),
        "/v1/indexer" => reply(StatusCode::OK, &indexers::list(&state).await),
        "/v1/indexerstatus" => reply(StatusCode::OK, &indexers::statuses(&state)),
        "/v1/indexer/testall" => match indexers::test_all(Arc::clone(&state)).await {
            // As Prowlarr: 400 when one did not pass, with every result.
            Ok((results, all_ok)) => reply(if all_ok { StatusCode::OK } else { StatusCode::BAD_REQUEST }, &results),
            Err(p) => reply(
                StatusCode::from_u16(p.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                &json!({ "message": p.detail }),
            ),
        },
        "/v1/health" => match stats::health(&state).await {
            Ok(issues) => reply(StatusCode::OK, &issues),
            Err(p) => reply(
                StatusCode::from_u16(p.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                &json!({ "message": p.detail }),
            ),
        },
        "/v1/indexerstats" => match stats::indexer_stats(&state, req.uri().query()).await {
            Ok(s) => reply(StatusCode::OK, &s),
            Err((status, body)) => {
                reply(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), &body)
            }
        },
        "/v1/search" if method == Method::POST => reply(StatusCode::INTERNAL_SERVER_ERROR, &search::grab_refused()),
        "/v1/search" => match search::search(&state, req.uri().query(), req.headers()).await {
            Ok(releases) => written(StatusCode::OK, releases),
            Err((status, body)) => {
                reply(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), &body)
            }
        },
        "/v1/appprofile" => profiles::list(&state).await,
        "/v1/appprofile/{id}" => profiles::one(&state, id).await,
        "/v1/system/backup" => backups::list(&state).await,
        "/v1/system/backup/{id}" => backups::delete(&state, id).await,
        "/v1/system/backup/restore/{id}" => return backups::restore(state, id).await,
        _ => unreachable!("every route of ROUTES is answered"),
    };
    crate::native::compressed(answer, gzip).await
}

/// `value` as a JSON answer.
fn reply(status: StatusCode, value: &impl Serialize) -> Answer {
    written(status, serde_json::to_vec(value).unwrap_or_default())
}

/// JSON already written.
fn empty(status: StatusCode) -> Answer {
    let mut r = Response::new(Reply::whole(""));
    *r.status_mut() = status;
    r
}

fn written(status: StatusCode, json: Vec<u8>) -> Answer {
    let mut r = Response::new(Reply::whole(json));
    *r.status_mut() = status;
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

/// Prowlarr's SystemResource with dredgr's values: what runs, where and since when. The values
/// that name the program are dredgr's own (`verify/EXPLAINED.toml`: `prowlarr-api-system-status`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SystemResource {
    app_name: &'static str,
    instance_name: &'static str,
    version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    build_time: Option<crate::openapi::DateTime>,
    is_debug: bool,
    is_production: bool,
    is_admin: bool,
    is_user_interactive: bool,
    startup_path: String,
    app_data: String,
    os_name: String,
    os_version: String,
    is_net_core: bool,
    is_linux: bool,
    is_osx: bool,
    is_windows: bool,
    is_docker: bool,
    is_containerized: bool,
    mode: &'static str,
    branch: &'static str,
    database_type: &'static str,
    database_version: &'static str,
    authentication: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    migration_version: Option<usize>,
    url_base: String,
    runtime_version: &'static str,
    runtime_name: &'static str,
    start_time: crate::openapi::DateTime,
    package_update_mechanism: &'static str,
}

fn system_status(state: &State) -> SystemResource {
    let exe = std::env::current_exe().ok();
    let (os_name, os_version) = os_release();
    let debug = cfg!(debug_assertions);
    let docker = std::path::Path::new("/.dockerenv").exists();
    let binary_written = exe.as_ref().and_then(|e| std::fs::metadata(e).and_then(|m| m.modified()).ok());
    SystemResource {
        app_name: "dredgr",
        instance_name: "dredgr",
        version: env!("CARGO_PKG_VERSION"),
        build_time: binary_written.map(crate::openapi::DateTime),
        is_debug: debug,
        is_production: !debug,
        is_admin: false,
        is_user_interactive: std::io::IsTerminal::is_terminal(&std::io::stdin()),
        startup_path: exe.as_ref().and_then(|e| e.parent()).map(|d| d.display().to_string()).unwrap_or_default(),
        app_data: state.system.data_dir.display().to_string(),
        os_name,
        os_version,
        is_net_core: false,
        is_linux: cfg!(target_os = "linux"),
        is_osx: cfg!(target_os = "macos"),
        is_windows: cfg!(target_os = "windows"),
        is_docker: docker,
        is_containerized: docker || std::path::Path::new("/run/.containerenv").exists(),
        mode: "console",
        branch: "main",
        database_type: "sqLite",
        database_version: rusqlite::version(),
        authentication: state.system.settings.lock().expect("settings lock").values.authentication_method.word(),
        migration_version: state.system.store.is_some().then_some(crate::store::MIGRATIONS.len()),
        url_base: state.url_base.clone(),
        runtime_version: env!("DREDGR_RUSTC_VERSION"),
        runtime_name: "rust",
        start_time: crate::openapi::DateTime(state.system.started),
        package_update_mechanism: "external",
    }
}

/// The distribution's id and version from `/etc/os-release` (`ubuntu`, `26.04`), as Prowlarr
/// names them; elsewhere the operating system's name, its version left empty.
fn os_release() -> (String, String) {
    let text = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_string())
    };
    match field("ID") {
        Some(id) if !id.is_empty() => (id, field("VERSION_ID").unwrap_or_default()),
        _ => (std::env::consts::OS.into(), String::new()),
    }
}
