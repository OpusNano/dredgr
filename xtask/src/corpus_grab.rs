//! Grabs through download blocks in the corpus run: for an upstream definition
//! with a `download` block whose L3 page is generated, the mock site also answers the grab of one
//! release, with pages built from the block's own selectors.
//!
//! The release is the first on the L3 page whose link leads to the site. The page the block
//! reads (the link's page, and `before`'s answer, the same page) holds one element per selector
//! the block reads: the first of `selectors` (Prowlarr and dredgr try them in order and take the
//! first that matches), or `infohash`'s `hash` and `title`. An element is made from the
//! selector's compounds from the body down (tags, ids, classes, attributes that satisfy its
//! operators, `:nth-child` positions with empty elements before them, `:has(...)` below it,
//! `:contains(...)` as text, the table wrappers the HTML parser would otherwise insert), as
//! `corpus_html` makes rows. Its value: a magnet link where the selector asks for one (an
//! attribute operator starting with `magnet:`), else a link to the site's file; an info hash and
//! a title for `infohash`; each made to pass the selector's operators and shaped so that its
//! filters give it back (`regexp` sampled around it, `querystring` and `base64decode` undone).
//!
//! dredgr's engine then grabs the release locally with the session the L3 search left: the link
//! (with the block's method) answers the page, or the file when the block reads no page; requests
//! before it (`before`) the page; requests after it (the selected link) the file. Those requests
//! become the mock's routes, so Prowlarr meets the same answers at the same addresses; what it
//! asks beyond them gets the L3 page, which `corpus_search::replay` then reports as a difference.
//! The grab must end with the file or a magnet link here (or fail before any request), or the
//! definition gets no grab.

use dredgr_engine::css::Selector;
use dredgr_engine::css::shape::{AttrOp, Combinator, Complex, Compound, Part};
use dredgr_engine::date::{Clock, Timestamp, Zone};
use dredgr_engine::definition::{Definition, DownloadSelector};
use dredgr_engine::login::Session;
use dredgr_engine::search::{CompiledDefinition, Config, Grabbed, Method, Outcome, Response, run_blocking};
use serde_json::{Value, json};

use crate::corpus_html::{VOID, attr_out, fit, sample, text_out, wrapper_chain};
use crate::corpus_pages::Settings;
use crate::corpus_search::{Page, mock_route};

/// The info hash the generated pages hold, and the title of the release they name.
const HASH: &str = "3f786850e387550fdab836ed7e6dc881de23001b";
/// With characters the block's `validfilename` and the magnet's escaping act on.
const TITLE: &str = "The Show S01E02 1080p WEB-DL/H.264 [GRP]";
/// The link a page's link selector leads to, before the selector's operators shape it.
const FILE_LINK: &str = "/get/1001";

/// The torrent file the site answers a grab with: one bencoded dictionary that starts as the
/// mock's own files do (`login::grab_answer` tells a file from a page by it).
pub(crate) fn torrent_file() -> String {
    let announce = "http://tracker.example.org/announce";
    let name = "corpus.grab";
    format!(
        "d8:announce{}:{announce}4:infod6:lengthi1001e4:name{}:{name}12:piece lengthi16384e6:pieces20:{}ee",
        announce.len(),
        name.len(),
        "0".repeat(20)
    )
}

fn magnet() -> String {
    format!("magnet:?xt=urn:btih:{HASH}&dn=The.Show.S01E02.1080p&tr=udp%3A%2F%2Ftracker.example.org%3A1337%2Fannounce")
}

/// One grab planned on a definition's L3 page.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    /// The release's place on the page (and in both feeds: L3 compares them in order).
    pub item: usize,
    /// Its link, as dredgr reads it.
    pub link: String,
    /// The mock routes that answer the grab.
    pub routes: Vec<Value>,
    /// What dredgr's engine got locally: `file`, the magnet link, or `failure: <why>`.
    pub expect: String,
}

