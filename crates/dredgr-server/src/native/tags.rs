//! Tags in dredgr's own API: `/tags`, and the `tags` an indexer holds
//! (`indexers.rs`). Tags live in the store alone (`store::tags`): the request path does not read
//! them, and every change is one transaction of the store's writer, so a tag deleted while an
//! indexer is saved with it is refused on one side or the other, never lost between them.

use hyper::StatusCode;

use super::{Call, NoContent, Problem};
use crate::openapi::{api_input, api_object};
use crate::store::tags::TagError;

api_object! {
    /// A tag: a label that binds what holds it (an indexer, an app, a proxy, a webhook). Its id is
    /// given by dredgr and never given again.
    pub struct Tag {
        pub id: u32,
        /// Letters a to z, digits and `-`, in lower case; no two tags have the same.
        pub label: String,
        /// The indexers that hold it, by id.
        pub indexer_ids: Vec<u32>,
        /// The apps that hold it, by id (`/apps`): an app with tags gets only the indexers that
        /// share one of them.
        pub app_ids: Vec<u32>,
        /// The proxies that hold it, by id (`/proxies`): an indexer sharing a tag with proxies
        /// reaches its site through the one of lowest id.
        pub proxy_ids: Vec<u32>,
        /// The webhooks that hold it, by id (`/webhooks`): a webhook with tags is sent only the
        /// grabs of indexers that share one of them.
        pub webhook_ids: Vec<u32>,
    }
}

api_input! {
    /// A tag to add or rename.
    pub struct TagInput {
        /// Letters, digits and `-`; kept in lower case.
        pub label: String,
    }
}

fn tag_of(t: crate::store::tags::Tag) -> Tag {
    Tag {
        id: t.id,
        label: t.label,
        indexer_ids: t.indexers,
        app_ids: t.apps,
        proxy_ids: t.proxies,
        webhook_ids: t.webhooks,
    }
}

fn store_of(call: &Call) -> Result<crate::store::Store, Problem> {
    match &call.state.system.store {
        Some(s) if s.running() => Ok(s.clone()),
        _ => Err(Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The store has stopped: tags can be neither read nor changed. dredgr's log says why; restart dredgr.",
        )),
    }
}

fn failed(e: impl std::fmt::Display) -> Problem {
    crate::log!(Error, "tags in the store: {e}");
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The store refused the work; dredgr's log says why. Nothing was changed.",
    )
}

impl std::fmt::Display for TagError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TagError::Sqlite(e) => write!(f, "{e}"),
            TagError::Taken(id) => write!(f, "tag {id} has this label"),
            TagError::InUse { indexers, apps, proxies, webhooks } => write!(
                f,
                "indexers {indexers:?}, apps {apps:?}, proxies {proxies:?} and webhooks {webhooks:?} hold the tag"
            ),
        }
    }
}

/// The tag id the path names; 404 when it cannot be one.
fn id_of(call: &Call) -> Result<u32, Problem> {
    let raw = call.param("id");
    raw.parse::<u32>().ok().filter(|_| !raw.starts_with('+')).ok_or_else(|| missing(raw))
}

fn missing(raw: impl std::fmt::Display) -> Problem {
    Problem::new(StatusCode::NOT_FOUND, format!("No tag has the id {raw}."))
}

fn label_of(input: &TagInput) -> Result<String, Problem> {
    crate::store::tags::label(&input.label)
        .map_err(|why| Problem::new(StatusCode::BAD_REQUEST, format!("label: {why} (not {:?}).", input.label)))
}

enum Op {
    List,
    Get(u32),
    Add(String),
    Rename(u32, String),
    Delete(u32),
}

/// Run `op` on the store's writer. Its answer: the tags it found, made or deleted (none when the
/// tag is missing).
async fn run(call: &Call, op: Op) -> Result<Result<Vec<crate::store::tags::Tag>, TagError>, Problem> {
    use crate::store::tags;
    store_of(call)?
        .call(move |c| {
            Ok(match op {
                Op::List => tags::list(c).map_err(TagError::from),
                Op::Get(id) => tags::get(c, id).map(|t| t.into_iter().collect()).map_err(TagError::from),
                Op::Add(label) => tags::add(c, &label).map(|t| vec![t]).map_err(TagError::from),
                Op::Rename(id, label) => tags::rename(c, id, &label).map(|t| t.into_iter().collect()),
                Op::Delete(id) => {
                    tags::delete(c, id).map(|done| if done { vec![deleted_stand_in(id)] } else { Vec::new() })
                }
            })
        })
        .await
        .map_err(failed)
}

fn deleted_stand_in(id: u32) -> crate::store::tags::Tag {
    crate::store::tags::Tag {
        id,
        label: String::new(),
        indexers: Vec::new(),
        apps: Vec::new(),
        proxies: Vec::new(),
        webhooks: Vec::new(),
    }
}

/// The one tag `op` found or made; 404 when there is none, 409 or 500 when the store refused.
async fn one(call: &Call, id: u32, op: Op, label: &str) -> Result<Tag, Problem> {
    match run(call, op).await? {
        Ok(mut found) => found.pop().map(tag_of).ok_or_else(|| missing(id)),
        Err(TagError::Taken(other)) => Err(Problem::new(
            StatusCode::CONFLICT,
            format!("label: tag {other} has the label {:?}.", label.to_ascii_lowercase()),
        )),
        Err(TagError::InUse { indexers, apps, proxies, webhooks }) => {
            let list = |what: &str, ids: &[u32]| {
                (!ids.is_empty())
                    .then(|| format!("{what} {}", ids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")))
            };
            let held: Vec<String> = [
                list("indexer(s)", &indexers),
                list("app(s)", &apps),
                list("proxy(ies)", &proxies),
                list("webhook(s)", &webhooks),
            ]
            .into_iter()
            .flatten()
            .collect();
            Err(Problem::new(
                StatusCode::CONFLICT,
                format!("Tag {id} is held by {}: take it off them first.", held.join(" and ")),
            ))
        }
        Err(e) => Err(failed(e)),
    }
}

pub(super) async fn list_tags(call: Call) -> Result<Vec<Tag>, Problem> {
    Ok(run(&call, Op::List).await?.map_err(failed)?.into_iter().map(tag_of).collect())
}

pub(super) async fn get_tag(call: Call) -> Result<Tag, Problem> {
    let id = id_of(&call)?;
    one(&call, id, Op::Get(id), "").await
}

/// Add a tag, or give the one that has the label (in any letter case), as Prowlarr gives it.
pub(super) async fn create_tag(call: Call, input: TagInput) -> Result<Tag, Problem> {
    let label = label_of(&input)?;
    one(&call, 0, Op::Add(label), "").await
}

pub(super) async fn update_tag(call: Call, input: TagInput) -> Result<Tag, Problem> {
    let id = id_of(&call)?;
    let label = label_of(&input)?;
    one(&call, id, Op::Rename(id, label), &input.label).await
}

pub(super) async fn delete_tag(call: Call) -> Result<NoContent, Problem> {
    let id = id_of(&call)?;
    one(&call, id, Op::Delete(id), "").await.map(|_| NoContent)
}
