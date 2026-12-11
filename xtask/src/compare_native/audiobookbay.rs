//! AudioBook Bay: the model of its pages and the case table in its golden, recorded against Jackett only
//! (Prowlarr removed it). The site is WordPress: the newest posts at its root, a search at
//! `?s=<term>&tt=1`, the next page at `page/2/` with the same query (a 404 page past the last),
//! each post's page at `abss/<slug>/` with its info hash in a table. The pages are written in the
//! shape Jackett 0.25.103's `AudioBookBay.cs` reads (nothing was read from the site): a post's
//! `div.postTitle h2 a`, its `div.postInfo` (`Category:` the first line, no-break spaces between
//! genres), its `div.postContent` ending `Posted: <d MMM yyyy><br>Format: <f> / Bitrate:
//! <b><br>File Size: <n> <unit>s`; a post the site hides from robots as `div.post.re-ab`, its
//! HTML in base64; the pagination's link to page 2. Every term finds every post. Hashes are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "audiobookbay",
    implementation: "AudioBookBay",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
