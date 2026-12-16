//! The mock site of a corpus definition with a `get`, `post` or `form` login (L2).
//!
//! The site holds a session: every search request without the session cookie is turned away
//! with a redirect, as a tracker does once its session has expired. The login itself gets routes
//! of its own, each matched by method, path and exact query (a login and a search may share a
//! path: `index.php`, `api/v1/torrents`):
//!
//! - `form` only: the login page, a form generated from `login.form` holding the login's inputs,
//!   hidden and checkbox fields, and the elements `selectorinputs` read; it sets a cookie of its
//!   own, which the submission must carry;
//! - the login request (the form's submission, or the `get`/`post` request): it hands out the
//!   session cookie and redirects to a welcome page; a `get` login, whose redirect is its final
//!   answer, gets the welcome page itself with status 200;
//! - the welcome page, which needs the session and which no `error` selector may match;
//! - the page the logged-out redirect points to, a page without rows (asked only by search paths
//!   with `followredirect`).
//!
//! The routes' addresses are those dredgr's engine requests on a first search (method, path and
//! query as sent). Prowlarr's requests are what the run compares: a login request of Prowlarr's
//! that differs from dredgr's misses its route, so the login fails on Prowlarr's side and the
//! difference shows in the replay.

use dredgr_engine::date::{Clock, Timestamp, Zone};
use dredgr_engine::definition::Definition;
use dredgr_engine::login::Session;
use dredgr_engine::search::{CompiledDefinition, Config, Request, Response, SearchError, run_blocking};
use serde_json::{Value, json};

use crate::compare::query_from;
use crate::corpus_search::Page;

pub(crate) const SESSION: &str = "dredgrsess=s3ss10n";
const PRE: &str = "dredgrpre=1";
const LOGGED_OUT_TO: &str = "/login";
const WELCOME: &str = "dredgr-welcome";
const LOGGED_OUT_PAGE: &str =
    "<!DOCTYPE html>\n<html><head><title>Please log in</title></head><body><p>Please log in.</p></body></html>\n";

/// The page the login lands on: a logout link, and the text of every `:not(:contains(...))` in
/// the login's `error` selectors, which fail a login whose page lacks it (polishtracker-api's
/// `:root:not(:contains("\"details\""))` expects its API's answer).
fn welcome_page(def: &Definition) -> String {
    let mut needed = String::new();
    for check in def.login.iter().flat_map(|l| &l.error) {
        let mut rest = check.selector.text.as_str();
        while let Some(i) = rest.find(":not(:contains(") {
            let open = i + ":not(:contains".len();
            let Some(close) = matching_paren(rest, open) else { break };
            needed.push_str(&format!("<p>{}</p>", unquote(&rest[open + 1..close])));
            rest = &rest[close..];
        }
    }
    format!(
        "<!DOCTYPE html>\n<html><head><title>Welcome</title></head><body><p>Welcome back.</p>{needed}<a href=\"logout.php\">Logout</a></body></html>\n"
    )
}

