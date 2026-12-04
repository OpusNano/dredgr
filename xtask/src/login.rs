//! `cargo xtask login`: how Prowlarr logs in, observed on the rig's login probe definitions
//! (`rig/defs/dredgrlogin*.yml`) against mock sites that require a session.
//!
//! Each scenario is a definition, a mock site (its login pages, its session and its logged-out
//! answer) and a list of steps: add the indexer, search, test it, change the site. For every step
//! the mock records what Prowlarr sent upstream; Prowlarr's answer and those requests are written
//! to `verify/golden/prowlarr-<version>/login/`, one file per scenario. Nothing leaves loopback; the
//! run happens inside the rig namespace. Each scenario's site has its own host (a hash of its
//! name); the definitions' scenarios run side by side (`SERIAL=1` one at a time).

use std::time::Duration;

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::search::{CompiledDefinition, Config, Grabbed, Method, Query, Request, Response, SearchError, SearchType, Step as RunStep, run_blocking};
use serde_json::{Value, json};

use crate::compare::{api, encode, feed_items, golden_body, golden_body_bytes, logged_body, mock};
use crate::http;
use crate::rig;

/// Long enough for Prowlarr's per-host spacing (2 s) and for requests it sends after answering.
const SETTLE: Duration = Duration::from_millis(2300);

#[derive(Clone, Debug)]
pub(crate) enum Step {
    /// Add the indexer through the API; Prowlarr tests it first.
    Add,
    /// A search through the Torznab feed with this keyword (empty: RSS).
    Search(&'static str),
    /// Prowlarr's "Test" button (`POST /api/v1/indexer/test`).
    Test,
    /// Replace the mock site's configuration, for example to end the session.
    Site(Value),
    /// What Prowlarr's settings form does for a `cardigannCaptcha` field: `POST
    /// /api/v1/indexer/action/checkCaptcha` with the indexer as it stands (the image comes back).
    Captcha,
    /// Type this into the `cardigannCaptcha` field, as a user who read the image would.
    Answer(&'static str),
    /// A grab, as an app sends it: the first download link of the last search's feed (I1b2,
    /// D-145).
    Grab,
}

pub(crate) struct Scenario {
    pub name: &'static str,
    pub def: &'static str,
    pub settings: Vec<(&'static str, &'static str)>,
    pub site: Value,
    pub steps: Vec<Step>,
}

const LOGOUT_LINK: &str = "<html><head><title>Index</title></head><body><a href=\"index.php\">Home</a> <a href=\"logout.php\">Logout</a></body></html>";
const NO_LOGOUT_LINK: &str = "<html><head><title>Index</title></head><body><a href=\"index.php\">Home</a> <a href=\"login.php\">Login</a></body></html>";
const LOGIN_FORM: &str = "<html><body><div id=\"news\">Welcome</div>\
<form id=\"searchform\" action=\"browse.php\" method=\"get\"><input name=\"search\" value=\"\"></form>\
<form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<input type=\"hidden\" name=\"csrf\" value=\"tok123\">\
<input type=\"text\" name=\"username\" value=\"\">\
<input type=\"password\" name=\"password\">\
<input type=\"checkbox\" name=\"keeplogged\" value=\"1\">\
<input type=\"checkbox\" name=\"remember\" value=\"yes\" checked>\
<select name=\"lang\"><option value=\"en\">English</option><option value=\"de\" selected>Deutsch</option></select>\
<textarea name=\"note\">hi</textarea>\
<input type=\"submit\" name=\"submit\" value=\"Log in\">\
</form></body></html>";
/// [`LOGIN_FORM`] with fields whose names are not plain ASCII words.
const LOGIN_FORM_NAMES: &str = "<html><body><form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<input type=\"hidden\" name=\"поле\" value=\"значение\">\
<input type=\"hidden\" name=\"a b&amp;c+d=e%41\" value=\"1\">\
<input type=\"text\" name=\"username\" value=\"\">\
<input type=\"password\" name=\"password\">\
</form></body></html>";
/// A results page of `dredgrloginhtml`'s shape with two rows and no logout link (the login
/// test's selector), and one without rows that has it: which of the two makes Prowlarr log in
/// again (found by `cargo xtask corpus`, L3: pages with rows and no logout link were asked twice).
const ROWS_NO_LOGOUT: &str = "<html><body><a href=\"login.php\">Login</a><table id=\"torrents\"><tbody>\
<tr class=\"torrent\"><td><a href=\"browse.php?cat=1\">Movies</a></td><td><a href=\"details.php?id=7\" title=\"Row One 2024 1080p\">Row One</a></td>\
<td><a href=\"download.php?id=7\">DL</a></td><td class=\"files\">3</td><td class=\"added\"><span title=\"2024-05-06 07:08:09\">x</span></td>\
<td class=\"size\">1.5 GB</td><td class=\"snatched\">4</td><td class=\"seeders\">5</td><td class=\"leechers\">6</td></tr>\
<tr class=\"torrent\"><td><a href=\"browse.php?cat=2\">TV</a></td><td><a href=\"details.php?id=8\" title=\"Row Two S01E01\">Row Two</a></td>\
<td><a href=\"download.php?id=8\">DL</a></td><td class=\"files\">1</td><td class=\"added\"><span title=\"2024-05-07 07:08:09\">x</span></td>\
<td class=\"size\">700 MB</td><td class=\"snatched\">0</td><td class=\"seeders\">1</td><td class=\"leechers\">2</td></tr>\
</tbody></table></body></html>";
const NO_ROWS_LOGOUT: &str = "<html><body><a href=\"logout.php\">Logout</a><table id=\"torrents\"><tbody></tbody></table><p>Nothing found</p></body></html>";
const ERROR_PAGE: &str = "<html><body><div class=\"error\"><b>Login failed:</b> <span class=\"reason\">Wrong password</span></div></body></html>";

/// A site that logs in with a cookie, in the shape of the classic tracker family: the login
/// answers with a redirect to `welcome.php`, the login test page is `index.php`, and pages need
/// the session cookie, without which they redirect to the login page.
pub(crate) fn cookie_site(cookie: &str, takelogin: Value) -> Value {
    json!({
        "kind": "json",
        "total": 5,
        "session": {
            "cookie": cookie,
            "logged_out": {"status": 302, "headers": [["Location", "login.php?returnto=%2Findex.php"]]},
        },
        "routes": [
            {"method": "GET", "path": "index.php", "needs_session": true, "body": LOGOUT_LINK},
            {"method": "GET", "path": "welcome.php", "needs_session": true, "body": LOGOUT_LINK},
            {"method": "GET", "path": "login.php", "body": LOGIN_FORM, "headers": [["Set-Cookie", "pre=1; path=/"]]},
            takelogin,
        ],
    })
}

pub(crate) fn takelogin_ok() -> Value {
    json!({"method": "POST", "path": "takelogin.php", "login": true, "status": 302, "headers": [["Location", "welcome.php"]]})
}

fn takelogin_error() -> Value {
    json!({"method": "POST", "path": "takelogin.php", "status": 200, "body": ERROR_PAGE})
}

/// The site's answer to a request without a session.
fn with_logged_out(mut site: Value, answer: Value) -> Value {
    site["session"]["logged_out"] = answer;
    site
}

/// The same site with `total` results.
fn with_total(mut site: Value, total: u64) -> Value {
    site["total"] = json!(total);
    site
}

/// Replace the route for `path`.
fn with_route(mut site: Value, path: &str, route: Value) -> Value {
    let routes = site["routes"].as_array_mut().expect("routes");
    routes.retain(|r| r["path"] != path);
    routes.push(route);
    site
}

/// A public site in the shape of postman's: its main page holds a form token and a login link
/// (and a form whose action and second field tell a `form` login from a `post` one);
/// with `closed` its searches want a session cookie, which no route hands out.
fn nomethod_site(closed: bool) -> Value {
    let page = "<html><body><form action=\"takelogin.php\" method=\"post\"><input type=\"hidden\" name=\"formtoken\" value=\"tok1\"><input type=\"hidden\" name=\"extra\" value=\"e1\"></form><a href=\"login.php?view=Login\">Login</a></body></html>";
    let mut site = json!({
        "kind": "json",
        "total": 5,
        "routes": [
            {"method": "GET", "path": "login.php", "body": page},
            {"method": "GET", "path": "index.php", "body": page},
        ],
    });
    if closed {
        site["session"] = json!({"cookie": "sid=good1", "logged_out": {"status": 302, "headers": [["Location", "login.php?view=Main"]]}});
    }
    site
}

/// A site in the shape of the UNIT3D API family: a bearer token, 401 JSON without it.
fn api_site(token: &str) -> Value {
    json!({
        "kind": "json",
        "total": 5,
        "session": {
            "cookie": "unused=0",
            "header": ["Authorization", format!("Bearer {token}")],
            "logged_out": {"status": 401, "content_type": "application/json", "body": "{\"message\":\"Unauthenticated.\"}"},
        },
    })
}

/// An API site whose search needs a session cookie that its `get` login hands out.
fn api_cookie_site(login_body: &str, login: bool) -> Value {
    json!({
        "kind": "json",
        "total": 5,
        "session": {
            "cookie": "apisess=1",
            "logged_out": {"status": 302, "headers": [["Location", "/login"]]},
        },
        "routes": [
            {"method": "GET", "path": "api/torrents", "login": login, "content_type": "application/json", "body": login_body},
        ],
    })
}

/// A post-login site whose pages give `answer` without a session: the first search logs in (Prowlarr
/// drops the session of the add-time test), the site then ends the session, and the second search
/// shows whether `answer`, sent to a request that carries a cookie, makes Prowlarr log in again.
fn relogin(name: &'static str, answer: Value) -> Scenario {
    Scenario {
        name,
        def: "dredgrloginpost",
        settings: vec![("username", "alice"), ("password", "pa ss&word")],
        site: with_logged_out(cookie_site("sid=good1", takelogin_ok()), answer.clone()),
        steps: vec![Step::Add, Step::Search("x"), Step::Site(with_logged_out(cookie_site("sid=good2", takelogin_ok()), answer)), Step::Search("after")],
    }
}

/// As [`relogin`], for the HTML search path of `dredgrloginhtml`: on an HTML path a logged-out
/// answer can be a 200 page like any other, so these show what Prowlarr takes for "logged out".
fn relogin_html(name: &'static str, answer: Value) -> Scenario {
    let site = |cookie: &str| {
        let mut s = with_logged_out(cookie_site(cookie, takelogin_ok()), answer.clone());
        s["kind"] = json!("html");
        s
    };
    Scenario {
        name,
        def: "dredgrloginhtml",
        settings: vec![("username", "alice"), ("password", "pa ss&word")],
        site: site("sid=good1"),
        steps: vec![Step::Add, Step::Search("x"), Step::Site(site("sid=good2")), Step::Search("after")],
    }
}

/// As [`relogin`], for the XML search path of `dredgrloginxml` (a `get` login with an API key,
/// as the upstream XML definitions have): which answers to a request that carries a
/// cookie make Prowlarr log in again on an XML path.
fn relogin_xml(name: &'static str, answer: Value) -> Scenario {
    let site = |cookie: &str| {
        json!({
            "kind": "xml",
            "total": 3,
            "session": {"cookie": cookie, "logged_out": answer},
            "routes": [{"method": "GET", "path": "api/login", "login": true, "content_type": "text/html; charset=utf-8", "body": "<html><body><p>Welcome back.</p></body></html>"}],
        })
    };
    Scenario {
        name,
        def: "dredgrloginxml",
        settings: vec![("apikey", "KEY123")],
        site: site("xmlsess=s1"),
        steps: vec![Step::Add, Step::Search("x"), Step::Site(site("xmlsess=s2")), Step::Search("after")],
    }
}

/// A grab from a site whose session ends between two grabs (I1b2): the search logs in,
/// the first grab carries its session, then the site ends it (`answer` is its logged-out answer,
/// `takelogin` its login after that) and two more grabs follow: whether a grab logs in again, and
/// what the app gets when it cannot. `json`: `dredgrloginpost` (JSON search, links under
/// `download/`), else `dredgrloginhtml` (HTML search, `download.php?id=`).
fn grab_relogin(name: &'static str, json: bool, answer: Value, takelogin: Value) -> Scenario {
    let site = |cookie: &str, takelogin: Value| {
        let mut s = with_logged_out(cookie_site(cookie, takelogin), answer.clone());
        if !json {
            s["kind"] = json!("html");
        }
        s
    };
    Scenario {
        name,
        def: if json { "dredgrloginpost" } else { "dredgrloginhtml" },
        settings: vec![("username", "alice"), ("password", "pa ss&word")],
        site: site("sid=good1", takelogin_ok()),
        steps: vec![Step::Add, Step::Search("x"), Step::Grab, Step::Site(site("sid=good2", takelogin)), Step::Grab, Step::Grab],
    }
}

/// `dredgrloginhtml` with a valid session whose `download.php` gives `routes` (the routes after
/// it as well): a grab the site answers with something else than the file while logged in.
fn grab_answered(name: &'static str, routes: Vec<Value>) -> Scenario {
    let mut site = cookie_site("sid=good1", takelogin_ok());
    site["kind"] = json!("html");
    for r in routes {
        let path = r["path"].as_str().expect("path").to_string();
        site = with_route(site, &path, r);
    }
    Scenario { name, def: "dredgrloginhtml", settings: vec![("username", "alice"), ("password", "pa ss&word")], site, steps: vec![Step::Add, Step::Search("x"), Step::Grab] }
}

/// A torrent file as the mock's start-of-file check takes it.
const SMALL_TORRENT: &str = "d8:announce23:http://tracker.invalid/4:infod6:lengthi1e4:name4:file12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

/// A Torznab error document, as Torznab sites answer a bad API key.
const TORZNAB_AUTH_ERROR: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"100\" description=\"Incorrect user credentials\"/>\n";

/// `dredgrloginhtml` with a session whose search page is `page` (for the query `query` only,
/// when given; the mock's own pages with rows and a logout link otherwise): the first search
/// logs in (no session yet), the second is asked with a good session and shows whether `page`
/// itself makes Prowlarr log in again.
fn html_session_page(name: &'static str, page: &str, query: Option<&str>) -> Scenario {
    let mut site = with_route(cookie_site("sid=good1", takelogin_ok()), "browse.php", json!({"method": "GET", "path": "browse.php", "query": query, "needs_session": true, "body": page}));
    site["kind"] = json!("html");
    Scenario { name, def: "dredgrloginhtml", settings: vec![("username", "alice"), ("password", "pa ss&word")], site, steps: vec![Step::Add, Step::Search("x"), Step::Search("again")] }
}

const EMPTY_RESULTS: &str = "<html><body><table id=\"torrents\"><tbody></tbody></table><p>Nothing found</p></body></html>";

/// `text` written in a legacy encoding, one character per byte, as the mock's `body_latin1`
/// takes it: the engine's decoder (its tables measured through Prowlarr) inverted. Pages
/// are written only with characters the encoding has.
fn in_encoding(name: &str, text: &str) -> String {
    let e = dredgr_engine::encoding::lookup(name).expect("a known encoding");
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                return c;
            }
            (0x80..=0xFFu8).find(|&b| e.decode(&[b]).starts_with(c)).map(char::from).unwrap_or_else(|| panic!("{c:?} is not in {name}"))
        })
        .collect()
}

