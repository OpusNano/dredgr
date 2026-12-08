//! Definitions and indexers in dredgr's own API.
//!
//! An indexer is shown as dredgr serves it (the configuration snapshot), its secrets never: a
//! setting's value is shown only for a checkbox or a select (the definition's own option keys),
//! every other value only as set or not, as is a Generic site's API key.
//!
//! Indexers are made, changed and deleted here too: each change is written to the
//! store, then the configuration snapshot the request path reads is swapped for one with the
//! change, one change at a time. An indexer the config file lists is changed only in the file.

use std::sync::Arc;

use hyper::StatusCode;

use super::{Call, NoContent, Problem, ProblemType};
use crate::catalogue::Summary;
use crate::config::{IndexerConfig, Source, TorznabConfig};
use crate::openapi::{DateTime, api_enum, api_input, api_object};

api_enum! {
    /// How dredgr searches the site.
    pub enum IndexerKind {
        /// Through a definition (a Cardigann YAML file).
        Definition = "definition",
        /// The site answers the Torznab API itself (Generic Torznab).
        Torznab = "torznab",
        /// The site answers the Newznab API itself (Generic Newznab, nzb files).
        Newznab = "newznab",
        /// A tracker dredgr runs from its own code (AvistaZ, PassThePopcorn and the others
        /// `/definitions` lists of this kind), verified against Prowlarr only.
        Native = "native",
    }
}

api_enum! {
    /// The window an indexer's query and grab limits count back over from now (rolling, not the
    /// calendar hour or day).
    pub enum LimitsUnit {
        Hour = "hour",
        Day = "day",
    }
}

impl From<crate::config::LimitsUnit> for LimitsUnit {
    fn from(u: crate::config::LimitsUnit) -> LimitsUnit {
        match u {
            crate::config::LimitsUnit::Hour => LimitsUnit::Hour,
            crate::config::LimitsUnit::Day => LimitsUnit::Day,
        }
    }
}

impl From<LimitsUnit> for crate::config::LimitsUnit {
    fn from(u: LimitsUnit) -> crate::config::LimitsUnit {
        match u {
            LimitsUnit::Hour => crate::config::LimitsUnit::Hour,
            LimitsUnit::Day => crate::config::LimitsUnit::Day,
        }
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
        /// `multi-select`, `number` (a decimal number as text); `info` and its variants (`info_cookie`, `info_flaresolverr`,
        /// `info_useragent`, `info_category_8000`) are text to show the user and take no value.
        pub r#type: String,
        /// What to call it.
        pub label: Option<String>,
        /// The value an indexer that does not set it has, as text (`true` or `false` for a
        /// checkbox, values joined by commas for a multi-select); for `info`, the text to show.
        /// Null for a select whose definition gives as its default a value that is not one of its
        /// options: an indexer must choose one.
        pub default: Option<String>,
        /// For a select or a multi-select: the values it takes, in the definition's order.
        pub options: Vec<SettingOption>,
        /// Whether its value is a secret: written, and never shown again (for a definition,
        /// every type but checkbox, select and multi-select; for a native tracker, passwords and
        /// keys).
        pub secret: bool,
        /// Whether an indexer is refused without a value for it (a native tracker's credentials;
        /// a definition's settings never are).
        pub required: bool,
        /// What to give, as the tracker's settings explain it; null for a definition's.
        pub help: Option<String>,
    }
}

api_object! {
    /// A definition: a site dredgr can search, and the settings an indexer of it takes. Most are
    /// definition files; a native tracker is one dredgr runs from its own code.
    pub struct Definition {
        /// The definition's id: its file's name without `.yml`, or the native tracker's
        /// (`avistaz`). An indexer of it names it in `definition`.
        pub id: String,
        /// `definition` for a definition file, `native` for a native tracker: the `kind` an
        /// indexer of it is made with.
        pub kind: IndexerKind,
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
        /// The query limit offered for an indexer of it, the site's own where dredgr knows one
        /// (PassThePopcorn, BroadcasTheNet, FileList: 150 an hour); null for none.
        /// Offered only: an add that leaves `queryLimit` out has no limit.
        pub query_limit: Option<u32>,
        /// The grab limit offered for an indexer of it; null for none (no definition has one).
        pub grab_limit: Option<u32>,
        /// The window `queryLimit` and `grabLimit` are offered for: `hour` with a query limit,
        /// otherwise `day`, as an add that leaves `limitsUnit` out has.
        pub limits_unit: LimitsUnit,
        pub verification: Verification,
    }
}

api_enum! {
    /// How far a definition file is verified, on dredgr's coverage ladder; each level includes the
    /// ones below it. Every comparison runs against a model of the site, never the site itself.
    pub enum VerificationLevel {
        /// It loads: dredgr's loader reads it whole, and every template, selector, regex and date
        /// format in it compiles.
        L0 = "L0",
        /// Its capabilities (search modes, parameters, categories) equal Prowlarr's.
        L1 = "L1",
        /// The requests it sends the site, logins included, equal Prowlarr's for every query of
        /// the test matrix.
        L2 = "L2",
        /// The releases it reads from a page made from its own selectors equal Prowlarr's.
        L3 = "L3",
        /// A native tracker: its requests, logins, answers, errors and grabs equal Prowlarr's in
        /// a model of the site made from Prowlarr's own code for it; never checked against the
        /// site itself (no account), so both may misread it alike.
        ProwlarrOnly = "prowlarrOnly",
        /// A native tracker Prowlarr lacks: its requests, answers, errors and grabs give the user
        /// what Jackett's give in a model of the site made from Jackett's own code for it; never
        /// checked against the site itself (no account), so both may misread it alike.
        JackettOnly = "jackettOnly",
    }
}

api_object! {
    /// How far a definition is verified, and against what.
    pub struct Verification {
        pub level: VerificationLevel,
        /// The Prowlarr version this file (or native tracker) was compared with (the Jackett
        /// version for a `jackettOnly` tracker); null when this
        /// file's text never was (a custom definition, or one changed since dredgr's comparison
        /// run): its level is then what loading it shows.
        pub compared_with: Option<String>,
        /// Differences from Prowlarr found for this definition and kept deliberately (`custom
        /// category order`: the site's own categories are listed in the definition's order).
        pub declared_differences: Vec<String>,
        /// Why the comparison stopped below the next level, as the run recorded it; null at L3,
        /// and when the file was never compared.
        pub stopped_by: Option<String>,
    }
}

api_enum! {
    /// What became of a file in the definition folders.
    pub enum DefinitionFileState {
        /// Read and offered under its id.
        Offered = "offered",
        /// dredgr's loader refuses it (`reason` says why): its id is not offered, not from a
        /// later folder either.
        Refused = "refused",
        /// A file of the same id in an earlier folder is used instead (`reason` names it); this
        /// one is not read.
        Hidden = "hidden",
        /// The source it was downloaded from holds it no more: not offered, kept only while an
        /// indexer uses it (removed at the first refresh after none does).
        Dropped = "dropped",
    }
}

api_object! {
    /// A `.yml` file in the definition folders.
    pub struct DefinitionFile {
        /// The id it would offer: its file's name without `.yml`.
        pub id: String,
        pub file: String,
        pub state: DefinitionFileState,
        /// For `refused`, the loader's errors with their lines; for `hidden`, the file used
        /// instead; for `dropped`, that its source dropped it; null for `offered`.
        pub reason: Option<String>,
        /// The source (`definitionsUrl`) it was downloaded from; null for the user's own files
        /// (`definitions/custom`, the config file's folders) and those of a source no longer
        /// listed.
        pub source: Option<String>,
    }
}

api_object! {
    /// A Generic Newznab or Torznab site dredgr knows by name: where an
    /// indexer of it starts. Make one with `kind`, `baseUrl`, `generic.apiPath` and
    /// `generic.additionalParameters` as given here and the site's API key; nothing of the
    /// preset is kept with it.
    pub struct Preset {
        /// dredgr's id for it: its name in lower case, other characters as `-`.
        pub id: String,
        pub name: String,
        pub kind: IndexerKind,
        pub base_url: String,
        /// The API's path after the base URL.
        pub api_path: String,
        pub description: String,
        /// The site's language (`en-US`).
        pub language: String,
        /// Who may use the site: an account is needed for every preset.
        pub privacy: Privacy,
        /// Whether an indexer of it is refused without an API key.
        pub api_key_required: bool,
        /// The additional parameters an indexer of it starts with (appended to every request's
        /// query); null: none.
        pub additional_parameters: Option<String>,
        /// The standard categories the site is known for (each parent before its
        /// subcategories), to show before it is added; an indexer of it has the site's own.
        pub categories: Vec<u32>,
    }
}

pub(super) async fn list_presets(_call: Call) -> Result<Vec<Preset>, Problem> {
    use crate::presets::{Kind, PRESETS, needs_api_key};
    Ok(PRESETS
        .iter()
        .map(|p| Preset {
            id: p.id.into(),
            name: p.name.into(),
            kind: if p.kind == Kind::Newznab { IndexerKind::Newznab } else { IndexerKind::Torznab },
            base_url: p.base_url.into(),
            api_path: p.api_path.into(),
            description: p.description.into(),
            language: p.language.into(),
            privacy: Privacy::Private,
            api_key_required: needs_api_key(p.kind, p.base_url),
            additional_parameters: p.additional_parameters.map(str::to_string),
            categories: p.categories.to_vec(),
        })
        .collect())
}

fn verification_of(v: &crate::coverage::Verification) -> Verification {
    Verification {
        level: [VerificationLevel::L0, VerificationLevel::L1, VerificationLevel::L2, VerificationLevel::L3]
            [v.level.min(3) as usize],
        compared_with: v.compared_with.map(str::to_string),
        declared_differences: v.declared.iter().map(|w| w.to_string()).collect(),
        stopped_by: v.stopped_by.map(str::to_string),
    }
}