/// The grab of a definition's L3 page: the release, the routes, and what dredgr got. `session`
/// is the indexer's after the L3 search.
pub(crate) fn plan(
    c: &CompiledDefinition,
    config: &Config,
    site: &str,
    outcome: &Outcome,
    session: &Session,
    now: i64,
    zone: &dyn Zone,
) -> Result<Plan, String> {
    let def = &c.definition;
    let block = def.download.as_ref().ok_or("no download block")?;
    let (item, link) = outcome
        .releases
        .iter()
        .enumerate()
        .find_map(|(i, r)| r.download().filter(|l| l.starts_with(site)).map(|l| (i, l.to_string())))
        .ok_or("no release on the L3 page links to the site")?;
    let reads_page = !block.selectors.is_empty() || block.infohash.is_some();
    let page = Page::html(def, &details_page(def, config)?);
    let file = torrent_file();
    let link_method = if block.method.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("post")) {
        Method::Post
    } else {
        Method::Get
    };
    let mut asked: Vec<(Method, String, bool)> = Vec::new();
    let mut seen_link = false;
    let mut session = session.clone();
    let clock = Clock { now: Timestamp(now), zone };
    let got = run_blocking(c.grab(config, &mut session, &link, clock), |req| {
        let is_link = !seen_link && req.url == link && req.method == link_method;
        seen_link |= is_link;
        let file_answer = if is_link { !reads_page } else { seen_link };
        asked.push((req.method, req.url.clone(), file_answer));
        if file_answer {
            Response {
                status: 200,
                headers: vec![("Content-Type".into(), "application/x-bittorrent".into())],
                body: file.clone().into_bytes(),
            }
        } else {
            Response {
                status: 200,
                headers: vec![("Content-Type".into(), page.content_type.clone())],
                body: page.body.clone(),
            }
        }
    });
    let expect = match &got {
        Ok(Outcome { grabbed: Some(Grabbed::File(r)), .. }) if r.body == file.as_bytes() => "file".to_string(),
        Ok(Outcome { grabbed: Some(Grabbed::Magnet(m)), .. }) => m.clone(),
        // A grab that fails before asking anything (girotorrent's link has no `id` for
        // `.DownloadUri.Query.id`): the failure is what both are compared on.
        Err(e) if asked.is_empty() => format!("failure: {e}"),
        other => {
            return Err(format!("dredgr's engine did not grab on the generated page: {:.200}", format!("{other:?}")));
        }
    };
    let mut routes: Vec<Value> = Vec::new();
    for (method, url, file_answer) in asked {
        let rest = url.strip_prefix(site).ok_or_else(|| format!("the grab leaves the site: {url}"))?;
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let method = if method == Method::Post { "POST" } else { "GET" };
        let mut route =
            if file_answer { mock_route("application/x-bittorrent", file.as_bytes()) } else { page.to_mock() };
        route["method"] = json!(method);
        route["path"] = json!(path);
        route["query"] = json!(query);
        if !routes
            .iter()
            .any(|r| r["method"] == route["method"] && r["path"] == route["path"] && r["query"] == route["query"])
        {
            routes.push(route);
        }
    }
    Ok(Plan { item, link, routes, expect })
}

/// What one selector's element holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Link,
    Hash,
    Title,
}

