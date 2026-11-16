//! Definitions and indexers in dredgr's own API (API-b, D-164).
//!
//! An indexer is shown as dredgr serves it (the configuration snapshot), its secrets never: a
//! setting's value is shown only for a checkbox or a select (the definition's own option keys),
//! every other value only as set or not (DESIGN 3.5), as is a Generic site's API key.

use std::sync::Arc;

use hyper::StatusCode;

use super::{Call, Problem};
use crate::catalogue::Summary;
use crate::openapi::{api_enum, api_object};

api_enum! {
    /// How dredgr searches the site.
    pub enum IndexerKind {
        /// Through a definition (a Cardigann YAML file).
        Definition = "definition",
        /// The site answers the Torznab API itself (Generic Torznab).
        Torznab = "torznab",
        /// The site answers the Newznab API itself (Generic Newznab, nzb files).
        Newznab = "newznab",
    }
}

api_enum! {
    /// Where the indexer was made, which decides where it is changed.
    pub enum IndexerSource {
        /// Listed in the config file: changed there (the file is written to dredgr's store at
        /// each start, and wins for the indexers it lists).
        File = "file",
        /// Added through this API.
        Api = "api",
    }
}

api_enum! {
    /// Who may use the site, as the definition says.
    pub enum Privacy {
        Public = "public",
        SemiPrivate = "semiPrivate",
        Private = "private",
    }
}

api_object! {
    /// One value a select or multi-select setting takes.
    pub struct SettingOption {
        /// The value, as an indexer's settings write it.
        pub value: String,
        /// What the site calls it.
        pub label: String,
    }
}

api_object! {
    /// A setting a definition asks for.
    pub struct DefinitionSetting {
        /// The name an indexer's settings use for it.
        pub name: String,
        /// The definition's type for it: `text`, `password`, `checkbox`, `select`,
        /// `multi-select`; `info` and its variants (`info_cookie`, `info_flaresolverr`,
        /// `info_useragent`, `info_category_8000`) are text to show the user and take no value.
        pub r#type: String,
        /// What to call it.
        pub label: Option<String>,
        /// The value an indexer that does not set it has, as text (`true` or `false` for a
        /// checkbox, values joined by commas for a multi-select); for `info`, the text to show.
        pub default: Option<String>,
        /// For a select or a multi-select: the values it takes, in the definition's order.
        pub options: Vec<SettingOption>,
        /// Whether its value is a secret: written, and never shown again (every type but
        /// checkbox, select and multi-select).
        pub secret: bool,
    }
}

api_object! {
    /// A definition: a site dredgr can search, and the settings an indexer of it takes.
    pub struct Definition {
        /// The definition's id: its file's name without `.yml`.
        pub id: String,
        /// The site's name.
        pub name: String,
        pub description: String,
        /// The site's language, as the definition gives it (`en-US`).
        pub language: String,
        /// Who may use the site; null when the definition does not say.
        pub privacy: Option<Privacy>,
        /// The site's addresses, the first the usual one.
        pub links: Vec<String>,
        /// The settings an indexer of it takes, in the definition's order.
        pub settings: Vec<DefinitionSetting>,
    }
}

api_object! {
    /// One setting of an indexer, as configured.
    pub struct IndexerSetting {
        /// The setting's name.
        pub name: String,
        /// Its value as text; null when it is a secret, which is never shown.
        pub value: Option<String>,
        /// Whether the value is a secret (every setting but a checkbox's or a select's, and every
        /// setting when the definition cannot be read).
        pub secret: bool,
        /// Whether it has a value that is not empty.
        pub set: bool,
    }
}

api_object! {
    /// A Generic Torznab or Newznab site's own settings.
    pub struct GenericSettings {
        /// The API's path after the base URL (`/api` unless set).
        pub api_path: String,
        /// Whether an API key for the site is set (it is never shown).
        pub api_key_set: bool,
        /// Text added to every search URL as written (`&extended=1`), if any.
        pub additional_parameters: Option<String>,
    }
}

api_object! {
    /// An indexer: a site dredgr searches, with its settings. Its feed is `/{id}/api`.
    pub struct Indexer {
        /// The indexer's id, as in its feed's URL.
        pub id: u32,
        pub name: String,
        pub kind: IndexerKind,
        /// For `definition`: the definition's id (its file's name without `.yml`); otherwise
        /// null.
        pub definition: Option<String>,
        /// For `definition`: the definition's file; otherwise null.
        pub definition_file: Option<String>,
        /// The site's address the indexer uses.
        pub base_url: String,
        /// For `definition`: the settings set, in the order they are applied; settings not
        /// listed have the definition's default. Empty for the other kinds.
        pub settings: Vec<IndexerSetting>,
        /// For `torznab` and `newznab`: the site's own settings; otherwise null.
        pub generic: Option<GenericSettings>,
        /// A fixed limit on each request to the site, in seconds, instead of the one learned from
        /// its answers; null when not set.
        pub request_timeout_seconds: Option<u64>,
        pub source: IndexerSource,
    }
}