api_object! {
    /// One setting of an indexer, as configured.
    pub struct IndexerSetting {
        /// The setting's name.
        pub name: String,
        /// Its value as text; null when it is a secret, which is never shown.
        pub value: Option<String>,
        /// Whether the value is a secret (for a definition, every setting but a checkbox's or a
        /// select's, and every setting when the definition cannot be read; for a native tracker,
        /// its passwords and keys).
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
        /// For `definition`: the definition's id (its file's name without `.yml`); for `native`:
        /// the tracker's id (`avistaz`); otherwise null.
        pub definition: Option<String>,
        /// For `definition`: the definition's file; otherwise null.
        pub definition_file: Option<String>,
        /// The site's address the indexer uses.
        pub base_url: String,
        /// For `definition` and `native`: the settings set, in the order they are applied;
        /// settings not listed have the definition's default. Empty for the other kinds.
        pub settings: Vec<IndexerSetting>,
        /// For `torznab` and `newznab`: the site's own settings; otherwise null.
        pub generic: Option<GenericSettings>,
        /// A fixed limit on each request to the site, in seconds, instead of the one learned from
        /// its answers; null when not set.
        pub request_timeout_seconds: Option<u64>,
        /// The tags it holds, by id, ascending (`/tags`).
        pub tags: Vec<u32>,
        /// The sync profile that says which of the apps' searches it serves (`/syncprofiles`).
        pub sync_profile_id: u32,
        /// Whether the indexer is used. A disabled one is not added to the apps, and the
        /// entries they hold for it are kept with their searches switched off.
        pub enable: bool,
        /// The priority the apps are given for it, to choose between equal releases: 1 (the
        /// first choice) to 50.
        pub priority: u32,
        /// For torrent indexers (`definition`, `torznab`): what the apps are told about its
        /// releases; null for `newznab`.
        pub torrent: Option<TorrentOptions>,
        /// At most this many queries (searches of every kind, RSS and paging, failed ones too;
        /// not caps) in the last `limitsUnit`; past it every feed request is answered 429 with
        /// a `Retry-After`, without asking the site. Null: no limit.
        pub query_limit: Option<u32>,
        /// At most this many grabs in the last `limitsUnit`, answered alike past it. Null: no
        /// limit.
        pub grab_limit: Option<u32>,
        /// The window both limits count back over from now.
        pub limits_unit: LimitsUnit,
        /// Whether a grab sends the app straight to the site's own link (301) instead of
        /// fetching the file through dredgr; the site is not asked, the grab still counts
        /// against `grabLimit`. Always true for `newznab`. Kept but without effect where
        /// `supportsRedirect` is false.
        pub redirect: bool,
        /// Whether the indexer's kind honours `redirect`: true for `torznab` and `newznab`, false
        /// for `definition` (its grabs go through dredgr).
        pub supports_redirect: bool,
        /// The day the user's VIP (or other paid) standing at the site expires, `YYYY-MM-DD` in
        /// dredgr's host's zone; null when not set. `/health/checks` warns in the 7 days before
        /// (`indexersVipExpiring`) and reports it expired from that day on
        /// (`indexersVipExpired`); searches are not changed by it.
        pub vip_expiration: Option<String>,
        pub source: IndexerSource,
        pub status: IndexerStatus,
    }
}

api_object! {
    /// A torrent indexer's options, which the apps are given when it is synced to them.
    pub struct TorrentOptions {
        /// The fewest seeders a release must have for the apps to take it; null: the sync
        /// profile's.
        pub minimum_seeders: Option<u32>,
        /// The ratio the download client should seed to; null: the client's default.
        pub seed_ratio: Option<f64>,
        /// How long the download client should seed, in minutes; null: the client's default.
        pub seed_time_minutes: Option<u32>,
        /// The same for season packs (Sonarr); null: the client's default.
        pub pack_seed_time_minutes: Option<u32>,
        /// Whether a release's link is its magnet link when it has one, instead of the torrent
        /// file's download link.
        pub prefer_magnet_url: bool,
    }
}

api_object! {
    /// How the indexer is doing: its back-off, its last failure and its last success.
    pub struct IndexerStatus {
        /// Until when dredgr leaves the site alone after a failure (searches and caps are
        /// answered at once with the back-off notice the apps understand); null when it is not
        /// in back-off.
        pub disabled_until: Option<DateTime>,
        /// The first failure since the site last answered: when it started failing; null while
        /// it answers.
        pub failing_since: Option<DateTime>,
        /// When the site (or the definition) last failed, kept after it answers again; null when
        /// it has not failed since dredgr started.
        pub last_failure: Option<DateTime>,
        /// Why it last failed, its secrets redacted; null with `lastFailure`.
        pub last_failure_reason: Option<String>,
        /// When the site last answered (a search, an RSS query, its caps, a grab or a test): null
        /// when it has not since dredgr started (not kept across starts, unlike the failure;
        /// `GET /api/v1/indexerstatus`, in Prowlarr's shape, has none).
        pub last_success: Option<DateTime>,
        /// Whether the site's login showed a captcha that waits for a person's answer (`GET
        /// /indexers/{id}/captcha` shows it): kept by the last login that met one (a search, a
        /// test, a grab, a fetch), false once answered. dredgr cannot log in until then. Always
        /// false for an indexer whose login shows no captcha.
        pub captcha_waiting: bool,
    }
}

/// A unix time in seconds as the API writes it.
pub(super) fn at(secs: i64) -> DateTime {
    DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64))
}

fn status_of(ix: &crate::indexer::Indexer) -> IndexerStatus {
    let s = ix.status(crate::indexer::UnixMs::now());
    let (last_failure, last_failure_reason) = s.last_failure.map_or((None, None), |(t, why)| (Some(at(t)), Some(why)));
    IndexerStatus {
        disabled_until: s.disabled_until.map(at),
        failing_since: s.failing_since.map(at),
        last_failure,
        last_failure_reason,
        last_success: s.last_success.map(at),
        captcha_waiting: ix.captcha_waits(),
    }
}

fn definition_of(s: &Summary) -> Definition {
    use dredgr_engine::definition::Privacy as P;
    Definition {
        id: s.id.clone(),
        kind: IndexerKind::Definition,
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
                    "checkbox" => Some(
                        if d.default.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("true")) {
                            "true"
                        } else {
                            "false"
                        }
                        .into(),
                    ),
                    "multi-select" => d.default_offered().then(|| d.defaults.join(",")),
                    "select" => d.default.clone().filter(|_| d.default_offered()),
                    _ => d.default.clone(),
                },
                options: d
                    .options
                    .iter()
                    .map(|(value, label)| SettingOption { value: value.clone(), label: label.clone() })
                    .collect(),
                secret: s.is_secret(&d.name),
                required: false,
                help: None,
            })
            .collect(),
        // A definition file says nothing of limits: Prowlarr pre-fills none for any.
        query_limit: None,
        grab_limit: None,
        limits_unit: LimitsUnit::Day,
        verification: verification_of(&s.verification),
    }
}

/// A native tracker as `/definitions` lists it: its settings from its schema, its level
/// `prowlarrOnly`, or `jackettOnly` for one Prowlarr lacks.
fn native_definition(spec: &dredgr_native::Spec) -> Definition {
    use dredgr_engine::definition::Privacy as P;
    use dredgr_native::SettingKind;
    Definition {
        id: spec.id.into(),
        kind: IndexerKind::Native,
        name: spec.name.into(),
        description: spec.description.into(),
        language: spec.language.into(),
        privacy: Some(match spec.privacy {
            P::Public => Privacy::Public,
            P::SemiPrivate => Privacy::SemiPrivate,
            P::Private => Privacy::Private,
        }),
        links: spec.links.iter().map(|l| (*l).to_string()).collect(),
        settings: spec
            .settings
            .iter()
            .map(|d| DefinitionSetting {
                name: d.name.into(),
                r#type: match d.kind {
                    SettingKind::Text => "text",
                    SettingKind::Password => "password",
                    SettingKind::Checkbox => "checkbox",
                    SettingKind::MultiSelect(_) => "multi-select",
                    SettingKind::Select(_) => "select",
                    SettingKind::Number => "number",
                }
                .into(),
                label: Some(d.label.into()),
                default: (!d.default.is_empty()).then(|| d.default.into()),
                options: match d.kind {
                    SettingKind::MultiSelect(options) | SettingKind::Select(options) => options
                        .iter()
                        .map(|&(value, label)| SettingOption { value: value.into(), label: label.into() })
                        .collect(),
                    _ => Vec::new(),
                },
                secret: d.secret(),
                required: d.required,
                help: Some(d.help.into()),
            })
            .collect(),
        query_limit: spec.query_limit,
        grab_limit: None,
        limits_unit: if spec.query_limit.is_some() { LimitsUnit::Hour } else { LimitsUnit::Day },
        verification: Verification {
            level: if dredgr_native::JACKETT_ONLY.contains(&spec.id) {
                VerificationLevel::JackettOnly
            } else {
                VerificationLevel::ProwlarrOnly
            },
            compared_with: Some(spec.compared_with.into()),
            declared_differences: spec.declared.iter().map(|d| (*d).to_string()).collect(),
            stopped_by: None,
        },
    }
}

/// Run blocking catalogue work off the runtime's workers. Every job goes through one boxed task
/// type: each closure type given to `spawn_blocking` costs its own copy of tokio's task code.
pub(super) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Problem> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let job: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _ = tx.send(work());
    });
    drop(tokio::task::spawn_blocking(job));
    rx.await.map_err(|_| {
        Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "Reading the definitions failed; dredgr's log may say why.")
    })
}