/// The page the block reads: an element for each selector it reads, in an HTML document.
fn details_page(def: &Definition, config: &Config) -> Result<String, String> {
    let block = def.download.as_ref().expect("a download block");
    let mut wanted: Vec<(Role, &DownloadSelector)> = Vec::new();
    if let Some(first) = block.selectors.first() {
        wanted.push((Role::Link, first));
    }
    if let Some(ih) = &block.infohash {
        wanted.extend(ih.hash.iter().map(|s| (Role::Hash, s)));
        wanted.extend(ih.title.iter().map(|s| (Role::Title, s)));
    }
    let mut tree = Tree { nodes: vec![Node { tag: "body".into(), attrs: Vec::new(), kids: Vec::new(), parent: None }] };
    let mut made_by_selector_text: Vec<(String, usize)> = Vec::new();
    for (role, ds) in wanted {
        let sel = ds.selector.as_ref().ok_or("a download selector without a selector")?;
        let text = sel.text.render(&Settings(config)).map_err(|e| format!("selector template: {e:?}"))?;
        let parsed = Selector::new(&text).map_err(|e| format!("selector {text:?}: {e:?}"))?;
        let complex = parsed.shape().into_iter().next().ok_or("an empty selector")?;
        let subject = &complex.compounds.last().expect("a compound").1;
        let ops: Vec<(String, AttrOp, String)> = attr_ops(subject);
        let magnetish = ops.iter().any(|(_, _, v)| v.starts_with("magnet:"));
        let base = match role {
            _ if magnetish => magnet(),
            Role::Link => FILE_LINK.to_string(),
            Role::Hash => HASH.to_string(),
            Role::Title => TITLE.to_string(),
        };
        let attribute = ds.attribute.as_deref();
        let on = |name: &str| {
            ops.iter().filter(move |(n, _, _)| n == name).map(|(_, op, v)| (*op, v.as_str())).collect::<Vec<_>>()
        };
        let value = match attribute {
            Some(a) => {
                let fitted = fit(&base, on(a).into_iter());
                let raw = if magnetish { fitted } else { undo(&fitted, ds) };
                fit(&raw, on(a).into_iter())
            }
            None if magnetish => base,
            None => undo(&base, ds),
        };
        let el = match made_by_selector_text.iter().find(|(t, _)| *t == text) {
            Some(&(_, el)) => el,
            None => {
                let el = tree.build(&complex, 0)?;
                made_by_selector_text.push((text.clone(), el));
                el
            }
        };
        match attribute {
            Some(a) => tree.set_attr(el, a, &value),
            None => tree.nodes[el].kids.push(Kid::Text(value)),
        }
    }
    let mut out = String::from("<!DOCTYPE html>\n<html><head></head>");
    tree.render(0, &mut out);
    out.push_str("</html>\n");
    Ok(out)
}

/// A value made into what the element must hold for the selector's filters to give it back:
/// undone from the last filter to the first where a filter can be.
fn undo(value: &str, ds: &DownloadSelector) -> String {
    let mut v = value.to_string();
    for f in ds.filters.iter().rev() {
        let arg = |i: usize| f.args.get(i).map(String::as_str).unwrap_or("");
        v = match f.name.as_str() {
            "regexp" => sample(arg(0), &v).map_or(v, |(s, _)| s),
            "querystring" => format!("?{}={v}", arg(0)),
            "base64decode" => crate::login::base64(v.as_bytes()),
            "replace" if !arg(1).is_empty() && !arg(0).is_empty() && v.contains(arg(1)) => v.replace(arg(1), arg(0)),
            "prepend" => v.strip_prefix(arg(0)).map(str::to_string).unwrap_or(v),
            "append" => v.strip_suffix(arg(0)).map(str::to_string).unwrap_or(v),
            _ => v,
        };
    }
    v
}

/// The attribute operators of a compound, ids and classes included.
fn attr_ops(c: &Compound) -> Vec<(String, AttrOp, String)> {
    c.parts
        .iter()
        .filter_map(|p| match p {
            Part::Id(v) => Some(("id".to_string(), AttrOp::Equals, v.clone())),
            Part::Class(v) => Some(("class".to_string(), AttrOp::Word, v.clone())),
            Part::Attr { name, op, value, .. } => Some((name.to_ascii_lowercase(), *op, value.clone())),
            _ => None,
        })
        .collect()
}

struct Node {
    tag: String,
    attrs: Vec<(String, String)>,
    kids: Vec<Kid>,
    parent: Option<usize>,
}

enum Kid {
    El(usize),
    Text(String),
}

struct Tree {
    nodes: Vec<Node>,
}

