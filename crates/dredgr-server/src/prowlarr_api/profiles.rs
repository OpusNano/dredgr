//! Prowlarr's app profiles, read only: dredgr's sync profiles (`/dredgr/v1/syncprofiles`) at
//! `GET /api/v1/appprofile` and `GET /api/v1/appprofile/{id}`, with the ids an indexer's
//! `appProfileId` names, in the shapes recorded (`verify/golden/<prowlarr>/api/api.json`).
//! Clients that sync from Prowlarr read them after `/api/v1/indexer` for each indexer's search
//! switches and minimum seeders.

use hyper::StatusCode;
use serde::Serialize;
use serde_json::json;

use crate::api::{Answer, State};
use crate::store::apps::{self as stored, SyncProfile};

/// Prowlarr's AppProfileResource.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppProfileResource {
    id: u32,
    name: String,
    enable_rss: bool,
    enable_automatic_search: bool,
    enable_interactive_search: bool,
    minimum_seeders: u32,
}

impl From<SyncProfile> for AppProfileResource {
    fn from(p: SyncProfile) -> AppProfileResource {
        AppProfileResource {
            id: p.id,
            name: p.name,
            enable_rss: p.profile.rss,
            enable_automatic_search: p.profile.automatic,
            enable_interactive_search: p.profile.interactive,
            minimum_seeders: p.profile.minimum_seeders,
        }
    }
}

/// `GET /api/v1/appprofile`: every profile, by id.
pub(super) async fn list(state: &State) -> Answer {
    match read(state, |c| stored::profiles(c)).await {
        Ok(all) => super::reply(StatusCode::OK, &all.into_iter().map(AppProfileResource::from).collect::<Vec<_>>()),
        Err(a) => *a,
    }
}

/// `GET /api/v1/appprofile/{id}`: an id that is not a number 404 with no body, as Prowlarr's
/// routes that take an `int`; one no profile has 404 with Prowlarr's message.
pub(super) async fn one(state: &State, id: &str) -> Answer {
    let Ok(id) = id.parse::<i32>() else { return super::empty(StatusCode::NOT_FOUND) };
    let found = match u32::try_from(id) {
        Ok(n) => read(state, move |c| stored::profile(c, n)).await,
        Err(_) => Ok(None),
    };
    match found {
        Ok(Some(p)) => super::reply(StatusCode::OK, &AppProfileResource::from(p)),
        Ok(None) => super::reply(
            StatusCode::NOT_FOUND,
            &json!({ "message": format!("AppSyncProfile with ID {id} does not exist"), "description": "No sync profile has this id; GET /api/v1/appprofile lists them." }),
        ),
        Err(a) => *a,
    }
}

async fn read<T: Send + 'static>(
    state: &State,
    work: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, Box<Answer>> {
    let store = match &state.system.store {
        Some(s) if s.running() => s.clone(),
        _ => {
            return Err(Box::new(super::reply(
                StatusCode::SERVICE_UNAVAILABLE,
                &json!({ "message": "The store has stopped: the sync profiles cannot be read. dredgr's log says why; restart dredgr." }),
            )));
        }
    };
    store.call(work).await.map_err(|e| {
        crate::log!(Error, "reading the sync profiles: {e}");
        Box::new(super::reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({ "message": "The store could not read the sync profiles; dredgr's log says why." }),
        ))
    })
}