pub(super) async fn list_definitions(call: Call) -> Result<Vec<Definition>, Problem> {
    let catalogue = Arc::clone(&call.state.system.catalogue);
    let all = blocking(move || catalogue.list()).await?;
    let mut out: Vec<Definition> = all
        .iter()
        .map(|s| definition_of(s))
        .chain(dredgr_native::TRACKERS.iter().map(|t| native_definition(t)))
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

pub(super) async fn list_definition_files(call: Call) -> Result<Vec<DefinitionFile>, Problem> {
    use crate::catalogue::FileState;
    let catalogue = Arc::clone(&call.state.system.catalogue);
    let files = blocking(move || catalogue.files()).await?;
    let text = definitions_url(&call);
    let by_folder: Vec<(std::path::PathBuf, &str)> =
        crate::upstream::sources(&text).map(|u| (crate::upstream::dir(&call.state.system.data_dir, u), u)).collect();
    Ok(files
        .into_iter()
        .map(|f| {
            let (state, reason) = match f.state {
                FileState::Offered(_) => (DefinitionFileState::Offered, None),
                FileState::Refused(why) => (DefinitionFileState::Refused, Some(why)),
                FileState::Hidden(by) => (DefinitionFileState::Hidden, Some(by.display().to_string())),
                FileState::Dropped => (
                    DefinitionFileState::Dropped,
                    Some("its source holds it no more; kept while an indexer uses it".to_string()),
                ),
            };
            let source =
                by_folder.iter().find(|(d, _)| f.path.parent() == Some(d.as_path())).map(|(_, u)| u.to_string());
            DefinitionFile { id: f.id, file: f.path.display().to_string(), state, reason, source }
        })
        .collect())
}

pub(super) async fn get_definition(call: Call) -> Result<Definition, Problem> {
    let id = call.param("id").to_string();
    let catalogue = Arc::clone(&call.state.system.catalogue);
    let found = {
        let id = id.clone();
        blocking(move || catalogue.find(&id)).await?
    };
    found.map(|s| definition_of(&s)).or_else(|| dredgr_native::spec(&id).map(native_definition)).ok_or_else(|| {
        Problem::new(
            StatusCode::NOT_FOUND,
            format!("Neither a definition folder nor dredgr's native trackers offer a definition {id:?}."),
        )
    })
}

api_enum! {
    /// What the last ask of a definitions source since dredgr started did.
    pub enum RefreshOutcome {
        /// A new archive was downloaded and mirrored into the folder.
        Installed = "installed",
        /// The source answered that nothing changed since the last download.
        Unchanged = "unchanged",
        /// The source could not be asked or answered otherwise (`error` says why); the folder
        /// stays as it was.
        Failed = "failed",
    }
}

api_object! {
    /// The downloaded definitions' refresh: each source the `definitionsUrl` setting lists, in
    /// its order (the earlier one wins for an id that several hold).
    pub struct DefinitionRefresh {
        /// None when the setting is empty: no definitions are downloaded.
        pub sources: Vec<SourceRefresh>,
    }
}

api_object! {
    /// One source of definitions: what its folder holds, and how the last ask went.
    pub struct SourceRefresh {
        /// The source's URL, as the setting lists it.
        pub source: String,
        /// The folder its definitions are downloaded into.
        pub folder: String,
        /// When the source the folder holds was last asked successfully (kept across starts);
        /// null when nothing was downloaded yet.
        pub checked: Option<DateTime>,
        /// The source's `ETag` and `Last-Modified` for what the folder holds, sent back as
        /// `If-None-Match` and `If-Modified-Since`; null when it sent none.
        pub etag: Option<String>,
        pub last_modified: Option<String>,
        /// How many definitions the last download held.
        pub definitions: u32,
        /// What the source holds that dredgr does not read (a newer schema version of
        /// Prowlarr/Indexers); null for nothing.
        pub note: Option<String>,
        /// When the source is next asked.
        pub next: DateTime,
        /// When the source was last asked since dredgr started, and what that did; null when it
        /// was not asked since.
        pub last_try: Option<DateTime>,
        pub outcome: Option<RefreshOutcome>,
        /// For `installed`: definitions written (new or changed), removed (the source holds them
        /// no more), kept (the source holds them no more, but an indexer uses them: not offered,
        /// kept until no indexer does) and blocked (Jackett's that Prowlarr/Indexers' blocklist
        /// names: not taken); 0 otherwise.
        pub written: u32,
        pub removed: u32,
        pub kept: u32,
        pub blocked: u32,
        /// Failed asks in a row, and the last one's reason; 0 and null after a success.
        pub failures: u32,
        pub error: Option<String>,
    }
}

fn refresh_of(state: &crate::api::State, url: &str, status: &crate::upstream::Status) -> SourceRefresh {
    use crate::upstream::Done;
    let data_dir = &state.system.data_dir;
    let meta = crate::upstream::read_meta(data_dir, url);
    let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    let outcome = match (status.failures, status.last_done) {
        (f, _) if f > 0 => Some(RefreshOutcome::Failed),
        (_, Some(Done::Installed(_))) => Some(RefreshOutcome::Installed),
        (_, Some(Done::Unchanged)) => Some(RefreshOutcome::Unchanged),
        (_, None) => None,
    };
    let installed = match status.last_done {
        Some(Done::Installed(i)) if outcome == Some(RefreshOutcome::Installed) => i,
        _ => crate::upstream::Installed::default(),
    };
    SourceRefresh {
        source: url.to_string(),
        folder: crate::upstream::dir(data_dir, url).display().to_string(),
        checked: meta.as_ref().map(|m| at(m.checked)),
        etag: meta.as_ref().and_then(|m| m.etag.clone()),
        last_modified: meta.as_ref().and_then(|m| m.last_modified.clone()),
        definitions: meta.as_ref().map_or(0, |m| n(m.files)),
        note: meta.as_ref().and_then(|m| m.note.clone()),
        next: at(crate::upstream::next(state, url).max(state.now())),
        last_try: status.last_try.map(at),
        outcome,
        written: n(installed.written),
        removed: n(installed.removed),
        kept: n(installed.kept),
        blocked: n(installed.blocked),
        failures: status.failures,
        error: status.error.clone(),
    }
}

fn definitions_url(call: &Call) -> String {
    call.state.system.settings.lock().expect("settings lock").values.definitions_url.clone()
}

pub(super) async fn get_definition_refresh(call: Call) -> Result<DefinitionRefresh, Problem> {
    definition_refresh(call, false).await
}

pub(super) async fn refresh_definitions(call: Call) -> Result<DefinitionRefresh, Problem> {
    definition_refresh(call, true).await
}

/// The refresh's state; with `now`, after a refresh now: every source asked at once (each
/// conditionally on what its folder holds), after the refresh under way if one is, and the
/// indexers whose definition changed taking it.
async fn definition_refresh(call: Call, now: bool) -> Result<DefinitionRefresh, Problem> {
    let text = definitions_url(&call);
    let sys = &call.state.system;
    if now {
        if text.is_empty() {
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "No source is set (`definitionsUrl` is empty): set one in `/settings` first.",
            ));
        }
        crate::upstream::once(&call.state, &text, false).await;
        sys.definitions.wake();
    }
    Ok(DefinitionRefresh {
        sources: crate::upstream::sources(&text)
            .map(|u| refresh_of(&call.state, u, &sys.definitions.status(u)))
            .collect(),
    })
}

/// An indexer as the API shows it; `summary` is its definition as read (None when it cannot be
/// read, and then every setting is a secret).
fn indexer_of(ix: &crate::indexer::Indexer, summary: Option<&Summary>) -> Indexer {
    let c = &ix.cfg;
    let kind = kind_of(c);
    let native = c.native.as_deref().and_then(dredgr_native::spec);
    Indexer {
        id: c.id,
        name: c.name.clone(),
        kind,
        definition: c
            .definition
            .as_ref()
            .map(|p| p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned()))
            .or_else(|| c.native.clone()),
        definition_file: c.definition.as_ref().map(|p| p.display().to_string()),
        base_url: c.base_url.clone(),
        settings: c
            .settings
            .iter()
            .map(|(name, value)| {
                let secret = match native {
                    Some(spec) => {
                        spec.settings.iter().find(|s| s.name == name).is_none_or(dredgr_native::Setting::secret)
                    }
                    None => summary.is_none_or(|s| s.is_secret(name)),
                };
                IndexerSetting {
                    name: name.clone(),
                    value: (!secret).then(|| value.clone()),
                    secret,
                    set: !value.is_empty(),
                }
            })
            .collect(),
        generic: c.generic().map(|(g, _)| GenericSettings {
            api_path: g.api_path.clone(),
            api_key_set: g.api_key.as_ref().is_some_and(|k| !k.is_empty()),
            additional_parameters: g.additional_parameters.clone(),
        }),
        request_timeout_seconds: c.request_timeout_s,
        tags: c.tags.clone(),
        sync_profile_id: c.sync_profile,
        enable: c.options.enable,
        priority: c.options.priority,
        torrent: (!c.usenet()).then(|| {
            let o = &c.options;
            TorrentOptions {
                minimum_seeders: o.minimum_seeders,
                seed_ratio: o.seed_ratio,
                seed_time_minutes: o.seed_time_minutes,
                pack_seed_time_minutes: o.pack_seed_time_minutes,
                prefer_magnet_url: o.prefer_magnet_url,
            }
        }),
        query_limit: c.options.query_limit,
        grab_limit: c.options.grab_limit,
        limits_unit: c.options.limits_unit.into(),
        redirect: c.options.redirect_on(c.newznab.is_some()),
        supports_redirect: ix.supports_redirect(),
        vip_expiration: c.options.vip_expiration.clone(),
        source: match c.source {
            crate::config::Source::File => IndexerSource::File,
            crate::config::Source::Api => IndexerSource::Api,
        },
        status: status_of(ix),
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

/// Every indexer as the configuration stands now, by id.
pub(super) fn by_id(call: &Call) -> Vec<Arc<crate::indexer::Indexer>> {
    indexers_by_id(&call.state)
}

/// [`by_id`] from the state alone.
pub(crate) fn indexers_by_id(state: &crate::api::State) -> Vec<Arc<crate::indexer::Indexer>> {
    state.config.with(|c| {
        let mut ids: Vec<u32> = c.indexers.keys().copied().collect();
        ids.sort_unstable();
        ids.iter().filter_map(|id| c.indexers.get(id).cloned()).collect()
    })
}

pub(super) async fn list_indexers(call: Call) -> Result<Vec<Indexer>, Problem> {
    let all = by_id(&call);
    shown(&call, all).await
}

pub(super) async fn get_indexer(call: Call) -> Result<Indexer, Problem> {
    let raw = call.param("id");
    let missing = || Problem::new(StatusCode::NOT_FOUND, format!("No indexer has the id {raw:?}."));
    let ix = raw
        .parse::<u32>()
        .ok()
        .filter(|_| !raw.starts_with('+'))
        .and_then(|id| call.state.indexer(id))
        .ok_or_else(missing)?;
    shown(&call, vec![ix]).await?.pop().ok_or_else(missing)
}

api_input! {
    /// One setting of an indexer to make or change.
    pub struct SettingInput {
        /// The setting's name, as the definition declares it.
        pub name: String,
        /// Its value as text: `true` or `false` for a checkbox, one of the options for a select,
        /// options joined by commas for a multi-select. Null keeps the value the indexer has (to
        /// leave a secret as it is without sending it); for a new indexer, null leaves it unset.
        pub value: Option<String>,
    }
}

api_input! {
    /// A Generic Torznab or Newznab site's own settings, to make or change an indexer.
    pub struct GenericInput {
        /// The API's path after the base URL, starting with `/`; `/api` when left out.
        pub api_path: Option<String>,
        /// The site's API key. Left out or null keeps the key the indexer has (none for a new
        /// one); an empty text removes it.
        pub api_key: Option<String>,
        /// Text added to every search URL as written (`&extended=1`); left out for none.
        pub additional_parameters: Option<String>,
    }
}

api_input! {
    /// An indexer as it should be: a new one, or every value of one to change (what is left out
    /// takes its default), except secrets, which are written and never shown: a secret setting
    /// left out or sent as null, and an API key left out, keep the value the indexer has.
    pub struct IndexerInput {
        /// What to call it; no other indexer may have the same name (letter case aside).
        pub name: String,
        /// How dredgr searches the site; an indexer's kind cannot change.
        pub kind: IndexerKind,
        /// For `definition` and `native`: the id `/definitions` lists (of that kind). Null
        /// otherwise.
        pub definition: Option<String>,
        /// The site's address (`http://` or `https://`, no user name, query or fragment). For
        /// `definition` and `native`, left out for the definition's first link; required for the
        /// others.
        pub base_url: Option<String>,
        /// For `definition` and `native`: the settings to set, each named once; settings left
        /// out have the definition's default, but secrets left out keep their value; a native
        /// tracker's required settings must have a value that is not only spaces. Null or empty
        /// for the other kinds.
        pub settings: Option<Vec<SettingInput>>,
        /// For `torznab` and `newznab`: the site's own settings (left out: `/api`, no key, no
        /// additional parameters). Null for `definition`.
        pub generic: Option<GenericInput>,
        /// A fixed limit on each request to the site, in seconds (1 to 86400), instead of the
        /// one learned from its answers; left out for none.
        pub request_timeout_seconds: Option<u64>,
        /// The tags it holds, by id (`/tags`); each must exist. Left out for none.
        pub tags: Option<Vec<u32>>,
        /// The sync profile that says which of the apps' searches it serves (`/syncprofiles`);
        /// left out for the default profile (1).
        pub sync_profile_id: Option<u32>,
        /// Whether the indexer is used; left out: true.
        pub enable: Option<bool>,
        /// The priority the apps are given for it, 1 (the first choice) to 50; left out: 25.
        pub priority: Option<u32>,
        /// For torrent indexers (`definition`, `torznab`): what the apps are told about its
        /// releases; left out for none set. Null or left out for `newznab`.
        pub torrent: Option<TorrentOptionsInput>,
        /// At most this many queries in the last `limitsUnit` (1 to 2147483647); left out: no
        /// limit.
        pub query_limit: Option<u32>,
        /// At most this many grabs in the last `limitsUnit` (1 to 2147483647); left out: no
        /// limit.
        pub grab_limit: Option<u32>,
        /// The window both limits count back over; left out: `day`.
        pub limits_unit: Option<LimitsUnit>,
        /// Whether a grab sends the app straight to the site's link; left out: true for
        /// `newznab` (which cannot have it false), false for the rest. Kept but without effect
        /// for `definition`.
        pub redirect: Option<bool>,
        /// The day the user's VIP standing at the site expires, `YYYY-MM-DD`; left out or empty:
        /// none.
        pub vip_expiration: Option<String>,
    }
}

api_input! {
    /// A torrent indexer's options, to make or change it: what is left out is unset.
    pub struct TorrentOptionsInput {
        /// The fewest seeders a release must have for the apps to take it (0 to 2147483647);
        /// left out: the sync profile's.
        pub minimum_seeders: Option<u32>,
        /// The ratio the download client should seed to, above 0; left out: the client's default.
        pub seed_ratio: Option<f64>,
        /// How long the download client should seed, in minutes (1 to 2147483647); left out: the
        /// client's default.
        pub seed_time_minutes: Option<u32>,
        /// The same for season packs (Sonarr); left out: the client's default.
        pub pack_seed_time_minutes: Option<u32>,
        /// Whether a release's link is its magnet link when it has one; left out: false.
        pub prefer_magnet_url: Option<bool>,
    }
}

fn bad(detail: impl Into<String>) -> Problem {
    Problem::new(StatusCode::BAD_REQUEST, detail)
}

/// The fixed request timeouts an indexer may have, in seconds.
pub(crate) const REQUEST_TIMEOUT_S: std::ops::RangeInclusive<u64> = 1..=86_400;

/// Whether `url` can be an indexer's base URL: `http` or `https`, a host, a port of digits if
/// any; no user name or password (it would be shown and logged as part of the address), no
/// query or fragment (paths are joined after it), no spaces or control characters.
pub(crate) fn base_url_problem(url: &str) -> Option<&'static str> {
    if url.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Some("holds a space or a control character");
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some("is not an absolute http:// or https:// address");
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Some("is not an http:// or https:// address");
    }
    if rest.contains(['?', '#']) {
        return Some("has a query or a fragment; give the site's address only");
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return Some("holds a user name or password; give them as the indexer's settings");
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((h, port))
                if port.is_empty()
                    || port
                        .strip_prefix(':')
                        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) =>
            {
                h
            }
            _ => return Some("has a bad IPv6 address or port"),
        },
        None => match authority.split_once(':') {
            Some((h, port)) if !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()) => h,
            Some(_) => return Some("has a bad port"),
            None => authority,
        },
    };
    if host.is_empty() {
        return Some("has no host");
    }
    None
}

