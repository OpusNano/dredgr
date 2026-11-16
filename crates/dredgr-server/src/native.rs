//! dredgr's own API, under `{url base}/dredgr/v1/` (DESIGN 3.5, D-010, D-163): JSON resources,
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
use http_body_util::Full;
use hyper::header::{ALLOW, CONTENT_TYPE, HeaderValue, WWW_AUTHENTICATE};
use hyper::{Method, Request, Response, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};

use crate::api::State;
use crate::openapi::{Components, DateTime, Operation, Schema, api_object};

/// Where the API's routes start, after the URL base.
pub const PREFIX: &str = "/dredgr/v1";

type Answer = Response<Full<Bytes>>;
type Pending = Pin<Box<dyn Future<Output = Answer> + Send>>;

mod indexers;

use indexers::{get_definition, get_indexer, list_definitions, list_indexers};

/// What a handler gets.
pub struct Call {
    pub state: Arc<State>,
    /// The path's parameters (`{id}` in a route's path), by name, percent-decoded.
    pub params: Vec<(&'static str, String)>,
}

impl Call {
    /// The path parameter `name` (a route only names those its path has).
    pub fn param(&self, name: &str) -> &str {
        self.params.iter().find(|(n, _)| *n == name).map_or("", |(_, v)| v.as_str())
    }
}

/// A route: what the document says of it, and its handler.
pub struct Route {
    pub op: Operation,
    run: fn(Call) -> Pending,
}

/// One entry of [`ROUTES`]: the handler's answer type is written here once, and the compiler
/// checks it against the handler's (`async fn(Call) -> Result<Answer, Problem>`).
macro_rules! route {
    (
        $method:literal $path:literal => $handler:ident -> $answer:ty,
        id: $id:literal, tag: $tag:literal, public: $public:literal,
        summary: $summary:literal, description: $description:literal,
        $(params: [$(($pname:literal, $pty:ty, $pdoc:literal)),* $(,)?],)?
        errors: [$(($status:literal, $why:literal)),* $(,)?] $(,)?
    ) => {
        Route {
            op: Operation {
                method: $method,
                path: $path,
                public: $public,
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
                params: &[$($(($pname, <$pty as Schema>::schema, $pdoc)),*)?],
                #[cfg(test)]
                errors: &[$(($status, $why)),*],
            },
            run: |call| Box::pin(async move { reply::<$answer>($handler(call).await) }),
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
        "GET" "/openapi.json" => openapi -> OpenApiDocument,
        id: "getOpenApi", tag: "system", public: true,
        summary: "This API's description (no API key needed).",
        description: "The OpenAPI 3.1 document of every route, generated from the code that serves them. The same for every installation of a version, so it needs no API key.",
        errors: [],
    },
    route! {
        "GET" "/definitions" => list_definitions -> Vec<indexers::Definition>,
        id: "listDefinitions", tag: "definitions", public: false,
        summary: "The definitions indexers can be made of.",
        description: "Every definition in the definition folders (the data directory's `definitions/custom` first, then the configured ones; the first folder holding a name has it), by id, with the settings an indexer of it takes. A file the loader refuses is not offered. Read when asked, not at start: the first answer after a start, or after the files change, takes longer.",
        errors: [],
    },
    route! {
        "GET" "/definitions/{id}" => get_definition -> indexers::Definition,
        id: "getDefinition", tag: "definitions", public: false,
        summary: "One definition and the settings it takes.",
        description: "The definition `id` as the definition folders offer it.",
        params: [("id", String, "The definition's id: its file's name without `.yml`.")],
        errors: [(404, "No definition folder offers this id.")],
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
];

api_object! {
    /// An error, as RFC 9457 problem details (`application/problem+json`).
    pub struct Problem {
        /// A URI naming the kind of problem; `about:blank` when the HTTP status says it all.
        pub r#type: String,
        /// A short summary of the kind of problem (for `about:blank`, the status's reason phrase).
        pub title: String,
        /// The HTTP status code of the answer.
        pub status: u16,
        /// What went wrong in this case.
        pub detail: String,
    }
}

impl Problem {
    /// A problem the HTTP status names (`type` `about:blank`).
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Problem {
        Problem { r#type: "about:blank".into(), title: status.canonical_reason().unwrap_or("Error").into(), status: status.as_u16(), detail: detail.into() }
    }

    fn answer(&self) -> Answer {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        json_answer(status, "application/problem+json", self)
    }
}

fn json_answer(status: StatusCode, content_type: &'static str, body: &impl Serialize) -> Answer {
    // Serializing these types cannot fail (no maps with non-text keys, no failing `Serialize`).
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    let mut r = Response::new(Full::new(Bytes::from(bytes)));
    *r.status_mut() = status;
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    r
}

/// What a handler answers with on success: JSON text.
pub trait Body {
    fn json(&self) -> Vec<u8>;
}

fn reply<T: Body>(result: Result<T, Problem>) -> Answer {
    match result {
        Ok(body) => {
            let mut r = Response::new(Full::new(Bytes::from(body.json())));
            r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            r
        }
        Err(p) => p.answer(),
    }
}

impl<T: Serialize> Body for Vec<T> {
    fn json(&self) -> Vec<u8> {
        // Cannot fail, as for the objects (`api_object!`).
        serde_json::to_vec(self).unwrap_or_default()
    }
}

/// `path`'s parameters if it is a path of `pattern` (`/indexers/{id}`): a `{name}` takes one
/// whole segment, not empty, percent-decoded (to UTF-8, or the path is not the route's); every
/// other segment must be equal. [`ROUTES`] holds no two patterns one path could match (tested).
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

/// Answer a request whose path, after the URL base, is `PREFIX` followed by `path`.
pub async fn handle<B>(state: Arc<State>, req: Request<B>, path: &str) -> Answer {
    let at_path: Vec<(&Route, Vec<(&'static str, String)>)> = ROUTES.iter().filter_map(|r| matches(r.op.path, path).map(|p| (r, p))).collect();
    if at_path.is_empty() {
        return Problem::new(StatusCode::NOT_FOUND, format!("No route {PREFIX}{path}; the routes are listed in {PREFIX}/openapi.json.")).answer();
    }
    // HEAD is GET without the body, which hyper leaves out of the answer.
    let method = if req.method() == Method::HEAD { &Method::GET } else { req.method() };
    let Some((route, params)) = at_path.into_iter().find(|(r, _)| r.op.method == method.as_str()) else {
        let allow = ROUTES.iter().filter(|r| matches(r.op.path, path).is_some()).map(|r| r.op.method).collect::<Vec<_>>().join(", ");
        let mut r = Problem::new(StatusCode::METHOD_NOT_ALLOWED, format!("{PREFIX}{path} answers {allow}, not {}.", req.method())).answer();
        if let Ok(v) = HeaderValue::from_str(&allow) {
            r.headers_mut().insert(ALLOW, v);
        }
        return r;
    };
    if !route.op.public && !crate::api::authorized(&state, &crate::api::params(req.uri().query()), &req) {
        let mut r = Problem::new(StatusCode::UNAUTHORIZED, "The API key is missing or wrong: send it in the X-Api-Key header or the apikey query parameter.").answer();
        // RFC 9110 15.5.2: a 401 names how to authenticate. No registered scheme fits an API
        // key; this one says where it goes.
        r.headers_mut().insert(WWW_AUTHENTICATE, HeaderValue::from_static("ApiKey header=\"X-Api-Key\", query=\"apikey\""));
        return r;
    }
    (route.run)(Call { state, params }).await
}

/// The document as the tests build it from [`ROUTES`], for `url_base`.
#[cfg(test)]
pub fn document(url_base: &str) -> Value {
    let operations: Vec<&Operation> = ROUTES.iter().map(|r| &r.op).collect();
    crate::openapi::document(&operations, &format!("{url_base}{PREFIX}"), Problem::schema)
}

api_object! {
    /// What runs, and since when.
    pub struct SystemStatus {
        /// dredgr's version.
        pub version: String,
        /// The operating system, as Rust names it (`linux`, `macos`, `windows`, `freebsd`).
        pub os: String,
        /// The processor architecture, as Rust names it (`x86_64`, `aarch64`).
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
        /// How many indexers are configured.
        pub indexers: u32,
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
        indexers: s.config.with(|c| c.indexers.len()) as u32,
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
        Some(store) if !store.running() => Err(Problem::new(StatusCode::SERVICE_UNAVAILABLE, "The store has stopped: nothing can be saved. dredgr's log says why; restart dredgr.")),
        _ => Ok(Health { status: "ok".into() }),
    }
}

/// The OpenAPI document as the tests built it ([`crate::openapi`]), its server `/dredgr/v1`.
const OPENAPI: &str = include_str!("openapi.json");

/// Where [`OPENAPI`] names its server, the one place the URL base goes in.
const OPENAPI_SERVER: &str = "\"servers\": [\n    {\n      \"url\": \"/dredgr/v1\"\n    }\n  ]";

/// The OpenAPI 3.1 document, as JSON text.
pub struct OpenApiDocument(String);

impl Body for OpenApiDocument {
    fn json(&self) -> Vec<u8> {
        self.0.as_bytes().to_vec()
    }
}

impl Schema for OpenApiDocument {
    fn schema(_: &mut Components) -> Value {
        json!({ "type": "object", "description": "An OpenAPI 3.1 document." })
    }
}

async fn openapi(call: Call) -> Result<OpenApiDocument, Problem> {
    let base = &call.state.url_base;
    if base.is_empty() {
        return Ok(OpenApiDocument(OPENAPI.to_string()));
    }
    let url = serde_json::to_string(&format!("{base}{PREFIX}")).unwrap_or_default();
    let server = OPENAPI_SERVER.replacen(&format!("\"{PREFIX}\""), &url, 1);
    Ok(OpenApiDocument(OPENAPI.replacen(OPENAPI_SERVER, &server, 1)))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use http_body_util::BodyExt as _;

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
            deadline: Duration::from_secs(10),
            config: Current::new(Snapshot { indexers }),
            hosts: HostQueue::default(),
            zone: LocalZone::utc(),
            links: LinkKey::from_bytes([7; crate::links::KEY_LEN]),
            system,
        })
    }

    const RIG_DEFS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs");

    fn rig_def(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(format!("{RIG_DEFS}/{name}.yml"))
    }

    fn setting_pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// Indexers of each kind and source: a login site from the file (its password and user name
    /// secrets), a definition of every setting type, a Generic Torznab site from the API (its key
    /// a secret), and a definition whose file is gone (every setting a secret).
    fn fixture_indexers() -> Vec<IndexerConfig> {
        let ix = |id: u32, name: &str, definition: Option<std::path::PathBuf>, settings: &[(&str, &str)]| IndexerConfig {
            id,
            name: name.into(),
            definition,
            torznab: None,
            newznab: None,
            base_url: format!("http://127.0.0.1:9/{name}/"),
            settings: setting_pairs(settings),
            request_timeout_s: None,
            source: crate::config::Source::File,
        };
        let mut generic = ix(7, "tz", None, &[]);
        generic.torznab = Some(crate::config::TorznabConfig { api_path: "/api".into(), api_key: Some("tzk3y-SECRET".into()), additional_parameters: Some("&extended=1".into()) });
        generic.source = crate::config::Source::Api;
        generic.request_timeout_s = Some(20);
        vec![
            ix(1, "login", Some(rig_def("dredgrbenchlogin")), &[("username", "alice-SECRET"), ("password", "pw-SECRET"), ("unknown", "u-SECRET")]),
            ix(2, "probe", Some(rig_def("dredgrprobejson")), &[("flag", "false"), ("mode", "failfield"), ("word", "w-SECRET"), ("countstr", "")]),
            generic,
            ix(9, "gone", Some(rig_def("dredgr-no-such-file")), &[("mode", "m-SECRET")]),
        ]
    }

    fn fixture(url_base: &str) -> Arc<State> {
        let system = System { catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![RIG_DEFS.into()])), ..System::default() };
        state_with(url_base, system, fixture_indexers())
    }

    /// A route's path with its parameters filled with values the fixture has.
    fn example(path: &str) -> String {
        path.replace("/definitions/{id}", "/definitions/dredgrbenchlogin").replace("/indexers/{id}", "/indexers/1")
    }

    struct Got {
        status: StatusCode,
        content_type: String,
        headers: hyper::HeaderMap,
        body: Value,
    }

    async fn ask(state: &Arc<State>, method: &str, uri: &str, key: Option<&str>) -> Got {
        let mut req = Request::builder().method(method).uri(uri).header("host", "localhost:9696");
        if let Some(k) = key {
            req = req.header("X-Api-Key", k);
        }
        let r = serve(Arc::clone(state), req.body(()).expect("request")).await;
        let status = r.status();
        let headers = r.headers().clone();
        let content_type = headers.get(CONTENT_TYPE).map(|v| v.to_str().expect("text").to_string()).unwrap_or_default();
        let bytes = r.into_body().collect().await.expect("body").to_bytes();
        let body = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).expect("JSON") };
        Got { status, content_type, headers, body }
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

