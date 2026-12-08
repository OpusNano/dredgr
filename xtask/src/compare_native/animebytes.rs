//! AnimeBytes: the model of its scrape API and the case table. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/AnimeBytes.cs` speaks it: no login; every search is `GET
//! <base>scrape.php?username=..&torrent_pass=..&sort=grouptime&
//! way=desc&type=anime|music&searchstr=..&limit=50|20[&year=..][&artistnames=..][&groupname=..]
//! [&<category>=1..][&freeleech=1][&hentai=0]`, answered with a JSON object (`Matches`, `Groups`,
//! `Error`) read by System.Text.Json; a release title is built from a group's names and a torrent's
//! properties, one release per title and, for a single file, one by its file name. Prowlarr keeps
//! each answer for 3 minutes (the same address is not asked again meanwhile), so every case below
//! that must reach the site asks an address of its own. A file is the torrent's `Link`, fetched as
//! linked. No account and no public API page: the refusal of a wrong passkey (`{"error": ..}`), the
//! fields Prowlarr does not read and the values' kinds (`Year` a text, as Prowlarr's reader allows)
//! are assumed.
//!
//! The passkey is fake.

use serde_json::{Value, json};

use super::avistaz::{BAD_TORRENT, TORRENT, search};
use super::{Group, Step, Tracker};

pub const TRACKER: Tracker = Tracker {
    name: "animebytes",
    implementation: "AnimeBytes",
    groups,
    clocked,
    request_headers: &[],
    preset: None,
    api_host: false,
};

pub(super) const USER: &str = "dredgruser";
/// 32 characters, as Prowlarr's validator wants (32, 48 or 56).
pub(super) const PASSKEY: &str = "dredgr-passkey-fake-0000-0000-01";

pub(super) const SCRAPE: &str = "scrape.php";

pub(super) fn creds(extra: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut s = vec![("username", json!(USER)), ("passkey", json!(PASSKEY))];
    s.extend(extra.iter().cloned());
    s
}

/// A torrent of a group as the API sends it: every field of Prowlarr's `AnimeBytesTorrent` and a
/// few it does not read.
pub(super) fn torrent(id: u64, property: &str, uploaded: &str, files: &[&str]) -> Value {
    json!({
        "ID": id, "EditionData": {"EditionTitle": ""}, "RawDownMultiplier": 1, "RawUpMultiplier": 1,
        "Link": format!("{{BASE}}torrent/{id}/download/{PASSKEY}"), "Property": property,
        "Snatched": 140, "Comments": 2, "Seeders": 25, "Leechers": 4, "Status": 1,
        "Size": 8_589_934_592u64 + id, "FileCount": files.len(),
        "FileList": files.iter().map(|f| json!({"filename": f, "size": 734_003_200})).collect::<Vec<_>>(),
        "UploadTime": uploaded,
    })
}

/// A group as the API sends it: its names, synonyms and torrents.
#[allow(clippy::too_many_arguments)]
pub(super) fn group(
    id: u64,
    category: &str,
    group_name: &str,
    full_name: &str,
    series: &str,
    year: &str,
    synonyms: Value,
    torrents: Vec<Value>,
) -> Value {
    json!({
        "ID": id, "CategoryName": category, "FullName": full_name, "GroupName": group_name,
        "SeriesID": "77", "SeriesName": series, "Year": year, "Image": "https://mei.animebytes.tv/x.jpg",
        "SynonymnsV2": synonyms, "Synonymns": ["unused"], "Snatched": 900, "Comments": 3,
        "Links": {"AniDB": "https://anidb.net/a1"}, "Votes": 10, "AvgVote": 8.5, "Associations": null,
        "Description": "A show about things.", "DescriptionHTML": "<p>A show about things.</p>",
        "EpCount": 12, "StudioList": "Studio", "PastWeek": 0, "Incomplete": false, "Ongoing": false,
        "Tags": ["action", "drama"], "Torrents": torrents,
    })
}

/// The synonyms of a group.
pub(super) fn syn(japanese: &str, romaji: &str, alternative: &str) -> Value {
    json!({"Japanese": japanese, "Romaji": romaji, "Alternative": alternative})
}