/// The indexer `input` describes, checked: `current` is the indexer it changes (None for a new
/// one), `summary` its definition (for `definition`), `taken` whether another indexer has a
/// name. Secrets the input leaves out are taken from `current`. Settings are kept in the
/// definition's order, so their order in the request changes nothing (not the session's
/// digest either). The importer (`crate::import::plan`) checks Prowlarr's indexers with it
/// too.
#[inline(never)]
/// The indexer `input` describes, changing `current` when given. `keep`: settings the input does
/// not name keep their value in `current` (a patch), not only the secrets.
pub(crate) fn configure(
    input: &IndexerInput,
    current: Option<&IndexerConfig>,
    summary: Option<&Summary>,
    taken: &dyn Fn(&str) -> bool,
    keep: bool,
) -> Result<IndexerConfig, Problem> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(bad("name: give the indexer a name, without control characters."));
    }
    if taken(name) {
        return Err(Problem::new(StatusCode::CONFLICT, format!("name: another indexer is called {name:?}.")));
    }
    if let Some(c) = current
        && kind_of(c) != input.kind
    {
        return Err(bad(format!(
            "kind: an indexer's kind cannot change (this one is {}); add a new indexer and delete this one.",
            kind_of(c).word()
        )));
    }
    let timeout = input.request_timeout_seconds;
    if timeout.is_some_and(|t| !REQUEST_TIMEOUT_S.contains(&t)) {
        return Err(bad("requestTimeoutSeconds: give 1 to 86400 seconds, or leave it out."));
    }
    let base_url = |default: Option<&String>| -> Result<String, Problem> {
        let url = input.base_url.as_ref().or(default).ok_or_else(|| bad("baseUrl: give the site's address."))?;
        match base_url_problem(url) {
            Some(why) => Err(bad(format!("baseUrl: {url:?} {why}."))),
            None => Ok(url.clone()),
        }
    };
    let mut cfg = IndexerConfig {
        id: current.map_or(0, |c| c.id),
        name: name.to_string(),
        definition: None,
        torznab: None,
        native: None,
        newznab: None,
        base_url: String::new(),
        settings: Vec::new(),
        request_timeout_s: timeout,
        tags: Vec::new(),
        sync_profile: input.sync_profile_id.unwrap_or(crate::store::apps::DEFAULT_PROFILE),
        options: Default::default(),
        source: Source::Api,
    };
    let t = input.torrent.as_ref();
    cfg.options = crate::config::IndexerOptions {
        enable: input.enable.unwrap_or(true),
        priority: input.priority.unwrap_or(crate::config::DEFAULT_PRIORITY),
        minimum_seeders: t.and_then(|t| t.minimum_seeders),
        seed_ratio: t.and_then(|t| t.seed_ratio),
        seed_time_minutes: t.and_then(|t| t.seed_time_minutes),
        pack_seed_time_minutes: t.and_then(|t| t.pack_seed_time_minutes),
        prefer_magnet_url: t.and_then(|t| t.prefer_magnet_url).unwrap_or(false),
        query_limit: input.query_limit,
        grab_limit: input.grab_limit,
        limits_unit: input.limits_unit.map_or_else(Default::default, Into::into),
        redirect: input.redirect,
        vip_expiration: input.vip_expiration.clone().filter(|d| !d.is_empty()),
    };
    if let Some(p) = cfg.options.problem(input.kind == IndexerKind::Newznab) {
        return Err(bad(format!("{}: {}.", p.api, p.why)));
    }
    if let Some(tags) = &input.tags {
        cfg.tags = tags.clone();
        cfg.tags.sort_unstable();
        cfg.tags.dedup();
    }
    if input.kind == IndexerKind::Definition {
        if input.generic.is_some() {
            return Err(bad("generic: only a torznab or newznab indexer takes it."));
        }
        let s = summary.ok_or_else(|| bad("definition: give the id of a definition `/definitions` lists."))?;
        cfg.base_url = base_url(s.links.first())?;
        cfg.definition = Some(s.path.clone());
        cfg.settings =
            settings(input.settings.as_deref().unwrap_or_default(), current.map_or(&[][..], |c| &c.settings), s, keep)?;
        return Ok(cfg);
    }
    if input.kind == IndexerKind::Native {
        if input.generic.is_some() {
            return Err(bad("generic: only a torznab or newznab indexer takes it."));
        }
        let known = || dredgr_native::TRACKERS.iter().map(|t| t.id).collect::<Vec<_>>().join(", ");
        let spec = input.definition.as_deref().and_then(dredgr_native::spec).ok_or_else(|| {
            bad(format!("definition: give the id of a native tracker `/definitions` lists ({}).", known()))
        })?;
        let first = spec.links.first().map(|l| (*l).to_string());
        cfg.base_url = if spec.links.is_empty() || spec.implementation == dredgr_native::torrentrss::SPEC.implementation
        {
            // A tracker without a site of its own (Torrent RSS Feed, TorrentPotato), or a feed
            // (the showRSS preset, its public feed when none is given): its address is the
            // feed's or API's full URL, a query (a passkey, the categories) included.
            let url = input
                .base_url
                .as_ref()
                .or(first.as_ref())
                .ok_or_else(|| bad("baseUrl: give the feed's or API's full URL."))?;
            match base_url_problem(url.split_once('?').map_or(url.as_str(), |(u, _)| u)) {
                Some(why) => return Err(bad(format!("baseUrl: {url:?} {why}."))),
                None => url.clone(),
            }
        } else {
            base_url(first.as_ref())?
        };
        cfg.native = Some(spec.id.to_string());
        if cfg.usenet() && cfg.options.has_torrent_options() {
            return Err(bad(
                "torrent: a Usenet indexer's releases are nzb files: these are for torrent indexers only; leave them out.",
            ));
        }
        cfg.settings = native_settings(
            input.settings.as_deref().unwrap_or_default(),
            current.map_or(&[][..], |c| &c.settings),
            spec,
            keep,
        )?;
        dredgr_native::Native::new(spec.id, &cfg.base_url, &cfg.settings)
            .map_err(|e| bad(format!("settings: {e}.")))?;
        return Ok(cfg);
    }
    if input.definition.is_some() {
        return Err(bad("definition: only a definition or native indexer takes it."));
    }
    if input.settings.as_ref().is_some_and(|s| !s.is_empty()) {
        return Err(bad("settings: a torznab or newznab indexer takes its own in `generic`."));
    }
    cfg.base_url = base_url(None)?;
    let g =
        input.generic.clone().unwrap_or(GenericInput { api_path: None, api_key: None, additional_parameters: None });
    let api_path = g.api_path.unwrap_or_else(|| "/api".into());
    if !api_path.starts_with('/') || api_path.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'?' || b == b'#') {
        return Err(bad(format!(
            "generic.apiPath: {api_path:?} must start with / and hold no spaces, control characters, query or fragment."
        )));
    }
    let api_key = match g.api_key {
        Some(k) if k.is_empty() => None,
        Some(k) => Some(k),
        None => current.and_then(|c| c.generic()).and_then(|(g, _)| g.api_key.clone()),
    };
    let kind =
        if input.kind == IndexerKind::Torznab { crate::presets::Kind::Torznab } else { crate::presets::Kind::Newznab };
    if api_key.is_none() && crate::presets::needs_api_key(kind, &cfg.base_url) {
        return Err(bad(format!(
            "generic.apiKey: the site at {:?} needs an API key: give the one its account shows.",
            cfg.base_url
        )));
    }
    let generic =
        TorznabConfig { api_path, api_key, additional_parameters: g.additional_parameters.filter(|a| !a.is_empty()) };
    if input.kind == IndexerKind::Torznab {
        cfg.torznab = Some(generic);
    } else {
        cfg.newznab = Some(generic);
    }
    Ok(cfg)
}

