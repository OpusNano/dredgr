//! Prowlarr's indexer routes: `GET /api/v1/indexer` (IndexerResource,
//! by name), `GET /api/v1/indexerstatus` (the indexers failing now) and `POST
//! /api/v1/indexer/testall` (each enabled indexer tested as `POST /dredgr/v1/indexers/{id}/test`
//! tests it), from the indexers as configured (`crate::native::indexers`). The shapes are the
//! recorded ones (`verify/golden/<prowlarr>/api/api.json`); what dredgr shows otherwise is in
//! `verify/EXPLAINED.toml` (`prowlarr-api-indexers`).

use std::sync::Arc;

use dredgr_engine::categories::{self, CategoryMap};
use dredgr_engine::definition::Privacy;
use serde::Serialize;
use serde_json::{Value, json};

use crate::api::State;
use crate::indexer::{Engine, Indexer, Ready, UnixMs};
use crate::openapi::DateTime;

/// One of an indexer's settings as Prowlarr's `fields` list it. Help texts are left out (they
/// are Prowlarr's form's); a value dredgr keeps secret is left out as Prowlarr leaves out a null.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Field {
    order: u32,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
    r#type: &'static str,
    advanced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    select_options: Option<Vec<SelectOption>>,
    privacy: &'static str,
    is_float: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    hidden: Option<&'static str>,
}

#[derive(Serialize)]
struct SelectOption {
    value: u32,
    name: String,
    order: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

impl Field {
    fn new(name: &str, label: &str, r#type: &'static str, value: Option<Value>) -> Field {
        Field {
            order: 0,
            name: name.into(),
            label: (!label.is_empty()).then(|| label.into()),
            unit: None,
            value,
            r#type,
            advanced: false,
            select_options: None,
            privacy: "normal",
            is_float: false,
            hidden: None,
        }
    }

    fn advanced(mut self) -> Field {
        self.advanced = true;
        self
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Category {
    id: u32,
    name: String,
    sub_categories: Vec<Category>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    limits_max: u32,
    limits_default: u32,
    categories: Vec<Category>,
    supports_raw_search: bool,
    search_params: Vec<String>,
    tv_search_params: Vec<String>,
    movie_search_params: Vec<String>,
    music_search_params: Vec<String>,
    book_search_params: Vec<String>,
}

/// Prowlarr's IndexerStatusResource: an indexer failing now, since when, and its back-off.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct IndexerStatus {
    indexer_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    disabled_till: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    most_recent_failure: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    initial_failure: Option<DateTime>,
}

/// Prowlarr's IndexerResource with dredgr's values. `added` is left out: dredgr does not keep
/// when an indexer was made.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct IndexerResource {
    id: u32,
    name: String,
    fields: Vec<Field>,
    implementation_name: String,
    implementation: String,
    config_contract: String,
    info_link: String,
    tags: Vec<u32>,
    indexer_urls: Vec<String>,
    legacy_urls: Vec<String>,
    definition_name: String,
    description: String,
    language: String,
    encoding: String,
    enable: bool,
    redirect: bool,
    supports_rss: bool,
    supports_search: bool,
    supports_redirect: bool,
    supports_pagination: bool,
    app_profile_id: u32,
    protocol: &'static str,
    privacy: &'static str,
    capabilities: Capabilities,
    priority: u32,
    download_client_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<IndexerStatus>,
    sort_name: String,
}

/// The status of `ix` while it is failing (from its first failure until the site answers again,
/// as Prowlarr keeps one); `disabledTill` while its back-off lasts.
fn status_of(ix: &Indexer) -> Option<IndexerStatus> {
    let s = ix.status(UnixMs::now());
    let since = s.failing_since?;
    Some(IndexerStatus {
        indexer_id: ix.id,
        disabled_till: s.disabled_until.map(at),
        most_recent_failure: s.last_failure.map(|(t, _)| at(t)),
        initial_failure: Some(at(since)),
    })
}

fn at(secs: i64) -> DateTime {
    DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64))
}

/// `GET /api/v1/indexerstatus`: the indexers failing now, by id.
pub(super) fn statuses(state: &State) -> Vec<IndexerStatus> {
    crate::native::indexers::indexers_by_id(state).iter().filter_map(|ix| status_of(ix)).collect()
}

