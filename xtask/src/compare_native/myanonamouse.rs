//! MyAnonamouse: the model of its JSON search and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/MyAnonamouse.cs` speaks it: no login; the user's `mam_id` (a
//! setting) as a cookie on every request, a `mam_id` the site sets kept and sent in its place; a
//! search is `GET <base>tor/js/loadSearchJSONbasic.php?tor[text]=..&tor[searchType]=..&..`,
//! answered with `{"data": [..]}` read into Prowlarr's typed class (Newtonsoft); the user's class
//! asked at `jsonLoad.php` (VIP freeleech). A file is `tor/download.php?tid=<id>[&fl=1]`. No
//! account and no page of the site: the site's refusal of a stale `mam_id` (403), its `Set-Cookie`
//! on every search and the fields Prowlarr does not read are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "myanonamouse",
    implementation: "MyAnonamouse",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie"],
    preset: None,
    api_host: false,
};