pub(crate) fn site(
    compiled: &CompiledDefinition,
    url: &str,
    settings: &[(String, String)],
    page: &Page,
    now: i64,
    zone: &dyn Zone,
) -> Result<Value, String> {
    let def = &compiled.definition;
    let method = def.login.as_ref().and_then(|l| l.method.as_deref()).unwrap_or_default();
    let landing_page = if method == "form" { Some(login_page(def)?) } else { None };
    let welcome = welcome_page(def);

    let mut config = Config::new(def, url);
    for (k, v) in settings {
        config.set(k, v);
    }
    let query = query_from(&[("t", "search")]);
    let clock = Clock { now: Timestamp(now), zone };
    let mut session = Session::new();
    let mut sent: Vec<Request> = Vec::new();
    let mut landing: Option<(String, String)> = None;
    let mut submit: Option<(String, String, String)> = None;
    let outcome = run_blocking(compiled.search(&config, &mut session, &query, clock), |req| {
        sent.push(req.clone());
        let (path, q) = split(&req.url);
        let n = sent.len();
        let html = |status: u16, headers: Vec<(&str, &str)>, body: &str| {
            let page = Page::html(def, body);
            Response {
                status,
                headers: std::iter::once(("Content-Type".to_string(), page.content_type))
                    .chain(headers.into_iter().map(|(k, v)| (k.to_string(), v.to_string())))
                    .collect(),
                body: page.body,
            }
        };
        if n == 1 {
            return html(302, vec![("Location", LOGGED_OUT_TO)], "");
        }
        // A search path with `followredirect` asks for the redirect's target.
        if n == 2
            && req.method == dredgr_engine::search::Method::Get
            && format!("/{path}") == LOGGED_OUT_TO
            && q.is_empty()
            && def.search.paths.first().is_some_and(|p| p.follow_redirect)
        {
            return html(200, vec![], LOGGED_OUT_PAGE);
        }
        if let Some(lp) = &landing_page
            && landing.is_none()
        {
            landing = Some((path, q));
            return html(200, vec![("Set-Cookie", &format!("{PRE}; path=/"))], lp);
        }
        if submit.is_none() {
            submit = Some((method_name(req), path, q));
            let cookie = format!("{SESSION}; path=/");
            if method == "get" {
                return html(200, vec![("Set-Cookie", &cookie)], &welcome);
            }
            return html(302, vec![("Location", &format!("/{WELCOME}")), ("Set-Cookie", &cookie)], "");
        }
        if path == WELCOME {
            return html(200, vec![], &welcome);
        }
        Response {
            status: 200,
            headers: vec![("Content-Type".into(), page.content_type.clone())],
            body: page.body.clone(),
        }
    });
    match outcome {
        Ok(_) => {}
        Err(SearchError::Login(e)) => return Err(format!("dredgr's login on the generated pages failed: {e}")),
        Err(e) => return Err(format!("dredgr's search on the generated pages failed: {e}")),
    }
    let Some((m, path, q)) = submit else { return Err("dredgr sent no login request".into()) };
    let (search_path, search_q) = split(&sent[0].url);
    if (path.as_str(), q.as_str()) == (search_path.as_str(), search_q.as_str()) && m == method_name(&sent[0]) {
        return Err(format!("the login request is the search request ({m} /{path}?{q})"));
    }
    let with_page = |mut route: Value, text: &str| {
        for (k, v) in Page::html(def, text).to_mock().as_object().expect("mock route") {
            route[k] = v.clone();
        }
        route
    };
    let mut routes = Vec::new();
    if let (Some((path, q)), Some(body)) = (landing, landing_page) {
        routes.push(with_page(
            json!({"method": "GET", "path": path, "query": q, "headers": [["Set-Cookie", format!("{PRE}; path=/")]]}),
            &body,
        ));
    }
    if method == "get" {
        routes.push(with_page(json!({"method": m, "path": path, "query": q, "login": true}), &welcome));
    } else {
        routes.push(json!({"method": m, "path": path, "query": q, "login": true, "status": 302, "headers": [["Location", format!("/{WELCOME}")]]}));
    }
    routes.push(with_page(json!({"method": "GET", "path": WELCOME, "needs_session": true}), &welcome));
    let logged_out = with_page(json!({"method": "GET", "path": &LOGGED_OUT_TO[1..], "query": ""}), LOGGED_OUT_PAGE);
    Ok(json!({
        "session": {"cookie": SESSION, "logged_out": {"status": 302, "headers": [["Location", LOGGED_OUT_TO]]}},
        "routes": in_match_order(routes, logged_out),
    }))
}

fn in_match_order(site: Vec<Value>, logged_out: Value) -> Vec<Value> {
    site.into_iter().chain([logged_out]).collect()
}

fn method_name(r: &Request) -> String {
    if r.method == dredgr_engine::search::Method::Post { "POST".into() } else { "GET".into() }
}

fn split(url: &str) -> (String, String) {
    let rest = url.splitn(4, '/').nth(3).unwrap_or("");
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    (path.to_string(), query.to_string())
}