    fn assert_valid(doc: &Value, schema: &Value, value: &Value, what: &str) {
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
    /// indents, a final line break). After a change to the API, `DREDGR_WRITE_OPENAPI=1 cargo
    /// test -p dredgr-server --lib native` writes it anew; commit the file with the change.
    #[test]
    fn the_served_document_is_the_generated_one() {
        let generated = serde_json::to_string_pretty(&document("")).expect("JSON") + "\n";
        if std::env::var_os("DREDGR_WRITE_OPENAPI").is_some() {
            std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/openapi.json"), &generated).expect("write openapi.json");
            return;
        }
        assert!(OPENAPI == generated, "src/openapi.json is not the document the code describes: run DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native, check its diff, commit it");
        assert_eq!(OPENAPI.matches(OPENAPI_SERVER).count(), 1, "the server entry is not where the URL base goes in");
    }

    #[test]
    fn the_document_has_exactly_the_routes() {
        let doc = document("");
        let documented: BTreeSet<(String, String)> = doc["paths"].as_object().expect("paths").iter().flat_map(|(p, item)| item.as_object().expect("item").keys().map(move |m| (m.to_ascii_uppercase(), p.clone()))).collect();
        let routed: BTreeSet<(String, String)> = ROUTES.iter().map(|r| (r.op.method.to_string(), r.op.path.to_string())).collect();
        assert_eq!(documented, routed);
        assert_eq!(routed.len(), ROUTES.len(), "a method and path twice in ROUTES");
        let ids: BTreeSet<&str> = ROUTES.iter().map(|r| r.op.id).collect();
        assert_eq!(ids.len(), ROUTES.len(), "an operationId twice");
    }

    /// Every route, asked as documented, answers 200 with JSON its documented schema accepts;
    /// asked without the key, a route that needs it answers 401 and a public one 200.
    #[tokio::test]
    async fn every_route_answers_as_documented() {
        let s = fixture("/base");
        let doc = document("/base");
        for r in ROUTES {
            let uri = format!("/base{PREFIX}{}", example(r.op.path));
            assert!(!uri.contains('{'), "{uri}: no example for its parameters");
            let got = ask(&s, r.op.method, &uri, Some("k/y+1")).await;
            assert_eq!(got.status, StatusCode::OK, "{uri}: {}", got.body);
            assert_eq!(got.content_type, "application/json", "{uri}");
            let schema = &doc["paths"][r.op.path][r.op.method.to_ascii_lowercase()]["responses"]["200"]["content"]["application/json"]["schema"];
            assert_valid(&doc, schema, &got.body, &uri);

            let anon = ask(&s, r.op.method, &uri, None).await;
            if r.op.public {
                assert_eq!(anon.status, StatusCode::OK, "{uri} without a key");
            } else {
                assert_problem(&doc, &anon, StatusCode::UNAUTHORIZED, &uri);
                assert!(anon.headers.contains_key(WWW_AUTHENTICATE), "{uri}: 401 without WWW-Authenticate");
                assert!(doc["paths"][r.op.path][r.op.method.to_ascii_lowercase()]["responses"]["401"].is_object(), "{uri}: 401 not documented");
            }
        }
        // The document served is the one generated, for the URL base it is served under.
        let got = ask(&s, "GET", "/base/dredgr/v1/openapi.json", None).await;
        assert_eq!(got.body, doc);
        // Any text the configuration may hold, escaped (one a request path could not reach too).
        for base in ["", "/a \"b\\"] {
            let text = openapi(Call { state: state(base, System::default()), params: Vec::new() }).await.expect("document").json();
            assert_eq!(serde_json::from_slice::<Value>(&text).expect("JSON"), document(base), "{base}");
        }
    }

    fn assert_problem(doc: &Value, got: &Got, status: StatusCode, what: &str) {
        assert_eq!(got.status, status, "{what}: {}", got.body);
        assert_eq!(got.content_type, "application/problem+json", "{what}");
        assert_valid(doc, &json!({ "$ref": "#/components/schemas/Problem" }), &got.body, what);
        assert_eq!(got.body["status"], status.as_u16(), "{what}");
        assert_eq!(got.body["type"], "about:blank", "{what}");
        assert_eq!(got.body["title"], status.canonical_reason().expect("reason"), "{what}");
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
        for path in ["/base/dredgr/v1", "/base/dredgr/v1/", "/base/dredgr/v1/nothing", "/base/dredgr/v1/system/status/", "/base/dredgr/v1/System/Status"] {
            // Unknown paths are 404 with or without the key.
            for key in [Some("k/y+1"), None] {
                assert_problem(&doc, &ask(&s, "GET", path, key).await, StatusCode::NOT_FOUND, path);
            }
        }
        let got = ask(&s, "POST", "/base/dredgr/v1/system/status", Some("k/y+1")).await;
        assert_problem(&doc, &got, StatusCode::METHOD_NOT_ALLOWED, "POST");
        assert_eq!(got.headers.get(ALLOW).map(|v| v.to_str().expect("text")), Some("GET"));
        // HEAD is GET without the body (hyper drops it on the wire).
        assert_eq!(ask(&s, "HEAD", "/base/dredgr/v1/system/status", Some("k/y+1")).await.status, StatusCode::OK);
        // Outside the URL base nothing is the API's; a path that only starts like it is the
        // feeds' (which answer 404 with no body).
        let outside = ask(&s, "GET", "/dredgr/v1/health", None).await;
        assert_eq!((outside.status, outside.body), (StatusCode::NOT_FOUND, Value::Null));
        let near = ask(&s, "GET", "/base/dredgr/v1x/health", None).await;
        assert_eq!((near.status, near.body), (StatusCode::NOT_FOUND, Value::Null));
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

    /// No path reaches two different patterns: at some position both are words and differ, or
    /// they are the same pattern (another method). So the router never has to choose.
    #[test]
    fn no_two_routes_overlap() {
        for a in ROUTES {
            for b in ROUTES {
                let (pa, pb): (Vec<&str>, Vec<&str>) = (a.op.path.split('/').collect(), b.op.path.split('/').collect());
                let word = |s: &str| !s.starts_with('{');
                let apart = pa.len() != pb.len() || pa.iter().zip(&pb).any(|(x, y)| word(x) && word(y) && x != y);
                assert!(apart || a.op.path == b.op.path, "{} and {} reach the same paths", a.op.path, b.op.path);
                assert!(!pa.iter().any(|x| x.is_empty() && !std::ptr::eq(x, &pa[0])), "{}: an empty segment", a.op.path);
            }
            // The document's parameters are the path's, in order.
            let names: Vec<&str> = a.op.path.split('/').filter_map(|x| x.strip_prefix('{').and_then(|n| n.strip_suffix('}'))).collect();
            assert_eq!(a.op.params.iter().map(|p| p.0).collect::<Vec<_>>(), names, "{}", a.op.path);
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
        let files = std::fs::read_dir(RIG_DEFS).expect("rig").filter(|e| e.as_ref().is_ok_and(|e| e.path().extension().is_some_and(|x| x == "yml"))).count();
        let list = all.body.as_array().expect("array");
        assert_eq!(list.len(), files);
        let probe = list.iter().find(|d| d["id"] == "dredgrprobejson").expect("probe listed");
        let one = ask(&s, "GET", "/dredgr/v1/definitions/dredgrprobejson", Some("k/y+1")).await;
        assert_eq!(&one.body, probe);
        let setting = |name: &str| probe["settings"].as_array().expect("settings").iter().find(|x| x["name"] == name).cloned().expect(name);
        assert_eq!(setting("flag"), json!({ "name": "flag", "type": "checkbox", "label": "A checkbox that is ticked by default", "default": "true", "options": [], "secret": false }));
        assert_eq!(setting("unflag")["default"], "false");
        assert_eq!(setting("word"), json!({ "name": "word", "type": "text", "label": "A text setting", "default": "hello world", "options": [], "secret": true }));
        assert_eq!(setting("mode")["options"], json!([{ "value": "main", "label": "main" }, { "value": "failfield", "label": "failfield" }]));
        assert_eq!(setting("mode")["secret"], false);
        let login = ask(&s, "GET", "/dredgr/v1/definitions/dredgrbenchlogin", Some("k/y+1")).await.body;
        assert_eq!((login["name"].as_str(), login["privacy"].as_str(), login["language"].as_str()), (Some("dredgr bench login"), Some("private"), Some("en-US")));
        assert_eq!(login["links"], json!(["http://127.0.0.1:18100/site/benchlogin/"]));

        // A multi-select's defaults joined by commas, a checkbox without a default unticked, no
        // `settings` key a user name and a password.
        let dir = std::env::temp_dir().join(format!("dredgr-native-{}-defs", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let base = std::fs::read_to_string(rig_def("dredgrbenchlogin")).expect("rig definition");
        let (head, tail) = base.split_once("settings:").expect("settings");
        let rest = &tail[tail.find("\nlogin:").expect("login")..];
        std::fs::write(dir.join("multi.yml"), format!("{head}settings:\n  - {{name: cats, type: multi-select, label: Cats, defaults: [b, a], options: {{a: A, b: B, c: C}}}}\n  - {{name: box, type: checkbox, label: Box}}\n  - {{name: note, type: info, label: Note, default: Read this}}\n{rest}")).expect("write");
        std::fs::write(dir.join("bare.yml"), format!("{head}{rest}")).expect("write");
        let s = state("", System { catalogue: Arc::new(crate::catalogue::Catalogue::new(vec![dir.clone()])), ..System::default() });
        let multi = ask(&s, "GET", "/dredgr/v1/definitions/multi", Some("k/y+1")).await.body;
        assert_eq!(multi["settings"][0]["default"], "b,a");
        assert_eq!(multi["settings"][0]["options"][2], json!({ "value": "c", "label": "C" }));
        assert_eq!((&multi["settings"][0]["secret"], &multi["settings"][1]["default"]), (&json!(false), &json!("false")));
        assert_eq!(multi["settings"][2], json!({ "name": "note", "type": "info", "label": "Note", "default": "Read this", "options": [], "secret": true }));
        let bare = ask(&s, "GET", "/dredgr/v1/definitions/bare", Some("k/y+1")).await.body;
        assert_eq!(bare["settings"].as_array().expect("settings").iter().map(|x| (x["name"].as_str(), x["type"].as_str(), x["secret"].as_bool())).collect::<Vec<_>>(), [(Some("username"), Some("text"), Some(true)), (Some("password"), Some("password"), Some(true))]);
        let _ = std::fs::remove_dir_all(&dir);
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
                "generic": null, "requestTimeoutSeconds": null, "source": "file",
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
        assert_eq!((&list[2]["kind"], &list[2]["source"], &list[2]["requestTimeoutSeconds"], &list[2]["definition"]), (&json!("torznab"), &json!("api"), &json!(20), &json!(null)));
        assert_eq!(list[2]["generic"], json!({ "apiPath": "/api", "apiKeySet": true, "additionalParameters": "&extended=1" }));
        // A definition that cannot be read: every value is hidden, even a select's name.
        assert_eq!(list[3]["settings"], json!([{ "name": "mode", "value": null, "secret": true, "set": true }]));
        let one = ask(&s, "GET", "/dredgr/v1/indexers/2", Some("k/y+1")).await;
        assert_eq!(&one.body, &list[1]);
        assert_valid(&doc, &json!({ "$ref": "#/components/schemas/Indexer" }), &one.body, "indexer 2");
    }

    #[tokio::test]
    async fn unknown_ids_are_404() {
        let s = fixture("");
        let doc = document("");
        for path in ["/indexers/3", "/indexers/x", "/indexers/+1", "/indexers/-1", "/indexers/4294967297", "/definitions/nothing", "/definitions/..%2Fdefs%2Fdredgrbenchlogin", "/definitions/.hidden"] {
            let got = ask(&s, "GET", &format!("/dredgr/v1{path}"), Some("k/y+1")).await;
            assert_problem(&doc, &got, StatusCode::NOT_FOUND, path);
            assert!(doc["paths"][if path.starts_with("/indexers") { "/indexers/{id}" } else { "/definitions/{id}" }]["get"]["responses"]["404"].is_object());
        }
        // A percent-encoded name is the name.
        assert_eq!(ask(&s, "GET", "/dredgr/v1/definitions/dredgr%62enchlogin", Some("k/y+1")).await.status, StatusCode::OK);
        // Without the key, nothing is told about which ids exist.
        assert_eq!(ask(&s, "GET", "/dredgr/v1/indexers/3", None).await.status, StatusCode::UNAUTHORIZED);
    }
}