/// A definition indexer's settings from the request, checked against the definition and in its
/// order: names it declares (not its `info` texts), each once; a checkbox `true` or `false`; a
/// select one of its options; a multi-select options joined by commas. A secret left out, and
/// any setting sent as null, keeps the value in `held`, as does any setting left out when `keep`
/// (a patch). A select whose default is not among its options must be set.
fn settings(
    given: &[SettingInput],
    held: &[(String, String)],
    s: &Summary,
    keep: bool,
) -> Result<Vec<(String, String)>, Problem> {
    for (i, g) in given.iter().enumerate() {
        let Some(d) = s.settings.iter().find(|d| d.name == g.name) else {
            return Err(bad(format!("settings: {:?} is not a setting of the definition {}.", g.name, s.id)));
        };
        if d.kind.starts_with("info") {
            return Err(bad(format!("settings: {:?} is text for the user and takes no value.", g.name)));
        }
        if given[..i].iter().any(|o| o.name == g.name) {
            return Err(bad(format!("settings: {:?} is given twice.", g.name)));
        }
    }
    let held_value = |name: &str| held.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    let mut out = Vec::new();
    for d in &s.settings {
        let value = match given.iter().find(|g| g.name == d.name) {
            Some(SettingInput { value: Some(v), .. }) => Some(v.clone()),
            Some(SettingInput { value: None, .. }) => held_value(&d.name),
            None if keep || s.is_secret(&d.name) => held_value(&d.name),
            None => None,
        };
        let options = || d.options.iter().map(|(o, _)| format!("{o:?}")).collect::<Vec<_>>().join(", ");
        let offered = |v: &str| d.options.iter().any(|(o, _)| o == v);
        let value = match (d.kind.as_str(), value) {
            ("checkbox", Some(v)) if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") => {
                Some(v.to_ascii_lowercase())
            }
            ("checkbox", Some(v)) => {
                return Err(bad(format!("settings: {:?} is a checkbox: give true or false, not {v:?}.", d.name)));
            }
            ("select", Some(v)) if !offered(&v) => {
                return Err(bad(format!("settings: {:?} takes one of {}, not {v:?}.", d.name, options())));
            }
            ("multi-select", Some(v)) if !v.split(',').filter(|x| !x.is_empty()).all(offered) => {
                return Err(bad(format!(
                    "settings: {:?} takes options among {} joined by commas, not {v:?}.",
                    d.name,
                    options()
                )));
            }
            ("select" | "multi-select", None) if !d.default_offered() => {
                return Err(bad(format!(
                    "settings: {:?} must be set: the definition's default is not one of its options ({}).",
                    d.name,
                    options()
                )));
            }
            (_, v) => v,
        };
        if let Some(v) = value {
            out.push((d.name.clone(), v));
        }
    }
    Ok(out)
}

/// A native tracker's settings from the request, in its schema's order: names it has, each once;
/// a checkbox `true` or `false`; a multi-select options joined by commas. A secret left out, and any setting sent as null, keeps the
/// value in `held` (any setting left out too when `keep`, a patch); the required ones are checked
/// by the tracker ([`dredgr_native::Native::new`]).
fn native_settings(
    given: &[SettingInput],
    held: &[(String, String)],
    spec: &dredgr_native::Spec,
    keep: bool,
) -> Result<Vec<(String, String)>, Problem> {
    for (i, g) in given.iter().enumerate() {
        if !spec.settings.iter().any(|s| s.name == g.name) {
            let names = spec.settings.iter().map(|s| s.name).collect::<Vec<_>>().join(", ");
            return Err(bad(format!("settings: {:?} is not a setting of {} (it takes {names}).", g.name, spec.name)));
        }
        if given[..i].iter().any(|o| o.name == g.name) {
            return Err(bad(format!("settings: {:?} is given twice.", g.name)));
        }
    }
    let held_value = |name: &str| held.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    let mut out = Vec::new();
    for s in spec.settings {
        let value = match given.iter().find(|g| g.name == s.name) {
            Some(SettingInput { value: Some(v), .. }) => Some(v.clone()),
            Some(SettingInput { value: None, .. }) => held_value(s.name),
            None if keep || s.secret() => held_value(s.name),
            None => None,
        };
        let value = match (s.kind, value) {
            (dredgr_native::SettingKind::Checkbox, Some(v))
                if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") =>
            {
                Some(v.to_ascii_lowercase())
            }
            (dredgr_native::SettingKind::Checkbox, Some(v)) => {
                return Err(bad(format!("settings: {:?} is a checkbox: give true or false, not {v:?}.", s.name)));
            }
            (dredgr_native::SettingKind::MultiSelect(options), Some(v))
                if !dredgr_native::multi_values(&v).all(|x| options.iter().any(|(o, _)| *o == x)) =>
            {
                let offered = options.iter().map(|(o, _)| format!("{o:?}")).collect::<Vec<_>>().join(", ");
                return Err(bad(format!(
                    "settings: {:?} takes options among {offered} joined by commas, not {v:?}.",
                    s.name
                )));
            }
            (dredgr_native::SettingKind::Number, Some(v))
                if !v.trim().is_empty() && v.trim().parse::<f64>().is_err() =>
            {
                return Err(bad(format!("settings: {:?} is a number, not {v:?}.", s.name)));
            }
            (dredgr_native::SettingKind::Select(options), Some(v)) if !options.iter().any(|(o, _)| *o == v) => {
                let offered = options.iter().map(|(o, _)| format!("{o:?}")).collect::<Vec<_>>().join(", ");
                return Err(bad(format!("settings: {:?} takes one of {offered}, not {v:?}.", s.name)));
            }
            (_, v) => v,
        };
        if let Some(v) = value {
            out.push((s.name.to_string(), v));
        }
    }
    Ok(out)
}

fn kind_of(c: &IndexerConfig) -> IndexerKind {
    match (&c.torznab, &c.newznab, &c.native) {
        (Some(_), _, _) => IndexerKind::Torznab,
        (_, Some(_), _) => IndexerKind::Newznab,
        (_, _, Some(_)) => IndexerKind::Native,
        _ => IndexerKind::Definition,
    }
}

/// The store, or why an indexer cannot be changed without one.
pub(super) fn store_of(call: &Call) -> Result<crate::store::Store, Problem> {
    match &call.state.system.store {
        Some(s) if s.running() => Ok(s.clone()),
        _ => Err(Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The store has stopped: nothing can be changed. dredgr's log says why; restart dredgr.",
        )),
    }
}

fn store_failed(e: impl std::fmt::Display) -> Problem {
    crate::log!(Error, "changing an indexer in the store: {e}");
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The store refused the change; dredgr's log says why. Nothing was changed.",
    )
}

/// The definition an input names, read off the runtime's workers: one the folders offer, or, for
/// a change, the file the indexer runs on now when it names that one (a definition its source
/// dropped is kept for the indexers that use it, and they stay changeable).
async fn definition_for(call: &Call, input: &IndexerInput, at: Option<&str>) -> Result<Option<Arc<Summary>>, Problem> {
    let Some(id) = input.definition.clone().filter(|_| input.kind == IndexerKind::Definition) else { return Ok(None) };
    let catalogue = Arc::clone(&call.state.system.catalogue);
    let current = at
        .and_then(|raw| raw.parse::<u32>().ok())
        .and_then(|n| call.state.indexer(n))
        .and_then(|ix| ix.cfg.definition.clone())
        .filter(|p| p.file_stem().is_some_and(|s| s.to_str() == Some(id.as_str())));
    let found = {
        let id = id.clone();
        blocking(move || catalogue.find(&id).or_else(|| current.and_then(|p| catalogue.describe(&p).ok()))).await?
    };
    found.map(Some).ok_or_else(|| bad(format!("definition: no definition folder offers {id:?}.")))
}

/// Whether an indexer other than `id` is called `name` (letter case aside).
fn name_taken(call: &Call, id: Option<u32>, name: &str) -> bool {
    call.state.config.with(|c| {
        c.indexers.values().any(|ix| Some(ix.id) != id && ix.name.trim().to_lowercase() == name.to_lowercase())
    })
}

/// The indexer `cfg` as the request path will run it: its connections validated as the service
/// says and through the proxy or FlareSolverr that carries it (an indexer being
/// added or changed is tested so, its test as its searches will run), its session saved, and
/// taking over from `old` when it replaces one.
pub(crate) fn build(
    state: &crate::api::State,
    cfg: IndexerConfig,
    old: Option<&crate::indexer::Indexer>,
) -> Arc<crate::indexer::Indexer> {
    Arc::new(made(state, cfg, old, true))
}

/// [`build`]'s indexer, not shared; `saving`: whether it saves its session and back-off (not an
/// indexer only tested before it is saved, which has no id in the store yet).
fn made(
    state: &crate::api::State,
    cfg: IndexerConfig,
    old: Option<&crate::indexer::Indexer>,
    saving: bool,
) -> crate::indexer::Indexer {
    let sys = &state.system;
    let by = sys.carriage_for(&cfg);
    let limits =
        crate::transport::Limits { fixed: cfg.request_timeout_s.map(std::time::Duration::from_secs), ..sys.limits };
    let mut ix = crate::indexer::Indexer::with_limits(cfg, limits)
        .validating(sys.validation.clone())
        .globally(sys.global_proxy.clone())
        .by(by);
    if let Some(saver) = sys.saver.as_ref().filter(|_| saving) {
        ix = ix.saving(saver, None, None, None);
    }
    if let Some(old) = old {
        ix = ix.continuing(old);
    }
    ix
}

/// Swap in a snapshot with indexer `id` put in (or taken out, with None). Under the edit lock.
pub(crate) fn swap(state: &crate::api::State, id: u32, ix: Option<Arc<crate::indexer::Indexer>>) {
    let mut indexers = state.config.with(|c| c.indexers.clone());
    match ix {
        Some(ix) => indexers.insert(id, ix),
        None => indexers.remove(&id),
    };
    state.config.replace(crate::api::Snapshot { indexers });
}