/// `GET /api/v1/indexer`: every indexer, by name as Prowlarr lists them. Read as the apps' sync
/// reads them: a definition compiled once; an enabled Generic site's caps fetched when no search
/// has fetched them yet (Prowlarr has them from the add), all at once, a site in back-off not
/// asked; a disabled one's only if fetched before.
pub(super) async fn list(state: &Arc<State>) -> Vec<IndexerResource> {
    let tasks: Vec<_> = crate::native::indexers::indexers_by_id(state)
        .into_iter()
        .map(|ix| {
            let state = Arc::clone(state);
            tokio::spawn(async move {
                let ready = match ix.ready_now() {
                    Some(r) => Some(r),
                    None if ix.is_generic() && ix.cfg.options.enable => {
                        ix.ready_for(&state, tokio::time::Instant::now() + state.deadline.get(), true).await.ok()
                    }
                    None if ix.is_generic() => None,
                    None => ix.ready().await.ok(),
                };
                resource(&ix, ready.as_deref())
            })
        })
        .collect();
    let mut out = Vec::with_capacity(tasks.len());
    for t in tasks {
        if let Ok(r) = t.await {
            out.push(r);
        }
    }
    out.sort_by(|a, b| a.sort_name.cmp(&b.sort_name).then(a.id.cmp(&b.id)));
    out
}

/// `POST /api/v1/indexer/testall`: Prowlarr's ProviderTestAllResult of each enabled indexer, by
/// id, and whether every one passed (Prowlarr answers 400 otherwise).
pub(super) async fn test_all(state: Arc<State>) -> Result<(Vec<Value>, bool), crate::native::Problem> {
    let tested = crate::native::indexers::test_enabled(state).await?;
    let mut all_ok = true;
    let out = tested
        .into_iter()
        .map(|t| {
            let why = match (&t.test, &t.problem) {
                (Some(test), _) if test.ok => None,
                (Some(test), _) => Some(test.reason.clone().unwrap_or_else(|| "The indexer does not work.".into())),
                (None, Some(p)) => Some(p.detail.clone()),
                (None, None) => Some("The indexer was not tested.".into()),
            };
            all_ok &= why.is_none();
            let failures: Vec<Value> =
                why.into_iter().map(|w| json!({"propertyName": "", "errorMessage": w, "severity": "error"})).collect();
            json!({"id": t.id, "isValid": failures.is_empty(), "validationFailures": failures})
        })
        .collect();
    Ok((out, all_ok))
}

/// .NET's `Encoding.EncodingName` of a definition's encoding, as Prowlarr shows it; another
/// encoding by its own name.
fn encoding_name(encoding: &str) -> String {
    let name = match encoding.to_ascii_lowercase().as_str() {
        "" | "utf-8" | "utf8" => "Unicode (UTF-8)",
        "windows-1251" => "Cyrillic (Windows)",
        "windows-1250" => "Central European (Windows)",
        "iso-8859-2" => "Central European (ISO)",
        "windows-1252" => "Western European (Windows)",
        "iso-8859-1" => "Western European (ISO)",
        "windows-874" | "tis-620" => "Thai (Windows)",
        "windows-1255" => "Hebrew (Windows)",
        "windows-1256" => "Arabic (Windows)",
        _ => return encoding.to_string(),
    };
    name.into()
}

fn privacy_word(p: Option<Privacy>) -> &'static str {
    match p {
        Some(Privacy::Public) => "public",
        Some(Privacy::SemiPrivate) => "semiPrivate",
        Some(Privacy::Private) | None => "private",
    }
}

/// A search parameter as Prowlarr's capabilities name it (`imdbid` is `imdbId`).
fn param_name(p: &str) -> String {
    match p {
        "imdbid" => "imdbId",
        "tvdbid" => "tvdbId",
        "tmdbid" => "tmdbId",
        "tvmazeid" => "tvMazeId",
        "rid" => "rId",
        "traktid" => "traktId",
        "doubanid" => "doubanId",
        other => other,
    }
    .into()
}