/// The page that holds the `form` login's form: the form element `login.form` selects, with a
/// hidden field, a text field per configured input, the fields `selectorinputs` read, an
/// unchecked and a checked checkbox, a select and a submit button; `selectorinputs` that read
/// other elements (a script holding a token) get those elements in the head.
fn login_page(def: &Definition) -> Result<String, String> {
    let login = def.login.as_ref().expect("login block");
    let form_text = login.form.as_ref().map_or("form", |s| s.text.as_str());
    let mut chain =
        chain(form_text).ok_or_else(|| format!("login.form `{form_text}` is not a selector the generator knows"))?;
    if !chain.iter().any(|c| c.tag == "form") {
        // A login.form that selects no form element (rainbowtracker's tbody) sits in one, as on
        // the site; the action is the form's, not the selected element's.
        chain.insert(0, Compound { tag: "form".into(), ..Compound::default() });
    }
    let form = chain.last().expect("a compound");
    let mut head = String::new();
    let mut decoys = String::new();
    let mut fields = String::from("<input type=\"hidden\" name=\"dredgrhidden\" value=\"h1\">\n");
    let mut names: Vec<String> = Vec::new();
    for (name, sel) in &login.selector_inputs {
        let text = sel
            .selector
            .as_ref()
            .map(|s| s.text.as_str())
            .ok_or_else(|| format!("selectorinput `{name}` without a selector"))?;
        let c = Compound::parse(text).ok_or_else(|| {
            format!("selectorinput `{name}`: `{text}` is not a compound selector the generator knows")
        })?;
        let mut attrs = c.attrs.clone();
        if let Some(a) = &sel.attribute {
            attrs.retain(|(k, _)| k != a);
            attrs.push((a.clone(), format!("si-{name}")));
        }
        // A token in a script is written as the text the selector looks for, then a quoted value
        // (`stKey: "si-securitytoken",`), the shape the definitions' `regexp` filters read.
        let body = c.contains.as_ref().map(|t| format!("{t}\"si-{name}\",")).unwrap_or_default();
        let el = element(&c.tag, &attrs, &body);
        // Before it, outside the form, an element `:not(...)` excludes, which a program that
        // ignored the `:not` would read first.
        for n in &c.not {
            let theirs = |k: &String| n.attrs.iter().any(|(nk, _)| nk == k);
            let mut a: Vec<_> = c.attrs.iter().filter(|(k, _)| !theirs(k)).chain(&n.attrs).cloned().collect();
            a.retain(|(k, _)| sel.attribute.as_ref() != Some(k));
            a.extend(sel.attribute.iter().map(|k| (k.clone(), format!("not-{name}"))));
            decoys.push_str(&element(&n.tag, &a, &body));
            decoys.push('\n');
        }
        if c.tag == "input" {
            if let Some((_, n)) = attrs.iter().find(|(k, _)| k == "name") {
                names.push(n.clone());
            }
            fields.push_str(&el);
            fields.push('\n');
        } else {
            head.push_str(&el);
        }
    }
    for (n, (key, _)) in login.inputs.iter().enumerate() {
        // `login.selectors`: the key is a selector, the field the `name` of the element
        // it finds; the element is written with the attributes that make it match, and a name
        // of its own when the selector does not give one.
        let mut attrs = vec![("type".to_string(), "text".to_string())];
        if login.selectors {
            let c = Compound::parse(key)
                .ok_or_else(|| format!("login input `{key}` is not a compound selector the generator knows"))?;
            if c.tag != "input" || c.contains.is_some() || !c.has_names.is_empty() {
                return Err(format!("login input `{key}` does not select a plain input"));
            }
            for (k, v) in c.attrs {
                attrs.retain(|(have, _)| *have != k);
                attrs.push((k, v));
            }
            if !attrs.iter().any(|(k, _)| k == "name") {
                attrs.push(("name".into(), format!("dredgrsel{n}")));
            }
        } else {
            attrs.push(("name".into(), key.clone()));
        }
        let name = attrs.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone()).expect("a name");
        if !names.contains(&name) {
            names.push(name);
            attrs.push(("value".into(), String::new()));
            fields.push_str(&element("input", &attrs, ""));
            fields.push('\n');
        }
    }
    for name in &form.has_names {
        if !names.contains(name) {
            fields.push_str(&element(
                "input",
                &[("type".into(), "password".into()), ("name".into(), name.clone())],
                "",
            ));
            fields.push('\n');
        }
    }
    fields.push_str("<input type=\"checkbox\" name=\"dredgrunchecked\" value=\"1\">\n<input type=\"checkbox\" name=\"dredgrremember\" value=\"yes\" checked>\n");
    fields.push_str("<select name=\"dredgrlang\"><option value=\"en\" selected>English</option></select>\n<input type=\"submit\" name=\"dredgrsubmit\" value=\"Log in\">\n");
    // The innermost element holds the fields; a table's rows hold them, as HTML parsing moves
    // an input standing directly in a table out of it.
    let mut body = match form.tag.as_str() {
        "table" | "tbody" => format!("<tr><td>\n{fields}</td></tr>"),
        _ => format!("\n{fields}"),
    };
    for c in chain.iter().rev() {
        let mut attrs = c.attrs.clone();
        if c.tag == "form" {
            if !attrs.iter().any(|(k, _)| k == "action") {
                attrs.push(("action".into(), "dredgr-takelogin.php".into()));
            }
            attrs.push(("method".into(), "post".into()));
        }
        body = element(&c.tag, &attrs, &body);
    }
    Ok(format!(
        "<!DOCTYPE html>\n<html><head><title>Login</title>{head}</head><body>\n<form id=\"dredgrsearch\" action=\"browse.php\" method=\"get\"><input name=\"search\" value=\"\"></form>\n{decoys}{body}\n</body></html>\n"
    ))
}