/// The pages of a site in a legacy encoding, written as UTF-8 here.
struct EncPages {
    encoding: &'static str,
    /// `login.php`: the form of `dredgrloginenc` (fields with text in the encoding).
    landing: &'static str,
    /// `index.php` and `welcome.php`: the login test's link.
    index: &'static str,
    /// `browse.php`: rows and the login test's link.
    browse: &'static str,
}

const RU: EncPages = EncPages {
    encoding: "windows-1251",
    landing: "<html><head><title>Вход</title></head><body><div id=\"news\">Добро пожаловать</div>\
<form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<label>Имя и пароль «ё»</label>\
<input type=\"hidden\" name=\"tok\" value=\"ключ+1 ё&amp;€\">\
<input type=\"hidden\" name=\"поле\" value=\"значение\">\
<input type=\"hidden\" name=\"a b&amp;c+d=e%41\" value=\"1\">\
<input type=\"text\" name=\"username\" value=\"\">\
<input type=\"password\" name=\"password\">\
<input type=\"checkbox\" name=\"remember\" value=\"да\" checked>\
<input type=\"submit\" name=\"submit\" value=\"Войти\">\
</form></body></html>",
    index: "<html><head><title>Главная</title></head><body><a href=\"index.php\">Главная</a> <a href=\"logout.php\">Выход</a></body></html>",
    browse: RU_BROWSE,
};

/// A results page of `dredgrloginenc`'s shape with two rows and `$link` before them.
macro_rules! ru_browse {
    ($link:literal) => {
        concat!("<html><body>", $link, "<table id=\"torrents\"><tbody>\
<tr class=\"torrent\"><td><a href=\"browse.php?cat=1\">Фильмы</a></td><td><a href=\"details.php?id=7\" title=\"Брат 1997 1080p\">Брат</a></td>\
<td><a href=\"download.php?id=7\">DL</a></td><td class=\"files\">3</td><td class=\"added\"><span title=\"2024-05-06 07:08:09\">x</span></td>\
<td class=\"size\">1.5 GB</td><td class=\"snatched\">4</td><td class=\"seeders\">5</td><td class=\"leechers\">6</td></tr>\
<tr class=\"torrent\"><td><a href=\"browse.php?cat=2\">Сериалы</a></td><td><a href=\"details.php?id=8\" title=\"Улицы S01E01\">Улицы</a></td>\
<td><a href=\"download.php?id=8\">DL</a></td><td class=\"files\">1</td><td class=\"added\"><span title=\"2024-05-07 07:08:09\">x</span></td>\
<td class=\"size\">700 MB</td><td class=\"snatched\">0</td><td class=\"seeders\">1</td><td class=\"leechers\">2</td></tr>\
</tbody></table>", "</body></html>")
    };
}
const RU_BROWSE: &str = ru_browse!("<a href=\"logout.php\">Выход</a>");
/// The same rows with a login link where the test's `Выход` link was.
const RU_BROWSE_NOLOGOUT: &str = ru_browse!("<a href=\"login.php\">Вход</a>");
const RU_ERROR: &str = "<html><body><div class=\"error\"><b>Неверный пароль:</b> <span class=\"reason\">Пользователь «Иван» не найден</span></div></body></html>";
const RU_WARN: &str = "<html><body><p class=\"warn\">Доступ запрещён — 3 попытки</p></body></html>";

const PL: EncPages = EncPages {
    encoding: "ISO-8859-2",
    landing: "<html><body><form action=\"takelogin.php\" method=\"post\"><input name=\"username\"><input type=\"password\" name=\"password\"></form></body></html>",
    index: "<html><body><a href=\"index.php\">Strona główna</a> <a href=\"logout.php\">Wyloguj</a></body></html>",
    browse: "<html><body><a href=\"logout.php\">Wyloguj się</a><table id=\"torrents\"><tbody>\
<tr class=\"torrent\"><td><a href=\"browse.php?cat=1\">Filmy</a></td><td><a href=\"details.php?id=7\" title=\"Dług 1999 1080p\">Dług</a></td>\
<td><a href=\"download.php?id=7\">DL</a></td><td class=\"files\">3</td><td class=\"added\"><span title=\"2024-05-06 07:08:09\">x</span></td>\
<td class=\"size\">1.5 GB</td><td class=\"snatched\">4</td><td class=\"seeders\">5</td><td class=\"leechers\">6</td></tr>\
</tbody></table></body></html>",
};
const PL_ERROR: &str = "<html><body><div class=\"error\">Błąd logowania: złe hasło dla \"Łukasz\"</div></body></html>";

/// A site in a legacy encoding in [`cookie_site`]'s shape, every page written in the
/// encoding and sent as `content_type`, and `browse.php` (the HTML search path) with rows.
fn enc_site(p: &EncPages, content_type: &str, cookie: &str, takelogin: Value, browse: &str) -> Value {
    let page = |path: &str, body: &str, needs_session: bool| {
        json!({"method": "GET", "path": path, "needs_session": needs_session, "content_type": content_type, "body": in_encoding(p.encoding, body), "body_latin1": true})
    };
    let mut login = page("login.php", p.landing, false);
    login["headers"] = json!([["Set-Cookie", "pre=1; path=/"]]);
    json!({
        "kind": "html",
        "total": 5,
        "session": {"cookie": cookie, "logged_out": {"status": 302, "headers": [["Location", "login.php?returnto=%2Findex.php"]]}},
        "routes": [page("index.php", p.index, true), page("welcome.php", p.index, true), login, takelogin, page("browse.php", browse, true)],
    })
}

/// The login's answer: a page in the site's encoding (an error page).
fn enc_takelogin_page(p: &EncPages, content_type: &str, body: &str) -> Value {
    json!({"method": "POST", "path": "takelogin.php", "status": 200, "content_type": content_type, "body": in_encoding(p.encoding, body), "body_latin1": true})
}

const CT_1251: &str = "text/html; charset=windows-1251";
const CT_UTF8: &str = "text/html; charset=utf-8";
const CT_8859_2: &str = "text/html; charset=iso-8859-2";