/// The categories of a mapping, as Prowlarr's capabilities list them (observed): in the order
/// of the mappings, each standard category under its parent (the parent listed when first
/// met), each mapping's custom category after it, flat.
fn categories_of(map: &CategoryMap) -> Vec<Category> {
    let name = |id: u32| categories::STANDARD.iter().find(|(i, _)| *i == id).map_or("", |(_, n)| *n).to_string();
    let mut out: Vec<Category> = Vec::new();
    for m in &map.mappings {
        let p = categories::parent(m.standard);
        let at = match out.iter().position(|c| c.id == p && c.id < categories::CUSTOM_BASE) {
            Some(i) => i,
            None => {
                out.push(Category { id: p, name: name(p), sub_categories: Vec::new() });
                out.len() - 1
            }
        };
        if m.standard != p && !out[at].sub_categories.iter().any(|c| c.id == m.standard) {
            out[at].sub_categories.push(Category {
                id: m.standard,
                name: name(m.standard),
                sub_categories: Vec::new(),
            });
        }
        if let (Some(id), Some(desc)) = (m.custom, m.desc.as_deref()) {
            out.push(Category { id, name: desc.to_string(), sub_categories: Vec::new() });
        }
    }
    out
}

fn capabilities(ready: Option<&Ready>) -> Capabilities {
    let names = |p: &[&str]| p.iter().map(|p| param_name(p)).collect::<Vec<_>>();
    // A Generic mode lists `q` first even where the site does not (as its caps document).
    let generic = |m: &dredgr_engine::newznab::Mode| {
        if !m.available() {
            return Vec::new();
        }
        std::iter::once("q").chain(m.params.iter().copied().filter(|&p| p != "q")).map(param_name).collect()
    };
    let from_caps = |c: &dredgr_engine::newznab::Caps, limits: (u32, u32)| Capabilities {
        limits_max: limits.1,
        limits_default: limits.0,
        categories: categories_of(&c.map),
        supports_raw_search: c.raw_search,
        search_params: generic(&c.search),
        tv_search_params: generic(&c.tv),
        movie_search_params: generic(&c.movie),
        music_search_params: generic(&c.music),
        book_search_params: generic(&c.book),
    };
    match ready.map(|r| &r.engine) {
        Some(Engine::Definition { def, .. }) => {
            let m = &def.definition.caps.modes;
            let mode = |p: &Option<Vec<String>>| {
                p.as_ref().map(|p| names(&p.iter().map(String::as_str).collect::<Vec<_>>())).unwrap_or_default()
            };
            Capabilities {
                limits_max: 100,
                limits_default: 100,
                categories: categories_of(&def.categories),
                supports_raw_search: def.definition.caps.allow_raw_search,
                search_params: mode(&m.search),
                tv_search_params: mode(&m.tv_search),
                movie_search_params: mode(&m.movie_search),
                music_search_params: mode(&m.music_search),
                book_search_params: mode(&m.book_search),
            }
        }
        // Prowlarr's capabilities of a Generic site keep 100 and 100, whatever its caps say
        // (observed; its caps document has the site's).
        Some(Engine::Torznab(site)) => from_caps(&site.caps, (100, 100)),
        Some(Engine::Native(native)) => from_caps(native.caps(), native.caps().limits.unwrap_or((100, 100))),
        // Not read yet (a disabled Generic site is never asked): Prowlarr's empty capabilities.
        None => Capabilities {
            limits_max: 100,
            limits_default: 100,
            categories: Vec::new(),
            supports_raw_search: false,
            search_params: vec!["q".into()],
            tv_search_params: Vec::new(),
            movie_search_params: Vec::new(),
            music_search_params: Vec::new(),
            book_search_params: Vec::new(),
        },
    }
}

/// The base and torrent settings every Prowlarr indexer has, in Prowlarr's order from `order`.
fn limits_fields(ix: &Indexer) -> Vec<Field> {
    let o = &ix.cfg.options;
    let unit = match o.limits_unit {
        crate::config::LimitsUnit::Day => 0,
        crate::config::LimitsUnit::Hour => 1,
    };
    let mut limits_unit = Field::new("baseSettings.limitsUnit", "Limits Unit", "select", Some(json!(unit))).advanced();
    limits_unit.select_options = Some(
        ["Day", "Hour"]
            .iter()
            .zip(0..)
            .map(|(n, v)| SelectOption { value: v, name: (*n).into(), order: v, hint: Some(format!("({v})")) })
            .collect(),
    );
    let mut query_timeout =
        Field::new("baseSettings.queryTimeout", "Query Timeout", "number", ix.cfg.request_timeout_s.map(|v| json!(v)))
            .advanced();
    query_timeout.unit = Some("seconds");
    vec![
        Field::new("baseSettings.queryLimit", "Query Limit", "number", o.query_limit.map(|v| json!(v))).advanced(),
        Field::new("baseSettings.grabLimit", "Grab Limit", "number", o.grab_limit.map(|v| json!(v))).advanced(),
        limits_unit,
        query_timeout,
    ]
}