/// A selector of compounds joined by child (`>`) or descendant (whitespace) combinators, outermost
/// first; the generator writes each as the parent of the next.
fn chain(text: &str) -> Option<Vec<Compound>> {
    let (mut parts, mut start, mut depth, mut quote) = (Vec::new(), 0, 0, None);
    for (i, ch) in text.char_indices() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '[' | '(') => depth += 1,
            (None, ']' | ')') => depth -= 1,
            (None, c) if depth == 0 && (c == '>' || c.is_whitespace()) => {
                parts.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    let chain: Option<Vec<_>> = parts.into_iter().filter(|p| !p.is_empty()).map(Compound::parse).collect();
    chain.filter(|c| !c.is_empty())
}

fn element(tag: &str, attrs: &[(String, String)], body: &str) -> String {
    let mut out = format!("<{tag}");
    for (k, v) in attrs {
        out.push_str(&format!(" {k}=\"{}\"", escape(v)));
    }
    out.push('>');
    if tag != "input" {
        out.push_str(&escape_text(body));
        out.push_str(&format!("</{tag}>"));
    }
    out
}

fn escape(v: &str) -> String {
    v.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
}

fn escape_text(v: &str) -> String {
    // Script text is raw: nothing to escape but a closing tag, which the generator never writes.
    v.to_string()
}

/// A compound selector (one element, no combinators) taken apart: its tag, the attributes that
/// make it match (`#id`, `.class`, `[a]`, `[a=v]`, `[a^=v]`, `[a$=v]`, `[a*=v]`, each given the
/// value itself), the text of a `:contains`, the `name` values of `:has(...)` arguments, and the
/// compounds of `:not(...)` arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Compound {
    tag: String,
    attrs: Vec<(String, String)>,
    contains: Option<String>,
    has_names: Vec<String>,
    not: Vec<Compound>,
}

impl Compound {
    fn parse(text: &str) -> Option<Compound> {
        let s = text.trim();
        let ident_end =
            |s: &str| s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(s.len());
        let mut c = Compound::default();
        let n = ident_end(s);
        c.tag = s[..n].to_ascii_lowercase();
        if c.tag.is_empty() {
            return None;
        }
        let mut rest = &s[n..];
        let mut classes: Vec<String> = Vec::new();
        while let Some(first) = rest.chars().next() {
            match first {
                '#' | '.' => {
                    let n = ident_end(&rest[1..]);
                    if n == 0 {
                        return None;
                    }
                    let name = rest[1..1 + n].to_string();
                    if first == '#' {
                        c.attrs.push(("id".into(), name));
                    } else {
                        classes.push(name);
                    }
                    rest = &rest[1 + n..];
                }
                '[' => {
                    let end = rest.find(']')?;
                    let inner = &rest[1..end];
                    let (name, value) = match inner.find('=') {
                        Some(i) => {
                            let name = inner[..i].trim_end_matches(['^', '$', '*', '~', '|']).trim();
                            (name, unquote(inner[i + 1..].trim()))
                        }
                        None => (
                            inner.trim(),
                            if inner.trim().eq_ignore_ascii_case("onsubmit") {
                                "return true;".to_string()
                            } else {
                                String::new()
                            },
                        ),
                    };
                    c.attrs.push((name.to_ascii_lowercase(), value));
                    rest = &rest[end + 1..];
                }
                ':' => {
                    let open = rest.find('(')?;
                    let name = &rest[1..open];
                    let close = matching_paren(rest, open)?;
                    let arg = &rest[open + 1..close];
                    match name {
                        "contains" => c.contains = Some(unquote(arg.trim())),
                        "has" => {
                            let inner = Compound::parse(arg)?;
                            c.has_names.extend(inner.attrs.into_iter().filter(|(k, _)| k == "name").map(|(_, v)| v));
                        }
                        "not" => c.not.push(Compound::parse(arg)?),
                        _ => return None,
                    }
                    rest = &rest[close + 1..];
                }
                _ => return None,
            }
        }
        if !classes.is_empty() {
            c.attrs.push(("class".into(), classes.join(" ")));
        }
        Some(c)
    }
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    let inner = ['"', '\''].iter().find_map(|&q| v.strip_prefix(q).and_then(|r| r.strip_suffix(q))).unwrap_or(v);
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { chars.next().unwrap_or('\\') } else { c });
    }
    out
}