pub(crate) fn scenarios() -> Vec<Scenario> {
    use Step::*;
    let post = |name, site, steps| Scenario { name, def: "dredgrloginpost", settings: vec![("username", "alice"), ("password", "pa ss&word")], site, steps };
    let enc_form = |name, site, steps| Scenario { name, def: "dredgrloginenc", settings: vec![("username", "Иван"), ("password", "пароль Üß€ ½ 日 😀 &+")], site, steps };
    let enc_post = |name, site, steps| Scenario { name, def: "dredgrloginencpost", settings: vec![("username", "Łukasz Ёж"), ("password", "zażółć ½ € é 😀")], site, steps };
    vec![
        post("post-ok", cookie_site("sid=good1", takelogin_ok()), vec![Add, Search(""), Search("hello world"), Test, Site(cookie_site("sid=good2", takelogin_ok())), Search("after logout"), Search("again")]),
        post(
            "post-redirect-chain",
            with_route(
                with_route(cookie_site("sid=good1", takelogin_ok()), "takelogin.php", json!({"method": "POST", "path": "takelogin.php", "login": true, "status": 302, "headers": [["Location", "step1.php"]]})),
                "step1.php",
                json!({"method": "GET", "path": "step1.php", "status": 303, "headers": [["Location", "/site/postredirectchain/welcome.php"]]}),
            ),
            vec![Add],
        ),
        post(
            "post-200-noerror",
            with_route(cookie_site("sid=good1", takelogin_ok()), "takelogin.php", json!({"method": "POST", "path": "takelogin.php", "login": true, "status": 200, "body": "<html><body>Welcome back</body></html>"})),
            vec![Add],
        ),
        post("post-error", cookie_site("sid=good1", takelogin_error()), vec![Add]),
        // A login POST the site answers 500: asked again, as a GET is, or not.
        post("post-500", cookie_site("sid=good1", json!({"method": "POST", "path": "takelogin.php", "status": 500, "body": "oops"})), vec![Add]),
        post(
            "post-testfail",
            with_route(cookie_site("sid=good1", takelogin_ok()), "index.php", json!({"method": "GET", "path": "index.php", "needs_session": true, "body": NO_LOGOUT_LINK})),
            vec![Add, Search("x")],
        ),
        post(
            "post-testredirect",
            with_route(cookie_site("sid=good1", takelogin_ok()), "index.php", json!({"method": "GET", "path": "index.php", "status": 302, "headers": [["Location", "login.php"]]})),
            vec![Add],
        ),
        post(
            "post-badredirect",
            cookie_site("sid=good1", json!({"method": "POST", "path": "takelogin.php", "status": 302, "headers": [["Location", "login.php?failed=1"]]})),
            vec![Add],
        ),
        relogin("relogin-302-elsewhere", json!({"status": 302, "headers": [["Location", "browse.php?page=1"]]})),
        relogin("relogin-401", json!({"status": 401, "body": "no"})),
        relogin("relogin-403", json!({"status": 403, "body": "no"})),
        relogin("relogin-201", json!({"status": 201, "content_type": "application/json", "body": "{\"data\":[]}"})),
        relogin("relogin-404", json!({"status": 404, "body": "no"})),
        relogin("relogin-429", json!({"status": 429, "body": "slow down"})),
        relogin("relogin-500", json!({"status": 500, "body": "oops"})),
        relogin("relogin-200-loginpage", json!({"status": 200, "body": LOGIN_FORM})),
        relogin("relogin-200-maintenance", json!({"status": 200, "body": "<html><body><p>Down for maintenance</p></body></html>"})),
        relogin("relogin-200-badjson", json!({"status": 200, "content_type": "application/json", "body": "{\"error\":\"nope\"}"})),
        relogin("relogin-200-html-as-json", json!({"status": 200, "content_type": "application/json", "body": "<html><body><p>Down for maintenance</p></body></html>"})),
        relogin("relogin-200-text", json!({"status": 200, "content_type": "text/plain", "body": "Down for maintenance"})),
        relogin("relogin-200-json-as-html", json!({"status": 200, "content_type": "text/html", "body": "{\"data\":[]}"})),
        relogin("relogin-200-norows", json!({"status": 200, "content_type": "application/json", "body": "{\"data\":[]}"})),
        relogin_html("html-relogin-302", json!({"status": 302, "headers": [["Location", "login.php?returnto=%2Fbrowse.php"]]})),
        relogin_html("html-relogin-200-loginpage", json!({"status": 200, "body": LOGIN_FORM})),
        relogin_html("html-relogin-200-loginpage-json", json!({"status": 200, "content_type": "application/json", "body": LOGIN_FORM})),
        relogin_html("html-relogin-200-maintenance", json!({"status": 200, "body": "<html><body><p>Down for maintenance</p></body></html>"})),
        relogin_html("html-relogin-200-norows", json!({"status": 200, "body": EMPTY_RESULTS})),
        relogin_html("html-relogin-200-nologout", json!({"status": 200, "body": NO_LOGOUT_LINK})),
        relogin_html("html-relogin-403", json!({"status": 403, "body": "no"})),
        html_session_page("html-session-rows-nologout", ROWS_NO_LOGOUT, None),
        html_session_page("html-session-norows-logout", NO_ROWS_LOGOUT, Some("search=again")),
        relogin_html("html-relogin-500", json!({"status": 500, "body": "oops"})),
        // Grabs from a login site (I1b2).
        grab_relogin("grab-relogin-302", false, json!({"status": 302, "headers": [["Location", "login.php?returnto=%2Fdownload.php"]]}), takelogin_ok()),
        grab_relogin("grab-relogin-200-loginpage", false, json!({"status": 200, "body": LOGIN_FORM}), takelogin_ok()),
        grab_relogin("grab-relogin-403", false, json!({"status": 403, "body": "no"}), takelogin_ok()),
        grab_relogin("grab-relogin-json-302", true, json!({"status": 302, "headers": [["Location", "login.php?returnto=%2Fdownload"]]}), takelogin_ok()),
        grab_relogin("grab-login-refused", false, json!({"status": 302, "headers": [["Location", "login.php"]]}), takelogin_error()),
        grab_answered(
            "grab-redirect",
            vec![
                json!({"method": "GET", "path": "download.php", "needs_session": true, "status": 302, "headers": [["Location", "files/a.torrent"]]}),
                json!({"method": "GET", "path": "files/a.torrent", "needs_session": true, "content_type": "application/x-bittorrent", "body": SMALL_TORRENT}),
            ],
        ),
        grab_answered("grab-200-html", vec![json!({"method": "GET", "path": "download.php", "needs_session": true, "body": "<html><body><p>Torrent not found</p></body></html>"})]),
        grab_answered("grab-404", vec![json!({"method": "GET", "path": "download.php", "needs_session": true, "status": 404, "body": "no such torrent"})]),
        // XML paths: what turns a search away there.
        relogin_xml("xml-relogin-302", json!({"status": 302, "headers": [["Location", "/login"]]})),
        relogin_xml("xml-relogin-401", json!({"status": 401, "content_type": "application/xml", "body": TORZNAB_AUTH_ERROR})),
        relogin_xml("xml-relogin-200-error", json!({"status": 200, "content_type": "application/xml", "body": TORZNAB_AUTH_ERROR})),
        // An HTML page that is well-formed XML (no rows in it), and one that is not.
        relogin_xml("xml-relogin-200-html-wellformed", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html><body><p>Down for maintenance</p></body></html>"})),
        relogin_xml("xml-relogin-200-loginpage", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": LOGIN_FORM})),
        relogin_xml("xml-relogin-200-loginpage-as-xml", json!({"status": 200, "content_type": "application/rss+xml", "body": LOGIN_FORM})),
        relogin_xml("xml-relogin-200-text", json!({"status": 200, "content_type": "text/plain", "body": "Unauthorized"})),
        Scenario {
            name: "get-ok",
            def: "dredgrloginget",
            settings: vec![("apikey", "KEY123")],
            site: api_site("KEY123"),
            steps: vec![Add, Search(""), Search("hello world"), Test, Site(api_site("KEY456")), Search("after revoke"), Search("again")],
        },
        // A login path with a query of its own, and inputs (abnormal-api's login path
        // with a query and no inputs went out with a trailing `?`).
        Scenario {
            name: "getq-inputs",
            def: "dredgrlogingetq",
            settings: vec![("apikey", "KEY123")],
            site: api_cookie_site("{\"data\":[]}", true),
            steps: vec![Add, Search("x")],
        },
        Scenario { name: "get-badkey", def: "dredgrloginget", settings: vec![("apikey", "WRONG")], site: api_site("KEY123"), steps: vec![Add] },
        Scenario {
            name: "get-relogin",
            def: "dredgrloginget",
            settings: vec![("apikey", "KEY123")],
            site: api_cookie_site("{\"data\":[]}", true),
            steps: vec![Add, Search("x")],
        },
        Scenario {
            name: "get-errorbody",
            def: "dredgrloginget",
            settings: vec![("apikey", "KEY123")],
            site: api_cookie_site("{\"message\":\"Unauthenticated.\"}", false),
            steps: vec![Add],
        },
        Scenario {
            name: "form-ok",
            def: "dredgrloginform",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add, Search(""), Search("hello world"), Site(cookie_site("sid=good2", takelogin_ok())), Search("after logout")],
        },
        // Field names from the page that are not plain ASCII words.
        Scenario {
            name: "form-names",
            def: "dredgrloginform",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: with_route(cookie_site("sid=good1", takelogin_ok()), "login.php", json!({"method": "GET", "path": "login.php", "body": LOGIN_FORM_NAMES, "headers": [["Set-Cookie", "pre=1; path=/"]]})),
            steps: vec![Add],
        },
        Scenario {
            name: "form-error",
            def: "dredgrloginform",
            settings: vec![("username", "bob"), ("password", "wrong")],
            site: cookie_site("sid=good1", takelogin_error()),
            steps: vec![Add],
        },
        Scenario {
            name: "cookie-ok",
            def: "dredgrlogincookie",
            settings: vec![("cookie", "sid=good1; theme=dark")],
            site: cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add, Search(""), Search("hello world"), Test, Site(cookie_site("sid=good2", takelogin_ok())), Search("after logout")],
        },
        // Legacy encodings: a `form` login in windows-1251 and a `post` login in
        // ISO-8859-2, with user names, passwords, fixed inputs and the form's own fields holding
        // characters inside and outside the encoding; pages sent with their charset, with
        // another one and with none.
        enc_form("enc-form-ok", enc_site(&RU, CT_1251, "sid=good1", takelogin_ok(), RU.browse), vec![Add, Search(""), Search("тест"), Site(enc_site(&RU, CT_1251, "sid=good2", takelogin_ok(), RU.browse)), Search("после")]),
        enc_form("enc-form-hdrutf8", enc_site(&RU, CT_UTF8, "sid=good1", takelogin_ok(), RU.browse), vec![Add, Search("тест")]),
        enc_form("enc-form-nocharset", enc_site(&RU, "text/html", "sid=good1", takelogin_ok(), RU.browse), vec![Add]),
        enc_form("enc-form-error", enc_site(&RU, CT_1251, "sid=good1", enc_takelogin_page(&RU, CT_1251, RU_ERROR), RU.browse), vec![Add]),
        enc_form("enc-form-error-hdrutf8", enc_site(&RU, CT_UTF8, "sid=good1", enc_takelogin_page(&RU, CT_UTF8, RU_ERROR), RU.browse), vec![Add]),
        enc_form("enc-form-error-plain", enc_site(&RU, CT_1251, "sid=good1", enc_takelogin_page(&RU, CT_1251, RU_WARN), RU.browse), vec![Add]),
        enc_form("enc-session-nologout", enc_site(&RU, CT_1251, "sid=good1", takelogin_ok(), RU_BROWSE_NOLOGOUT), vec![Add, Search("x"), Search("again")]),
        enc_post("enc-post-ok", enc_site(&PL, CT_8859_2, "sid=good1", takelogin_ok(), PL.browse), vec![Add, Search(""), Search("Łódź")]),
        enc_post("enc-post-error", enc_site(&PL, CT_8859_2, "sid=good1", enc_takelogin_page(&PL, CT_8859_2, PL_ERROR), PL.browse), vec![Add]),
        enc_post("enc-post-error-nocharset", enc_site(&PL, "text/html", "sid=good1", enc_takelogin_page(&PL, "text/html", PL_ERROR), PL.browse), vec![Add]),
        Scenario {
            name: "cookie-bad",
            def: "dredgrlogincookie",
            settings: vec![("cookie", "sid=stale")],
            site: cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add],
        },
        // `login.cookies` (fixed cookies of the definition, `JAVA=OK` upstream): which requests
        // carry them, in which order beside the site's own cookies, what a site cookie of the
        // same name does, and on each login method.
        Scenario {
            name: "cookies-form-ok",
            def: "dredgrlogincookies",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: html_cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add, Search(""), Search("x"), Site(html_cookie_site("sid=good2", takelogin_ok())), Search("after logout")],
        },
        Scenario {
            name: "cookies-site-sets",
            def: "dredgrlogincookies",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: with_route(
                html_cookie_site(
                    "sid=good1",
                    json!({"method": "POST", "path": "takelogin.php", "login": true, "status": 302, "headers": [["Location", "welcome.php"], ["Set-Cookie", "lang=de; path=/"]]}),
                ),
                "login.php",
                json!({"method": "GET", "path": "login.php", "body": LOGIN_FORM, "headers": [["Set-Cookie", "JAVA=NO; path=/"]]}),
            ),
            steps: vec![Add, Search("x"), Search("again")],
        },
        Scenario {
            name: "cookies-post",
            def: "dredgrlogincookiespost",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: html_cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add, Search("x"), Site(html_cookie_site("sid=good2", takelogin_ok())), Search("after logout")],
        },
        Scenario {
            name: "cookies-tpl",
            def: "dredgrlogincookiestpl",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: html_cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add, Search("x")],
        },
        // Entries of shapes no upstream definition has: how Prowlarr reads one.
        Scenario {
            name: "cookies-odd",
            def: "dredgrlogincookiesodd",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: html_cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add],
        },
        Scenario {
            name: "cookies-odd2",
            def: "dredgrlogincookiesodd2",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: html_cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add],
        },
        Scenario {
            name: "cookies-get",
            def: "dredgrlogincookiesget",
            settings: vec![("apikey", "KEY123")],
            site: api_cookie_site("{\"data\":[]}", true),
            steps: vec![Add, Search("x"), Search("again")],
        },
        // A login block without a method (upstream on postman, a public site): on a site that
        // answers without a session, and on one that wants a session for its searches.
        Scenario { name: "nomethod-open", def: "dredgrloginnomethod", settings: vec![], site: nomethod_site(false), steps: vec![Add, Search(""), Search("x"), Test] },
        Scenario { name: "nomethod-closed", def: "dredgrloginnomethod", settings: vec![], site: nomethod_site(true), steps: vec![Add, Search("x"), Test] },
        Scenario {
            name: "cookies-cookie-method",
            def: "dredgrlogincookiesck",
            settings: vec![("cookie", "sid=good1; theme=dark")],
            site: cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add, Search("x"), Test],
        },
        // `login.selectors` (the keys of `inputs` are CSS selectors, upstream on speedmasterhd,
        // spiritofrevolution and extremebits): which field a selector names and in which place,
        // and what happens when the element it finds is outside the form, has no name, is missing,
        // is not an `input`, or is an unchecked checkbox.
        sel("sel-ok", sel_page("<input type=\"checkbox\" name=\"keep\" value=\"1\">", SEL_EXTRA, ""), takelogin_ok(), true),
        sel("sel-keep-checked", sel_page("<input type=\"checkbox\" name=\"keep\" value=\"1\" checked>", SEL_EXTRA, ""), takelogin_ok(), false),
        sel("sel-outside", sel_page(SEL_KEEP, "", "<form id=\"other\"><input type=\"hidden\" id=\"extra\" name=\"ex\" value=\"orig\"></form>"), takelogin_ok(), false),
        sel("sel-select", sel_page(SEL_KEEP, "<select id=\"extra\" name=\"ex\"><option value=\"a\" selected>A</option></select>", ""), takelogin_ok(), false),
        sel("sel-textarea", sel_page(SEL_KEEP, "<textarea id=\"extra\" name=\"ex\">orig</textarea>", ""), takelogin_ok(), false),
        sel("sel-div", sel_page(SEL_KEEP, "<div id=\"extra\" name=\"ex\">orig</div>", ""), takelogin_ok(), false),
        sel("sel-samename", sel_page(SEL_KEEP, "<input type=\"hidden\" id=\"extra\" name=\"csrf\" value=\"orig\">", ""), takelogin_ok(), false),
        sel("sel-multi", sel_page(SEL_KEEP, "<input type=\"hidden\" id=\"extra\" name=\"ex1\" value=\"o1\"><input type=\"hidden\" id=\"extra\" name=\"ex2\" value=\"o2\">", ""), takelogin_ok(), false),
        sel("sel-error", sel_page(SEL_KEEP, SEL_EXTRA, ""), takelogin_error(), false),
        // Two fields of one name in the form, neither named by an input: how the form is read.
        sel("sel-dupfield", sel_page(SEL_KEEP, "<input type=\"hidden\" name=\"dup\" value=\"d1\">\
<input type=\"hidden\" id=\"extra\" name=\"ex\" value=\"orig\"><input type=\"hidden\" name=\"dup\" value=\"d2\">", ""), takelogin_ok(), false),
        sel("sel-emptyname", sel_page(SEL_KEEP, "<input type=\"hidden\" id=\"extra\" name=\"\" value=\"orig\">", ""), takelogin_ok(), false),
        // Kinds of form field no other scenario has: which of them a login sends.
        sel("sel-formkinds", sel_page(SEL_KEEP, "<input type=\"hidden\" id=\"extra\" name=\"ex\" value=\"orig\">\
<input type=\"text\" name=\"dis\" value=\"dv\" disabled><button name=\"btn\" value=\"bv\">B</button>\
<input type=\"checkbox\" name=\"cbnv\" checked><input type=\"radio\" name=\"r\" value=\"r1\" checked>\
<input type=\"radio\" name=\"r\" value=\"r2\"><input type=\"image\" name=\"img\" src=\"x.png\">", ""), takelogin_ok(), false),
        // Inputs without a name and with an empty one, no selector naming them (last of this
        // definition: if Prowlarr fails on them, the failure would stay with it).
        sel("sel-unnamed", sel_page(SEL_KEEP, "<input type=\"submit\" value=\"Go\"><input type=\"hidden\" name=\"\" value=\"e1\">\
<input type=\"hidden\" id=\"extra\" name=\"ex\" value=\"orig\">", ""), takelogin_ok(), false),
        Scenario { def: "dredgrloginselmiss", ..sel("sel-missing", sel_page(SEL_KEEP, "", ""), takelogin_ok(), false) },
        Scenario {
            name: "sel-post",
            def: "dredgrloginselpost",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: html_cookie_site("sid=good1", takelogin_ok()),
            steps: vec![Add, Search("x")],
        },
        // In Prowlarr these two failures stay with the definition: every later login of another
        // indexer of it fails the same way before asking for the login page. Each has its own.
        Scenario { def: "dredgrloginselnoname", ..sel("sel-noname", sel_page(SEL_KEEP, "<input type=\"hidden\" id=\"extra\" value=\"orig\">", ""), takelogin_ok(), false) },
        // `preprocessingfilters` (upstream amigosshare): the login's test selector finds the
        // search page's `<script data-page="app">`, which the filters cut away. Whether Prowlarr
        // checks it on the page as it came (one request per search) or as filtered (a login and
        // a second request every time).
        Scenario {
            name: "pre-cookie-test",
            def: "dredgrloginpre",
            settings: vec![("cookie", "sid=good1; theme=dark")],
            site: pre_site(false),
            steps: vec![Add, Search("x"), Search("again")],
        },
        // The same with a search page whose own text fails the test (`"user":null`) while the
        // filters still make rows of it: does Prowlarr check a `cookie` login's test at all.
        Scenario {
            name: "pre-cookie-nouser",
            def: "dredgrloginpre",
            settings: vec![("cookie", "sid=good1; theme=dark")],
            site: pre_site(true),
            steps: vec![Add, Search("x")],
        },
        // `login.captcha` (43 upstream definitions): what Prowlarr's API offers (the schema's
        // `cardigannCaptcha` field, `checkCaptcha`), which requests fetch the image and the login
        // page, where the answer goes, and what happens without one and when the session ends.
        Scenario {
            name: "cap-ok",
            def: "dredgrlogincaptcha",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: cap_site("sid=good1", CAP_FORM, takelogin_ok()),
            steps: vec![Captcha, Answer("XK7P2"), Add, Search("x")],
        },
        // No captcha fetched, no answer: the add's login meets the captcha itself.
        Scenario { name: "cap-none", steps: vec![Add], ..cap("cap-none", CAP_FORM) },
        // An answer typed without a captcha fetched first.
        Scenario { name: "cap-blind", steps: vec![Answer("XK7P2"), Add], ..cap("cap-blind", CAP_FORM) },
        // The add's login meets the captcha; the answer typed then: does the next login use the
        // login page and cookies that failed login fetched.
        Scenario { name: "cap-retry", steps: vec![Add, Answer("XK7P2"), Add], ..cap("cap-retry", CAP_FORM) },
        // The site shows no captcha this time (NexusPHP sites show it only sometimes).
        Scenario { name: "cap-noimg", steps: vec![Captcha, Add, Search("x")], ..cap("cap-noimg", &CAP_FORM.replace(CAP_IMG, "")) },
        // Neither the image nor the answer's field: is the field sent anyway.
        Scenario { name: "cap-noimg-noinput", steps: vec![Add], ..cap("cap-noimg-noinput", &CAP_FORM.replace(CAP_IMG, "").replace(CAP_INPUT, "")) },
        // The image but no field for the answer in the form.
        Scenario { name: "cap-noinput", steps: vec![Captcha, Answer("XK7P2"), Add], ..cap("cap-noinput", &CAP_FORM.replace(CAP_INPUT, "")) },
        // A wrong answer, then the same settings saved again.
        Scenario {
            name: "cap-error",
            def: "dredgrlogincaptcha",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: cap_site("sid=good1", CAP_FORM, takelogin_error()),
            steps: vec![Captcha, Answer("WRONG"), Add, Add],
        },
        Scenario { name: "cap-test", steps: vec![Captcha, Answer("XK7P2"), Add, Test], ..cap("cap-test", CAP_FORM) },
        Scenario { name: "cap-twice", steps: vec![Captcha, Captcha, Answer("XK7P2"), Add], ..cap("cap-twice", CAP_FORM) },
        // hellashut and pornolab: `login.selectors`, the captcha's input a selector, the image
        // under a path of its own.
        Scenario {
            name: "cap-sel",
            def: "dredgrlogincaptchasel",
            settings: vec![("username", "bob"), ("password", "s3cret")],
            site: cap_site("sid=good1", CAP_FORM_SEL, takelogin_ok()),
            steps: vec![Captcha, Answer("XK7P2"), Add],
        },
        // The test action and the back-off: whether "Test" asks a site that is in
        // back-off, whether its success ends the back-off, whether its failure starts one, and
        // what it answers for a site with no results.
        post(
            "test-backoff",
            cookie_site("sid=good1", takelogin_ok()),
            vec![
                Add,
                Search("x"),
                Site(with_route(cookie_site("sid=good1", takelogin_ok()), "api/torrents", json!({"path": "api/torrents", "status": 500, "content_type": "text/plain", "body": "broken"}))),
                Search("fails"),
                Search("held"),
                Test,
                Site(cookie_site("sid=good1", takelogin_ok())),
                Search("still held"),
                Test,
                Search("after test"),
            ],
        ),
        post(
            "test-fails",
            cookie_site("sid=good1", takelogin_ok()),
            vec![
                Add,
                Search("x"),
                Site(with_route(cookie_site("sid=good1", takelogin_ok()), "api/torrents", json!({"path": "api/torrents", "status": 500, "content_type": "text/plain", "body": "broken"}))),
                Test,
                Site(cookie_site("sid=good1", takelogin_ok())),
                Search("after failed test"),
            ],
        ),
        post("test-empty", cookie_site("sid=good1", takelogin_ok()), vec![Add, Search("x"), Site(with_total(cookie_site("sid=good1", takelogin_ok()), 0)), Test, Search("after empty test")]),
    ]
    .into_iter()
    .chain(dl_scenarios())
    .collect()
}