/// The groups of the `rows` group: every branch of Prowlarr's title and category rules.
pub(super) fn groups_all() -> Vec<Value> {
    let mut show_bd = torrent(
        1001,
        "Blu-ray | MKV | h264 10-bit | 1080p | FLAC 2.0 | Dual Audio | Softsubs (Kametsu) | Freeleech",
        "2026-11-10 12:34:56",
        &["[Kametsu] Some Show - 01 (BD 1080p).mkv", "[Kametsu] Some Show - 02 (BD 1080p).mkv", "Fonts/a.ttf"],
    );
    show_bd["RawDownMultiplier"] = json!(0);
    let mut show_ep = torrent(
        1002,
        "Web | MKV | h264 | 720p | AAC 2.0 | Softsubs (SubsPlease)",
        "2026-11-12 08:00:00",
        &["[SubsPlease] Some Show - 05 (720p) 2019.mkv", "info.nfo"],
    );
    show_ep["EditionData"] = json!({"EditionTitle": "Episode 5"});
    show_ep["RawUpMultiplier"] = json!(2);
    let show_disc = torrent(
        1003,
        "Blu-ray | M2TS | H.264 | 1080p | LPCM 2.0 | RAW",
        "2026-11-01 00:00:00",
        &["BDMV/STREAM/00001.m2ts", "BDMV/index.bdmv"],
    );
    let show = group(
        11,
        "Anime",
        "TV Series",
        "Some Show &amp; Friends",
        "Some Show",
        "2019",
        syn("サムショウ", " Samu Shou ", "SS, some show, , Some Show Second"),
        vec![show_bd, show_ep, show_disc],
    );
    let mut film_remux = torrent(
        2001,
        "Blu-ray | MKV | H.265 | 1080p | TrueHD 5.1 | Hardsubs (Grp) | Softsubs (Other)",
        "2026-11-10 12:34:56",
        &["Some.Film.2019.1080p.Remux.mkv"],
    );
    film_remux["RawDownMultiplier"] = json!(0.5);
    let film_iso = torrent(2002, "DVD9 | ISO | H.264 | 480p", "2026-11-05 10:00:00", &["FILM.ISO"]);
    let film = group(
        12,
        "Anime",
        "Movie",
        "Some Film: The Movie",
        "",
        "2019",
        syn("映画", "Eiga", ""),
        vec![film_remux, film_iso],
    );
    let mut second = torrent(
        3001,
        "TV | MKV | h264 | 720p | AAC 2.0 | Translated (Subbers)",
        "2026-11-06 11:00:00",
        &["Show 2nd Season 01.mkv", "Show 2nd Season 02.mkv"],
    );
    second["EditionData"] = json!({"EditionTitle": "Season 3"});
    let mut second_ep =
        torrent(3002, "TV | MKV | h264 | 720p | RAW (Raws)", "2026-11-06 11:00:00", &["Show 2nd Season 03.mkv"]);
    second_ep["EditionData"] = json!({"EditionTitle": "Season 3 Episode 7"});
    let season_two = group(
        13,
        "Anime",
        "TV Series",
        "Other Show 2nd Season",
        " ",
        "2020",
        syn("", "Other Show II", "Other Show S2"),
        vec![second, second_ep],
    );
    let ova = group(
        14,
        "Anime",
        "OVA",
        "Some OVA",
        "",
        "2018",
        syn("", "", ""),
        vec![torrent(
            4001,
            "DVD | MKV | h264 | 480p | AC3 2.0 | Softsubs (OVAGrp)",
            "2026-11-07 12:00:00",
            &["Some OVA.mkv", "Some OVA.ass"],
        )],
    );
    let special = group(
        15,
        "Anime",
        "TV Special",
        "Some Special",
        "",
        "2018",
        syn("", "", ""),
        vec![torrent(5001, "Web | MKV | h264 | 720p", "2026-11-08 13:00:00", &["Special.mkv"])],
    );
    let manga = group(
        16,
        "Manga",
        "Manga",
        "Some Manga",
        "",
        "2015",
        syn("", "", ""),
        vec![torrent(6001, "Raw | Archived Scans", "2026-11-09 14:00:00", &["v01.zip", "v02.zip"])],
    );
    let novel = group(
        17,
        "Light Novel",
        "Light Novel",
        "Some Novel",
        "",
        "2016",
        syn("", "", ""),
        vec![torrent(6002, "Translated (Novels) | EPUB", "2026-11-03 15:00:00", &["Some Novel.epub"])],
    );
    let game = group(
        18,
        "Game",
        "Game",
        "Some Game",
        "",
        "2010",
        syn("", "", ""),
        vec![
            torrent(7001, "PSP | ISO | English", "2026-11-04 16:00:00", &["game.iso"]),
            torrent(7002, "Mac | Archive", "2026-11-04 16:00:01", &["game.dmg"]),
            torrent(7003, "PC | Archive | Japanese", "2026-11-04 16:00:02", &["game.zip"]),
        ],
    );
    let vn = group(
        19,
        "Visual Novel",
        "Visual Novel",
        "Some VN",
        "",
        "2012",
        syn("", "", ""),
        vec![torrent(7101, "Switch | Archive", "2026-11-02 17:00:00", &["vn.nsp"])],
    );
    let album = group(
        20,
        "Album",
        "Album",
        "Some Artist - Some Album",
        "",
        "2019",
        syn("", "", ""),
        vec![
            torrent(
                8001,
                "FLAC | Lossless | Log (100%) | Cue | CD",
                "2026-11-11 18:00:00",
                &["01.flac", "02.flac", "cover.jpg"],
            ),
            torrent(8002, "MP3 | V0 (VBR) | CD", "2026-11-11 19:00:00", &["01.mp3", "02.mp3"]),
            torrent(8003, "AAC | 256 | WEB", "2026-11-11 19:00:00", &["01.m4a"]),
        ],
    );
    let live = group(
        21,
        "Live Action",
        "Live Action Series",
        "Some Drama",
        "",
        "2021",
        syn("", "", ""),
        vec![torrent(9001, "Web | MKV | h264 | 1080p", "2026-11-11 20:00:00", &["Drama 01.mkv", "Drama 02.mkv"])],
    );
    let entities = group(
        22,
        "Anime",
        "ONA",
        "Caf&eacute; &lt;Sp&eacute;cial&gt; &quot;Quoted&quot;",
        "",
        "2020",
        syn("", "", ""),
        vec![torrent(
            9101,
            "Web | MKV | h264 | 1080p | Softsubs (Caf&eacute; &amp; Co) | FREELEECH",
            "2026-11-11 21:00:00",
            &["Cafe 01.mkv", "Cafe 02.mkv"],
        )],
    );
    vec![show, film, season_two, ova, special, manga, novel, game, vn, album, live, entities]
}

pub(super) fn answer(groups: &[Value]) -> String {
    json!({"Matches": groups.len(), "Limit": 50, "Results": groups.len().to_string(), "Groups": groups}).to_string()
}

pub(super) fn search_route(status: u16, content_type: &str, body: &str) -> Value {
    json!({"method": "GET", "path": SCRAPE, "status": status, "content_type": content_type, "body": body})
}