/// Compile a definition indexer now, as a start does in the background, so its first
/// search does not wait for it; a definition that fails is logged as at start.
pub(crate) async fn compile(ix: &crate::indexer::Indexer) {
    if ix.is_generic() {
        return;
    }
    match ix.ready().await {
        Err(e) => crate::log!(Warn, "indexer {} ({}): {}", ix.id, ix.name, ix.redact(&e)),
        Ok(r) => {
            if let Some(why) = &r.unsupported {
                crate::log!(Warn, "indexer {} ({}): cannot be searched yet: {why}", ix.id, ix.name);
            }
        }
    }
}

/// The indexer the id `raw` names, for a change: 404 when there is none, 409 when the config file
/// has it.
fn changeable(call: &Call, raw: &str) -> Result<Arc<crate::indexer::Indexer>, Problem> {
    let ix = raw
        .parse::<u32>()
        .ok()
        .filter(|_| !raw.starts_with('+'))
        .and_then(|id| call.state.indexer(id))
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, format!("No indexer has the id {raw:?}.")))?;
    if ix.cfg.source == Source::File {
        return Err(Problem::new(
            StatusCode::CONFLICT,
            format!(
                "Indexer {} is listed in the config file, which is written to dredgr's store at each start: change or remove it there, then restart dredgr.",
                ix.id
            ),
        ));
    }
    Ok(ix)
}

pub(super) async fn create_indexer(call: Call, input: IndexerInput) -> Result<Indexer, Problem> {
    saved(&call, Body::Whole(Box::new(input)), None).await
}

pub(super) async fn update_indexer(call: Call, input: IndexerInput) -> Result<Indexer, Problem> {
    saved(&call, Body::Whole(Box::new(input)), Some(call.param("id"))).await
}

pub(super) async fn patch_indexer(call: Call, patch: IndexerPatch) -> Result<Indexer, Problem> {
    saved(&call, Body::Patch(patch), Some(call.param("id"))).await
}

/// [`save`], then the apps synced when it changed anything: after the compile, as the sync reads
/// the categories from the compiled definition.
async fn saved(call: &Call, body: Body, at: Option<&str>) -> Result<Indexer, Problem> {
    let (ix, changed) = save(call, body, at).await?;
    if changed {
        crate::sync::run::soon(&call.state, crate::sync::run::Which::All);
    }
    Ok(ix)
}

/// Some of an indexer's values to change: a JSON merge patch (RFC 7396) over the
/// indexer as an [`IndexerInput`] gives it, `settings` merged by name.
#[derive(serde::Deserialize, Debug, Clone, PartialEq)]
#[serde(transparent)]
pub struct IndexerPatch(pub serde_json::Map<String, serde_json::Value>);

impl crate::openapi::Schema for IndexerPatch {
    fn schema(c: &mut crate::openapi::Components) -> serde_json::Value {
        <IndexerInput as crate::openapi::Schema>::schema(c);
        c.component("IndexerPatch", |c| {
            let properties = c.built("IndexerInput").map_or(serde_json::Value::Null, |s| s["properties"].clone());
            serde_json::json!({
                "type": "object", "properties": properties, "additionalProperties": false,
                "description": "Some of an indexer's values to change, as a JSON merge patch (RFC 7396) of the indexer as `IndexerInput` gives it: a property left out keeps its value; null sets it as `PUT` leaving it out does (its default; a secret keeps its value); `generic` and `torrent` are merged property by property the same way. `settings` names only the settings that change, each once (a null value keeps it); the others keep their values.",
            })
        })
    }
}

impl IndexerPatch {
    /// The whole input the patch makes of the indexer `c`: `c` as an input (its secrets left out,
    /// so kept), the patch merged over it but for `settings`, which are the patch's alone (the
    /// others are kept by [`configure`]'s `keep`).
    fn over(&self, c: &IndexerConfig) -> Result<IndexerInput, Problem> {
        let mut patch = self.0.clone();
        let settings = patch.remove("settings");
        let mut whole = input_of(c);
        merge(&mut whole, &serde_json::Value::Object(patch));
        if let Some(s) = settings.filter(|s| !s.is_null()) {
            whole["settings"] = s;
        }
        serde_json::from_value(whole).map_err(|e| bad(format!("The body is not what this route takes: {e}.")))
    }
}

/// The indexer `c` as an [`IndexerInput`] (JSON) that [`configure`] makes `c` of again, without
/// its settings and its API key (kept when left out).
fn input_of(c: &IndexerConfig) -> serde_json::Value {
    let o = &c.options;
    let mut v = serde_json::json!({
        "name": c.name, "kind": kind_of(c).word(),
        "definition": c.definition.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).or_else(|| c.native.clone()),
        "baseUrl": c.base_url, "requestTimeoutSeconds": c.request_timeout_s, "tags": c.tags, "syncProfileId": c.sync_profile,
        "enable": o.enable, "priority": o.priority, "queryLimit": o.query_limit, "grabLimit": o.grab_limit,
        "limitsUnit": LimitsUnit::from(o.limits_unit).word(), "redirect": o.redirect, "vipExpiration": o.vip_expiration,
    });
    if o.has_torrent_options() {
        v["torrent"] = serde_json::json!({ "minimumSeeders": o.minimum_seeders, "seedRatio": o.seed_ratio, "seedTimeMinutes": o.seed_time_minutes, "packSeedTimeMinutes": o.pack_seed_time_minutes, "preferMagnetUrl": o.prefer_magnet_url });
    }
    if let Some((g, _)) = c.generic() {
        v["generic"] = serde_json::json!({ "apiPath": g.api_path, "additionalParameters": g.additional_parameters });
    }
    v
}

/// RFC 7396: `patch` merged into `target`; null removes a member, an object merges into one.
fn merge(target: &mut serde_json::Value, patch: &serde_json::Value) {
    let serde_json::Value::Object(p) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = serde_json::Value::Object(serde_json::Map::new());
    }
    if let serde_json::Value::Object(t) = target {
        for (k, v) in p {
            if v.is_null() {
                t.remove(k);
            } else {
                merge(t.entry(k.clone()).or_insert(serde_json::Value::Null), v);
            }
        }
    }
}

/// What a request gives of the indexer: all of it (`POST`, `PUT`), a patch over it (`PATCH`), or
/// the change of a bulk `PATCH /indexers` (made a patch over each indexer as it is).
enum Body {
    Whole(Box<IndexerInput>),
    Patch(IndexerPatch),
    Bulk(Arc<IndexersChange>),
}

/// Make an indexer, or change the one the path names: checked, written to the store, then
/// served. An
/// indexer that is enabled, of any kind, is tested first unless the request says `forceSave`
/// (as Prowlarr tests every enabled indexer it saves), outside the edit lock: on an
/// indexer of its own that saves nothing, whose session (a login's cookies, a native tracker's
/// token) and back-off the saved one takes over. A site that answers with no releases worked; one
/// whose login shows a captcha is refused with the way to answer it. A patch applies over the
/// indexer as it is; when another change came first, over that one instead. `at`: the id of the
/// indexer to change (None: a new one). Also gives whether anything changed; the caller syncs the
/// apps then.
async fn save(call: &Call, body: Body, at: Option<&str>) -> Result<(Indexer, bool), Problem> {
    let change = at.is_some();
    let changeable = || changeable(call, at.unwrap_or_default());
    let force = call.flag("forceSave")?;
    let store = store_of(call)?;
    let mut raced = 0;
    let (input, summary, mut edit, old) = loop {
        let (input, base) = match &body {
            Body::Whole(input) => (std::borrow::Cow::Borrowed(&**input), None),
            Body::Patch(patch) => {
                let base = changeable()?;
                (std::borrow::Cow::Owned(patch.over(&base.cfg)?), Some(base))
            }
            Body::Bulk(change) => {
                let base = changeable()?;
                (std::borrow::Cow::Owned(change.patch(&base.cfg).over(&base.cfg)?), Some(base))
            }
        };
        let summary = definition_for(call, &input, at).await?;
        let edit = call.state.system.edit.lock().await;
        if let Some(s) = summary.as_ref().filter(|s| !s.path.is_file()) {
            return Err(bad(format!(
                "definition: {:?} was removed by a refresh of the definitions just now (its source holds it no more).",
                s.id
            )));
        }
        let old = if change { Some(changeable()?) } else { None };
        if base.as_ref().zip(old.as_ref()).is_some_and(|(b, o)| !Arc::ptr_eq(b, o)) {
            raced += 1;
            if raced < 3 {
                continue;
            }
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "The indexer was changed by other requests three times while this one applied its patch: nothing was saved. Send the change again.",
            ));
        }
        break (input, summary, edit, old);
    };
    let keep = !matches!(body, Body::Whole(_));
    let configured = |old: Option<&Arc<crate::indexer::Indexer>>| {
        configure(&input, old.map(|o| &o.cfg), summary.as_deref(), &|n| name_taken(call, old.map(|o| o.id), n), keep)
    };
    let mut cfg = configured(old.as_ref())?;
    if let Some(old) = old.as_ref().filter(|o| o.cfg == cfg) {
        drop(edit);
        return Ok((indexer_of(old, summary.as_deref()), false));
    }
    let tested = if cfg.options.enable && !force {
        let tested = made(&call.state, cfg.clone(), old.as_deref(), false);
        drop(edit);
        let deadline = tokio::time::Instant::now() + call.state.deadline.get();
        if let Err(f) = tested.test(&call.state, deadline).await {
            crate::log!(
                Warn,
                "indexer {} not {} through the API: its test failed",
                cfg.name,
                if change { "changed" } else { "added" }
            );
            if tested.captcha().is_some() {
                return Err(Problem::typed(
                    ProblemType::Captcha,
                    "The indexer's test met a captcha at the site's login, so it was not saved. Send the request again with ?forceSave=true to save it untested, then fetch the captcha with POST /indexers/{id}/captcha and answer it with POST /indexers/{id}/captcha/answer.",
                    tested.redact(&f.message),
                ));
            }
            let why = tested.redact(&f.message);
            return Err(Problem::typed(
                ProblemType::TestFailed,
                format!(
                    "The indexer's test failed, so it was not saved: {why}. Correct it, or send the request again with ?forceSave=true to save it as it is."
                ),
                why,
            ));
        }
        edit = call.state.system.edit.lock().await;
        let now = if change { Some(changeable()?) } else { None };
        if !now.iter().zip(&old).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "The indexer was changed by another request while this one tested it: nothing was saved. Send the change again.",
            ));
        }
        cfg = configured(old.as_ref())?;
        Some(tested)
    } else {
        None
    };
    let row = cfg.clone();
    let written = store
        .call(move |c| {
            Ok(if change {
                crate::store::indexers::update(c, &row).map(|done| done.then_some(row.id))
            } else {
                crate::store::indexers::insert(c, &row).map(Some)
            })
        })
        .await
        .map_err(store_failed)?
        .map_err(|e| match e {
            crate::store::indexers::SyncError::UnknownTag(tag) => {
                bad(format!("tags: no tag has the id {tag}; `/tags` lists them."))
            }
            crate::store::indexers::SyncError::UnknownProfile(p) => {
                bad(format!("syncProfileId: no sync profile has the id {p}; `/syncprofiles` lists them."))
            }
            e => store_failed(e),
        })?;
    cfg.id = written.ok_or_else(|| store_failed(format!("indexer {} is not the API's in the store", cfg.id)))?;
    let ix = build(&call.state, cfg, tested.as_ref().or(old.as_deref()));
    if tested.is_some() {
        ix.save_now();
    }
    swap(&call.state, ix.id, Some(Arc::clone(&ix)));
    drop(edit);
    crate::log!(
        Info,
        "indexer {} ({}) {} through the API{}",
        ix.id,
        ix.name,
        if change { "changed" } else { "added" },
        if force { " (forceSave)" } else { "" }
    );
    compile(&ix).await;
    Ok((indexer_of(&ix, summary.as_deref()), true))
}