fn torrent_fields(ix: &Indexer) -> Vec<Field> {
    let o = &ix.cfg.options;
    let mut ratio = Field::new("torrentBaseSettings.seedRatio", "Seed Ratio", "number", o.seed_ratio.map(|v| json!(v)));
    ratio.is_float = true;
    let mut seed =
        Field::new("torrentBaseSettings.seedTime", "Seed Time", "number", o.seed_time_minutes.map(|v| json!(v)))
            .advanced();
    seed.unit = Some("minutes");
    let mut pack = Field::new(
        "torrentBaseSettings.packSeedTime",
        "Pack Seed Time",
        "number",
        o.pack_seed_time_minutes.map(|v| json!(v)),
    )
    .advanced();
    pack.unit = Some("minutes");
    vec![
        Field::new(
            "torrentBaseSettings.appMinimumSeeders",
            "Apps Minimum Seeders",
            "number",
            o.minimum_seeders.map(|v| json!(v)),
        )
        .advanced(),
        ratio,
        seed,
        pack,
        Field::new(
            "torrentBaseSettings.preferMagnetUrl",
            "Prefer Magnet URL",
            "checkbox",
            Some(json!(o.prefer_magnet_url)),
        )
        .advanced(),
    ]
}

/// Numbered from `from`, as Prowlarr numbers each group of fields.
fn numbered(fields: Vec<Field>, from: u32) -> impl Iterator<Item = Field> {
    fields.into_iter().zip(from..).map(|(mut f, n)| {
        f.order = n;
        f
    })
}

/// A Generic site's fields, in Prowlarr's order (recorded for Torznab; Newznab's from its schema).
fn generic_fields(ix: &Indexer, g: &crate::config::TorznabConfig, usenet: bool) -> Vec<Field> {
    let c = &ix.cfg;
    let mut key =
        Field::new("apiKey", "API Key", "textbox", g.api_key.as_deref().is_none_or(str::is_empty).then(|| json!("")));
    key.privacy = "apiKey";
    let mut fields = vec![
        Field::new("baseUrl", "Url", "textbox", Some(json!(c.base_url))),
        Field::new("apiPath", "API Path", "textbox", Some(json!(g.api_path))).advanced(),
        key,
    ];
    if !usenet {
        fields.extend(torrent_fields(ix));
    }
    fields.push(
        Field::new(
            "additionalParameters",
            "Additional Parameters",
            "textbox",
            Some(json!(g.additional_parameters.clone().unwrap_or_default())),
        )
        .advanced(),
    );
    fields.push(Field::new(
        "vipExpiration",
        "VIP Expiration",
        "textbox",
        Some(json!(c.options.vip_expiration.clone().unwrap_or_default())),
    ));
    fields.extend(limits_fields(ix));
    numbered(fields, 0).collect()
}

/// A setting's value as Prowlarr's field holds it: a checkbox's a boolean, a select's the index
/// of its option, a multi-select's the indexes; a secret left out.
fn setting_value(kind: &str, options: &[(String, String)], value: Option<&str>, secret: bool) -> Option<Value> {
    let index = |v: &str| options.iter().position(|(k, _)| k == v).map(|i| json!(i));
    match kind {
        _ if secret => None,
        "checkbox" => Some(json!(value.is_some_and(|v| v.eq_ignore_ascii_case("true")))),
        "number" => value.and_then(|v| {
            v.trim().parse::<i64>().map(|n| json!(n)).or_else(|_| v.trim().parse::<f64>().map(|n| json!(n))).ok()
        }),
        "select" => value.and_then(index),
        "multi-select" => value.map(|v| Value::Array(v.split(',').filter_map(index).collect())),
        _ => value.map(|v| json!(v)),
    }
}

fn select_options(options: &[(String, String)]) -> Option<Vec<SelectOption>> {
    (!options.is_empty()).then(|| {
        options
            .iter()
            .zip(0..)
            .map(|((_, label), n)| SelectOption { value: n, name: label.clone(), order: n, hint: None })
            .collect()
    })
}