fn matching_paren(s: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, ch) in s.char_indices().skip_while(|(i, _)| *i < open) {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, ch) {
            (_, '\\') => escaped = true,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_page_at_the_logged_out_address_answers_first() {
        let login = json!({"method": "GET", "path": &super::LOGGED_OUT_TO[1..], "query": "", "login": true});
        let logged_out = json!({"method": "GET", "path": &super::LOGGED_OUT_TO[1..], "query": ""});
        let routes = super::in_match_order(vec![login.clone()], logged_out);
        let first = routes.iter().find(|r| r["path"] == login["path"] && r["query"] == "" && r["method"] == "GET");
        assert_eq!(first, Some(&login));
    }

    #[test]
    fn compound_selectors_become_elements() {
        let c = Compound::parse("form[action$=\"act=Login&CODE=01\"]").unwrap();
        assert_eq!(c.attrs, vec![("action".to_string(), "act=Login&CODE=01".to_string())]);
        let c = Compound::parse("form#loginbox_form.a.b").unwrap();
        assert_eq!(
            c.attrs,
            vec![("id".to_string(), "loginbox_form".to_string()), ("class".to_string(), "a b".to_string())]
        );
        let c = Compound::parse("form:has(input[name=\"password\"])").unwrap();
        assert_eq!(c.has_names, vec!["password".to_string()]);
        let c = Compound::parse("script:contains(\"stKey: \")").unwrap();
        assert_eq!((c.tag.as_str(), c.contains.as_deref()), ("script", Some("stKey: ")));
        assert!(Compound::parse("div form").is_none());
        assert_eq!(unquote(r#""\"details\"""#), "\"details\"");
        assert_eq!(matching_paren(r#":contains("a\")b")x"#, 9), Some(17));
        let c = Compound::parse("input[name=\"sid\"]:not(input[id=\"dl-sid\"])").unwrap();
        assert_eq!(c.not[0].attrs, vec![("id".to_string(), "dl-sid".to_string())]);
        assert!(Compound::parse("form:first-child").is_none());
        let tags = |t| chain(t).map(|c| c.into_iter().map(|c| c.tag).collect::<Vec<_>>());
        assert_eq!(tags("div.mrg_16 > table > tbody"), Some(vec!["div".into(), "table".into(), "tbody".into()]));
        assert_eq!(tags("div form[title=\"a > b\"]"), Some(vec!["div".into(), "form".into()]));
        assert_eq!(tags(" "), None);
    }

    #[test]
    fn urls_split_into_path_and_query() {
        assert_eq!(split("http://127.10.0.1:18100/index.php?page=login"), ("index.php".into(), "page=login".into()));
        assert_eq!(split("http://127.10.0.1:18100/"), (String::new(), String::new()));
    }
}

#[cfg(test)]
mod dry {
    use super::*;

    #[test]
    #[ignore]
    fn login_sites_dry_run() {
        let mut ok = 0;
        for src in crate::corpus::sources() {
            let url = "http://127.10.0.1:18100/";
            let Ok(c) = CompiledDefinition::compile(&crate::corpus::rewrite_hosts(&src.text, url)) else { continue };
            let m = c.definition.login.as_ref().and_then(|l| l.method.clone()).unwrap_or_default();
            if c.unsupported().is_some() || !matches!(m.as_str(), "get" | "post" | "form") {
                continue;
            }
            let settings: Vec<(String, String)> = c
                .definition
                .settings
                .iter()
                .flatten()
                .filter(|s| {
                    matches!(s.kind.as_str(), "text" | "password") && s.default.as_deref().unwrap_or("").is_empty()
                })
                .map(|s| (s.name.clone(), "dredgr".into()))
                .collect();
            let page = crate::corpus_search::empty_page(&c.definition);
            match site(&c, url, &settings, &page, 1_800_000_000, &dredgr_engine::date::UTC) {
                Ok(_) => ok += 1,
                Err(e) => println!("{} ({m}): {e}", src.id),
            }
        }
        println!("ok: {ok}");
    }
}