pub(super) async fn delete_indexer(call: Call) -> Result<NoContent, Problem> {
    let store = store_of(&call)?;
    let _edit = call.state.system.edit.lock().await;
    let old = changeable(&call, call.param("id"))?;
    let id = old.id;
    if !store.call(move |c| crate::store::indexers::delete(c, id)).await.map_err(store_failed)? {
        return Err(store_failed(format!("indexer {id} is not the API's in the store")));
    }
    swap(&call.state, id, None);
    crate::log!(Info, "indexer {id} ({}) deleted through the API", old.name);
    crate::sync::run::soon(&call.state, crate::sync::run::Which::All);
    Ok(NoContent)
}

/// Indexers a bulk route works on at the same time: each test waits on its own site, and the
/// edit lock keeps the changes themselves one at a time.
const AT_ONCE: usize = 16;

api_input! {
    /// One change for several indexers (`PATCH /indexers`): each value given is set on every
    /// indexer named, the others kept as each indexer has them.
    pub struct IndexersChange {
        /// The indexers to change, each once, at least one.
        pub ids: Vec<u32>,
        /// Enable (true) or disable (false) them; left out: each keeps its own.
        pub enable: Option<bool>,
        /// Their priority, 1 (the apps' first choice) to 50; left out: each keeps its own.
        pub priority: Option<u32>,
        /// Tags to add to each (ids `/tags` lists); the indexers' other tags are kept.
        pub tags_added: Option<Vec<u32>>,
        /// Tags to take off each; the indexers' other tags are kept.
        pub tags_removed: Option<Vec<u32>>,
    }
}

api_input! {
    /// Several indexers named by their ids (`POST /indexers/test`, `DELETE /indexers`).
    pub struct IndexerIds {
        /// The indexers, each once, at least one.
        pub ids: Vec<u32>,
    }
}

api_object! {
    /// What a bulk change did to one indexer.
    pub struct IndexerChanged {
        /// The indexer's id, as the request named it.
        pub id: u32,
        /// The indexer as `GET /indexers/{id}` shows it after the change (as it was when it
        /// already was as asked); null when it was not changed.
        pub indexer: Option<Indexer>,
        /// Why it was not changed, as `PATCH /indexers/{id}` would have answered: 400 its test
        /// failed or a value is not one it takes, 404 no indexer has the id, 409 the config file
        /// lists it or other requests changed it meanwhile, 500 the store refused. Null when it
        /// was changed (or already as asked).
        pub problem: Option<Problem>,
    }
}

api_object! {
    /// What the test of one of several indexers found.
    pub struct IndexerTested {
        /// The indexer's id, as the request named it.
        pub id: u32,
        /// What its test found, as `POST /indexers/{id}/test` answers; null when it was not
        /// tested.
        pub test: Option<IndexerTest>,
        /// Why it was not tested (404: no indexer has the id); null when it was.
        pub problem: Option<Problem>,
    }
}

api_object! {
    /// Whether one of several indexers was deleted.
    pub struct IndexerDeleted {
        /// The indexer's id, as the request named it.
        pub id: u32,
        /// Why it was not deleted (404: no indexer has the id; 409: the config file lists it);
        /// null when it was.
        pub problem: Option<Problem>,
    }
}

/// `ids` when they are a list of indexers a bulk route takes: at least one, each once.
fn bulk_ids(ids: &[u32]) -> Result<(), Problem> {
    if ids.is_empty() {
        return Err(bad("ids: name at least one indexer."));
    }
    let mut seen = std::collections::HashSet::with_capacity(ids.len());
    match ids.iter().find(|id| !seen.insert(**id)) {
        Some(id) => Err(bad(format!("ids: {id} is named twice; name each indexer once."))),
        None => Ok(()),
    }
}

impl IndexersChange {
    /// The patch this change makes of the indexer `c`: its tags with those added and removed.
    fn patch(&self, c: &IndexerConfig) -> IndexerPatch {
        let mut p = serde_json::Map::new();
        if let Some(on) = self.enable {
            p.insert("enable".into(), on.into());
        }
        if let Some(n) = self.priority {
            p.insert("priority".into(), n.into());
        }
        let (added, removed) =
            (self.tags_added.as_deref().unwrap_or_default(), self.tags_removed.as_deref().unwrap_or_default());
        if !added.is_empty() || !removed.is_empty() {
            let tags: Vec<u32> = c.tags.iter().chain(added).filter(|t| !removed.contains(t)).copied().collect();
            p.insert("tags".into(), tags.into());
        }
        IndexerPatch(p)
    }
}

/// `work` for each of `ids`, [`AT_ONCE`] at a time, the answers in the order of `ids`. Each runs
/// as a task of its own, so one started finishes even when the client goes away.
async fn each<T, F, W>(call: Call, ids: &[u32], work: W) -> Result<Vec<T>, Problem>
where
    T: Send + 'static,
    F: std::future::Future<Output = T> + Send + 'static,
    W: Fn(Arc<Call>, u32) -> F,
{
    let call = Arc::new(call);
    let gate = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    let tasks: Vec<_> = ids
        .iter()
        .map(|&id| {
            let (gate, run) = (Arc::clone(&gate), work(Arc::clone(&call), id));
            tokio::spawn(async move {
                let _turn = gate.acquire_owned().await;
                run.await
            })
        })
        .collect();
    let mut out = Vec::with_capacity(tasks.len());
    for t in tasks {
        out.push(t.await.map_err(|e| {
            Problem::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("A part of the request failed: {e}. dredgr's log may say more."),
            )
        })?);
    }
    Ok(out)
}

/// Change several indexers at once: each as `PATCH /indexers/{id}` with the change (tested
/// as it would test them, unless `forceSave`), one at a time under the edit lock and their tests
/// [`AT_ONCE`] at a time; then one sync of the apps for all of them.
pub(super) async fn change_indexers(call: Call, change: IndexersChange) -> Result<Vec<IndexerChanged>, Problem> {
    bulk_ids(&change.ids)?;
    let (added, removed) =
        (change.tags_added.as_deref().unwrap_or_default(), change.tags_removed.as_deref().unwrap_or_default());
    if change.enable.is_none() && change.priority.is_none() && added.is_empty() && removed.is_empty() {
        return Err(bad("Give a change: enable, priority, tagsAdded or tagsRemoved."));
    }
    if let Some(t) = added.iter().find(|t| removed.contains(t)) {
        return Err(bad(format!("tagsAdded, tagsRemoved: tag {t} is in both; name it in one.")));
    }
    if let Some(p) = change
        .priority
        .and_then(|priority| crate::config::IndexerOptions { priority, ..Default::default() }.problem(false))
    {
        return Err(bad(format!("{}: {}.", p.api, p.why)));
    }
    call.flag("forceSave")?;
    let store = store_of(&call)?;
    let wanted = added.to_vec();
    let unknown = store
        .call(move |c| {
            for t in wanted {
                if crate::store::tags::get(c, t)?.is_none() {
                    return Ok(Some(t));
                }
            }
            Ok(None)
        })
        .await
        .map_err(store_failed)?;
    if let Some(t) = unknown {
        return Err(bad(format!("tagsAdded: no tag has the id {t}; `/tags` lists them.")));
    }
    let state = Arc::clone(&call.state);
    let ids = change.ids.clone();
    let change = Arc::new(change);
    let done = each(call, &ids, |call, id| {
        let change = Arc::clone(&change);
        async move {
            match save(&call, Body::Bulk(change), Some(&id.to_string())).await {
                Ok((ix, changed)) => (IndexerChanged { id, indexer: Some(ix), problem: None }, changed),
                Err(p) => (IndexerChanged { id, indexer: None, problem: Some(p) }, false),
            }
        }
    })
    .await?;
    if done.iter().any(|(_, changed)| *changed) {
        crate::sync::run::soon(&state, crate::sync::run::Which::All);
    }
    Ok(done.into_iter().map(|(d, _)| d).collect())
}

/// Test several indexers at once, each as `POST /indexers/{id}/test` does, [`AT_ONCE`] at a time.
pub(super) async fn test_indexers(call: Call, which: IndexerIds) -> Result<Vec<IndexerTested>, Problem> {
    bulk_ids(&which.ids)?;
    each(call, &which.ids, |call, id| async move {
        match test_one(&call, &id.to_string()).await {
            Ok(t) => IndexerTested { id, test: Some(t), problem: None },
            Err(p) => IndexerTested { id, test: None, problem: Some(p) },
        }
    })
    .await
}

/// Test every enabled indexer, each as `POST /indexers/{id}/test` does, from the state alone:
/// Prowlarr's `POST /api/v1/indexer/testall` (`crate::prowlarr_api`), which tests only
/// the enabled ones. By id; none enabled: none tested.
pub(crate) async fn test_enabled(state: Arc<crate::api::State>) -> Result<Vec<IndexerTested>, Problem> {
    let ids: Vec<u32> = indexers_by_id(&state).iter().filter(|ix| ix.cfg.options.enable).map(|ix| ix.id).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let call = Call {
        state,
        params: Vec::new(),
        query: Default::default(),
        query_text: String::new(),
        body: Default::default(),
        json: false,
        headers: Default::default(),
        via: super::Via::Key,
        peer: None,
    };
    test_indexers(call, IndexerIds { ids }).await
}

/// Delete several indexers at once: those the API made, in one write to the store (all or none),
/// then one sync of the apps. The config file's and unknown ids are answered as not deleted.
pub(super) async fn delete_indexers(call: Call, which: IndexerIds) -> Result<Vec<IndexerDeleted>, Problem> {
    bulk_ids(&which.ids)?;
    let store = store_of(&call)?;
    let _edit = call.state.system.edit.lock().await;
    let mut out: Vec<IndexerDeleted> =
        which.ids.iter().map(|&id| IndexerDeleted { id, problem: changeable(&call, &id.to_string()).err() }).collect();
    let ids: Vec<u32> = out.iter().filter(|d| d.problem.is_none()).map(|d| d.id).collect();
    if ids.is_empty() {
        return Ok(out);
    }
    let done = store.call(move |c| crate::store::indexers::delete_all(c, &ids)).await.map_err(store_failed)?;
    let mut indexers = call.state.config.with(|c| c.indexers.clone());
    let mut gone = done.into_iter();
    for d in out.iter_mut().filter(|d| d.problem.is_none()) {
        if gone.next() == Some(true) {
            if let Some(ix) = indexers.remove(&d.id) {
                crate::log!(Info, "indexer {} ({}) deleted through the API", d.id, ix.name);
            }
        } else {
            d.problem = Some(store_failed(format!("indexer {} is not the API's in the store", d.id)));
        }
    }
    call.state.config.replace(crate::api::Snapshot { indexers });
    crate::sync::run::soon(&call.state, crate::sync::run::Which::All);
    Ok(out)
}