/// A details page of the download-block probes: `body` inside.
fn dl_page(body: &str) -> String {
    format!("<html><head><title>Details</title></head><body>{body}</body></html>")
}

const DL_PRIMARY: &str = "<a class=\"primary\" href=\"/fake/get.php?id=1&amp;k=a b\">Get</a>";
const DL_SECOND: &str = "<a class=\"second\" href=\"download.php?id=1\">Mirror</a>";
const DL_SCRIPT: &str = "<script>var m = 'magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Script+Name&tr=udp%3A%2F%2Ft.invalid%3A1';</script>";
const DL_HASH: &str = "<a href=\"magnet:?xt=urn:btih:ABCDEF0123456789ABCDEF0123456789ABCDEF01&amp;dn=x\">Magnet</a>";
const DL_TITLE: &str = "<h1 class=\"t\">  Mock: Release / One? &amp; \"Two\"  </h1>";

/// A public HTML site (the mock's listing at `browse.php`) with these routes.
fn dl_site(routes: Vec<Value>) -> Value {
    json!({"kind": "html", "total": 3, "routes": routes})
}

/// A route answering a page.
fn dl_route(method: Option<&str>, path: &str, status: u16, content_type: &str, body: &str) -> Value {
    let mut r = json!({"path": path, "status": status, "content_type": content_type, "body": body});
    if let Some(m) = method {
        r["method"] = json!(m);
    }
    r
}