fn field_type(kind: &str) -> &'static str {
    match kind {
        "password" => "password",
        "checkbox" => "checkbox",
        "number" => "number",
        "select" => "select",
        "multi-select" => "tag",
        k if k.starts_with("info") => "info",
        _ => "textbox",
    }
}

/// A definition's fields as Prowlarr's Cardigann lists them (its schema, recorded): the
/// definition, the address, the base and torrent settings, then the definition's own settings.
fn definition_fields(ix: &Indexer, id: &str, ready: Option<&Ready>) -> Vec<Field> {
    let c = &ix.cfg;
    let mut file = Field::new("definitionFile", "", "textbox", Some(json!(id)));
    file.hidden = Some("hidden");
    let mut fields: Vec<Field> = vec![file, Field::new("baseUrl", "Base Url", "select", Some(json!(c.base_url)))];
    fields.extend(limits_fields(ix));
    if !c.usenet() {
        fields.extend(torrent_fields(ix));
    }
    let mut fields: Vec<Field> = numbered(fields, 0).collect();
    let Some(Engine::Definition { def, .. }) = ready.map(|r| &r.engine) else { return fields };
    let declared = crate::catalogue::settings_of(&def.definition);
    let own = declared.iter().map(|d| {
        let value = c.settings.iter().find(|(n, _)| *n == d.name).map(|(_, v)| v.as_str()).or(d.default.as_deref());
        let secret = crate::catalogue::is_secret(&declared, &d.name);
        let mut f = Field::new(
            &d.name,
            d.label.as_deref().unwrap_or(""),
            field_type(&d.kind),
            setting_value(&d.kind, &d.options, value, secret),
        );
        if d.kind == "password" {
            f.privacy = "password";
        }
        f.select_options = select_options(&d.options);
        f
    });
    fields.extend(numbered(own.collect(), 0));
    fields
}

/// A native tracker's fields: the address, its settings, the base and torrent settings.
fn native_fields(ix: &Indexer, spec: Option<&dredgr_native::Spec>) -> Vec<Field> {
    use dredgr_native::SettingKind as K;
    let c = &ix.cfg;
    let mut fields = vec![Field::new("baseUrl", "Base Url", "select", Some(json!(c.base_url)))];
    for s in spec.map_or(&[][..], |s| s.settings) {
        let options: Vec<(String, String)> = match s.kind {
            K::Select(o) | K::MultiSelect(o) => o.iter().map(|(v, l)| ((*v).to_string(), (*l).to_string())).collect(),
            _ => Vec::new(),
        };
        let kind = match s.kind {
            K::Text => "text",
            K::Password => "password",
            K::Checkbox => "checkbox",
            K::Number => "number",
            K::Select(_) => "select",
            K::MultiSelect(_) => "multi-select",
        };
        let value = c
            .settings
            .iter()
            .find(|(n, _)| n == s.name)
            .map(|(_, v)| v.as_str())
            .or((!s.default.is_empty()).then_some(s.default));
        let mut f = Field::new(s.name, s.label, field_type(kind), setting_value(kind, &options, value, s.secret()));
        if s.secret() {
            f.privacy = "password";
        }
        f.select_options = select_options(&options);
        fields.push(f);
    }
    fields.extend(limits_fields(ix));
    if !c.usenet() {
        fields.extend(torrent_fields(ix));
    }
    numbered(fields, 0).collect()
}