impl Tree {
    fn add(&mut self, parent: usize, tag: &str) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node { tag: tag.to_string(), attrs: Vec::new(), kids: Vec::new(), parent: Some(parent) });
        self.nodes[parent].kids.push(Kid::El(id));
        id
    }

    /// A child of `parent` named `tag`, with the wrappers the HTML parser needs between them.
    fn add_wrapped(&mut self, parent: usize, tag: &str) -> usize {
        let mut p = parent;
        for w in wrapper_chain(&self.nodes[parent].tag, tag) {
            p = self.add(p, w);
        }
        self.add(p, tag)
    }

    fn set_attr(&mut self, el: usize, name: &str, value: &str) {
        let attrs = &mut self.nodes[el].attrs;
        match attrs.iter_mut().find(|(n, _)| n == name) {
            Some(a) => a.1 = value.to_string(),
            None => attrs.push((name.to_string(), value.to_string())),
        }
    }

    /// The elements of a complex selector made below `scope` (the body, or the element a
    /// `:has(...)` belongs to); the subject's element.
    fn build(&mut self, complex: &Complex, scope: usize) -> Result<usize, String> {
        let mut prev: Option<usize> = None;
        for (comb, compound) in &complex.compounds {
            if compound.parts.iter().any(|p| matches!(p, Part::Scope)) {
                prev = Some(scope);
                continue;
            }
            // `:root` is the document's element: what it holds goes into the body.
            if compound.parts.iter().any(|p| matches!(p, Part::Root)) {
                prev = Some(0);
                continue;
            }
            let parent = match comb {
                Combinator::Descendant | Combinator::Child => prev.unwrap_or(scope),
                Combinator::Sibling | Combinator::Adjacent => {
                    prev.and_then(|p| self.nodes[p].parent).ok_or("a sibling of nothing")?
                }
            };
            let ptag = self.nodes[parent].tag.clone();
            let tag = compound.tag.clone().unwrap_or_else(|| {
                match ptag.as_str() {
                    "tr" => "td",
                    "table" | "tbody" | "thead" => "tr",
                    "ul" | "ol" => "li",
                    _ => "div",
                }
                .to_string()
            });
            // `:nth-child(n)`: n - 1 empty elements of the same name before it.
            let nth = compound.parts.iter().find_map(|p| match p {
                Part::Nth { a, b, last: false, .. } => Some(if *b >= 1 { *b } else { (*a).max(1) }),
                _ => None,
            });
            let el = self.add_wrapped(parent, &tag);
            if let Some(n) = nth {
                let host = self.nodes[el].parent.expect("a parent");
                self.nodes[host].kids.pop();
                for _ in 1..n {
                    self.add(host, &tag);
                }
                self.nodes[host].kids.push(Kid::El(el));
            }
            let mut by_name: Vec<(String, Vec<(AttrOp, String)>)> = Vec::new();
            for (name, op, v) in attr_ops(compound) {
                match by_name.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, ops)) => ops.push((op, v)),
                    None => by_name.push((name, vec![(op, v)])),
                }
            }
            for (name, ops) in by_name {
                let value = fit("", ops.iter().map(|(op, v)| (*op, v.as_str())));
                self.set_attr(el, &name, &value);
            }
            for p in &compound.parts {
                match p {
                    Part::Contains(t) => self.nodes[el].kids.push(Kid::Text(t.clone())),
                    Part::Has(rels) => {
                        for rel in rels {
                            self.build(rel, el)?;
                        }
                    }
                    _ => {}
                }
            }
            prev = Some(el);
        }
        prev.ok_or_else(|| "a selector of no element".to_string())
    }

    fn render(&self, el: usize, out: &mut String) {
        let n = &self.nodes[el];
        out.push('<');
        out.push_str(&n.tag);
        for (k, v) in &n.attrs {
            attr_out(out, k, v);
        }
        out.push('>');
        if VOID.contains(&n.tag.as_str()) {
            return;
        }
        for k in &n.kids {
            match k {
                Kid::El(c) => self.render(*c, out),
                Kid::Text(t) => text_out(out, t),
            }
        }
        out.push_str("</");
        out.push_str(&n.tag);
        out.push('>');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_one_bencoded_dictionary() {
        let f = torrent_file();
        assert!(f.starts_with("d8:announce") && f.ends_with("ee"), "{f}");
    }
}