/// The site with `search` the answer to every search and a file at every torrent's link.
pub(super) fn site_with(search: Value) -> Value {
    let file = |id: u64| json!({"method": "GET", "path": format!("torrent/{id}/download/{PASSKEY}"), "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT});
    let mut routes = vec![search];
    routes.extend([1001, 1002, 1003, 2001, 2002, 3001, 3002, 4001, 6001, 9001, 9101].into_iter().map(file));
    json!({"kind": "json", "total": 0, "routes": routes})
}

pub(super) fn site(groups: &[Value]) -> Value {
    site_with(search_route(200, "application/json", &answer(groups)))
}

fn refused() -> Value {
    site_with(search_route(200, "application/json", r#"{"error":"Invalid passkey"}"#))
}

fn few() -> Vec<Value> {
    groups_all()[..2].to_vec()
}

/// A group of `n` single-torrent groups, uploaded at `date` from id `from`: the RSS trim's input.
fn many(from: u64, n: u64, date: &str) -> Vec<Value> {
    (from..from + n)
        .map(|i| {
            group(
                i,
                "Anime",
                "TV Series",
                &format!("Show {i}"),
                "",
                "2019",
                syn("", "", ""),
                vec![torrent(i * 10, "Web | MKV | 720p", date, &["a.mkv", "b.mkv"])],
            )
        })
        .collect()
}

fn groups() -> Vec<Group> {
    let mut g = vec![
        // Split so they run at once: Prowlarr waits 4 s between requests.
        Group {
            name: "modes-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Some Film")]),
                search("q-special", &[("t", "search"), ("q", "Café & co +1 \"quoted\" a’b–c 100% (x) [y] ;=")]),
                search("spaces", &[("t", "search"), ("q", "  lead  and   trail  ")]),
                search("movie-rss", &[("t", "movie"), ("cat", "2000")]),
                search("movie-q", &[("t", "movie"), ("q", "Some Film: The Return (2019)")]),
                search("movie-imdb", &[("t", "movie"), ("imdbid", "tt0111161"), ("q", "Some Imdb")]),
            ],
        },
        Group {
            name: "modes-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Caps,
                search("music", &[("t", "music"), ("q", "Some Album")]),
                search("music-rss", &[("t", "music")]),
                search(
                    "music-artist",
                    &[("t", "music"), ("artist", "Some Artist"), ("album", "Some Album"), ("year", "2019")],
                ),
                search("music-va", &[("t", "music"), ("q", "Mix"), ("artist", "VA"), ("year", "0")]),
                search("music-artist-only", &[("t", "music"), ("artist", "Lone Artist")]),
                search("book", &[("t", "book"), ("q", "Some Book: Part 2")]),
                search("book-rss", &[("t", "book"), ("cat", "7000")]),
            ],
        },
        Group {
            name: "modes-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-rss", &[("t", "tvsearch"), ("cat", "5000")]),
                search("tv-q", &[("t", "tvsearch"), ("q", "Some Show")]),
                search("tv-q-special", &[("t", "tvsearch"), ("q", "Café & co: +1 \"quoted\"")]),
                search("tv-season", &[("t", "tvsearch"), ("q", "Season Show"), ("season", "1")]),
                search("tv-season-ep", &[("t", "tvsearch"), ("q", "Episode Show"), ("season", "1"), ("ep", "2")]),
                search("tv-daily", &[("t", "tvsearch"), ("q", "Daily Show"), ("season", "2024"), ("ep", "11/05")]),
                search("tv-ep-only", &[("t", "tvsearch"), ("q", "Bare Show"), ("ep", "2")]),
            ],
        },
        Group {
            name: "modes-d",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("tv-tvdb", &[("t", "tvsearch"), ("tvdbid", "71998"), ("q", "Some Tvdb")]),
                search("tv-season0", &[("t", "tvsearch"), ("q", "Zero Show"), ("season", "0")]),
                search("tv-season-only", &[("t", "tvsearch"), ("season", "3"), ("cat", "5070")]),
                search("tv-abs", &[("t", "tvsearch"), ("q", "Abs Show 12")]),
                search("search-imdb", &[("t", "search"), ("q", "Search Imdb"), ("imdbid", "tt0111161")]),
                search("blank", &[("t", "search"), ("q", "   "), ("cat", "5070")]),
            ],
        },
        Group {
            name: "terms-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("ep-number", &[("t", "search"), ("q", "Term Show 12")]),
                search("ep-one", &[("t", "search"), ("q", "Term Show 5")]),
                search("sxxexx", &[("t", "search"), ("q", "Term Show S01E02")]),
                search("sxx", &[("t", "search"), ("q", "Term Show S01")]),
                search("nxnn", &[("t", "search"), ("q", "Term Show 1x02")]),
                search("dash", &[("t", "search"), ("q", "Term Show - 7")]),
                search("long-number", &[("t", "search"), ("q", "Term Show 1000")]),
                search("year", &[("t", "search"), ("q", "Term Film 2019")]),
            ],
        },
        Group {
            name: "terms-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("the-movie", &[("t", "search"), ("q", "Term Film The Movie")]),
                search("the-movie-case", &[("t", "search"), ("q", "Term Film the MOVIE")]),
                search("the-movie-number", &[("t", "search"), ("q", "Term Film The Movie 2")]),
                search("only-number", &[("t", "search"), ("q", "86")]),
                search("hash", &[("t", "search"), ("q", "Term Show #5")]),
                search("wide-digit", &[("t", "search"), ("q", "Term Show ５")]),
                search("letters-digits", &[("t", "search"), ("q", "Term Show v2")]),
                search("tv-term-ep", &[("t", "tvsearch"), ("q", "Term Show 3"), ("season", "1"), ("ep", "3")]),
            ],
        },
        Group {
            name: "by-year",
            settings: creds(&[("searchByYear", json!(true))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("year", &[("t", "search"), ("q", "Year Film 2019")]),
                search("no-year", &[("t", "search"), ("q", "Year Film")]),
                search("old", &[("t", "search"), ("q", "Year Film 1899")]),
                search("year-only", &[("t", "search"), ("q", "2019")]),
                search("music", &[("t", "music"), ("q", "Year Album 2019")]),
                search("tv", &[("t", "tvsearch"), ("q", "Year Show 2020"), ("season", "1")]),
                search("inside", &[("t", "search"), ("q", "Year 2019 Film")]),
            ],
        },
        Group {
            name: "cats-a",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("anime", &[("t", "search"), ("q", "Cat A"), ("cat", "5070")]),
                search("tv", &[("t", "search"), ("q", "Cat B"), ("cat", "5000")]),
                search("movies", &[("t", "movie"), ("q", "Cat C"), ("cat", "2000")]),
                search("audio", &[("t", "music"), ("q", "Cat D"), ("cat", "3000")]),
                search("games", &[("t", "search"), ("q", "Cat E"), ("cat", "1000,4050")]),
            ],
        },
        Group {
            name: "cats-b",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("comics", &[("t", "book"), ("q", "Cat F"), ("cat", "7030")]),
                search("season", &[("t", "tvsearch"), ("q", "Cat G"), ("season", "2"), ("cat", "5070")]),
                search("season0", &[("t", "tvsearch"), ("q", "Cat H"), ("season", "0"), ("cat", "5070")]),
                search("unmapped", &[("t", "search"), ("q", "Cat I"), ("cat", "6000")]),
                search("lossless", &[("t", "music"), ("q", "Cat J"), ("cat", "3040")]),
            ],
        },
        Group {
            name: "cats-c",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("custom-series", &[("t", "search"), ("q", "Cat K"), ("cat", "100000")]),
                search("psp", &[("t", "search"), ("q", "Cat L"), ("cat", "1020")]),
                search("season-movies", &[("t", "tvsearch"), ("q", "Cat M"), ("season", "1"), ("cat", "2000")]),
                search("mixed", &[("t", "search"), ("q", "Cat N"), ("cat", "7030,5070,2000")]),
            ],
        },
        Group {
            name: "paging",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("limit-offset", &[("t", "search"), ("q", "Page A"), ("limit", "20"), ("offset", "40")]),
                search("offset-only", &[("t", "search"), ("q", "Page B"), ("offset", "50")]),
                search("limit-small", &[("t", "search"), ("q", "Page C"), ("limit", "2")]),
                search("offset-small", &[("t", "search"), ("q", "Page D"), ("limit", "100"), ("offset", "1")]),
            ],
        },
        Group {
            name: "rows",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                Step::Grab { item: 3 },
                search("tv", &[("t", "tvsearch"), ("q", "Rows Show"), ("season", "1"), ("ep", "2")]),
            ],
        },
        Group {
            name: "kept",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("first", &[("t", "search"), ("q", "Kept Film")]),
                Step::Site { site: site(&groups_all()[2..5]) },
                search("again", &[("t", "search"), ("q", "Kept Film")]),
                search("movie-same", &[("t", "movie"), ("q", "Kept Film")]),
                search("other", &[("t", "search"), ("q", "Kept Other")]),
                search("cats", &[("t", "search"), ("q", "Kept Film"), ("cat", "5070")]),
                search("rss", &[("t", "search")]),
                search("limit", &[("t", "search"), ("q", "Kept Film"), ("limit", "1")]),
            ],
        },
        // A search without a term keeps the first 20 releases or those of the last day, whichever
        // are more; with a term every one.
        Group {
            name: "rss-trim-old",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site(&[many(100, 5, "2030-01-01 00:00:00"), many(200, 30, "2020-01-01 00:00:00")].concat()),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("keyword", &[("t", "search"), ("q", "Show")]),
                search("tv-season", &[("t", "tvsearch"), ("season", "1")]),
                search("music-artist", &[("t", "music"), ("artist", "Trim Artist")]),
                search("music-year", &[("t", "music"), ("year", "2019")]),
                search("cats", &[("t", "search"), ("cat", "5070")]),
            ],
        },
        Group {
            name: "rss-trim-new",
            settings: creds(&[]),
            steps: vec![
                Step::Site {
                    site: site(&[many(300, 25, "2030-01-01 00:00:00"), many(400, 10, "2020-01-01 00:00:00")].concat()),
                },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("blank", &[("t", "search"), ("q", "  ")]),
                search("book", &[("t", "book")]),
            ],
        },
        Group {
            name: "freeleech",
            settings: creds(&[("freeleechOnly", json!(true))]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("music", &[("t", "music"), ("q", "Free Album")]),
            ],
        },
        Group {
            name: "exclude-raw",
            settings: creds(&[("excludeRaw", json!(true))]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "exclude-hentai",
            settings: creds(&[("excludeHentai", json!(true))]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                search("music", &[("t", "music"), ("q", "Hentai Album")]),
                search("tv", &[("t", "tvsearch"), ("q", "Hentai Show")]),
            ],
        },
        Group {
            name: "no-sonarr",
            settings: creds(&[("enableSonarrCompatibility", json!(false))]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "no-filenames",
            settings: creds(&[("useFilenameForSingleEpisodes", json!(false))]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "no-synonyms",
            settings: creds(&[
                ("addJapaneseTitle", json!(false)),
                ("addRomajiTitle", json!(false)),
                ("addAlternativeTitle", json!(false)),
            ]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "only-alternative",
            settings: creds(&[
                ("addJapaneseTitle", json!(false)),
                ("addRomajiTitle", json!(false)),
                ("enableSonarrCompatibility", json!(false)),
                ("useFilenameForSingleEpisodes", json!(false)),
            ]),
            steps: vec![
                Step::Site { site: site(&groups_all()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-spaces",
            settings: vec![
                ("username", json!(format!(" {USER} "))),
                ("passkey", json!("dredgr-passkey-fake-0000-0000-0 ")),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "creds-wide",
            settings: vec![
                ("username", json!("dredgr usér&=+")),
                ("passkey", json!("dredgr-passkey-fake-é&=+ 0000-01")),
            ],
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
            ],
        },
        Group {
            name: "test-fails",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: refused() },
                Step::Add { force: false },
                Step::Site { site: site(&few()) },
                Step::Retry,
                Step::Test,
            ],
        },
        Group {
            name: "force-fails",
            settings: creds(&[]),
            steps: vec![Step::Site { site: refused() }, Step::Add { force: true }],
        },
        Group {
            name: "add-empty",
            settings: creds(&[]),
            steps: vec![Step::Site { site: site(&[]) }, Step::Add { force: false }],
        },
        Group {
            name: "key-revoked",
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: refused() },
                search("after", &[("t", "search"), ("q", "Revoked")]),
                Step::Test,
            ],
        },
    ];
    for (name, settings, force) in [
        ("add-none", Vec::new(), false),
        ("add-blank", vec![("username", json!("  ")), ("passkey", json!("  "))], false),
        ("add-no-passkey", vec![("username", json!(USER))], false),
        ("add-no-user", vec![("passkey", json!(PASSKEY))], false),
        ("add-none-force", Vec::new(), true),
        ("add-passkey-31", vec![("username", json!(USER)), ("passkey", json!(&PASSKEY[..31]))], false),
        (
            "add-passkey-48",
            vec![("username", json!(USER)), ("passkey", json!(format!("{PASSKEY}-fake-0000-00002")))],
            false,
        ),
        (
            "add-passkey-56",
            vec![("username", json!(USER)), ("passkey", json!(format!("{PASSKEY}-fake-0000-0000-00000003")))],
            false,
        ),
        (
            "add-passkey-wide",
            vec![("username", json!(USER)), ("passkey", json!("dredgr-passkey-fake-0000-0000-é1"))],
            false,
        ),
    ] {
        g.push(Group { name, settings, steps: vec![Step::Site { site: site(&few()) }, Step::Add { force }] });
    }
    let files: [(&'static str, Value); 6] = [
        ("grab-403", json!({"status": 403, "content_type": "text/html", "body": "<html>Forbidden</html>"})),
        ("grab-404", json!({"status": 404, "content_type": "text/html", "body": "<html>Not found</html>"})),
        ("grab-500", json!({"status": 500, "content_type": "text/html", "body": "<html>Error</html>"})),
        ("grab-html", json!({"status": 200, "content_type": "text/html; charset=utf-8", "body": "<html>login</html>"})),
        ("grab-bad", json!({"status": 200, "content_type": "application/x-bittorrent", "body": BAD_TORRENT})),
        (
            "grab-redirect",
            json!({"status": 302, "content_type": "text/plain", "headers": [["Location", "{BASE}files/moved.torrent"]], "body": ""}),
        ),
    ];
    for (name, route) in files {
        let mut s = site(&few());
        let routes = s["routes"].as_array_mut().expect("routes");
        let mut r = route.clone();
        r["path"] = json!(format!("torrent/1001/download/{PASSKEY}"));
        r["method"] = json!("GET");
        routes.insert(1, r);
        if name == "grab-redirect" {
            routes.push(json!({"path": "files/moved.torrent", "status": 200, "content_type": "application/x-bittorrent", "body": TORRENT}));
        }
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: s },
                Step::Add { force: false },
                search("rss", &[("t", "search")]),
                Step::Grab { item: 0 },
                search("after", &[("t", "search"), ("q", "Grab After")]),
            ],
        });
    }
    let ok = |body: String| search_route(200, "application/json", &body);
    let few_json = || answer(&few());
    let failing: [(&'static str, Value); 32] = [
        ("e400", search_route(400, "application/json", r#"{"error":"Bad request"}"#)),
        ("e401", search_route(401, "application/json", r#"{"error":"Unauthorized"}"#)),
        ("e403", search_route(403, "application/json", r#"{"error":"Access denied"}"#)),
        ("e404", search_route(404, "text/html", "<html>Not found</html>")),
        ("e429", search_route(429, "application/json", r#"{"error":"Rate limit reached"}"#)),
        ("e500", search_route(500, "text/html", "<html>Server Error</html>")),
        ("e503", search_route(503, "application/json", r#"{"error":"Service unavailable"}"#)),
        ("html", search_route(200, "text/html; charset=utf-8", "<html>blocked</html>")),
        ("notjson", ok("{\"Matches\": 1, ".into())),
        ("error-200", ok(r#"{"error":"Invalid passkey"}"#.into())),
        ("error-200-case", ok(r#"{"Error":"Invalid passkey","Matches":2,"Groups":[]}"#.into())),
        ("error-200-blank", ok(format!(r#"{{"error":"  ","Matches":2,"Groups":{}}}"#, Value::Array(few())))),
        ("error-200-null", ok(format!(r#"{{"error":null,"Matches":2,"Groups":{}}}"#, Value::Array(few())))),
        ("error-200-number", ok(r#"{"error":5}"#.into())),
        ("matches-0", ok(format!(r#"{{"Matches":0,"Groups":{}}}"#, Value::Array(few())))),
        ("matches-missing", ok(format!(r#"{{"Groups":{}}}"#, Value::Array(few())))),
        ("matches-text", ok(format!(r#"{{"Matches":"2","Groups":{}}}"#, Value::Array(few())))),
        ("matches-more", ok(format!(r#"{{"Matches":99,"Groups":{}}}"#, Value::Array(few())))),
        ("groups-null", ok(r#"{"Matches":2,"Groups":null}"#.into())),
        ("groups-empty", ok(r#"{"Matches":2,"Groups":[]}"#.into())),
        ("groups-object", ok(r#"{"Matches":2,"Groups":{}}"#.into())),
        ("keys-lower", ok(format!(r#"{{"matches":2,"groups":{}}}"#, Value::Array(few())))),
        ("array", ok("[]".into())),
        ("empty-body", ok(String::new())),
        ("null", ok("null".into())),
        ("charset", search_route(200, "application/json; charset=utf-8", &few_json())),
        ("text-plain", search_route(200, "text/plain", &few_json())),
        ("json-suffix", search_route(200, "application/json-patch+json", &few_json())),
        ("json-upper", search_route(200, "Application/JSON", &few_json())),
        ("no-type", search_route(200, "", &few_json())),
        ("bom", ok(format!("\u{feff}{}", few_json()))),
        ("trailing", ok(format!("{} x", few_json()))),
    ];
    for (name, route) in failing {
        g.push(Group {
            name,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site_with(route) },
                search("keyword", &[("t", "search"), ("q", "Failing")]),
                Step::Site { site: site(&few()) },
                search("after", &[("t", "search"), ("q", "Failing After")]),
            ],
        });
    }
    // Each in a group of its own: a failure backs the indexer off. `@` marks a group's field,
    // the rest a torrent's.
    let variants: [(&'static str, &'static str, Value); 77] = [
        ("year-number", "@Year", json!(2019)),
        ("year-null", "@Year", Value::Null),
        ("year-empty", "@Year", json!("")),
        ("year-text", "@Year", json!("abc")),
        ("year-zero", "@Year", json!("0")),
        ("year-float", "@Year", json!(2019.5)),
        ("series-null", "@SeriesName", Value::Null),
        ("series-entities", "@SeriesName", json!("Some &amp; Show")),
        ("full-null", "@FullName", Value::Null),
        ("category-null", "@CategoryName", Value::Null),
        ("category-other", "@CategoryName", json!("anime")),
        ("groupname-null", "@GroupName", Value::Null),
        ("groupname-special", "@GroupName", json!("DVD Special")),
        ("groupname-live-movie", "@GroupName", json!("Live Action Movie")),
        ("synonyms-null", "@SynonymnsV2", Value::Null),
        ("synonyms-list", "@SynonymnsV2", json!([])),
        ("synonyms-values-null", "@SynonymnsV2", json!({"Japanese": null, "Romaji": null, "Alternative": null})),
        ("synonyms-number", "@SynonymnsV2", json!({"Japanese": 5})),
        ("synonyms-case", "@SynonymnsV2", json!({"japanese": "ジャパン", "ROMAJI": "Romaji Case"})),
        (
            "synonyms-season",
            "@SynonymnsV2",
            json!({"Japanese": "", "Romaji": "Some Show 3rd Season", "Alternative": "Some Show III, Some Show 4"}),
        ),
        (
            "synonyms-part",
            "@SynonymnsV2",
            json!({"Romaji": "Some Show Part 2", "Alternative": "Some Show No. 3, Some Show 1/2, Some Show #4, Some Show S5"}),
        ),
        ("synonyms-roman", "@SynonymnsV2", json!({"Romaji": "Some Show II", "Alternative": "Some Show Season 12"})),
        ("description-null", "@Description", Value::Null),
        ("description-number", "@Description", json!(5)),
        ("tags-null", "@Tags", Value::Null),
        ("torrents-null", "@Torrents", Value::Null),
        ("torrents-empty", "@Torrents", json!([])),
        ("id-text", "ID", json!("1001")),
        ("id-null", "ID", Value::Null),
        ("down-text", "RawDownMultiplier", json!("0")),
        ("down-text-fraction", "RawDownMultiplier", json!("0.5")),
        ("down-text-empty", "RawDownMultiplier", json!("")),
        ("down-text-space", "RawDownMultiplier", json!(" 0.5")),
        ("down-text-plus", "RawDownMultiplier", json!("+0.5")),
        ("down-text-exp", "RawDownMultiplier", json!("5e-1")),
        ("down-text-dot", "RawDownMultiplier", json!(".5")),
        ("down-text-nan", "RawDownMultiplier", json!("NaN")),
        ("down-text-inf", "RawDownMultiplier", json!("Infinity")),
        ("down-text-ninf", "RawDownMultiplier", json!("-Infinity")),
        ("down-text-nan-lower", "RawDownMultiplier", json!("nan")),
        ("up-text-nan", "RawUpMultiplier", json!("NaN")),
        ("down-null", "RawDownMultiplier", Value::Null),
        ("down-half", "RawDownMultiplier", json!(0.5)),
        ("up-float", "RawUpMultiplier", json!(1.5)),
        ("link-null", "Link", Value::Null),
        ("link-relative", "Link", json!("torrent/1001/download/x")),
        ("link-spaces", "Link", json!("{BASE}torrent/1001/download/a b?x=é")),
        ("link-number", "Link", json!(5)),
        ("property-null", "Property", Value::Null),
        ("property-empty", "Property", json!("")),
        (
            "property-entities",
            "Property",
            json!("Blu-ray &amp; DVD | MKV / 1080p |  | Softsubs (A&amp;B) | Softsubs (Second) | freeleech!"),
        ),
        ("property-dupes", "Property", json!("MKV | MKV | h265 | ISO | 4K | Softsubs(NoSpace) | RAW")),
        ("property-remux", "Property", json!("Blu-ray | MKV | 2160p | 1080I | 720p | H264 | HEVC")),
        ("snatched-null", "Snatched", Value::Null),
        ("seeders-neg", "Seeders", json!(-3)),
        ("seeders-text", "Seeders", json!("30")),
        ("leechers-sum", "Leechers", json!(2_147_483_640)),
        ("size-text", "Size", json!("1234")),
        ("size-neg", "Size", json!(-5_368_709_120i64)),
        ("size-big", "Size", json!(9_000_000_000_000_000i64)),
        ("filecount-null", "FileCount", Value::Null),
        ("files-null", "FileList", Value::Null),
        ("files-empty", "FileList", json!([])),
        (
            "files-one-sub",
            "FileList",
            json!([{"filename": "Show - 01.mkv", "size": 1}, {"filename": "Show - 01.ASS", "size": 1}, {"filename": "Show - 01.md5", "size": 1}]),
        ),
        ("files-name-null", "FileList", json!([{"filename": null, "size": 1}, {"filename": "x.mkv", "size": 1}])),
        ("upload-iso", "UploadTime", json!("2026-11-10T12:34:56")),
        ("upload-null", "UploadTime", Value::Null),
        ("upload-short", "UploadTime", json!("2026-11-10 12:34")),
        ("upload-space", "UploadTime", json!(" 2026-11-10 12:34:56")),
        ("upload-zone", "UploadTime", json!("2026-11-10 12:34:56Z")),
        ("edition-null", "EditionData", Value::Null),
        ("edition-title-null", "EditionData", json!({"EditionTitle": null})),
        ("edition-episode", "EditionData", json!({"EditionTitle": "Episode 12 &amp; more"})),
        ("edition-season-episode", "EditionData", json!({"EditionTitle": "Season 2 Episode 3"})),
        ("edition-episode-0", "EditionData", json!({"EditionTitle": "Episode 0"})),
        ("edition-season-big", "EditionData", json!({"EditionTitle": "Season 99999999999"})),
        ("edition-text", "EditionData", json!({"EditionTitle": "Director's Cut"})),
    ];
    for (case, field, value) in variants {
        let mut t = few();
        match field.strip_prefix('@') {
            Some(k) => t[0][k] = value,
            None => t[0]["Torrents"][0][field] = value,
        }
        g.push(Group {
            name: case,
            settings: creds(&[]),
            steps: vec![
                Step::Site { site: site(&few()) },
                Step::Add { force: false },
                Step::Site { site: site(&t) },
                search(case, &[("t", "search"), ("q", "Variant")]),
            ],
        });
    }
    g
}

/// The second phase, on the stepped clock: the back-off after each of the site's failures, the
/// answers during it, the search once it ran out. Each search asks its own address (an answer
/// is kept for 3 minutes).
fn clocked() -> Vec<Group> {
    let q = |case: &'static str, term: &'static str| search(case, &[("t", "search"), ("q", term)]);
    let failing = |status: u16, content_type: &str, body: &str, retry_after: Option<&str>| {
        let mut r = search_route(status, content_type, body);
        if let Some(after) = retry_after {
            r["headers"] = json!([["Retry-After", after]]);
        }
        site_with(r)
    };
    let group = |name: &'static str, failing: Value| Group {
        name,
        settings: creds(&[]),
        steps: vec![
            Step::Site { site: site(&few()) },
            Step::Add { force: false },
            q("first", "Clock First"),
            Step::Site { site: failing },
            q("limited", "Clock Limited"),
            q("held", "Clock Held"),
            Step::Caps,
            Step::Grab { item: 0 },
            Step::Site { site: site(&few()) },
            Step::Past,
            q("after", "Clock After"),
        ],
    };
    vec![
        group("c-refused", refused()),
        group("c-401", failing(401, "application/json", r#"{"error":"Unauthorized"}"#, None)),
        group("c-403", failing(403, "application/json", r#"{"error":"Access denied"}"#, None)),
        group("c-429", failing(429, "application/json", r#"{"error":"Rate limit reached"}"#, None)),
        group("c-429-after", failing(429, "application/json", r#"{"error":"Rate limit reached"}"#, Some("120"))),
        group("c-503", failing(503, "application/json", r#"{"error":"Service unavailable"}"#, None)),
    ]
}

/// What the recording shows of Prowlarr's AnimeBytes (goldens `native/animebytes.json` and
/// `native/animebytes-clock.json`): the rules dredgr's follows unless a difference is
/// declared.
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::{Phase, digest};
    use super::PASSKEY;
    use crate::rig;

    fn golden(phase: Phase) -> Value {
        let path = rig::root().join(format!(
            "verify/golden/prowlarr-{}/native/{}.json",
            rig::pin("PROWLARR_VERSION"),
            phase.stem(&super::TRACKER)
        ));
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("JSON");
        assert_eq!(
            doc["digest"],
            digest(&super::TRACKER, phase).as_str(),
            "the model changed: `cargo xt compare native animebytes`"
        );
        doc
    }

    fn step<'a>(doc: &'a Value, g: &str, kind: &str, case: Option<&str>) -> &'a Value {
        let group = doc["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|x| x["name"] == g)
            .unwrap_or_else(|| panic!("no group {g}"));
        group["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|s| s["step"] == kind && case.is_none_or(|c| s["case"] == c))
            .unwrap_or_else(|| panic!("{g} {kind} {case:?}"))
    }

    /// Each request's query after the credentials and the fixed sort.
    fn queries(s: &Value) -> Vec<String> {
        let head = format!("/scrape.php?username=dredgruser&torrent_pass={PASSKEY}&sort=grouptime&way=desc&");
        s["upstream"]
            .as_array()
            .expect("upstream")
            .iter()
            .map(|u| {
                u["uri"].as_str().and_then(|x| x.strip_prefix(head.as_str())).expect("the scrape path").to_string()
            })
            .collect()
    }

    fn titles(s: &Value) -> Vec<String> {
        s["items"]
            .as_array()
            .map(|i| i.iter().map(|x| x["title"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default()
    }

    /// The queries: the term without a show's episode, a number or `The Movie` at its end; the
    /// limit by whether there is a term; categories as raw keys, a season search without the
    /// specials; a basic search's id dropped; an answer kept 3 minutes (the same address not
    /// asked again).
    #[test]
    fn animebytes_asks_prowlarrs_queries() {
        let doc = golden(Phase::Cases);
        let want: &[(&str, &str, &[&str])] = &[
            ("modes-a", "rss", &[]),
            ("modes-a", "keyword", &["type=anime&searchstr=Some+Film&limit=50"]),
            ("modes-a", "movie-imdb", &[]),
            (
                "modes-b",
                "music-artist",
                &["type=music&searchstr=&limit=20&artistnames=Some+Artist&groupname=Some+Album&year=2019"],
            ),
            ("modes-b", "book", &["type=anime&searchstr=Some+Book+Part&limit=50"]),
            ("modes-c", "tv-season-ep", &["type=anime&searchstr=Episode+Show&limit=50"]),
            ("modes-d", "tv-season-only", &["type=anime&searchstr=&limit=20&anime[tv_series]=1&anime[ona]=1"]),
            ("modes-d", "search-imdb", &["type=anime&searchstr=Search+Imdb&limit=50"]),
            ("terms-a", "sxx", &["type=anime&searchstr=Term+Show+S01&limit=50"]),
            ("terms-a", "dash", &["type=anime&searchstr=Term+Show+-&limit=50"]),
            ("terms-b", "only-number", &["type=anime&searchstr=86&limit=50"]),
            ("by-year", "tv", &["type=anime&searchstr=Year+Show&limit=50&year=2020"]),
            ("by-year", "music", &["type=music&searchstr=Year+Album&limit=50"]),
            ("kept", "again", &[]),
            ("kept", "other", &["type=anime&searchstr=Kept+Other&limit=50"]),
        ];
        for (g, case, expected) in want {
            let s = step(&doc, g, "search", Some(case));
            assert_eq!(queries(s), expected.iter().map(|c| c.to_string()).collect::<Vec<_>>(), "{g} {case}");
        }
    }

    /// Rows: titles from the group's names and the torrent's properties, newest first; the
    /// RSS trim (20, or more of the last day); which values fail the search.
    #[test]
    fn animebytes_reads_rows_as_observed() {
        let doc = golden(Phase::Cases);
        let tv = step(&doc, "rows", "search", Some("tv"));
        let t = titles(tv);
        assert_eq!(
            t[..2],
            [
                "[SubsPlease] Some Show - 05 (720p) 2019.mkv",
                "[SubsPlease] Some Show 2019 - 05 [Web][MKV][h264][720p][AAC 2.0][Softsubs (SubsPlease)]"
            ]
        );
        assert!(
            t.contains(&"Some Game  [Mac][Archive]".to_string()),
            "a game's torrent without a platform keeps the last one's categories"
        );
        assert!(
            !t.iter().any(|x| x.contains("Special.mkv") || x.contains("Drama")),
            "specials and torrents without categories are dropped"
        );
        assert_eq!(
            tv["items"][0]["guid"].as_str().map(|g| g.rsplit("nh=").next()),
            Some(Some("270CE7409E4B01CBFA046523984A310A"))
        );
        for (g, case, n) in [
            ("rows", "rss", 20),
            ("rss-trim-old", "keyword", 35),
            ("rss-trim-old", "tv-season", 20),
            ("rss-trim-old", "music-year", 35),
            ("rss-trim-new", "rss", 25),
        ] {
            assert_eq!(titles(step(&doc, g, "search", Some(case))).len(), n, "{g} {case}");
        }
        for case in [
            "year-empty",
            "year-float",
            "synonyms-list",
            "torrents-null",
            "link-null",
            "link-relative",
            "property-null",
            "files-null",
            "files-name-null",
            "upload-iso",
            "edition-season-big",
        ] {
            assert_eq!(step(&doc, case, "search", Some(case))["status"], 429, "{case}");
        }
    }

    /// Failures: every one the generic ladder (one ask; 5xx three), 429 an hour, a refused
    /// passkey's `{"error": ..}` too; `Matches` 0 is no releases.
    #[test]
    fn animebytes_fails_as_observed() {
        let doc = golden(Phase::Cases);
        for (g, asks) in [
            ("e401", 1),
            ("e500", 3),
            ("e503", 3),
            ("error-200", 1),
            ("error-200-case", 1),
            ("json-upper", 1),
            ("bom", 1),
            ("groups-null", 1),
        ] {
            let s = step(&doc, g, "search", Some("keyword"));
            assert_eq!((s["status"].as_u64(), s["upstream"].as_array().map(Vec::len)), (Some(429), Some(asks)), "{g}");
        }
        for g in ["charset", "json-suffix", "matches-0", "error-200-blank", "keys-lower"] {
            assert_eq!(step(&doc, g, "search", Some("keyword"))["status"], 200, "{g}");
        }
        let clock = golden(Phase::Clocked);
        for (g, backoff, asks) in [
            ("c-refused", 60, 1),
            ("c-401", 60, 1),
            ("c-403", 60, 1),
            ("c-429", 3600, 1),
            ("c-429-after", 300, 1),
            ("c-503", 60, 3),
        ] {
            let s = step(&clock, g, "search", Some("limited"));
            assert_eq!(
                (s["indexer_status"]["backoff_s"].as_i64(), s["upstream"].as_array().map(Vec::len)),
                (Some(backoff), Some(asks)),
                "{g}"
            );
        }
    }
}
