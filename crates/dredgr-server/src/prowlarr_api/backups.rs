//! Prowlarr's System, Backup routes over the backups' folder dredgr's schedule
//! writes (`crate::backup::scheduled`): the list (`GET /api/v1/system/backup`), a backup's file
//! at the `path` the list gives (`/backup/scheduled/{name}`, outside `/api`), its delete and the
//! restore of a listed one, in the shapes recorded (`verify/golden/<prowlarr>/api/backups.json`).
//! Every backup is `scheduled`: dredgr keeps those made on request in the same folder. A
//! backup's id is a hash of its name (Prowlarr's are too, stable across lists); the upload
//! restore is not served (a multipart form): `POST /dredgr/v1/restore` takes the archive.

use std::sync::Arc;

use hyper::header::{CONTENT_TYPE, HeaderValue};
use hyper::{Response, StatusCode};
use serde::Serialize;
use serde_json::json;

use crate::api::{Answer, Reply, State};
use crate::native::Body as _;
use crate::native::backup::{ScheduledBackup, listed};

/// Prowlarr's BackupResource.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackupResource {
    id: i32,
    name: String,
    path: String,
    #[serde(rename = "type")]
    kind: &'static str,
    size: u64,
    time: crate::openapi::DateTime,
}

/// Where Prowlarr's file route serves a backup, after the URL base.
pub(crate) const FILES: &str = "/backup/scheduled/";

/// A backup's id: its name's FNV-1a hash, 31 bits (a positive `int`, as Prowlarr's).
fn id_of(name: &str) -> i32 {
    let h = name.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    (h & 0x7fff_ffff) as i32
}

fn resource(b: ScheduledBackup) -> BackupResource {
    BackupResource {
        id: id_of(&b.name),
        path: format!("{FILES}{}", b.name),
        name: b.name,
        kind: "scheduled",
        size: b.size,
        time: b.made,
    }
}

fn problem(p: crate::native::Problem) -> Answer {
    super::reply(
        StatusCode::from_u16(p.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        &json!({ "message": p.detail }),
    )
}

fn empty(status: StatusCode) -> Answer {
    let mut r = Response::new(Reply::whole(""));
    *r.status_mut() = status;
    r
}

pub(super) async fn list(state: &State) -> Answer {
    match listed(state).await {
        Ok(all) => super::reply(StatusCode::OK, &all.into_iter().map(resource).collect::<Vec<_>>()),
        Err(p) => problem(p),
    }
}

/// The listed backup of the id in the path: Err the answer when there is none (as recorded: an
/// id that is not a number 404 with no body, an unknown one 404 `NotFound`).
async fn named(state: &State, id: &str) -> Result<String, Box<Answer>> {
    let Ok(id) = id.parse::<i32>() else { return Err(Box::new(empty(StatusCode::NOT_FOUND))) };
    let all = listed(state).await.map_err(|p| Box::new(problem(p)))?;
    all.into_iter()
        .find(|b| id_of(&b.name) == id)
        .map(|b| b.name)
        .ok_or_else(|| Box::new(super::reply(StatusCode::NOT_FOUND, &json!({ "message": "NotFound" }))))
}

pub(super) async fn delete(state: &State, id: &str) -> Answer {
    let name = match named(state, id).await {
        Ok(n) => n,
        Err(a) => return *a,
    };
    match crate::native::backup::delete(state, &name).await {
        Ok(true) => super::reply(StatusCode::OK, &json!({})),
        Ok(false) => super::reply(StatusCode::NOT_FOUND, &json!({ "message": "NotFound" })),
        Err(p) => problem(p),
    }
}

/// A listed backup restored: `{"restartRequired": true}` as Prowlarr answers, and dredgr starts
/// again with it once that is sent (Prowlarr waits for its user to restart it).
pub(super) async fn restore(state: Arc<State>, id: &str) -> Answer {
    if id.eq_ignore_ascii_case("upload") {
        let message = format!(
            "dredgr does not take a backup as a form here: send the archive itself to POST {}/dredgr/v1/restore.",
            state.url_base
        );
        return super::reply(StatusCode::NOT_FOUND, &json!({ "message": message }));
    }
    if !state.system.store.as_ref().is_some_and(|s| s.running()) {
        return super::reply(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({ "message": "The store has stopped: nothing can be changed. dredgr's log says why; restart dredgr." }),
        );
    }
    let name = match named(&state, id).await {
        Ok(n) => n,
        Err(a) => return *a,
    };
    let body = match crate::native::backup::read_listed(&state, &name).await {
        Ok(Some(b)) => b,
        Ok(None) => return super::reply(StatusCode::NOT_FOUND, &json!({ "message": "NotFound" })),
        Err(p) => return problem(p),
    };
    match crate::native::backup::restore_bytes(Arc::clone(&state), body).await {
        Ok((_, sent)) => {
            let body = serde_json::to_vec(&json!({ "restartRequired": true })).unwrap_or_default();
            let mut r = Response::new(Reply::Signalling(Some(body.into()), sent));
            r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            r
        }
        Err(p) => problem(p),
    }
}

/// A backup's file at the path the list gives, with the API key as every `/api` route asks for
/// it (Prowlarr's local exemption is not dredgr's).
pub(crate) async fn file<B>(state: Arc<State>, req: hyper::Request<B>, name: &str) -> Answer {
    let p = crate::api::params(req.uri().query());
    if !crate::api::key_given(&state, &p, req.headers()) {
        return empty(StatusCode::UNAUTHORIZED);
    }
    match crate::native::backup::send_listed(&state, name).await {
        Ok(f) => f.into_answer(200),
        Err(p) => problem(p),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_are_stable_positive_hashes_of_the_name() {
        let a = super::id_of("dredgr_backup_v1.2.0_2026.11.29_10.00.00.zip");
        assert!(a > 0);
        assert_eq!(a, super::id_of("dredgr_backup_v1.2.0_2026.11.29_10.00.00.zip"));
        assert_ne!(a, super::id_of("dredgr_backup_v1.2.0_2026.11.29_10.00.01.zip"));
        let fnv1a_of_a = 0xe40c_292c_u32;
        assert_eq!(super::id_of("a"), i32::try_from(fnv1a_of_a & 0x7fff_ffff).unwrap());
    }
}