api_object! {
    /// What a test of an indexer found: whether the site answered a search as the apps' RSS check
    /// asks it (`t=search` without terms) with releases.
    pub struct IndexerTest {
        /// Whether the indexer works: the site answered with at least one release.
        pub ok: bool,
        /// How many releases the site's answer held.
        pub releases: u32,
        /// Why the indexer does not work, when it does not; null when it does.
        pub reason: Option<String>,
        /// Until when dredgr leaves the site alone after the test (searches are answered with a
        /// back-off notice meanwhile); null when it is not in back-off. A test that works ends a
        /// back-off; one that fails starts one.
        pub disabled_until: Option<DateTime>,
        /// The captcha the site's login showed, when the test met one: answer it with `POST
        /// /indexers/{id}/captcha/answer`. Null when none waits.
        pub captcha: Option<Captcha>,
    }
}

/// Test an indexer: one search as an app's RSS check sends it, sent even while the indexer is in
/// back-off, its outcome put into the back-off (`Indexer::test`). A Generic site is run
/// on an indexer made anew, so its caps are fetched again first. Works for the config file's
/// indexers too: a test changes no setting.
pub(super) async fn test_indexer(call: Call) -> Result<IndexerTest, Problem> {
    test_one(&call, call.param("id")).await
}

/// [`test_indexer`] of the indexer the id `raw` names.
async fn test_one(call: &Call, raw: &str) -> Result<IndexerTest, Problem> {
    let missing = || Problem::new(StatusCode::NOT_FOUND, format!("No indexer has the id {raw:?}."));
    let id = raw.parse::<u32>().ok().filter(|_| !raw.starts_with('+')).ok_or_else(missing)?;
    let ix = if call.state.indexer(id).is_some_and(|ix| ix.is_generic()) {
        let _edit = call.state.system.edit.lock().await;
        let old = call.state.indexer(id).ok_or_else(missing)?;
        let ix = Arc::new(old.renewed());
        swap(&call.state, id, Some(Arc::clone(&ix)));
        ix
    } else {
        call.state.indexer(id).ok_or_else(missing)?
    };
    tested(call, &ix).await
}

/// Run the test action on `ix` and say what it found, with the captcha it met.
async fn tested(call: &Call, ix: &crate::indexer::Indexer) -> Result<IndexerTest, Problem> {
    let deadline = tokio::time::Instant::now() + call.state.deadline.get();
    let result = ix.test(&call.state, deadline).await;
    let now = crate::indexer::UnixMs::now();
    let disabled_until = ix.disabled(now).map(|(_, until)| at(until));
    let captcha = ix.captcha().map(captcha_of);
    let test = match &result {
        Ok(r) if r.is_empty() => {
            IndexerTest { ok: false, releases: 0, reason: Some(EMPTY.into()), disabled_until, captcha }
        }
        Ok(r) => IndexerTest {
            ok: true,
            releases: u32::try_from(r.len()).unwrap_or(u32::MAX),
            reason: None,
            disabled_until,
            captcha,
        },
        Err(f) => IndexerTest {
            ok: false,
            releases: 0,
            reason: Some(ix.redact(&f.message).into_owned()),
            disabled_until,
            captcha,
        },
    };
    crate::log!(
        Info,
        "indexer {} ({}) tested through the API: {}",
        ix.id,
        ix.name,
        if test.ok { "works" } else { "does not work" }
    );
    Ok(test)
}

/// Test the indexer `input` gives without saving it: made as a save makes it (its values checked
/// as for `POST /indexers`, carried by the proxy its tags pick), tested as a save tests it, then
/// dropped. Nothing outlives the call: no id, session, back-off or captcha to answer later, so the
/// answer has no `disabledUntil` and a captcha is told as the reason. The name is not checked
/// against the other indexers' (a test does not take it; the save does), nor the tags and sync
/// profile against the store's (a save refuses unknown ones; a test runs the same without them).
pub(super) async fn test_unsaved(call: Call, input: IndexerInput) -> Result<IndexerTest, Problem> {
    let summary = definition_for(&call, &input, None).await?;
    let cfg = configure(&input, None, summary.as_deref(), &|_| false, false)?;
    let ix = {
        let _edit = call.state.system.edit.lock().await;
        made(&call.state, cfg, None, false)
    };
    let deadline = tokio::time::Instant::now() + call.state.deadline.get();
    let result = ix.test(&call.state, deadline).await;
    let test = match &result {
        Ok(r) if r.is_empty() => {
            IndexerTest { ok: false, releases: 0, reason: Some(EMPTY.into()), disabled_until: None, captcha: None }
        }
        Ok(r) => IndexerTest {
            ok: true,
            releases: u32::try_from(r.len()).unwrap_or(u32::MAX),
            reason: None,
            disabled_until: None,
            captcha: None,
        },
        Err(_) if ix.captcha().is_some() => IndexerTest {
            ok: false,
            releases: 0,
            reason: Some(UNSAVED_CAPTCHA.into()),
            disabled_until: None,
            captcha: None,
        },
        Err(f) => IndexerTest {
            ok: false,
            releases: 0,
            reason: Some(ix.redact(&f.message).into_owned()),
            disabled_until: None,
            captcha: None,
        },
    };
    crate::log!(
        Info,
        "indexer {} tested through the API before it was saved: {}",
        ix.name,
        if test.ok { "works" } else { "does not work" }
    );
    Ok(test)
}

/// A test's reason when the site answered without a release.
const EMPTY: &str = "The site answered, but with no releases: check the indexer's settings (categories, freeleech only and the like) and the site itself.";

/// A test's reason when an unsaved indexer's login met a captcha: only a saved one can answer it.
const UNSAVED_CAPTCHA: &str =
    "The site's login asks for a captcha, which can be answered only once the indexer is saved.";

api_object! {
    /// A captcha the site's login page shows, waiting for the user's answer.
    pub struct Captcha {
        /// Names this captcha (its page, cookies and image): the answer gives it back, and is
        /// taken only while this captcha still waits.
        pub id: String,
        /// The image's type as the site sent it (`image/gif`): show `imageData` as a `data:` URL
        /// of this type.
        pub content_type: String,
        /// The image as the site sent it, in base64 (standard alphabet, padded).
        pub image_data: String,
    }
}

api_object! {
    /// The captcha waiting for an answer, if any.
    pub struct CaptchaCheck {
        /// The captcha; null when none waits (or, after a fetch, when the login page shows none
        /// this time: the next login then sends that page without one).
        pub captcha: Option<Captcha>,
    }
}

api_input! {
    /// The answer to the captcha an indexer's login page shows.
    pub struct CaptchaAnswer {
        /// The captcha's `id`, as dredgr gave it with the image.
        pub captcha_id: String,
        /// What the image shows, as the user read it.
        pub answer: String,
    }
}

fn captcha_of(c: crate::indexer::Captcha) -> Captcha {
    Captcha { id: c.id, content_type: c.content_type, image_data: dredgr_engine::filter::base64_encode(&c.image) }
}

/// The indexer the path names, when its login can show a captcha: 404 for no such indexer,
/// 400 for one whose login shows none (compiled first: no request to the site).
async fn captcha_indexer(call: &Call) -> Result<Arc<crate::indexer::Indexer>, Problem> {
    let raw = call.param("id");
    let ix = raw
        .parse::<u32>()
        .ok()
        .filter(|_| !raw.starts_with('+'))
        .and_then(|id| call.state.indexer(id))
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, format!("No indexer has the id {raw:?}.")))?;
    if let Err(e) = ix.ready().await {
        return Err(bad(format!("Indexer {} cannot be used: {}", ix.id, ix.redact(&e))));
    }
    if ix.takes_captcha() != Some(true) {
        return Err(bad(format!("Indexer {}'s login shows no captcha.", ix.id)));
    }
    Ok(ix)
}

/// The captcha waiting in the indexer's session: what its last login met, or the
/// last fetch got. Nothing is asked of the site.
pub(super) async fn get_captcha(call: Call) -> Result<CaptchaCheck, Problem> {
    let ix = captcha_indexer(&call).await?;
    Ok(CaptchaCheck { captcha: ix.captcha().map(captcha_of) })
}

/// Fetch the login page and its captcha now (Prowlarr's `checkCaptcha`), kept for
/// the next login in place of any captcha kept before.
pub(super) async fn fetch_captcha(call: Call) -> Result<CaptchaCheck, Problem> {
    let ix = captcha_indexer(&call).await?;
    let deadline = tokio::time::Instant::now() + call.state.deadline.get();
    match ix.fetch_captcha(&call.state, deadline).await {
        Ok(c) => {
            crate::log!(
                Info,
                "indexer {} ({}): captcha fetched through the API: {}",
                ix.id,
                ix.name,
                if c.is_some() { "one shown" } else { "none shown" }
            );
            Ok(CaptchaCheck { captcha: c.map(captcha_of) })
        }
        Err(f) => Err(Problem::new(
            StatusCode::BAD_GATEWAY,
            format!("The site's login page or captcha could not be fetched: {}", ix.redact(&f.message)),
        )),
    }
}

/// Answer the waiting captcha and log in with it at once, through the test action: the session
/// that login gets is the indexer's from then on.
pub(super) async fn answer_captcha(call: Call, input: CaptchaAnswer) -> Result<IndexerTest, Problem> {
    let ix = captcha_indexer(&call).await?;
    if input.answer.is_empty() {
        return Err(bad("answer: empty; type what the image shows."));
    }
    if let Err(now) = ix.answer_captcha(&input.captcha_id, &input.answer) {
        let detail = match now {
            Some(_) => format!(
                "Another captcha waits for indexer {} now (a login met a new one since this one was shown): nothing was sent. `GET /indexers/{}/captcha` shows it.",
                ix.id, ix.id
            ),
            None => format!(
                "No captcha waits for indexer {}: nothing was sent. `POST /indexers/{}/captcha` fetches one.",
                ix.id, ix.id
            ),
        };
        return Err(Problem::new(StatusCode::CONFLICT, detail));
    }
    crate::log!(Info, "indexer {} ({}): captcha answered through the API", ix.id, ix.name);
    tested(&call, &ix).await
}
