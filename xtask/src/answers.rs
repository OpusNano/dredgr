//! dredgr's own API answers, pinned. A fixed list of requests per area is played in order against
//! an in-process server whose clock is held still, with three local Generic Torznab sites behind
//! it (`compare_api`'s); each answer's status, content type and body, made stable, is kept as a
//! digest in `verify/answers/<area>.tsv` ([`crate::feeds::Answers`]). A changed answer is a
//! changed line; `cargo xt feeds` rewrites the lists and their diff is reviewed with the commit.
//! `DREDGR_SHOW_ANSWERS=1` prints the answers as kept.

#[cfg(test)]
mod replay {
    use std::sync::Arc;

    use dredgr_server::api::{self, Snapshot, State, System};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Bytes;

    use crate::feeds::Answers;

    /// Set (to anything) to print each answer as it is kept, to see what a changed line holds.
    const SHOW_VAR: &str = "DREDGR_SHOW_ANSWERS";

    /// The unix second the server's clock is held at.
    const NOW: i64 = 1_767_225_600;

    /// The requests, played in this order, one per line: `<area> <METHOD> <path>[ ua=<user
    /// agent>][ type=<content type>][ <body>]`. A `+` in the user agent sends a space; none is
    /// sent unless given. The content type of a `/dredgr/` request is `application/json` unless
    /// given (`type=` alone sends none). `{site}` in a path or body is the local sites' address;
    /// `{link}` in a path is the first download token (`?link=`) of the last answer holding one.
    /// Ids follow from the order: a fresh store numbers from 1, the default sync profile is 1.
    const REQUESTS: &[&str] = &[
        "settings GET /dredgr/v1/system/status",
        "settings GET /dredgr/v1/health",
        "settings GET /dredgr/v1/health/checks",
        "settings GET /dredgr/v1/settings",
        r#"settings PATCH /dredgr/v1/settings {"logLevel":"debug"}"#,
        r#"settings PATCH /dredgr/v1/settings {"noSuchSetting":1}"#,
        "settings GET /dredgr/v1/auth",
        r#"tags POST /dredgr/v1/tags {"label":"one"}"#,
        r#"tags POST /dredgr/v1/tags {"label":""}"#,
        r#"tags PUT /dredgr/v1/tags/1 {"label":"uno"}"#,
        "tags GET /dredgr/v1/tags",
        "tags GET /dredgr/v1/tags/9",
        "indexers GET /dredgr/v1/syncprofiles",
        r#"indexers POST /dredgr/v1/syncprofiles {"name":"Interactive","enableRss":false,"enableAutomaticSearch":false,"enableInteractiveSearch":true,"minimumSeeders":7}"#,
        r#"indexers POST /dredgr/v1/indexers {"name":"apiok","kind":"torznab","baseUrl":"{site}/site/apiok"}"#,
        r#"indexers POST /dredgr/v1/indexers {"name":"apifail","kind":"torznab","baseUrl":"{site}/site/apifail","tags":[1],"syncProfileId":2}"#,
        r#"indexers POST /dredgr/v1/indexers {"name":"nothing"}"#,
        "indexers GET /dredgr/v1/indexers",
        "indexers GET /dredgr/v1/indexers/2",
        "indexers GET /dredgr/v1/indexers/9",
        "indexers POST /dredgr/v1/indexers/1/test",
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"One","kind":"http","host":"127.0.0.1","port":9,"tags":[1]}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":"Two","kind":"gopher","host":"127.0.0.1","port":9}"#,
        r#"proxies PUT /dredgr/v1/proxies/1?forceSave=true {"name":"Uno","kind":"socks5","host":"127.0.0.1","port":9}"#,
        "proxies GET /dredgr/v1/proxies",
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"tv","kind":"sonarr","syncLevel":"disabled","baseUrl":"http://127.0.0.1:9","apiKey":"appkey","dredgrUrl":"http://127.0.0.1:9696"}"#,
        r#"apps POST /dredgr/v1/apps {"name":"bad","kind":"nosuchapp"}"#,
        "apps GET /dredgr/v1/apps",
        "apps GET /dredgr/v1/apps/1",
        "apps GET /dredgr/v1/sync/targets",
        r#"webhooks POST /dredgr/v1/webhooks?forceSave=true {"name":"grabs","url":"http://127.0.0.1:9/hook","onGrab":true}"#,
        r#"webhooks POST /dredgr/v1/webhooks {"name":"bad","url":"not a url"}"#,
        r#"webhooks PUT /dredgr/v1/webhooks/1?forceSave=true {"name":"all","url":"http://127.0.0.1:9/hook","method":"PUT"}"#,
        "webhooks GET /dredgr/v1/webhooks",
        "torznab GET /1/api?t=caps&apikey=k",
        "torznab GET /1/api?t=search&q=show&apikey=k",
        "torznab GET /1/api?t=search&apikey=k",
        "torznab GET /2/api?t=search&q=show&apikey=k",
        "torznab GET /1/api?t=tvsearch&season=one&apikey=k",
        "torznab GET /1/api?t=search&q=show",
        "torznab GET /9/api?t=caps&apikey=k",
        "history GET /dredgr/v1/history",
        "history GET /dredgr/v1/stats",
        "prowlarr GET /api/v1/system/status?apikey=k",
        "prowlarr GET /api/v1/indexer?apikey=k",
        "prowlarr GET /api/v1/indexerstatus?apikey=k",
        "prowlarr GET /api/v1/indexerstats?apikey=k",
        "prowlarr GET /api/v1/appprofile?apikey=k",
        "prowlarr GET /api/v1/health?apikey=k",
        "prowlarr GET /api/v1/search?query=show&apikey=k",
        "prowlarr GET /api/v1/indexer",
        "webhooks DELETE /dredgr/v1/webhooks/1",
        "apps DELETE /dredgr/v1/apps/1",
        "proxies DELETE /dredgr/v1/proxies/1",
        "indexers DELETE /dredgr/v1/indexers/2",
        "tags DELETE /dredgr/v1/tags/1",
        "indexers GET /dredgr/v1/indexers",
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"  probe two ","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"word","value":"w-SECRET"},{"name":"mode","value":"failfield"},{"name":"flag","value":"FALSE"}]}"#,
        "indexers GET /dredgr/v1/indexers/3",
        r#"indexers PUT /dredgr/v1/indexers/3?forceSave=true {"name":"probe 2","kind":"definition","definition":"dredgrprobejson","baseUrl":"http://127.0.0.1:18100/site/probejson/","settings":[{"name":"flag","value":"true"}]}"#,
        r#"indexers PUT /dredgr/v1/indexers/3?forceSave=true {"name":"probe 2","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"flag","value":"true"},{"name":"word","value":null}]}"#,
        r#"indexers PUT /dredgr/v1/indexers/3?forceSave=true {"name":"probe 2","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"flag","value":"true"},{"name":"word","value":""}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nz","kind":"newznab","baseUrl":"http://127.0.0.1:9/nz-a","generic":{"apiKey":"nzk3y-SECRET"},"requestTimeoutSeconds":15}"#,
        r#"indexers PUT /dredgr/v1/indexers/4?forceSave=true {"name":"nz","kind":"newznab","baseUrl":"http://127.0.0.1:9/nz-a","generic":{"additionalParameters":"&extended=1"}}"#,
        r#"indexers PUT /dredgr/v1/indexers/4?forceSave=true {"name":"nz","kind":"newznab","baseUrl":"http://127.0.0.1:9/nz-a","generic":{"apiKey":""}}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nzb planet","kind":"newznab","baseUrl":"https://api.nzbplanet.net","generic":{"apiKey":"pl4net-SECRET"}}"#,
        r#"indexers PUT /dredgr/v1/indexers/5?forceSave=true {"name":"nzb planet","kind":"newznab","baseUrl":"https://api.nzbplanet.net","generic":{}}"#,
        r#"indexers PUT /dredgr/v1/indexers/5?forceSave=true {"name":"nzb planet","kind":"newznab","baseUrl":"https://api.nzbplanet.net","generic":{"apiKey":""}}"#,
        "indexers DELETE /dredgr/v1/indexers/5",
        "indexers DELETE /dredgr/v1/indexers/3",
        "indexers GET /dredgr/v1/indexers/3",
        "indexers DELETE /dredgr/v1/indexers/3",
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"probe two","kind":"definition","definition":"dredgrprobejson"}"#,
        "torznab GET /3/api?t=caps&apikey=k",
        r#"tags POST /dredgr/v1/tags {"label":"held"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"patched","kind":"definition","definition":"dredgrprobejson","tags":[2],"settings":[{"name":"word","value":"w-SECRET"},{"name":"mode","value":"failfield"},{"name":"flag","value":"false"}]}"#,
        "indexers PATCH /dredgr/v1/indexers/7 {}",
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"settings":[{"name":"flag","value":"true"}],"priority":10}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"settings":[{"name":"word","value":null},{"name":"mode","value":"main"}]}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"priority":null,"tags":null}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"torrent":{"minimumSeeders":3}}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"torrent":{"seedRatio":1.5}}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"torrent":null,"name":"patched 2"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nz patch","kind":"newznab","baseUrl":"http://127.0.0.1:9/nz-b","generic":{"apiPath":"/nz/api","apiKey":"nzk3y-SECRET"},"requestTimeoutSeconds":15}"#,
        r#"indexers PATCH /dredgr/v1/indexers/8?forceSave=true {"generic":{"additionalParameters":"&extended=1"},"enable":false}"#,
        r#"indexers PATCH /dredgr/v1/indexers/8?forceSave=true {"generic":{"apiKey":""}}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"priorty":3}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"kind":"torznab"}"#,
        "indexers PATCH /dredgr/v1/indexers/7?forceSave=true [1]",
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"priority":0}"#,
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true {"settings":[{"name":"nope","value":"1"}]}"#,
        "indexers PATCH /dredgr/v1/indexers/99?forceSave=true {}",
        r#"indexers PATCH /dredgr/v1/indexers/8?forceSave=true {"name":"PATCHED 2"}"#,
        "indexers PATCH /dredgr/v1/indexers/7 type=text/plain {}",
        r#"indexers PATCH /dredgr/v1/indexers/7?forceSave=true type=application/merge-patch+json {"priority":7}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","enable":false,"priority":1,"torrent":{"minimumSeeders":0,"seedRatio":2.5,"seedTimeMinutes":60,"packSeedTimeMinutes":2147483647,"preferMagnetUrl":true},"queryLimit":3,"grabLimit":2147483647,"limitsUnit":"hour","redirect":true,"vipExpiration":"2027-02-28"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","vipExpiration":""}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","priority":0}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","priority":51}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","torrent":{"seedRatio":0}}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","torrent":{"seedRatio":-2}}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","torrent":{"seedTimeMinutes":0}}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","torrent":{"packSeedTimeMinutes":2147483648}}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","torrent":{"minimumSeeders":2147483648}}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","queryLimit":0}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","grabLimit":0}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","grabLimit":2147483648}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","vipExpiration":"2027-02-29"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","vipExpiration":" 2027-02-28"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","vipExpiration":"2027-02-28T00:00:00Z"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","vipExpiration":"02/28/2027"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","torrent":{"seeds":1}}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","limitsUnit":"week"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","queryLimit":-1}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nz opts","kind":"newznab","baseUrl":"http://127.0.0.1:9/nz/","torrent":{"preferMagnetUrl":false}}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nz off","kind":"newznab","baseUrl":"http://127.0.0.1:9/nz/","redirect":false}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"def redirect","kind":"definition","definition":"dredgrprobejson","redirect":true}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nz seeded","kind":"newznab","baseUrl":"http://127.0.0.1:9/nz/","torrent":{"seedRatio":1}}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nzbindex opts","kind":"native","definition":"nzbindex","baseUrl":"http://127.0.0.1:9/","torrent":{"seedRatio":1}}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"nzbindex opts","kind":"native","definition":"nzbindex","baseUrl":"http://127.0.0.1:9/"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseURL":"http://x/"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","definition":"dredgrprobejson"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"cardigann"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"nothing"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":" ","kind":"definition","definition":"dredgrprobejson"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"a\u0007b","kind":"definition","definition":"dredgrprobejson"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"nosuch","value":"1"}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"mode","value":"main"},{"name":"mode","value":"main"}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"flag","value":"yes"}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"mode","value":"Main"}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"mode","value":""}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseUrl":"ftp://127.0.0.1/"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseUrl":"http://user:pw@127.0.0.1/"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseUrl":"http://127.0.0.1/?a=1"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseUrl":"http:///path"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseUrl":"http://127.0.0.1:99999999/"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseUrl":"http://a b/"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","baseUrl":"127.0.0.1"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","requestTimeoutSeconds":0}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","requestTimeoutSeconds":86401}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"definition","definition":"dredgrprobejson","generic":{}}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"torznab"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"torznab","baseUrl":"http://x/","definition":"dredgrprobejson"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"torznab","baseUrl":"http://x/","settings":[{"name":"a","value":"b"}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"torznab","baseUrl":"http://x/","generic":{"apiPath":"api"}}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"newznab","baseUrl":"http://x/","generic":{"apiPath":"/api?t=x"}}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"newznab","baseUrl":"https://API.DogNZB.CR"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"new","kind":"newznab","baseUrl":"https://api.nzb.life","generic":{"apiKey":""}}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"newznab","baseUrl":"http://127.0.0.1:9/opts/"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name": "#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true type=application/x-www-form-urlencoded {"name":"new","kind":"definition","definition":"dredgrprobejson"}"#,
        "indexers POST /dredgr/v1/indexers?forceSave=true type=",
        "indexers GET /dredgr/v1/indexers",
        r#"indexers POST /dredgr/v1/indexers?forceSave=true type=application/json;charset=utf-8 {"name":"utf-8","kind":"definition","definition":"dredgrprobejson"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true type=application/vnd.dredgr+json {"name":"vnd","kind":"definition","definition":"dredgrprobejson"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true type=Application/JSON {"name":"upper","kind":"definition","definition":"dredgrprobejson"}"#,
        "indexers GET /dredgr/v1/syncprofiles",
        r#"indexers POST /dredgr/v1/syncprofiles {"name":"Seeded","minimumSeeders":20}"#,
        r#"indexers POST /dredgr/v1/syncprofiles {"name":"STANDARD"}"#,
        r#"indexers POST /dredgr/v1/syncprofiles {"name":""}"#,
        r#"indexers POST /dredgr/v1/syncprofiles {"name":"x","minimumSeeders":-1}"#,
        r#"indexers PUT /dredgr/v1/syncprofiles/9 {"name":"Standard"}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","syncProfileId":99}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","syncProfileId":3}"#,
        "indexers GET /dredgr/v1/syncprofiles/3",
        "prowlarr GET /api/v1/appprofile?apikey=k",
        "prowlarr GET /api/v1/indexer?apikey=k",
        "prowlarr GET /api/v1/appprofile/3?apikey=k",
        "prowlarr GET /api/v1/appprofile/9?apikey=k",
        "prowlarr GET /api/v1/appprofile/-1?apikey=k",
        "prowlarr GET /api/v1/appprofile/x?apikey=k",
        "prowlarr GET /api/v1/appprofile",
        "prowlarr PUT /api/v1/appprofile/3?apikey=k",
        "indexers DELETE /dredgr/v1/syncprofiles/3",
        "indexers DELETE /dredgr/v1/syncprofiles/1",
        r#"indexers PUT /dredgr/v1/syncprofiles/1 {"name":"Everything","minimumSeeders":2}"#,
        r#"indexers PUT /dredgr/v1/indexers/9?forceSave=true {"name":"opts","kind":"torznab","baseUrl":"http://127.0.0.1:9/opts/","syncProfileId":null}"#,
        "indexers DELETE /dredgr/v1/syncprofiles/3",
        "indexers GET /dredgr/v1/syncprofiles/3",
        r#"indexers POST /dredgr/v1/syncprofiles {"name":"after"}"#,
        "apps GET /dredgr/v1/apps",
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"Sonarr","kind":"sonarr","syncLevel":"disabled","baseUrl":"http://127.0.0.1:9","apiKey":"sonarr-SECRET"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"unheld"}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"  Sonarr anime ","kind":"sonarr","apiKey":" anime-SECRET "}"#,
        r#"apps POST /dredgr/v1/apps {"name":"Radarr","kind":"radarr","syncLevel":"disabled","apiKey":"r-SECRET","baseUrl":"https://radarr.lan/radarr/","dredgrUrl":"http://dredgr.lan:9696/","syncCategories":[2040,2000,2040],"rejectBlocklistedTorrentHashes":true,"tags":[3,2]}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"radarr","apiKey":"k","animeSyncCategories":[5070]}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"radarr","apiKey":"k","animeStandardFormatSearch":false}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"radarr"}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"radarr","apiKey":"  "}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"radarr","apiKey":"k","baseUrl":"radarr:7878"}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"radarr","apiKey":"k","dredgrUrl":"http://u:p@dredgr/"}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"radarr","apiKey":"k","tags":[2,99]}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":" ","kind":"radarr","apiKey":"k"}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"x","kind":"readarr","apiKey":"k"}"#,
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"SONARR","kind":"radarr","apiKey":"k"}"#,
        r#"apps PUT /dredgr/v1/apps/4 {"name":"Radarr 4K","kind":"radarr","syncLevel":"disabled"}"#,
        r#"apps PUT /dredgr/v1/apps/4 {"name":"Radarr 4K","kind":"sonarr"}"#,
        r#"apps PUT /dredgr/v1/apps/4?forceSave=true {"name":"sonarr anime","kind":"radarr"}"#,
        r#"apps PUT /dredgr/v1/apps/9 {"name":"Sonarr","kind":"radarr"}"#,
        r#"apps PUT /dredgr/v1/apps/4?forceSave=true {"name":"Radarr 4K","kind":"radarr","apiKey":"new-SECRET","tags":[3]}"#,
        "tags GET /dredgr/v1/tags/3",
        "tags DELETE /dredgr/v1/tags/3",
        "apps GET /dredgr/v1/apps/9",
        "apps GET /dredgr/v1/apps/x",
        "apps GET /dredgr/v1/apps/+1",
        "apps GET /dredgr/v1/apps/-1",
        "apps DELETE /dredgr/v1/apps/4",
        "apps DELETE /dredgr/v1/apps/4",
        "tags DELETE /dredgr/v1/tags/3",
        r#"apps POST /dredgr/v1/apps?forceSave=true {"name":"after","kind":"radarr","apiKey":"k"}"#,
        r#"apps PUT /dredgr/v1/apps/2 {"name":"Sonarr","kind":"sonarr","baseUrl":"http://127.0.0.1:9"}"#,
        r#"apps PUT /dredgr/v1/apps/2?forceSave=maybe {"name":"Sonarr","kind":"sonarr","baseUrl":"http://127.0.0.1:9"}"#,
        "apps GET /dredgr/v1/apps/2",
        r#"apps PUT /dredgr/v1/apps/2?FORCESAVE=True {"name":"Sonarr","kind":"sonarr","baseUrl":"http://127.0.0.1:9"}"#,
        "apps POST /dredgr/v1/apps/2/test",
        "apps POST /dredgr/v1/apps/2/sync",
        "apps POST /dredgr/v1/apps/9/test",
        "apps POST /dredgr/v1/apps/9/sync",
        "indexers GET /dredgr/v1/definitions/torrentrss",
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"feed","kind":"native","definition":"torrentrss","settings":[]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"feed","kind":"native","definition":"torrentrss","baseUrl":"http://feed.test/ feed.rss","settings":[]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"feed","kind":"native","definition":"torrentrss","baseUrl":"http://feed.test/rss","settings":[{"name":"cookie","value":"garbage"}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"feed","kind":"native","definition":"torrentrss","baseUrl":"http://feed.test/rss","settings":[{"name":"defaultReleaseSize","value":"lots"}]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"feed","kind":"native","definition":"torrentrss","baseUrl":"http://feed.test/rss.php?passkey=abc&cat=1,2","settings":[{"name":"cookie","value":"uid=1; pass=x"},{"name":"defaultReleaseSize","value":"512"}]}"#,
        r#"tags POST /dredgr/v1/tags {"label":"Movies"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"movies"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"MOVIES"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"tv shows"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"a_b"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"a.b"}"#,
        r#"tags POST /dredgr/v1/tags {"label":" padded "}"#,
        r#"tags POST /dredgr/v1/tags {"label":"ünïcode"}"#,
        r#"tags POST /dredgr/v1/tags {"id":77,"label":"given-id"}"#,
        r#"tags PUT /dredgr/v1/tags/4 {"label":"Held"}"#,
        r#"tags PUT /dredgr/v1/tags/4 {"label":"bad label"}"#,
        r#"tags PUT /dredgr/v1/tags/99 {"label":"x"}"#,
        r#"tags PUT /dredgr/v1/tags/4 {"label":"Films"}"#,
        "tags GET /dredgr/v1/tags/99",
        "tags GET /dredgr/v1/tags/x",
        "tags GET /dredgr/v1/tags/+3",
        "tags GET /dredgr/v1/tags/-1",
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"tagged","kind":"torznab","baseUrl":"http://127.0.0.1:9/tagged/","tags":[4,99]}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"tagged","kind":"torznab","baseUrl":"http://127.0.0.1:9/tagged/","tags":[4,2,4]}"#,
        "tags GET /dredgr/v1/tags/4",
        "tags DELETE /dredgr/v1/tags/4",
        r#"indexers PUT /dredgr/v1/indexers/17?forceSave=true {"name":"tagged","kind":"torznab","baseUrl":"http://127.0.0.1:9/tagged/","tags":[2]}"#,
        "tags GET /dredgr/v1/tags",
        "tags DELETE /dredgr/v1/tags/4",
        "tags DELETE /dredgr/v1/tags/4",
        r#"indexers PUT /dredgr/v1/indexers/17?forceSave=true {"name":"tagged","kind":"torznab","baseUrl":"http://127.0.0.1:9/tagged/","tags":null}"#,
        r#"indexers PUT /dredgr/v1/indexers/17?forceSave=true {"name":"tagged","kind":"torznab","baseUrl":"http://127.0.0.1:9/tagged/","tags":[2]}"#,
        "indexers DELETE /dredgr/v1/indexers/17",
        "tags GET /dredgr/v1/tags/2",
        r#"tags POST /dredgr/v1/tags {"label":"after"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"pa"}"#,
        r#"tags POST /dredgr/v1/tags {"label":"pb"}"#,
        r#"indexers POST /dredgr/v1/indexers?forceSave=true {"name":"ptz","kind":"torznab","baseUrl":"http://127.0.0.1:9/","tags":[6]}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"One","kind":"http","host":"127.0.0.3","port":9,"username":"pu","password":"pp-SECRET","tags":[7]}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"Two","kind":"socks5","host":"127.0.0.3","port":9,"tags":[6]}"#,
        r#"proxies PUT /dredgr/v1/proxies/2?forceSave=true {"name":"One","kind":"http","host":"127.0.0.3","port":9,"username":"pu","tags":[6,7]}"#,
        "proxies GET /dredgr/v1/proxies/3",
        "proxies GET /dredgr/v1/proxies",
        "tags DELETE /dredgr/v1/tags/6",
        "tags GET /dredgr/v1/tags/6",
        r#"proxies POST /dredgr/v1/proxies {"name":"x","kind":"socks4","host":"127.0.0.3","port":1,"password":"p"}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":"x","kind":"socks5","host":"127.0.0.3","port":1,"username":"u"}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":"x","kind":"http","host":"http://proxy","port":1}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":"x","kind":"http","host":"proxy","port":0}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":"x","kind":"http","host":"proxy","port":1,"tags":[99]}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":" ","kind":"http","host":"proxy","port":1}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":"TWO","kind":"http","host":"proxy","port":1}"#,
        r#"proxies POST /dredgr/v1/proxies {"name":"alone","kind":"http","host":"127.0.0.3","port":9}"#,
        "proxies POST /dredgr/v1/proxies/99/test",
        "proxies DELETE /dredgr/v1/proxies/2",
        "proxies DELETE /dredgr/v1/proxies/3",
        "proxies GET /dredgr/v1/proxies/3",
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"Three","kind":"http","host":"proxy.example","port":8080}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"fs","kind":"flaresolverr","url":"http://127.0.0.1:9/","tags":[6]}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"web","kind":"http","host":"127.0.0.3","port":3128,"tags":[6]}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"web2","kind":"socks5","host":"127.0.0.4","port":1080,"tags":[6]}"#,
        r#"proxies PUT /dredgr/v1/proxies/5?forceSave=true {"name":"fs","kind":"flaresolverr","url":"http://127.0.0.1:9/","timeoutSeconds":5,"tags":[7]}"#,
        r#"proxies PUT /dredgr/v1/proxies/6?forceSave=true {"name":"web","kind":"flaresolverr","url":"http://127.0.0.1:9/","tags":[6]}"#,
        r#"proxies PUT /dredgr/v1/proxies/5?forceSave=true {"name":"fs","kind":"flaresolverr","url":"http://127.0.0.1:9/","timeoutSeconds":5,"tags":[6]}"#,
        "proxies GET /dredgr/v1/proxies",
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"flaresolverr","url":"http://127.0.0.1:9/","host":"h","port":1}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"flaresolverr","url":"http://127.0.0.1:9/","username":"u"}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"flaresolverr"}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"flaresolverr","url":"localhost:8191"}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"flaresolverr","url":"http://127.0.0.1:9/","timeoutSeconds":0}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"flaresolverr","url":"http://127.0.0.1:9/","timeoutSeconds":601}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"http","host":"h","port":1,"url":"http://127.0.0.1:9/"}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"http","host":"h","port":1,"timeoutSeconds":60}"#,
        r#"proxies POST /dredgr/v1/proxies?forceSave=true {"name":"x","kind":"http","host":"h"}"#,
        "proxies DELETE /dredgr/v1/proxies/7",
        "proxies DELETE /dredgr/v1/proxies/6",
        "proxies DELETE /dredgr/v1/proxies/5",
        "proxies DELETE /dredgr/v1/proxies/4",
        r#"tags POST /dredgr/v1/tags {"label":"hooktag"}"#,
        r#"webhooks POST /dredgr/v1/webhooks?forceSave=true {"name":"All","url":"http://127.0.0.1:9/hook","onGrab":true,"tags":[8]}"#,
        r#"webhooks POST /dredgr/v1/webhooks?forceSave=true {"name":"x","url":"http://u:p@h/"}"#,
        r#"webhooks POST /dredgr/v1/webhooks?forceSave=true {"name":"x","url":"ftp://h/"}"#,
        r#"webhooks POST /dredgr/v1/webhooks?forceSave=true {"name":"all","url":"http://127.0.0.1:9/"}"#,
        r#"webhooks POST /dredgr/v1/webhooks?forceSave=true {"name":"x","url":"http://127.0.0.1:9/x","onGrab":true,"tags":[99]}"#,
        r#"webhooks POST /dredgr/v1/webhooks {"name":"down","url":"http://127.0.0.1:9/down"}"#,
        "tags GET /dredgr/v1/tags/8",
        "tags DELETE /dredgr/v1/tags/8",
        r#"webhooks PUT /dredgr/v1/webhooks/2?forceSave=true {"name":"All","url":"http://127.0.0.1:9/hook"}"#,
        "tags GET /dredgr/v1/tags/8",
        "webhooks DELETE /dredgr/v1/webhooks/2",
        "webhooks DELETE /dredgr/v1/webhooks/2",
        "webhooks GET /dredgr/v1/webhooks",
        r#"settings PATCH /dredgr/v1/settings {"deadlineSeconds":30,"listen":"0.0.0.0:9697","urlBase":"dredgr/","historyDays":0,"backupFolder":"elsewhere","backupIntervalDays":1}"#,
        r#"settings PATCH /dredgr/v1/settings {"deadlineSeconds":0}"#,
        r#"settings PATCH /dredgr/v1/settings {"deadlineSeconds":50,"listen":"nowhere"}"#,
        r#"settings PATCH /dredgr/v1/settings {"deadlineSeconds":50,"urlBase":"/a b"}"#,
        r#"settings PATCH /dredgr/v1/settings {"deadlineSeconds":50,"definitionsUrl":"ftp://a/p.zip"}"#,
        r#"settings PATCH /dredgr/v1/settings {"deadlineSeconds":50,"historyDays":36501}"#,
        r#"settings PATCH /dredgr/v1/settings {"deadlineSeconds":-1}"#,
        r#"settings PATCH /dredgr/v1/settings {"deadline":50}"#,
        r#"settings PATCH /dredgr/v1/settings {"apiKey":"new"}"#,
        r#"settings PATCH /dredgr/v1/settings {"logLevel":"trace"}"#,
        "settings PATCH /dredgr/v1/settings {}",
        r#"settings PATCH /dredgr/v1/settings {"definitionsUrl":""}"#,
        "settings DELETE /dredgr/v1/settings/definitionsUrl",
        "settings DELETE /dredgr/v1/settings/deadlineSeconds",
        "settings DELETE /dredgr/v1/settings/deadline_s",
        r#"settings PATCH /dredgr/v1/settings {"certificateValidation":"disabledForLocalAddresses"}"#,
        r#"settings PATCH /dredgr/v1/settings {"globalProxy":{"kind":"socks5","host":"[::1]","port":1080,"username":"gu","password":"gp/9","bypass":[" *.example.org ","192.168.1.*"]}}"#,
        r#"settings PATCH /dredgr/v1/settings {"globalProxy":{"kind":"socks5","host":"::1","port":1081,"username":"gu","bypassLocal":false}}"#,
        r#"settings PATCH /dredgr/v1/settings {"globalProxy":{"kind":"socks5","host":"p","port":1080,"username":"u","password":""}}"#,
        r#"settings PATCH /dredgr/v1/settings {"globalProxy":{"kind":"http","host":"p","port":0}}"#,
        r#"settings PATCH /dredgr/v1/settings {"globalProxy":{"kind":"http","host":"p","port":1,"bypass":["http://x/"]}}"#,
        r#"settings PATCH /dredgr/v1/settings {"globalProxy":{"kind":"ftp","host":"p","port":1}}"#,
        "settings GET /dredgr/v1/settings",
        r#"settings PATCH /dredgr/v1/settings {"globalProxy":{"kind":"http","host":"proxy.lan","port":3128}}"#,
        "settings DELETE /dredgr/v1/settings/globalProxy",
        "settings DELETE /dredgr/v1/settings/certificateValidation",
        "settings DELETE /dredgr/v1/settings/historyDays",
        "settings DELETE /dredgr/v1/settings/listen",
        "settings DELETE /dredgr/v1/settings/urlBase",
        "settings DELETE /dredgr/v1/settings/backupFolder",
        "settings DELETE /dredgr/v1/settings/backupIntervalDays",
        "settings GET /dredgr/v1/settings",
        "history GET /dredgr/v1/logs",
        "history GET /dredgr/v1/logs?level=warn",
        "history GET /dredgr/v1/logs?level=verbose",
        "history GET /dredgr/v1/logs?limit=0",
        "history GET /dredgr/v1/logs?limit=1001",
        "history GET /dredgr/v1/logs?limit=x",
        "history GET /dredgr/v1/logs?before=12",
        "history GET /dredgr/v1/logs?before=",
        "history GET /dredgr/v1/logs?level=trace",
        r#"prowlarr POST /dredgr/v1/indexers?forceSave=true {"name":"Cardi B","kind":"definition","definition":"dredgrprobejson","settings":[{"name":"word","value":"w0rd-SECRET"},{"name":"mode","value":"failfield"},{"name":"flag","value":"false"}],"requestTimeoutSeconds":30,"tags":[2]}"#,
        r#"prowlarr POST /dredgr/v1/indexers?forceSave=true {"name":"form login","kind":"definition","definition":"dredgrloginform","baseUrl":"http://127.0.0.1:9/","settings":[{"name":"username","value":"alice.b"},{"name":"password","value":"s3cr3t-SECRET"}]}"#,
        "prowlarr GET /api/v1/indexer?apikey=k",
        "prowlarr POST /api/v1/indexer/testall?apikey=k",
        "prowlarr GET /api/v1/indexerstatus?apikey=k",
        "prowlarr GET /api/v1/indexerstats?indexers=4,%201,&apikey=k",
        "prowlarr GET /api/v1/indexerstats?tags=x&apikey=k",
        "prowlarr GET /api/v1/indexerstats?protocols=Usenet&apikey=k",
        r#"history POST /dredgr/v1/indexers?forceSave=true {"name":"hist","kind":"torznab","baseUrl":"{site}/site/hist","generic":{"apiKey":"site-KEY-123"}}"#,
        r#"torznab POST /dredgr/v1/indexers?forceSave=true {"name":"usenet","kind":"newznab","baseUrl":"{site}/site/nz"}"#,
        r#"torznab POST /dredgr/v1/indexers?forceSave=true {"name":"redirect","kind":"torznab","baseUrl":"{site}/site/apiok","redirect":true,"grabLimit":1}"#,
        "torznab GET /21/api?t=tvsearch&season=one&tvdbid=x1&tmdbid=12&apikey=k",
        "torznab GET /21/api?t=movie&tmdbid=12x&apikey=k",
        "torznab GET /21/api?t=caps&apikey=k ua=Sonarr/4",
        "torznab GET /21/api?t=tvsearch&q=found&season=1&ep=2&cat=5000&apikey=k ua=Sonarr/4.0.9.2244+(ubuntu+24.04)",
        "torznab GET /api/v1/indexer/21/newznab?t=search&cat=5000&apikey=k ua=Radarr/5.2",
        "torznab GET /21/download?link={link}&file=Release+1 ua=Sonarr/4",
        "torznab GET /21/download?link=nothing&file=x",
        "history GET /dredgr/v1/search?query=found%20again&indexerIds=21 ua=curl/8.5.0",
        "torznab GET /21/api?t=search&q=fail&apikey=k",
        "torznab GET /21/api?t=search&q=found&apikey=k",
        "history GET /dredgr/v1/history?indexerIds=21",
        "history GET /dredgr/v1/history?indexerIds=21&events=grab,rss",
        "history GET /dredgr/v1/history?indexerIds=21&successful=false",
        "history GET /dredgr/v1/history?indexerIds=21&source=Radarr",
        "history GET /dredgr/v1/history?indexerIds=21&source=curl,Radarr",
        "history GET /dredgr/v1/history?indexerIds=21&source=radarr",
        "history GET /dredgr/v1/history?indexerIds=21&source=",
        "history GET /dredgr/v1/history?indexerIds=21&limit=3",
        "history GET /dredgr/v1/history?indexerIds=21&limit=3&before=6",
        "history GET /dredgr/v1/history?indexerIds=21&limit=3&after=5",
        "history GET /dredgr/v1/history?indexerIds=21&limit=2&after=4",
        "history GET /dredgr/v1/history?indexerIds=21&limit=3&before=6&source=Sonarr",
        "history GET /dredgr/v1/history?events=search",
        "history GET /dredgr/v1/history?limit=0",
        "history GET /dredgr/v1/history?limit=1001",
        "history GET /dredgr/v1/history?before=x",
        "history GET /dredgr/v1/history?after=x",
        "history GET /dredgr/v1/history?before=9&after=1",
        "history GET /dredgr/v1/history?successful=yes",
        "history GET /dredgr/v1/history?indexerIds=a",
        "history GET /dredgr/v1/stats?indexerIds=21",
        "history GET /dredgr/v1/stats?since=1970-01-01T00:00:00Z&until=1970-01-02T00:00:00%2B01:00",
        "history GET /dredgr/v1/stats?since=yesterday",
        "history GET /dredgr/v1/stats?until=2026-11-18",
        "history GET /dredgr/v1/stats?since=2100-01-01T00:00:00Z",
        "history GET /dredgr/v1/stats?indexerIds=x",
        "torznab GET /22/api?t=search&q=x&apikey=k",
        "torznab GET /22/download?link={link}&file=x",
        "torznab GET /23/api?t=search&q=x&apikey=k",
        "torznab GET /23/download?link={link}&file=x",
        "torznab GET /23/download?link={link}&file=x",
        r#"torznab POST /dredgr/v1/indexers?forceSave=true {"name":"aged","kind":"torznab","baseUrl":"{site}/site/aged"}"#,
        "torznab GET /24/api?t=search&q=x&apikey=k",
        "torznab GET /24/api?t=search&q=x&maxage=1&apikey=k",
        "torznab GET /24/api?t=search&q=x&maxage=2&apikey=k",
        "torznab GET /24/api?t=search&q=x&maxage=0&apikey=k",
    ];

    /// The log files the server reads `/logs` from: the older one, then the one written now.
    const LOG_OLDER: &str =
        "2026-11-18T12:34:56.789Z INFO  started\n2026-11-18T12:34:57.000Z WARN  a search failed:\n  the site said no\n";
    const LOG_NEWER: &str = "2026-11-18T12:35:00.001Z DEBUG GET /x\n2026-11-18T12:35:01.000Z ERROR the store\n";

    /// The JSON keys whose values differ from run to run or from machine to machine: the
    /// version, build and host, wall-clock times the held clock does not drive, and durations.
    const MASKED: &[&str] = &[
        "version",
        "os",
        "arch",
        "startTime",
        "uptimeSeconds",
        "buildTime",
        "isDebug",
        "isProduction",
        "startupPath",
        "osName",
        "osVersion",
        "runtimeVersion",
        "databaseVersion",
        "elapsedMs",
        "averageMs",
        "p95Ms",
        "averageResponseTime",
        "averageGrabResponseTime",
    ];

    /// `text` with the value of each [`MASKED`] key that is not null written as `"[masked]"`.
    fn masked(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find("\":") {
            let key_start = rest[..at].rfind('"').map_or(at, |q| q + 1);
            let (head, tail) = rest.split_at(at + 2);
            out.push_str(head);
            rest = tail;
            if !MASKED.contains(&&head[key_start..at]) || rest.starts_with("null") {
                continue;
            }
            let end = if let Some(string) = rest.strip_prefix('"') {
                let mut escaped = false;
                1 + string
                    .char_indices()
                    .find(|&(_, c)| {
                        let closes = c == '"' && !escaped;
                        escaped = c == '\\' && !escaped;
                        closes
                    })
                    .map_or(string.len(), |(i, _)| i + 1)
            } else {
                rest.find([',', '}', ']']).unwrap_or(rest.len())
            };
            out.push_str("\"[masked]\"");
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }

    /// The answer with what differs from run to run replaced: the sites' address (also inside
    /// the sealed download links of indexers 1 and 2, opened), the data folder, the checkout's
    /// folder (where the definitions are read) and the [`MASKED`] values.
    fn stable(body: &[u8], site: &str, data: &str, root: &str, key: &dredgr_server::links::LinkKey) -> Vec<u8> {
        let open = |text: String, id| crate::compare_native::replay::stable_body(&text, key, id, site, "{site}");
        let text = open(open(String::from_utf8_lossy(body).into_owned(), 1), 2);
        masked(&text.replace(site, "{site}").replace(data, "{data}").replace(root, "{root}")).into_bytes()
    }

    #[test]
    fn masking_keeps_nulls_and_other_keys() {
        let text = r#"{"version":"1.2\"3","os":null,"averageMs":12,"name":"version","p95Ms":4}"#;
        assert_eq!(
            masked(text),
            r#"{"version":"[masked]","os":null,"averageMs":"[masked]","name":"version","p95Ms":"[masked]"}"#
        );
    }

    #[tokio::test]
    async fn own_api_answers_match_the_lists() {
        let dir = std::env::temp_dir().join(format!("dredgr-answers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dredgr_server::store::Store::open(&dir).expect("store");
        let logs = dredgr_server::log::dir(&dir);
        std::fs::create_dir_all(&logs).expect("logs folder");
        std::fs::write(logs.join("dredgr.1.txt"), LOG_OLDER).expect("older log");
        std::fs::write(logs.join("dredgr.txt"), LOG_NEWER).expect("newer log");
        let root = crate::rig::root();
        let system = System {
            started: std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW as u64),
            app_status: std::sync::Mutex::new(dredgr_server::sync::status::Apps::new(NOW)),
            catalogue: Arc::new(dredgr_server::catalogue::Catalogue::new(vec![root.join("rig/defs")])),
            store: Some(store.clone()),
            saver: Some(dredgr_server::store::Saver::new(store.clone())),
            data_dir: dir.clone(),
            limits: dredgr_server::transport::Limits { spacing: std::time::Duration::ZERO, ..Default::default() },
            ..System::default()
        };
        system.clock.set(NOW);
        let state = Arc::new(State {
            api_key: "k".into(),
            url_base: String::new(),
            deadline: std::time::Duration::from_secs(5).into(),
            config: dredgr_server::store::Current::new(Snapshot { indexers: Default::default() }),
            hosts: Default::default(),
            zone: dredgr_server::tz::LocalZone::utc(),
            links: dredgr_server::links::LinkKey::from_bytes([7; dredgr_server::links::KEY_LEN]),
            system,
        });
        let site = format!("http://{}", crate::compare_api::replay::serve_sites().await);
        let mut lists: std::collections::BTreeMap<&str, Answers> = Default::default();
        let mut link = String::new();
        for (n, line) in REQUESTS.iter().enumerate() {
            let mut parts = line.splitn(4, ' ');
            let (area, method, path, rest) = (
                parts.next().expect("area"),
                parts.next().expect("method"),
                parts.next().expect("path").replace("{site}", &site).replace("{link}", &link),
                parts.next().unwrap_or(""),
            );
            let (agent, rest) = match rest.strip_prefix("ua=") {
                Some(given) => given.split_once(' ').unwrap_or((given, "")),
                None => ("", rest),
            };
            let (content_type, body) = match rest.strip_prefix("type=") {
                Some(typed) => typed.split_once(' ').unwrap_or((typed, "")),
                None => ("application/json", rest),
            };
            let mut req = hyper::Request::builder().method(method).uri(&path).header("host", "localhost:9696");
            if !agent.is_empty() {
                req = req.header("user-agent", agent.replace('+', " "));
            }
            if path.starts_with("/dredgr/") {
                req = req.header("X-Api-Key", "k");
                if !content_type.is_empty() {
                    req = req.header("content-type", content_type);
                }
            }
            let body = Bytes::from(body.replace("{site}", &site));
            let answer = api::handle(Arc::clone(&state), req.body(Full::new(body)).expect("request")).await;
            // A change to apps or indexers syncs the apps in a task of its own: the next answer
            // may show its outcome only once it has ended.
            let start = std::time::Instant::now();
            while dredgr_server::sync::run::pending(&state) {
                assert!(start.elapsed() < std::time::Duration::from_secs(30), "the apps' sync did not end");
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            let status = answer.status().as_u16();
            let ct = answer.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let mut body =
                answer.headers().get("location").map_or(Vec::new(), |l| [b"location: ", l.as_bytes(), b"\n"].concat());
            body.extend_from_slice(&answer.into_body().collect().await.expect("body").to_bytes());
            if let Some(token) = String::from_utf8_lossy(&body).split("?link=").nth(1) {
                link = token.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
            }
            let bytes = stable(&body, &site, &dir.to_string_lossy(), &root.to_string_lossy(), &state.links);
            if std::env::var_os(SHOW_VAR).is_some() {
                eprintln!("== {n:02} {method} {path} {status} {ct}\n{}", String::from_utf8_lossy(&bytes));
            }
            let list = lists.entry(area).or_insert_with(|| Answers::api(area));
            list.add(&format!("{n:02} {method} {path}"), status, &ct, &bytes);
        }
        let _ = std::fs::remove_dir_all(&dir);
        let differences: Vec<String> = lists.into_values().flat_map(|l| l.check(true)).collect();
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }
}