fn dl_torrent(path: &str) -> Value {
    dl_route(Some("GET"), path, 200, "application/x-bittorrent", SMALL_TORRENT)
}

/// `dredgrdlsel` (links `sub/details.php?id=N&hit=1`) with the details page holding `body`.
fn dl_sel(name: &'static str, first: &'static str, body: &str) -> Scenario {
    let mut details = dl_route(Some("GET"), "sub/details.php", 200, "text/html; charset=utf-8", &dl_page(body));
    details["headers"] = json!([["Set-Cookie", "dlc=1; path=/"]]);
    let routes = vec![details, dl_torrent("get.php"), dl_torrent("sub/get.php"), dl_torrent("sub/download.php")];
    Scenario { name, def: "dredgrdlsel", settings: vec![("first", first)], site: dl_site(routes), steps: vec![Step::Add, Step::Search(""), Step::Grab] }
}

/// `dredgrdlsel` whose first link (`sub/get.php`) answers `route` and whose second is the file:
/// what Prowlarr's check of a selected link accepts.
fn dl_sel_test(name: &'static str, route: Value) -> Scenario {
    let html = "text/html; charset=utf-8";
    let routes = vec![dl_route(Some("GET"), "sub/details.php", 200, html, &dl_page(&format!("{DL_PRIMARY}{DL_SECOND}"))), route, dl_torrent("sub/files/a.torrent"), dl_torrent("sub/download.php")];
    Scenario { name, def: "dredgrdlsel", settings: vec![("first", "primary")], site: dl_site(routes), steps: vec![Step::Add, Step::Search(""), Step::Grab] }
}

/// `dredgrdllogin`: a login site whose `before` (`thanks.php`), details page and file
/// need the session, the first two setting cookies of their own. `Site(Null)` in `steps` ends
/// the session (the site's cookie becomes `sid=good2`); `logged_out` replaces the site's answer
/// without a session (a 302 to the login page by default).
fn dl_login(name: &'static str, steps: Vec<Step>, logged_out: Option<Value>) -> Scenario {
    let html = "text/html; charset=utf-8";
    let site = |cookie: &str| {
        let mut s = cookie_site(cookie, takelogin_ok());
        s["kind"] = json!("html");
        if let Some(answer) = &logged_out {
            s = with_logged_out(s, answer.clone());
        }
        let mut thanks = dl_route(Some("POST"), "thanks.php", 200, html, "<html><body>Thanks!</body></html>");
        thanks["needs_session"] = json!(true);
        thanks["headers"] = json!([["Set-Cookie", "thx=1; path=/"]]);
        let mut details = dl_route(Some("GET"), "details.php", 200, html, &dl_page("<a class=\"primary\" href=\"get.php?id=1\">Get</a>"));
        details["needs_session"] = json!(true);
        details["headers"] = json!([["Set-Cookie", "dlc=1; path=/"]]);
        let mut file = dl_torrent("get.php");
        file["needs_session"] = json!(true);
        for r in [thanks, details, file] {
            let path = r["path"].as_str().expect("path").to_string();
            s = with_route(s, &path, r);
        }
        s
    };
    let steps = steps.into_iter().map(|st| if matches!(&st, Step::Site(v) if v.is_null()) { Step::Site(site("sid=good2")) } else { st }).collect();
    Scenario { name, def: "dredgrdllogin", settings: vec![("username", "alice"), ("password", "pa ss&word")], site: site("sid=good1"), steps }
}

/// The download-block probes: what Prowlarr sends a site and answers the app when a
/// definition's `download` block runs on a grab.
fn dl_scenarios() -> Vec<Scenario> {
    use Step::*;
    let html = "text/html; charset=utf-8";
    let steps = || vec![Add, Search(""), Grab];
    let before_page = dl_page("<a href=\"download.php?id=1&amp;key=abc\">Download</a>");
    let before = |name: &'static str, thanks: Value| Scenario {
        name,
        def: "dredgrdlbefore",
        settings: vec![],
        site: dl_site(vec![dl_route(Some("GET"), "sub/details.php", 200, html, &before_page), thanks.clone(), { let mut t = thanks; t["path"] = json!("sub/thanks.php"); t }, dl_torrent("sub/download.php")]),
        steps: steps(),
    };
    let hash = |name: &'static str, body: String| Scenario {
        name,
        def: "dredgrdlhash",
        settings: vec![],
        site: dl_site(vec![dl_route(Some("GET"), "details.php", 200, html, &body)]),
        steps: steps(),
    };
    vec![
        dl_sel("dl-sel-first", "primary", &format!("{DL_PRIMARY}{DL_SECOND}{DL_SCRIPT}")),
        dl_sel("dl-sel-second", "missing", &format!("{DL_PRIMARY}{DL_SECOND}{DL_SCRIPT}")),
        dl_sel("dl-sel-script", "missing", &format!("{DL_PRIMARY}{DL_SCRIPT}")),
        dl_sel("dl-sel-none", "missing", DL_PRIMARY),
        dl_sel("dl-sel-emptyhref", "primary", &format!("<a class=\"primary\" href=\"\">Get</a>{DL_SECOND}")),
        dl_sel("dl-sel-noattr", "primary", &format!("<a class=\"primary\">Get</a>{DL_SECOND}")),
        Scenario {
            name: "dl-sel-404",
            def: "dredgrdlsel",
            settings: vec![("first", "primary")],
            site: dl_site(vec![dl_route(Some("GET"), "sub/details.php", 404, html, "<html><body>gone</body></html>")]),
            steps: steps(),
        },
        Scenario {
            name: "dl-sel-filehtml",
            def: "dredgrdlsel",
            settings: vec![("first", "primary")],
            site: dl_site(vec![
                dl_route(Some("GET"), "sub/details.php", 200, html, &dl_page(DL_PRIMARY)),
                dl_route(Some("GET"), "get.php", 200, html, "<html><body>Not a torrent</body></html>"),
                dl_route(Some("GET"), "sub/get.php", 200, html, "<html><body>Not a torrent</body></html>"),
            ]),
            steps: steps(),
        },
        dl_sel_test("dl-sel-test404", dl_route(Some("GET"), "sub/get.php", 404, "text/plain", "no such torrent")),
        dl_sel_test("dl-sel-testtext", dl_route(Some("GET"), "sub/get.php", 200, "text/plain", "hello")),
        dl_sel_test("dl-sel-testoctet", dl_route(Some("GET"), "sub/get.php", 200, "application/octet-stream", "hello")),
        dl_sel_test("dl-sel-testoctettorrent", dl_route(Some("GET"), "sub/get.php", 200, "application/octet-stream", SMALL_TORRENT)),
        dl_sel_test("dl-sel-testhtmltorrent", dl_route(Some("GET"), "sub/get.php", 200, "text/html; charset=utf-8", SMALL_TORRENT)),
        dl_sel_test("dl-sel-testtorrentbad", dl_route(Some("GET"), "sub/get.php", 200, "application/x-bittorrent", "hello")),
        dl_sel_test("dl-sel-testbencode", dl_route(Some("GET"), "sub/get.php", 200, "application/x-bittorrent", "d3:fooi1ee")),
        dl_sel_test("dl-sel-testredirect", json!({"method": "GET", "path": "sub/get.php", "status": 302, "headers": [["Location", "files/a.torrent"]]})),
        Scenario { name: "dl-post", def: "dredgrdlpost", settings: vec![], site: dl_site(vec![]), steps: steps() },
        before("dl-before", dl_route(Some("POST"), "thanks.php", 200, html, "<html><body>Thanks!</body></html>")),
        before("dl-before-usebefore", dl_route(Some("POST"), "thanks.php", 200, html, "<html><body><a class=\"fromthanks\" href=\"download.php?id=2\">Yours</a></body></html>")),
        before("dl-before-302", json!({"method": "POST", "path": "thanks.php", "status": 302, "headers": [["Location", "sub/details.php?id=1&hit=1&thanked=1"]]})),
        before("dl-before-500", dl_route(Some("POST"), "thanks.php", 500, "text/plain", "oops")),
        Scenario {
            name: "dl-beforeget",
            def: "dredgrdlbeforeget",
            settings: vec![("abs", "false"), ("missing", "false")],
            site: dl_site(vec![dl_route(Some("GET"), "ajax.php", 200, "application/json", "{\"ok\":true}")]),
            steps: steps(),
        },
        Scenario {
            name: "dl-beforeget-missing",
            def: "dredgrdlbeforeget",
            settings: vec![("abs", "false"), ("missing", "true")],
            site: dl_site(vec![dl_route(Some("GET"), "ajax.php", 200, "application/json", "{\"ok\":true}")]),
            steps: steps(),
        },
        Scenario { name: "dl-beforeget-abs", def: "dredgrdlbeforeget", settings: vec![("abs", "true"), ("missing", "false")], site: dl_site(vec![]), steps: steps() },
        hash("dl-hash", dl_page(&format!("{DL_TITLE}{DL_HASH}"))),
        hash("dl-hash-chars", dl_page(&format!("<h1 class=\"t\">A+B (x) !*'~.-_ é日 #%25 ü,;=$@[]</h1>{DL_HASH}"))),
        hash("dl-hash-lower", dl_page(&format!("{DL_TITLE}<a href=\"magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01\">m</a>"))),
        hash("dl-hash-notitle", dl_page(DL_HASH)),
        hash("dl-hash-nohash", dl_page(DL_TITLE)),
        Scenario {
            name: "dl-post-500",
            def: "dredgrdlpost",
            settings: vec![],
            site: dl_site(vec![dl_route(Some("POST"), "download.php", 500, "text/plain", "oops")]),
            steps: steps(),
        },
        dl_login("dl-login", vec![Add, Search("x"), Grab, Search("again"), Grab], None),
        dl_login("dl-login-away-302", vec![Add, Search("x"), Grab, Site(Value::Null), Grab, Grab], None),
        dl_login("dl-login-away-200", vec![Add, Search("x"), Grab, Site(Value::Null), Grab, Grab], Some(json!({"status": 200, "body": LOGIN_FORM}))),
        Scenario {
            name: "dl-hashbefore",
            def: "dredgrdlhashbefore",
            settings: vec![],
            site: dl_site(vec![
                dl_route(Some("GET"), "api/json_info", 200, "application/json", "[{\"name\": \"Json Name: Two\", \"hash\": \"fedcba9876543210fedcba9876543210fedcba98\"}]"),
                dl_route(Some("GET"), "info/1", 200, html, &dl_page("<p>info</p>")),
            ]),
            steps: steps(),
        },
    ]
}

/// A 1x1 GIF, the captcha image the mock serves.
const CAP_GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x21\xf9\x04\x01\x00\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
const CAP_IMG: &str = "<img class=\"captcha\" src=\"captcha.php?r=12&amp;s=a b\" alt=\"CAPTCHA\">";
const CAP_INPUT: &str = "<input type=\"text\" name=\"code\" value=\"\">";
/// The login form of `dredgrlogincaptcha`, with its captcha image and the field for the answer.
const CAP_FORM: &str = "<html><body><form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<input type=\"hidden\" name=\"csrf\" value=\"tok123\">\
<input type=\"text\" name=\"username\" value=\"\">\
<input type=\"password\" name=\"password\">\
<img class=\"captcha\" src=\"captcha.php?r=12&amp;s=a b\" alt=\"CAPTCHA\">\
<input type=\"text\" name=\"code\" value=\"\">\
<input type=\"submit\" name=\"submit\" value=\"Log in\">\
</form></body></html>";
/// The login form of `dredgrlogincaptchasel`: the image under `/cap/` from the site's root, the
/// answer's field named per page (`cap_code_<id>`) and a hidden id beside it.
const CAP_FORM_SEL: &str = "<html><body><form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<input type=\"text\" name=\"username\" value=\"\">\
<input type=\"password\" name=\"password\">\
<input type=\"hidden\" name=\"cap_sid\" value=\"S9\">\
<img src=\"/site/capsel/cap/S9.gif\">\
<input type=\"text\" name=\"cap_code_9f3\" value=\"\" size=\"6\">\
<input type=\"submit\" name=\"submit\" value=\"Log in\">\
</form></body></html>";