/// `ix` as Prowlarr's IndexerResource; `ready` its engine when read.
fn resource(ix: &Indexer, ready: Option<&Ready>) -> IndexerResource {
    let c = &ix.cfg;
    let usenet = c.usenet();
    let def = match ready.map(|r| &r.engine) {
        Some(Engine::Definition { def, .. }) => Some(&def.definition),
        _ => None,
    };
    let spec = c.native.as_deref().and_then(dredgr_native::spec);
    let (implementation, definition_name, description, language, encoding, privacy, links, legacy, fields, pagination) =
        if let Some((g, _)) = c.generic() {
            let (implementation, description) = if usenet {
                ("Newznab", "Newznab is an API search specification for Usenet")
            } else {
                ("Torznab", "A Newznab-like api for torrents.")
            };
            (
                implementation.to_string(),
                implementation.to_string(),
                description.to_string(),
                "en-US".to_string(),
                "Unicode (UTF-8)".to_string(),
                "private",
                Vec::new(),
                Vec::new(),
                generic_fields(ix, g, usenet),
                true,
            )
        } else if c.native.is_some() {
            let implementation =
                spec.map_or_else(|| c.native.clone().unwrap_or_default(), |s| s.implementation.to_string());
            let links = spec.map_or_else(Vec::new, |s| s.links.iter().map(|l| (*l).to_string()).collect());
            let legacy = spec.map_or_else(Vec::new, |s| s.legacy.iter().map(|l| (*l).to_string()).collect());
            let (description, language) =
                spec.map_or_else(Default::default, |s| (s.description.to_string(), s.language.to_string()));
            (
                implementation.clone(),
                implementation,
                description,
                language,
                "Unicode (UTF-8)".to_string(),
                privacy_word(spec.map(|s| s.privacy)),
                links,
                legacy,
                native_fields(ix, spec),
                spec.is_some_and(|s| s.pages),
            )
        } else {
            let id = c
                .definition
                .as_ref()
                .and_then(|p| p.file_stem())
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            let (description, language, encoding, privacy, links, legacy) = def.map_or_else(
                || (String::new(), String::new(), "Unicode (UTF-8)".to_string(), "private", Vec::new(), Vec::new()),
                |d| {
                    (
                        d.description.clone(),
                        d.language.clone(),
                        encoding_name(&d.encoding),
                        privacy_word(d.privacy),
                        d.links.clone(),
                        d.legacy_links.clone(),
                    )
                },
            );
            (
                "Cardigann".to_string(),
                id.clone(),
                description,
                language,
                encoding,
                privacy,
                links,
                legacy,
                definition_fields(ix, &id, ready),
                false,
            )
        };
    // The address the indexer uses first, then the site's others (Homarr links the first).
    let mut urls = vec![c.base_url.clone()];
    urls.extend(links.into_iter().filter(|l| l.trim_end_matches('/') != c.base_url.trim_end_matches('/')));
    let info = definition_name.to_ascii_lowercase().replace(' ', "-");
    IndexerResource {
        id: c.id,
        name: c.name.clone(),
        fields,
        implementation_name: if c.generic().is_some() || c.native.is_some() {
            implementation.clone()
        } else {
            "Cardigann".into()
        },
        config_contract: format!("{implementation}Settings"),
        implementation,
        info_link: format!("https://wiki.servarr.com/prowlarr/supported-indexers#{info}"),
        tags: c.tags.clone(),
        indexer_urls: urls,
        legacy_urls: legacy,
        definition_name,
        description,
        language,
        encoding,
        enable: c.options.enable,
        redirect: c.options.redirect_on(c.newznab.is_some()),
        supports_rss: true,
        supports_search: true,
        supports_redirect: ix.supports_redirect(),
        supports_pagination: pagination,
        app_profile_id: c.sync_profile,
        protocol: if usenet { "usenet" } else { "torrent" },
        privacy,
        capabilities: capabilities(ready),
        priority: c.options.priority,
        download_client_id: 0,
        status: status_of(ix),
        sort_name: c.name.to_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prowlarr's order (observed, `api.json`): each standard category under its parent, listed
    /// when first met, each mapping's custom one right after it.
    #[test]
    fn categories_in_prowlarrs_order() {
        let m = |standard: u32, custom: Option<u32>, desc: &str| dredgr_engine::categories::Mapping {
            tracker: String::new(),
            standard,
            custom,
            desc: Some(desc.into()),
            default: false,
        };
        let map = CategoryMap {
            mappings: vec![
                m(2040, Some(102040), "Movies/HD"),
                m(2000, Some(102000), "Movies"),
                m(5000, None, "TV"),
                m(2030, None, "SD"),
            ],
        };
        let got = serde_json::to_value(categories_of(&map)).expect("json");
        let ids: Vec<(u64, Vec<u64>)> = got
            .as_array()
            .expect("list")
            .iter()
            .map(|c| {
                (
                    c["id"].as_u64().expect("id"),
                    c["subCategories"]
                        .as_array()
                        .expect("subs")
                        .iter()
                        .map(|s| s["id"].as_u64().expect("id"))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(ids, [(2000, vec![2040, 2030]), (102040, vec![]), (102000, vec![]), (5000, vec![])]);
        assert_eq!(
            (got[0]["name"].as_str(), got[0]["subCategories"][0]["name"].as_str(), got[1]["name"].as_str()),
            (Some("Movies"), Some("Movies/HD"), Some("Movies/HD"))
        );
    }

    /// A definition's indexer as Cardigann's resource: the definition file hidden first, its own
    /// settings after the base ones, a select's value its option's index, a checkbox's a boolean,
    /// a secret (every text setting) never shown.
    #[tokio::test]
    async fn a_definition_as_cardigann() {
        let dir = std::env::temp_dir().join(format!("dredgr-prowlarr-api-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let def = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs/dredgrbenchhtml.yml"))
            .expect("definition");
        let settings = "settings:\n  - {name: username, type: text, label: User}\n  - {name: password, type: password, label: Password}\n  - {name: sort, type: select, label: Sort, default: seeders, options: {seeders: Seeders, size: Size}}\n  - {name: freeleech, type: checkbox, label: Freeleech, default: false}\n";
        let path = dir.join("cardi.yml");
        std::fs::write(&path, def.replace("settings: []\n", settings)).expect("write");
        let set = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let cfg = crate::config::IndexerConfig {
            id: 4,
            name: "Cardi B".into(),
            definition: Some(path),
            torznab: None,
            native: None,
            newznab: None,
            base_url: "http://127.0.0.1:9/".into(),
            settings: set(&[("username", "alice.b"), ("password", "s3cr3t"), ("sort", "size"), ("freeleech", "true")]),
            request_timeout_s: Some(30),
            tags: vec![2],
            sync_profile: 1,
            options: Default::default(),
            source: Default::default(),
        };
        let ix = Indexer::new(cfg);
        let ready = ix.ready().await.expect("compiles");
        let v = serde_json::to_value(resource(&ix, Some(&ready))).expect("json");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            (
                v["implementation"].as_str(),
                v["configContract"].as_str(),
                v["definitionName"].as_str(),
                v["sortName"].as_str()
            ),
            (Some("Cardigann"), Some("CardigannSettings"), Some("cardi"), Some("cardi b"))
        );
        assert_eq!(
            (v["indexerUrls"][0].as_str(), v["protocol"].as_str(), v["supportsRedirect"].as_bool(), v["tags"].clone()),
            (Some("http://127.0.0.1:9/"), Some("torrent"), Some(false), serde_json::json!([2]))
        );
        let fields = v["fields"].as_array().expect("fields");
        let field = |name: &str| fields.iter().find(|f| f["name"] == name).unwrap_or_else(|| panic!("{name} in {v}"));
        assert_eq!(
            (
                field("definitionFile")["value"].as_str(),
                field("definitionFile")["hidden"].as_str(),
                fields[0]["name"].as_str()
            ),
            (Some("cardi"), Some("hidden"), Some("definitionFile"))
        );
        assert_eq!(
            (&field("sort")["value"], &field("freeleech")["value"], field("sort")["selectOptions"][1]["name"].as_str()),
            (&serde_json::json!(1), &serde_json::json!(true), Some("Size"))
        );
        assert_eq!(
            (field("username").get("value"), field("password").get("value"), field("password")["privacy"].as_str()),
            (None, None, Some("password"))
        );
        let timeout = field("baseSettings.queryTimeout");
        assert_eq!(
            (
                timeout["order"].as_u64(),
                timeout["label"].as_str(),
                timeout["type"].as_str(),
                timeout["unit"].as_str(),
                timeout["advanced"].as_bool(),
                &timeout["value"]
            ),
            (Some(5), Some("Query Timeout"), Some("number"), Some("seconds"), Some(true), &serde_json::json!(30)),
            "after limitsUnit, as Prowlarr 3.1's schema"
        );
        assert!(!v.to_string().contains("alice.b") && !v.to_string().contains("s3cr3t"), "no secret shown: {v}");
        assert!(
            v["capabilities"]["categories"].as_array().is_some_and(|c| !c.is_empty()),
            "the definition's categories: {v}"
        );
    }

    #[test]
    fn encodings_as_dotnet_names_them() {
        assert_eq!(
            [
                encoding_name("UTF-8"),
                encoding_name("windows-1251"),
                encoding_name("iso-8859-2"),
                encoding_name("x-other")
            ],
            ["Unicode (UTF-8)", "Cyrillic (Windows)", "Central European (ISO)", "x-other"]
        );
    }
}