fn definition_of(s: &Summary) -> Definition {
    use dredgr_engine::definition::Privacy as P;
    Definition {
        id: s.id.clone(),
        name: s.name.clone(),
        description: s.description.clone(),
        language: s.language.clone(),
        privacy: s.privacy.map(|p| match p {
            P::Public => Privacy::Public,
            P::SemiPrivate => Privacy::SemiPrivate,
            P::Private => Privacy::Private,
        }),
        links: s.links.clone(),
        settings: s
            .settings
            .iter()
            .map(|d| DefinitionSetting {
                name: d.name.clone(),
                r#type: d.kind.clone(),
                label: d.label.clone(),
                // As the engine reads an unset setting (`search::Config::new`).
                default: match d.kind.as_str() {
                    "checkbox" => Some(if d.default.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("true")) { "true" } else { "false" }.into()),
                    "multi-select" => Some(d.defaults.join(",")),
                    _ => d.default.clone(),
                },
                options: d.options.iter().map(|(value, label)| SettingOption { value: value.clone(), label: label.clone() }).collect(),
                secret: s.is_secret(&d.name),
            })
            .collect(),
    }
}

/// Run blocking catalogue work off the runtime's workers. Every job goes through one boxed task
/// type: each closure type given to `spawn_blocking` costs its own copy of tokio's task code
/// (6 to 14 KB of binary each, measured, D-164).
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Problem> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let job: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _ = tx.send(work());
    });
    drop(tokio::task::spawn_blocking(job));
    rx.await.map_err(|_| Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "Reading the definitions failed; dredgr's log may say why."))
}

pub(super) async fn list_definitions(call: Call) -> Result<Vec<Definition>, Problem> {
    let catalogue = Arc::clone(&call.state.system.catalogue);
    let all = blocking(move || catalogue.list()).await?;
    Ok(all.iter().map(|s| definition_of(s)).collect())
}

pub(super) async fn get_definition(call: Call) -> Result<Definition, Problem> {
    let id = call.param("id").to_string();
    let catalogue = Arc::clone(&call.state.system.catalogue);
    let found = {
        let id = id.clone();
        blocking(move || catalogue.find(&id)).await?
    };
    found.map(|s| definition_of(&s)).ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, format!("No definition folder offers a definition {id:?}.")))
}

/// An indexer as the API shows it; `summary` is its definition as read (None when it cannot be
/// read, and then every setting is a secret).
fn indexer_of(ix: &crate::indexer::Indexer, summary: Option<&Summary>) -> Indexer {
    let c = &ix.cfg;
    let kind = match (&c.torznab, &c.newznab) {
        (Some(_), _) => IndexerKind::Torznab,
        (_, Some(_)) => IndexerKind::Newznab,
        _ => IndexerKind::Definition,
    };
    Indexer {
        id: c.id,
        name: c.name.clone(),
        kind,
        definition: c.definition.as_ref().map(|p| p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())),
        definition_file: c.definition.as_ref().map(|p| p.display().to_string()),
        base_url: c.base_url.clone(),
        settings: c
            .settings
            .iter()
            .map(|(name, value)| {
                let secret = summary.is_none_or(|s| s.is_secret(name));
                IndexerSetting { name: name.clone(), value: (!secret).then(|| value.clone()), secret, set: !value.is_empty() }
            })
            .collect(),
        generic: c.generic().map(|(g, _)| GenericSettings { api_path: g.api_path.clone(), api_key_set: g.api_key.as_ref().is_some_and(|k| !k.is_empty()), additional_parameters: g.additional_parameters.clone() }),
        request_timeout_seconds: c.request_timeout_s,
        source: match c.source {
            crate::config::Source::File => IndexerSource::File,
            crate::config::Source::Api => IndexerSource::Api,
        },
    }
}

/// The indexers as the API shows them, each definition read for which settings are secrets.
async fn shown(call: &Call, indexers: Vec<Arc<crate::indexer::Indexer>>) -> Result<Vec<Indexer>, Problem> {
    let catalogue = Arc::clone(&call.state.system.catalogue);
    blocking(move || {
        indexers
            .iter()
            .map(|ix| {
                let summary = ix.cfg.definition.as_ref().and_then(|p| catalogue.describe(p).ok());
                indexer_of(ix, summary.as_deref())
            })
            .collect()
    })
    .await
}

pub(super) async fn list_indexers(call: Call) -> Result<Vec<Indexer>, Problem> {
    let all: Vec<Arc<crate::indexer::Indexer>> = call.state.config.with(|c| {
        // Ids sorted, not the indexers: the sort of `u32` is in the binary already.
        let mut ids: Vec<u32> = c.indexers.keys().copied().collect();
        ids.sort_unstable();
        ids.iter().filter_map(|id| c.indexers.get(id).cloned()).collect()
    });
    shown(&call, all).await
}

pub(super) async fn get_indexer(call: Call) -> Result<Indexer, Problem> {
    let raw = call.param("id");
    let missing = || Problem::new(StatusCode::NOT_FOUND, format!("No indexer has the id {raw:?}."));
    let ix = raw.parse::<u32>().ok().filter(|_| !raw.starts_with('+')).and_then(|id| call.state.indexer(id)).ok_or_else(missing)?;
    shown(&call, vec![ix]).await?.pop().ok_or_else(missing)
}