/// A `dredgrlogincaptcha` scenario on [`cap_site`] with this login form (steps to be set).
fn cap(name: &'static str, form: &str) -> Scenario {
    Scenario { name, def: "dredgrlogincaptcha", settings: vec![("username", "bob"), ("password", "s3cret")], site: cap_site("sid=good1", form, takelogin_ok()), steps: Vec::new() }
}

/// [`cookie_site`] whose login page is `form`, with its captcha image (which sets a cookie of its
/// own) at `captcha.php` and `cap/S9.gif`.
fn cap_site(cookie: &str, form: &str, takelogin: Value) -> Value {
    let gif: String = CAP_GIF.iter().map(|&b| char::from(b)).collect();
    let img = |path: &str| json!({"method": "GET", "path": path, "content_type": "image/gif", "body": gif, "body_latin1": true, "headers": [["Set-Cookie", "capsess=c7; path=/"]]});
    let mut s = with_route(cookie_site(cookie, takelogin), "login.php", json!({"method": "GET", "path": "login.php", "body": form, "headers": [["Set-Cookie", "pre=1; path=/"]]}));
    s["routes"].as_array_mut().expect("routes").extend([img("captcha.php"), img("cap/S9.gif")]);
    s
}

/// The site of `dredgrloginpre`: [`cookie_site`] whose login test page and search page are the
/// Inertia page of `dredgrprobepre` (`rig/pages/probepre-main.html`); `no_user`: the search
/// page's JSON has no user (the login test's `:contains` fails on it).
fn pre_site(no_user: bool) -> Value {
    let page = std::fs::read_to_string(rig::root().join("rig/pages/probepre-main.html")).expect("probe page");
    let user = "\"auth\":{\"user\":{\"id\":42,\"name\":\"bob\",\"roles\":[\"member\"]}}";
    assert!(page.contains(user), "probepre-main.html: no user");
    let search = if no_user { page.replace(user, "\"auth\":{\"user\":null}") } else { page.clone() };
    let mut s = cookie_site("sid=good1", takelogin_ok());
    s["kind"] = json!("html");
    s = with_route(s, "index.php", json!({"method": "GET", "path": "index.php", "needs_session": true, "body": page}));
    with_route(s, "browse.php", json!({"method": "GET", "path": "browse.php", "needs_session": true, "body": search}))
}

/// The `keep` checkbox of [`sel_page`], unchecked, and its `#extra` field.
const SEL_KEEP: &str = "<input type=\"checkbox\" name=\"keep\" value=\"1\">";
const SEL_EXTRA: &str = "<input type=\"hidden\" id=\"extra\" name=\"ex\" value=\"orig\">";

/// The login page of the `login.selectors` probe (`dredgrloginsel`): `keep` and `extra` go
/// inside the login form, `outside` before it.
fn sel_page(keep: &str, extra: &str, outside: &str) -> String {
    format!(
        "<html><body>{outside}<form id=\"searchform\" action=\"browse.php\" method=\"get\"><input name=\"search\" value=\"\"></form>\
<form id=\"loginform\" action=\"takelogin.php\" method=\"post\">\
<input type=\"hidden\" name=\"csrf\" value=\"tok123\">\
<input type=\"text\" id=\"username\" name=\"uname\" value=\"\">\
<input type=\"password\" placeholder=\"Password\" name=\"pwd\">\
{keep}\
<input type=\"checkbox\" name=\"remember\" value=\"yes\" checked>\
{extra}\
<input type=\"hidden\" name=\"uufl\" value=\"F1\">\
<input type=\"submit\" name=\"submit\" value=\"Log in\">\
</form></body></html>"
    )
}

/// A `login.selectors` scenario on `dredgrloginsel` with this login page; `full`: also searches,
/// and after the session ends.
fn sel(name: &'static str, page: String, takelogin: Value, full: bool) -> Scenario {
    use Step::*;
    let site = |cookie: &str| with_route(html_cookie_site(cookie, takelogin.clone()), "login.php", json!({"method": "GET", "path": "login.php", "body": page, "headers": [["Set-Cookie", "pre=1; path=/"]]}));
    let steps = if full { vec![Add, Search("x"), Site(site("sid=good2")), Search("after logout")] } else { vec![Add] };
    Scenario { name, def: "dredgrloginsel", settings: vec![("username", "bob"), ("password", "s3cret")], site: site("sid=good1"), steps }
}

/// [`cookie_site`] with an HTML search path.
fn html_cookie_site(cookie: &str, takelogin: Value) -> Value {
    let mut s = cookie_site(cookie, takelogin);
    s["kind"] = json!("html");
    s
}

fn site_name(s: &Scenario) -> String {
    s.name.replace('-', "")
}

/// Every scenario's site address: a hash of its name in `127.5.0.0/16` (`corpus::hosts_in`), the
/// same whichever scenarios run (by index it moved with `cargo xt login <prefix>` and ran out
/// past 254 scenarios).
fn site_urls() -> std::collections::BTreeMap<String, String> {
    let all = scenarios();
    crate::corpus::hosts_in("127.5", all.iter().map(|s| s.name)).into_iter().map(|(name, host)| {
        let url = format!("http://{host}:{}/site/{}/", rig::MOCK_PORT, name.replace('-', ""));
        (name, url)
    }).collect()
}

/// The name of the scenario's own copy of its definition in Prowlarr. Every scenario gets one:
/// Prowlarr keeps some of a Cardigann indexer's state with the definition, not the indexer (a
/// captcha's login page, D-128; scenarios of one definition run at once sent each other's
/// cookies).
fn installed_name(s: &Scenario) -> String {
    format!("{}{}", s.def, site_name(s))
}

/// Install the scenario's own copy of its definition, pointing at its site.
fn install_copy(data: &std::path::Path, s: &Scenario, url: &str) {
    let name = installed_name(s);
    let text = crate::compare::definition_text(s.def);
    let mut out = String::new();
    let (mut id, mut link) = (false, false);
    for line in text.lines() {
        if line == format!("id: {}", s.def) {
            out.push_str(&format!("id: {name}"));
            id = true;
        } else if line.starts_with("name: ") {
            out.push_str(&format!("name: {name}"));
        } else if line.starts_with("  - http://127.0.0.1:") {
            out.push_str(&format!("  - {url}"));
            link = true;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    assert!(id && link, "{}: no id or link line", s.def);
    let dir = data.join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    std::fs::write(dir.join(format!("{name}.yml")), out).expect("write definition");
}

fn item_fields_of(schema: &[Value], def: &str) -> Vec<Value> {
    schema.iter().find(|x| x["definitionName"] == def).and_then(|x| x["fields"].as_array().cloned()).unwrap_or_default()
}

/// The indexer resource Prowlarr's API takes, from its schema.
fn resource(schema: &[Value], s: &Scenario, url: &str) -> Value {
    let def = installed_name(s);
    let mut item = schema
        .iter()
        .find(|x| x["definitionName"] == def)
        .unwrap_or_else(|| panic!("{def} is not in Prowlarr's schema: Prowlarr did not load it (see .rig/run/prowlarr.log)"))
        .clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(s.name);
    for field in item["fields"].as_array_mut().expect("fields") {
        if field["name"] == "baseUrl" {
            field["value"] = json!(url);
        }
        for (name, value) in &s.settings {
            if field["name"] == *name {
                field["value"] = if field["type"] == "checkbox" { json!(*value == "true") } else { json!(value) };
            }
        }
    }
    item
}

/// The mock's log for one site from sequence number `since` on, reduced to what a comparison
/// needs.
fn upstream(site: &str, since: u64) -> Vec<Value> {
    crate::compare::mock_log(site, since)
        .into_iter()
        .map(|e| {
            let headers: Vec<Value> = e["headers"]
                .as_array()
                .map(|h| h.iter().filter(|kv| !matches!(kv[0].as_str(), Some("traceparent" | "user-agent" | "host"))).cloned().collect())
                .unwrap_or_default();
            json!({"method": e["method"], "uri": e["uri"], "headers": headers, "body": logged_body(&e, "body"),
                "status": e["status"], "resp_headers": e["resp_headers"], "resp_body": logged_body(&e, "resp_body")})
        })
        .collect()
}

/// A site configuration with answer recording on.
fn recorded(site: &Value) -> Value {
    let mut site = site.clone();
    site["record"] = json!(true);
    site
}

/// Prowlarr's answers as kept: long enough for a login's error message with non-ASCII text, which
/// its API writes as `\uXXXX` escapes.
fn short(s: &str) -> String {
    s.chars().take(1000).collect()
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let only: Vec<String> = std::env::args().skip(2).collect();
    let scenarios: Vec<Scenario> = scenarios().into_iter().filter(|s| only.is_empty() || only.iter().any(|o| s.name.starts_with(o.as_str()))).collect();
    let all_urls = site_urls();
    let urls: Vec<String> = scenarios.iter().map(|s| all_urls[s.name].clone()).collect();
    for s in &scenarios {
        let r = mock("PUT", &format!("/__mock/sites/{}", site_name(s)), Some(&recorded(&s.site).to_string()));
        assert_eq!(r.status, 200, "mock rejected site {}: {}", s.name, r.body);
    }
    let data = rig::run_dir().join("prowlarr-login");
    let _ = std::fs::remove_dir_all(&data);
    for (s, url) in scenarios.iter().zip(&urls) {
        install_copy(&data, s, url);
    }
    let prowlarr = rig::start_prowlarr_for_cases(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let schema = api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");

    let golden_dir = rig::root().join(format!("verify/golden/prowlarr-{version}/login"));
    if only.is_empty() {
        let _ = std::fs::remove_dir_all(&golden_dir);
    }
    std::fs::create_dir_all(&golden_dir).expect("golden dir");

    // Every scenario has its own site, host, definition copy and indexer, and reads only its own
    // site's log: they run side by side in one Prowlarr (`SERIAL=1` one at a time).
    let started = std::time::Instant::now();
    let pairs: Vec<(&Scenario, &String)> = scenarios.iter().zip(&urls).collect();
    let threads = rig::record_threads(pairs.len());
    let out = std::io::stdout();
    crate::corpus_search::par_map(&pairs, threads, |&(s, url)| {
        let (golden, text) = record(s, url, &schema, &prowlarr.key, &version);
        std::fs::write(golden_dir.join(format!("{}.json", s.name)), serde_json::to_string_pretty(&golden).expect("json") + "\n").expect("write golden");
        use std::io::Write;
        let _ = out.lock().write_all(text.as_bytes());
    });
    println!("\n{} scenarios in {:.0} s ({threads} at once); Prowlarr's answers are in {}", scenarios.len(), started.elapsed().as_secs_f64(), golden_dir.display());

    // dredgr against the same answers.
    let mut differences = 0;
    for s in &scenarios {
        let g: Value = serde_json::from_str(&std::fs::read_to_string(golden_dir.join(format!("{}.json", s.name))).expect("golden")).expect("json");
        let diffs = replay(&g);
        println!("dredgr on {}: {}", s.name, if diffs.is_empty() { "same".to_string() } else { format!("{} difference(s)", diffs.len()) });
        for d in &diffs {
            println!("    {d}");
        }
        differences += diffs.len();
    }
    differences == 0
}

/// One scenario's steps through Prowlarr: its golden document, and what it printed.
fn record(s: &Scenario, url: &str, schema: &[Value], key: &str, version: &str) -> (Value, String) {
    use std::fmt::Write;
    let site = site_name(s);
    let mut item = resource(schema, s, url);
    let def_installed = installed_name(s);
    let mut id: Option<u64> = None;
    let mut links: Vec<String> = Vec::new();
    let mut steps_out = Vec::new();
    let mut text = String::new();
    let _ = writeln!(text, "\n=== {} ({})", s.name, s.def);
    // LOGIN_DEBUG=1: what Prowlarr sent this site before the scenario's first step (how
    // D-128 found that Prowlarr keeps a captcha's login page with the definition).
    if std::env::var_os("LOGIN_DEBUG").is_some() {
        for e in upstream(&site, 0) {
            let _ = writeln!(text, "    (before the first step) {} {} {}", e["method"], e["uri"], e["headers"]);
        }
    }
    for step in &s.steps {
        let since = crate::compare::mock_seq();
        let (label, answer) = match step {
            Step::Add => {
                let r = api(key, "POST", "/api/v1/indexer", Some(&item.to_string()));
                if r.status == 201 {
                    let v = r.json();
                    id = v["id"].as_u64();
                    item = v;
                }
                ("add".to_string(), json!({"status": r.status, "body": if r.status == 201 { json!("") } else { json!(short(&r.body)) }}))
            }
            Step::Search(q) => {
                let Some(id) = id else { continue };
                let mut params = vec![("t", "search")];
                if !q.is_empty() {
                    params.push(("q", q));
                }
                let feed = rig::prowlarr_url(&format!("/{id}/api?{}&apikey={key}", encode(&params)));
                let r = http::get(&feed, 120).expect("feed");
                let items = if r.status == 200 { feed_items(&r.body).len() } else { 0 };
                let error = if r.status != 200 || r.body.contains("<error") { short(&r.body) } else { String::new() };
                links = enclosures(&r.body);
                (format!("search {q:?}"), json!({"status": r.status, "items": items, "error": error}))
            }
            Step::Grab => {
                let Some(link) = links.first() else { continue };
                let (r, body) = http::request_bytes("GET", link, &[], None, 120).expect("grab");
                ("grab".to_string(), grab_answer(&r, &body))
            }
            Step::Test => {
                if id.is_none() {
                    continue;
                }
                let r = api(key, "POST", "/api/v1/indexer/test", Some(&item.to_string()));
                ("test".to_string(), json!({"status": r.status, "body": short(&r.body)}))
            }
            Step::Site(cfg) => {
                let r = mock("PUT", &format!("/__mock/sites/{site}"), Some(&recorded(cfg).to_string()));
                assert_eq!(r.status, 200, "mock rejected site change: {}", r.body);
                ("site change".to_string(), json!({}))
            }
            Step::Captcha => {
                let r = api(key, "POST", "/api/v1/indexer/action/checkCaptcha", Some(&item.to_string()));
                let body = serde_json::from_str::<Value>(&r.body).unwrap_or_else(|_| json!(short(&r.body)));
                ("captcha".to_string(), json!({"status": r.status, "body": body}))
            }
            Step::Answer(answer) => {
                let field = item["fields"].as_array_mut().expect("fields").iter_mut().find(|f| f["type"] == "cardigannCaptcha");
                let field = field.unwrap_or_else(|| panic!("{}: no cardigannCaptcha field in Prowlarr's schema", s.def));
                field["value"] = json!(answer);
                (format!("answer {answer:?}"), json!({"field": field["name"]}))
            }
        };
        std::thread::sleep(SETTLE);
        let up = upstream(&site, since);
        let _ = writeln!(text, "--- {label}: {answer}");
        for e in &up {
            let hs: Vec<String> = e["headers"].as_array().unwrap().iter().map(|kv| format!("{}: {}", kv[0].as_str().unwrap(), kv[1].as_str().unwrap())).collect();
            let _ = writeln!(text, "    {} {} -> {}  body={}\n      {}", e["method"].as_str().unwrap(), e["uri"].as_str().unwrap(), e["status"], e["body"], hs.join(" | "));
        }
        steps_out.push(json!({"step": label, "answer": answer, "upstream": up}));
    }
    let mut golden = json!({
        "prowlarr": version,
        "scenario": s.name,
        "definition": s.def,
        "url": url,
        "settings": s.settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "site": s.site,
        "steps": steps_out,
    });
    // The settings form Prowlarr offers for a captcha definition, as its schema has it.
    let captcha_fields: Vec<Value> = item_fields_of(schema, &def_installed).into_iter().filter(|f| f["type"] == "cardigannCaptcha").collect();
    if !captcha_fields.is_empty() {
        golden["captcha_fields"] = json!(captcha_fields);
    }
    (golden, text)
}

/// The download links of a feed (`<enclosure url="...">`), unescaped.
pub(crate) fn enclosures(body: &str) -> Vec<String> {
    body.split("<enclosure url=\"").skip(1).filter_map(|s| s.split('"').next()).map(|l| l.replace("&amp;", "&")).collect()
}

/// What a grab answered, as kept in a golden: whether it is the torrent file (the mock's start
/// with `d8:announce`), else its start.
pub(crate) fn grab_answer(r: &http::Reply, body: &[u8]) -> Value {
    let torrent = body.starts_with(b"d8:announce") && body.ends_with(b"e");
    json!({
        "status": r.status,
        "content_type": r.header("content-type").unwrap_or(""),
        "location": r.header("location").unwrap_or(""),
        "bytes": body.len(),
        "torrent": torrent,
        "body": if torrent { String::new() } else { short(&String::from_utf8_lossy(body)) },
    })
}

/// Headers the transport sets (or the mock's client adds); not compared.
const TRANSPORT_HEADERS: &[&str] = &["connection", "accept-encoding", "content-type", "content-length", "host", "user-agent", "traceparent"];

/// Run a recorded scenario through dredgr's engine, answering each request with the answer the
/// mock gave Prowlarr's request at the same position, and list the differences: requests
/// (method, URI, body, cookies, referer, definition headers) and outcomes. Prowlarr's way with
/// sessions is reproduced: the add-time test runs on a session of its own, which is then dropped
/// (observed: the first search after adding logs in again), and searches Prowlarr answered from
/// its back-off without asking the site are skipped (back-off belongs to the server).
pub(crate) fn replay(g: &Value) -> Vec<String> {
    let name = g["scenario"].as_str().expect("scenario");
    let def_name = g["definition"].as_str().expect("definition");
    let text = std::fs::read_to_string(rig::root().join(format!("rig/defs/{def_name}.yml"))).expect("definition");
    let compiled = CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{def_name} does not load: {d:#?}"));
    let mut config = Config::new(&compiled.definition, g["url"].as_str().expect("url"));
    for kv in g["settings"].as_array().expect("settings") {
        config.set(kv[0].as_str().unwrap(), kv[1].as_str().unwrap());
    }
    let clock = Clock { now: Timestamp(1_800_000_000), zone: &UTC };
    let mut indexer_session = Session::new();
    // The login page Prowlarr keeps for the next login, whichever session runs it: it
    // keeps it with the definition, not with the indexer's session.
    let mut kept = Session::new();
    let mut diffs = Vec::new();
    // The first download link of the last search, for a grab.
    let mut link: Option<String> = None;
    for (n, step) in g["steps"].as_array().expect("steps").iter().enumerate() {
        let label = format!("{name} step {n} ({})", step["step"].as_str().unwrap_or("?"));
        let what = step["step"].as_str().unwrap_or("");
        let upstream = step["upstream"].as_array().cloned().unwrap_or_default();
        let answer = &step["answer"];
        let status = answer["status"].as_u64().unwrap_or(0);
        if let Some(text) = what.strip_prefix("answer ") {
            let text: String = serde_json::from_str(text).expect("answer text");
            kept.answer_captcha(&text);
            continue;
        }
        if what == "grab" {
            replay_grab(&label, &compiled, &config, clock, &mut indexer_session, link.as_deref(), &upstream, answer, &mut diffs);
            continue;
        }
        let q = match what {
            "add" | "test" | "captcha" => String::new(),
            w if w.starts_with("search ") => serde_json::from_str::<String>(&w["search ".len()..]).unwrap_or_default(),
            _ => continue,
        };
        if status == 429 && upstream.is_empty() {
            continue;
        }
        let mut throwaway = Session::new();
        let session = if matches!(what, "add" | "captcha") { &mut throwaway } else { &mut indexer_session };
        if let Some(p) = kept.take_pending() {
            session.keep_pending(p);
        }
        let query = Query { kind: SearchType::Search, q: (!q.is_empty()).then_some(q), ..Query::default() };
        let mut sent = 0usize;
        let run = if what == "captcha" { compiled.captcha(&config, session, clock) } else { compiled.search(&config, session, &query, clock) };
        let outcome = run_blocking(run, |req| send_as_recorded(&label, &upstream, &mut sent, &mut diffs, req));
        if what == "captcha" {
            // Prowlarr's answer: the image as base64 with its type, or `{}` for a page without one.
            let theirs = &answer["body"]["captchaRequest"];
            let ours = session.captcha().map(|c| json!({"type": "image", "contentType": c.content_type, "imageData": base64(&c.data)}));
            if outcome.is_err() || ours.as_ref().unwrap_or(&Value::Null) != theirs {
                diffs.push(format!("{label}: captcha: prowlarr {theirs} | dredgr {ours:?} ({:?})", outcome.as_ref().err()));
            }
        }
        if let Some(p) = session.take_pending() {
            kept.keep_pending(p);
        }
        // A login the site answered with an error status ends dredgr's search there; Prowlarr
        // asks the page again and fails then (`post-500`; EXPLAINED `login-error-status`).
        let stopped_at_login = matches!(&outcome, Err(SearchError::Login(LoginError::Status(_)))) && status != 200 && status != 201;
        // A 429 to a search request that went with a session ends dredgr's search there, failed;
        // Prowlarr logs in and asks again (P12, D-285; EXPLAINED `no-login-on-429`).
        let stopped_at_429 = matches!(&outcome, Err(SearchError::Status(429))) && sent > 0 && is_429_with_session(&upstream[sent - 1]);
        if sent < upstream.len() && !stopped_at_login && !stopped_at_429 {
            diffs.push(format!("{label}: Prowlarr sent {} request(s), dredgr {sent}", upstream.len()));
        }
        if what == "captcha" {
            continue;
        }
        // Outcomes. Prowlarr's add-time test also fails a search with no results; that rule is
        // the server's, so it is checked here, not in the engine.
        let prowlarr_ok = match what {
            "add" => status == 201,
            _ => status == 200,
        };
        // A login that met a captcha: Prowlarr's "Found captcha during automatic login" (only add
        // and test answers carry the reason; a failed search answers with the back-off).
        let their_captcha = answer["body"].as_str().is_some_and(|b| b.contains("Found captcha during automatic login"));
        let our_captcha = matches!(&outcome, Err(SearchError::Login(LoginError::Captcha)));
        if matches!(what, "add" | "test") && their_captcha != our_captcha {
            diffs.push(format!("{label}: stopped at a captcha: prowlarr {their_captcha}, dredgr {our_captcha} ({:?})", outcome.as_ref().err()));
        }
        let no_results_rule = matches!(what, "add" | "test") && answer["body"].as_str().is_some_and(|b| b.contains("no results were returned"));
        if what.starts_with("search ")
            && let Ok(o) = &outcome
        {
            link = o.releases.first().and_then(|r| r.download()).map(str::to_string);
        }
        match (&outcome, prowlarr_ok) {
            (Ok(o), true) => {
                let items = answer["items"].as_u64();
                if let Some(items) = items
                    && items as usize != o.releases.len()
                {
                    diffs.push(format!("{label}: Prowlarr {items} items, dredgr {}", o.releases.len()));
                }
            }
            (Ok(o), false) if no_results_rule && o.releases.is_empty() => {}
            (Ok(o), false) => diffs.push(format!("{label}: Prowlarr failed ({status} {}), dredgr found {} releases", short(&answer.to_string()), o.releases.len())),
            (Err(_), true) if stopped_at_429 => {}
            (Err(e), true) => diffs.push(format!("{label}: Prowlarr succeeded, dredgr failed: {e}")),
            (Err(_), false) => {}
        }
        // A login turned away by an `error` check: Prowlarr's add answer ends in the same message
        // (read from a page in the definition's encoding).
        if what == "add"
            && let Err(SearchError::Login(LoginError::Rejected(ours))) = &outcome
            && let Some(theirs) = prowlarr_login_message(answer)
            && theirs != *ours
        {
            diffs.push(format!("{label}: login message: prowlarr {theirs:?} | dredgr {ours:?}"));
        }
    }
    diffs
}

/// Whether a recorded upstream request carried a `Cookie` and was answered 429.
fn is_429_with_session(req: &Value) -> bool {
    req["status"].as_u64() == Some(429) && req["headers"].as_array().is_some_and(|h| h.iter().any(|kv| kv[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case("cookie"))))
}

/// A grab step: dredgr's engine fetches `link` with the indexer's session, answered as Prowlarr
/// was answered. Where Prowlarr gave up and dredgr logs in instead (`verify/EXPLAINED.toml`)
/// the replay stops at that login: the requests up to it and the decision are compared, the rest
/// has no recording. A grab Prowlarr answered from its back-off, unasked, is skipped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn replay_grab(label: &str, compiled: &CompiledDefinition, config: &Config, clock: Clock<'_>, session: &mut Session, link: Option<&str>, upstream: &[Value], answer: &Value, diffs: &mut Vec<String>) {
    if upstream.is_empty() && answer["status"] == 429 {
        return;
    }
    let Some(link) = link else {
        diffs.push(format!("{label}: no download link from dredgr's last search"));
        return;
    };
    let theirs = answer["torrent"] == true;
    // A download block (`verify/EXPLAINED.toml` `download-block-requests`): dredgr asks
    // for the link's page once and keeps a checked link's answer as the file, where Prowlarr asks
    // again; its requests must be Prowlarr's, in Prowlarr's order, with some left out.
    let subsequence = compiled.definition.download.is_some();
    let mut sent = 0usize;
    // Where dredgr logs in and Prowlarr gave up, the later steps go on from the session as
    // Prowlarr kept it (the login dredgr started cleared it).
    let as_before = session.clone();
    let mut run = compiled.grab(config, session, link, clock);
    let outcome = loop {
        if run.login_due() && !theirs {
            break None;
        }
        match run.step() {
            RunStep::Request(req) => {
                if subsequence {
                    let uri = req.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
                    // Prowlarr appends `before`'s query to a path holding a `?` with no `&`
                    // (`dl-beforeget-abs`; EXPLAINED `download-before-query`).
                    let theirs_uri = uri.replacen("/thanks&", "/thanks", 1);
                    let method = if req.method == Method::Post { "POST" } else { "GET" };
                    if let Some(j) = upstream[sent.min(upstream.len())..].iter().position(|p| (p["uri"] == uri.as_str() || p["uri"] == theirs_uri.as_str()) && p["method"] == method) {
                        sent += j;
                    }
                    let mut req = req;
                    if theirs_uri != uri && upstream.get(sent).is_some_and(|p| p["uri"] == theirs_uri.as_str()) {
                        req.url = req.url.replacen("/thanks&", "/thanks", 1);
                    }
                    let resp = send_as_recorded(label, upstream, &mut sent, diffs, &req);
                    run.feed(resp);
                    continue;
                }
                let resp = send_as_recorded(label, upstream, &mut sent, diffs, &req);
                run.feed(resp);
            }
            RunStep::Done(o) => break Some(o),
        }
    };
    if sent < upstream.len() && !subsequence {
        diffs.push(format!("{label}: Prowlarr sent {} request(s), dredgr {sent}", upstream.len()));
    }
    drop(run);
    let Some(outcome) = outcome else {
        *session = as_before;
        return;
    };
    // A magnet link: Prowlarr redirects the app to it (a download block's selector or
    // infohash).
    let their_magnet = answer["location"].as_str().filter(|l| l.starts_with("magnet:"));
    let our_magnet = match &outcome {
        Ok(o) => match &o.grabbed {
            Some(Grabbed::Magnet(m)) => Some(m.as_str()),
            _ => None,
        },
        Err(_) => None,
    };
    if their_magnet != our_magnet {
        diffs.push(format!("{label}: magnet: prowlarr {their_magnet:?} | dredgr {our_magnet:?}"));
    }
    let ours = matches!(&outcome, Ok(o) if matches!(&o.grabbed, Some(Grabbed::File(r)) if r.body.starts_with(b"d8:announce")));
    if ours != theirs {
        diffs.push(format!("{label}: Prowlarr {} the file, dredgr {}", if theirs { "got" } else { "did not get" }, if ours { "did".to_string() } else { format!("did not ({outcome:?})") }));
    }
}

/// Answer one of dredgr's requests with the answer the mock gave Prowlarr's request at the same
/// position, noting where the two requests differ (method, URI, body, cookies, referer,
/// definition headers).
fn send_as_recorded(label: &str, upstream: &[Value], sent: &mut usize, diffs: &mut Vec<String>, req: &Request) -> Response {
    let k = *sent;
    *sent += 1;
    let Some(p) = upstream.get(k) else {
        diffs.push(format!("{label}: dredgr sent request {} that Prowlarr did not: {:?} {}", k + 1, req.method, req.url));
        return Response { status: 599, headers: Vec::new(), body: Vec::new() };
    };
    let d_uri = req.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
    let d_method = if req.method == Method::Post { "POST" } else { "GET" };
    if p["uri"].as_str() != Some(d_uri.as_str()) || p["method"].as_str() != Some(d_method) {
        diffs.push(format!("{label}: request {}: prowlarr {} {} | dredgr {d_method} {d_uri}", k + 1, p["method"], p["uri"]));
    }
    if p["body"] != golden_body(&names_unescaped(req.body.as_deref().unwrap_or(""))) {
        diffs.push(format!("{label}: request {} body: prowlarr {:?} | dredgr {:?}", k + 1, p["body"], req.body));
    }
    let p_headers: Vec<(String, String)> = p["headers"]
        .as_array()
        .map(|h| h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_ascii_lowercase(), kv[1].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let d_headers: Vec<(String, String)> = req.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect();
    let mut names: Vec<&str> = p_headers.iter().chain(&d_headers).map(|(k, _)| k.as_str()).filter(|k| !TRANSPORT_HEADERS.contains(k)).collect();
    names.sort_unstable();
    names.dedup();
    for h in names {
        let pv: Vec<&str> = p_headers.iter().filter(|(k, _)| k == h).map(|(_, v)| v.as_str()).collect();
        let dv: Vec<&str> = d_headers.iter().filter(|(k, _)| k == h).map(|(_, v)| v.as_str()).collect();
        if pv != dv {
            diffs.push(format!("{label}: request {} header {h}: prowlarr {pv:?} | dredgr {dv:?}", k + 1));
        }
    }
    // The transport's part: a 5xx answer is retried, up to 3 attempts, before the
    // engine sees it. Prowlarr's recorded retries are consumed here.
    let mut p = p;
    let mut attempts = 1;
    while (500..600).contains(&p["status"].as_u64().unwrap_or(0))
        && attempts < 3
        && let Some(next) = upstream.get(*sent)
        && next["uri"] == p["uri"]
        && next["method"] == p["method"]
        && next["body"] == p["body"]
    {
        p = next;
        *sent += 1;
        attempts += 1;
    }
    let headers: Vec<(String, String)> = p["resp_headers"]
        .as_array()
        .map(|h| h.iter().filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    Response { status: p["status"].as_u64().unwrap_or(0) as u16, headers, body: golden_body_bytes(&p["resp_body"]) }
}

/// Standard base64 with padding, as Prowlarr writes a captcha image.
pub(crate) fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= chunk.len() { char::from(A[(n >> (18 - 6 * i)) as usize & 63]) } else { '=' });
        }
    }
    out
}

/// A login body of dredgr's as Prowlarr writes it, to compare the two: field names unescaped.
/// That is the one deliberate difference in login bodies (`verify/EXPLAINED.toml`), so
/// only the escapes it makes are undone: `%25`, `%26`, `%2B`, `%3D` and bytes from `%80` up, in
/// names; values stay as they are.
fn names_unescaped(body: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len());
    for (n, pair) in body.split('&').enumerate() {
        if n > 0 {
            out.push(b'&');
        }
        let (name, value) = match pair.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (pair, None),
        };
        let bytes = name.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let byte = (bytes[i] == b'%').then(|| name.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
            match byte {
                Some(b) if matches!(b, b'%' | b'&' | b'+' | b'=') || b >= 0x80 => {
                    out.push(b);
                    i += 3;
                }
                _ => {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
        }
        if let Some(v) = value {
            out.push(b'=');
            out.extend_from_slice(v.as_bytes());
        }
    }
    out
}

/// The message at the end of Prowlarr's answer to adding an indexer whose login failed
/// (`... for more details. Error: Wrong password`).
pub(crate) fn prowlarr_login_message(answer: &Value) -> Option<String> {
    let body: Value = serde_json::from_str(answer["body"].as_str()?).ok()?;
    let message = body[0]["errorMessage"].as_str()?;
    message.split_once(". Error: ").map(|(_, m)| m.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_as_prowlarr_writes_the_captcha() {
        assert_eq!(base64(CAP_GIF), "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==");
        assert_eq!([base64(b""), base64(b"f"), base64(b"fo"), base64(b"foo")], ["", "Zg==", "Zm8=", "Zm9v"]);
    }

    #[test]
    fn names_unescaped_undoes_only_the_declared_escapes() {
        assert_eq!(names_unescaped("a b%26c%2Bd%3De%2541=1%26&%EF%EE=%41&x%41=1&solo"), b"a b&c+d=e%41=1%26&\xEF\xEE=%41&x%41=1&solo");
    }

    /// Every scenario has a host of its own in `127.5.0.0/16`, recorded in its golden:
    /// scenarios run at once must not share Prowlarr's per-host spacing, and a scenario keeps its
    /// address whichever others run.
    #[test]
    fn every_scenario_has_its_own_host() {
        let urls = site_urls();
        assert_eq!(urls.len(), scenarios().len(), "two scenarios share a name");
        let hosts: std::collections::HashSet<&str> = urls.values().map(|u| u.split('/').nth(2).expect("host")).collect();
        assert_eq!(hosts.len(), urls.len(), "two scenarios share a host");
        assert!(hosts.iter().all(|h| h.starts_with("127.5.")), "{hosts:?}");
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/login"));
        for (name, url) in &urls {
            let g: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{name}.json"))).expect("golden")).expect("json");
            assert_eq!(g["url"].as_str(), Some(url.as_str()), "{name}: recorded at another address: `cargo xt login {name}`");
        }
    }

    /// Replays Prowlarr's recorded logins (`verify/golden/<version>/login/`) through the engine.
    #[test]
    fn recorded_logins_replay_without_differences() {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/login"));
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|_| panic!("{} is missing: run `cargo xtask login`", dir.display()));
        let mut all = Vec::new();
        let mut n = 0;
        for e in entries {
            let g: Value = serde_json::from_str(&std::fs::read_to_string(e.expect("entry").path()).expect("read")).expect("json");
            all.extend(replay(&g));
            n += 1;
        }
        assert!(n > 0);
        assert!(all.is_empty(), "{} difference(s) in {n} scenarios:\n{}", all.len(), all.join("\n"));
    }
}
