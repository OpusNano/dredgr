//! `cargo xtask compare`: differential check of dredgr's engine against the pinned Prowlarr, on
//! the rig's own JSON definitions served by the mock (coverage levels L2 and L3, as
//! `docs/COVERAGE.md` names them).
//!
//! For every query of a fixed matrix and every indexer, Prowlarr is asked through its Torznab feed
//! while the mock records what Prowlarr sent upstream. Then dredgr's engine runs the same query
//! against the same mock site. The two are compared on structure: the upstream requests (method,
//! path and query, body, definition headers) and the releases (field by field).
//!
//! Prowlarr's side of every case is also written to `verify/golden/` so that the answers stay
//! available without running Prowlarr. Nothing here leaves loopback; the run happens inside the
//! rig namespace.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dredgr_engine::date::{self, Clock, Timestamp, Zone};
use dredgr_engine::login::Session;
use dredgr_engine::release::Releases;
use dredgr_engine::search::{CompiledDefinition, Config, Method, Query, Request, Response, SearchType, run_blocking};
use dredgr_server::torznab;
use serde_json::{Value, json};

use crate::http::{self, Reply};
use crate::rig;

const HOST_SPACING: Duration = Duration::from_millis(2100);

/// One indexer under comparison: a definition, a mock site on its own loopback address, and the
/// settings that differ from the definition's defaults.
struct Target {
    def_name: &'static str,
    site: String,
    url: String,
    settings: Vec<(&'static str, String)>,
    /// For a value probe: the setting under test and the release field it lands in.
    probe: Option<(&'static str, &'static str)>,
    prowlarr_id: u64,
    /// Prowlarr refuses to add an indexer whose test search fails; that failure is then its
    /// answer, with the requests of the test search.
    add_error: Option<(String, Vec<Value>)>,
    compiled: CompiledDefinition,
    /// The mock site's configuration.
    mock: Value,
    /// The mock site's configuration while Prowlarr adds the indexer, when it differs.
    add_mock: Option<Value>,
}

/// Value probes: (setting of the probe definition, release field it ends up in, values).
const VALUE_PROBES: &[(&str, &str, &[&str])] = &[
    (
        "sizestr",
        "size",
        &[
            "1,5 GB",
            "1.024,5 MB",
            "1,024 KB",
            "700 MiB",
            "1.5 TB",
            "512",
            "3 GiB",
            "1 234 MB",
            "2,5",
            "1.234.567",
            "12.5kb",
            "1.5GB",
            "100 B",
            "2 Gb",
            "nonsense",
            "",
            "1E-05 GB",
            "1x2 MB",
            "-1 GB",
            "1e3 MB",
            "a1b2 KB",
            "1.5 GB (2 files)",
            "Size: 700 MB",
            "1 GB 512 MB",
            ".5 GB",
            "1 MB 512 GB",
            "x.y GB",
            "5 GB.",
            "GB 5",
            "5 gigabytes",
            "5 KB MB",
            "5 G",
            "5 GBytes",
            "5GB2",
            "1.5 Gb/s",
            "5 TB 3",
            "0.5. GB",
            "5 kB",
            "5 PB",
            "5 MB GB KB",
            "5 Mo",
            "5,5 Go",
            "5 bytes",
            "1 TiB 2 B",
            "5 GBGB",
            "5 gb",
            "5 MiBs",
            "5 KiB 5 MB",
            "5 TB 5 GB",
            "5 numbers",
            "5 xgb",
            "5 PiB",
            "5 KiBMB",
            "5 gib",
            "٥ GB",
            "５ GB",
            "99999999999999999999 TB",
            "17179869184 GB",
            "9007199254740993",
            "5 B KB",
            "5 GiB 5 MB",
            "5 MiB 5 KiB",
        ],
    ),
    (
        "countstr",
        "attr:seeders",
        &[
            "٥",
            "５",
            "99999999999999999999",
            "2147483647",
            "2147483646",
            "2147483600",
            "100000000",
            "10000",
            "50000",
            "100000",
            "500000",
            "1000000",
            "1000001",
            "1500000",
            "2000000",
            "2500000",
            "3000000",
            "4000000",
            "4999999",
            "5000000",
            "2147483648",
            "9223372036854775807",
            "9223372036854775808",
            "1,234",
            "1.234",
            "12abc",
            " 7 ",
            "-5",
            "3.0",
            "1 000",
            "2,5",
            "+4",
            "0x10",
            "",
            "abc",
            // Letters before the digits.
            "row 3",
            "A1",
            "a1b2",
            "x 5",
            "Seeders: 12",
            "12 of 34",
            "1a2",
            "Total 1,234",
            "#7",
            "(8)",
            "ab12cd34",
            // Commas around the digits (pixelcove).
            "A generated description, row 3",
            ",3",
            "x,3",
            "3,",
            "1,,2",
            ", 3",
            "a, b 3",
            "3, 4",
            ".3",
            "x.3",
            "3 ,4",
        ],
    ),
    (
        "datestr",
        "published",
        &[
            "2024-11-07 10:00:00",
            "11/07/2024 10:00:00",
            "Thu, 07 Nov 2024 10:00:00 GMT",
            "2024-11-07T10:00:00Z",
            "2024-11-07T10:00:00+02:00",
            "7 Nov 2024",
            "07.11.2024 10:00",
            "2024-11-07",
            "Nov 7, 2024 10:00 PM",
            "1730973600000",
            "17309736",
            "yesterday",
            "today",
            "tomorrow",
            "yesterday 10:00",
            "today at 23:30",
            "2 hours ago",
            "now",
            "",
        ],
    ),
    (
        "factorstr",
        "attr:downloadvolumefactor",
        &[
            "0,5",
            "0.25",
            "2",
            "free",
            "",
            "0.00001",
            "0,00001",
            "0.0001",
            "0.000015",
            "0.00009999",
            "0.0000001",
            "1E-05",
            "1234567890123456",
            "1-2",
            "a1b2",
            "1.5x2",
            "-0.5",
            "x-1.5",
            "1e3",
            "1.2.3",
            "+1.5",
            "1 2",
            "1/2",
            "0.5 (50%)",
            "50%",
            "1,5,0",
            "--1",
            "1-",
            ".5",
            "5.",
            "x.y",
            "1,000,000.5",
            "0.5.",
            "100000000000000000",
            "12345678901234567",
            "123456789012345678",
            "0.000123456789012345678",
            "٥",
            "５",
            ".",
            "1..5",
            ",5",
        ],
    ),
    // How Prowlarr splits, cleans and joins a genre; `.Result.genre` shows in the
    // description.
    (
        "genrestr",
        "attr:genre",
        &[
            "Action, Science Fiction",
            "Action,Drama",
            "Science_Fiction",
            "Action|Drama",
            "Action/Drama",
            "Action; Drama",
            "Action  Drama",
            "action, Action, ACTION",
            "Sci-Fi & Fantasy",
            " Action ",
            "",
            "Action,,Drama",
            "Ação, Ficção_científica",
            "Action\tDrama",
            "Action.Drama",
            "_Action_",
            "Action, Drama, Action",
            "Комедия, драма",
            "Action - Drama",
            "Action+Drama",
            "a_b__c",
            "Action\nDrama",
            "Drama, Action",
            "Action,Drama|Comedy/Horror",
        ],
    ),
    // `validate` with `Science_Fiction` allowed (immortuos): what it gives back, in `.Result` of a
    // plain field echoed in the title.
    (
        "validstr",
        "title",
        &[
            "Action, Science Fiction",
            "Action, Science_Fiction",
            "science_fiction",
            "Comedy|Action",
            "Drama, Thriller",
            "Hip/Hop, Action",
            "ACTION, comedy",
            "Action Comedy",
            "x264, Action",
        ],
    ),
    // Tags from the upload factor.
    ("upfactorstr", "attr:tag", &["0", "0.5", "1", "1.5", "2", "3", "0.0", "2.0", "-1", "free"]),
    // Tags from the description (`internal` seen on "Internal | ..." descriptions).
    (
        "descstr",
        "attr:tag",
        &[
            "Internal",
            "internal",
            "INTERNAL",
            "Internal | x",
            "x | Internal",
            "x Internal y",
            "Internals",
            "not-internal",
            "Scene",
            "Exclusive",
            "Freeleech",
            "Golden Popcorn",
            "Approved",
            "Nuked",
            "DoubleUpload",
        ],
    ),
];

/// Magnet links on `dredgrprobemagnet`'s one row, as the download link (`dl`) or the magnet field
/// (`mg`), with no `infohash` field: the hash Prowlarr takes from each (one indexer per page).
const MAGNET_PROBES: &[(&str, &str)] = &[
    ("dl", "magnet:?xt=1001"),
    ("dl", "magnet:?xt=urn:btih:ABCDEF0123456789ABCDEF0123456789ABCDEF01&dn=x"),
    ("dl", "magnet:?dn=x&xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01"),
    ("dl", "magnet:?xt=urn:sha1:ABC"),
    ("dl", "magnet:?xt=urn:btmh:1220aa"),
    ("dl", "magnet:?xt=urn:btih:"),
    ("dl", "MAGNET:?xt=urn:btih:abc"),
    ("dl", "magnet:?XT=urn:btih:abc"),
    ("dl", "magnet:?dn=only"),
    ("dl", "magnet:xt=urn:btih:abc"),
    ("dl", "magnet:?xt=urn:btih:abc%20def&dn=y"),
    ("dl", "magnet:?xt.1=urn:btih:abc"),
    ("dl", "magnet:?xt=urn:btih:abc&xt=urn:btih:def"),
    ("dl", "magnet:?xt=urn:btih:abc#frag"),
    ("dl", "http://x.invalid/get?xt=urn:btih:abc"),
    ("mg", "magnet:?xt=1001"),
    ("mg", "magnet:?xt=urn:sha1:ABC"),
    ("mg", "magnet:?xt=urn:btih:abc&xt=urn:btih:def"),
    ("mg", "MAGNET:?xt=urn:btih:abc"),
];

/// Rows of `dredgrprobenolink`, one per page: which rows without a download link Prowlarr keeps.
const NOLINK_PROBES: &[&str] = &[
    r#"{"dt": "details.php?id=1"}"#,
    r#"{}"#,
    r#"{"dl": "", "dt": "details.php?id=1"}"#,
    r#"{"ih": "", "dt": "details.php?id=1"}"#,
    r#"{"dl": "dl.php?id=1"}"#,
    r#"{"mg": "magnet:?xt=urn:btih:9e3779b99e3779b99e3779b99e3779b99e3779b9"}"#,
    r#"{"dl": "", "ih": ""}"#,
    r#"{"dl": " ", "dt": "details.php?id=1"}"#,
    r#"{"dt": ""}"#,
    r#"{"dl": "dl.php?id=1", "ih": "", "dt": "details.php?id=1"}"#,
    r#"{"dl": "", "ih": "", "dt": "details.php?id=1"}"#,
    r#"{"ih": "9e3779b99e3779b99e3779b99e3779b99e3779b9"}"#,
    r#"{"ih": "9e3779b99e3779b99e3779b99e3779b99e3779b9", "dt": "details.php?id=1"}"#,
    r#"{"dl": "", "ih": "9e3779b99e3779b99e3779b99e3779b99e3779b9", "dt": "details.php?id=1"}"#,
];

/// The rows of [`NOLINK_PROBES`] again on twins of `dredgrprobenolink` (`type: private`) that
/// differ only in `type`: whether Prowlarr makes a magnet link of an info hash depends on it
/// and the rest should not.
const NOLINK_TWINS: &[(&str, u8)] = &[("dredgrprobenolinkpub", 1), ("dredgrprobenolinksemi", 30)];

/// Link values on `dredgrprobelinks`' one row, as the poster (`po`), download link (`dl`),
/// details page (`dt`) or comments page (`cm`): which ones Prowlarr writes, refuses or fails the
/// search on. One indexer per page.
const LINK_PROBES: &[(&str, &str)] = &[
    ("po", "https:http://img.invalid/a.jpg"),
    ("po", "http:/img.invalid/a.jpg"),
    ("po", "http:img.invalid/a.jpg"),
    ("po", "//img.invalid/a.jpg"),
    ("po", "/a.jpg"),
    ("po", "a.jpg"),
    ("po", "ftp://img.invalid/a.jpg"),
    ("po", "javascript:void(0)"),
    ("po", "data:image/png;base64,AAAA"),
    ("po", "mailto:a@img.invalid"),
    ("po", "http://"),
    ("po", "http://img .invalid/a.jpg"),
    ("po", "http://img.invalid/a b.jpg"),
    ("po", "http://img.invalid:99999/a.jpg"),
    ("po", "HTTP://IMG.INVALID/A.jpg"),
    ("po", "x:y"),
    ("po", "#"),
    ("po", "http://[::1]/a.jpg"),
    ("dl", "https:http://dl.invalid/a.torrent"),
    ("dl", "http:/dl.invalid/a.torrent"),
    ("dl", "javascript:void(0)"),
    ("dl", "http://"),
    ("dl", "http://dl .invalid/a.torrent"),
    ("dl", "HTTP://DL.INVALID/A.torrent"),
    ("dl", "x:y"),
    ("dt", "https:http://dt.invalid/a"),
    ("dt", "javascript:void(0)"),
    ("dt", "http://"),
    ("dt", "x:y"),
    ("cm", "https:http://cm.invalid/a"),
    ("cm", "javascript:void(0)"),
    ("cm", "x:y"),
    // The edges of the model built from the values above.
    ("po", "https:/img.invalid/a.jpg"),
    ("po", "https:img.invalid/a.jpg"),
    ("po", "HTTP:/img.invalid/a.jpg"),
    ("po", "xy:z"),
    ("po", "c:\\a.jpg"),
    ("po", "http://img.invalid:80/a.jpg"),
    ("po", "http://img.invalid:/a.jpg"),
    ("po", "http://img.invalid:8080/a.jpg"),
    ("po", "https://img.invalid:443/a.jpg"),
    ("po", "http://img_1.invalid/a.jpg"),
    ("po", "http://img!.invalid/a.jpg"),
    ("po", "http://img.invalid\\a.jpg"),
    ("po", "\\a.jpg"),
    ("po", "http://Bücher.invalid/a.jpg"),
    ("po", "http://user:pw@IMG.invalid/a.jpg"),
    ("po", "http:///a.jpg"),
    ("po", "ftp:img.invalid/a.jpg"),
    ("po", "ws://IMG.invalid/a"),
    ("po", "http://img%20x.invalid/a.jpg"),
    ("po", "http://img.invalid./a.jpg"),
    ("po", "http://img.invalid/../a.jpg"),
    ("po", "http://img.invalid/b/./c/../a.jpg?x=1#f"),
    ("po", "http://1.2.3.4/a.jpg"),
    ("po", "http://img.invalid?x=1"),
    ("dl", "http://dl.invalid:80/a.torrent"),
    ("dl", "https:/dl.invalid/a.torrent"),
    ("dt", "HTTP:/dt.invalid/a"),
    // Default ports of other schemes, `\` in an absolute path, inside a relative one, in a query
    // and after a drive letter, a drive letter's case, hosts with capitals outside ASCII;
    // `.Result` of each link shows in the description.
    ("po", "ftp://img.invalid:21/a.jpg"),
    ("po", "ftp://img.invalid:80/a.jpg"),
    ("po", "ws://img.invalid:80/a"),
    ("po", "wss://img.invalid:443/a"),
    ("po", "ws://img.invalid:443/a"),
    ("po", "gopher://img.invalid:70/a"),
    ("po", "telnet://img.invalid:23/"),
    ("po", "ldap://img.invalid:389/a"),
    ("po", "nntp://img.invalid:119/a"),
    ("po", "news://img.invalid:119/a"),
    ("po", "xy://img.invalid:80/a"),
    ("po", "http://img.invalid/b\\a.jpg"),
    ("po", "b\\c\\a.jpg"),
    ("po", "a.jpg?x=\\y"),
    ("po", "http://img.invalid/a.jpg?x=\\y"),
    ("po", "c:\\b\\a.jpg"),
    ("po", "C:\\a.jpg"),
    ("po", "c:/a.jpg"),
    ("po", "http://ÄPFEL.invalid/a.jpg"),
    ("po", "http://ΣΑ.invalid/a.jpg"),
    ("dl", "ftp://dl.invalid:21/a.torrent"),
    ("dl", "http://dl.invalid/b\\a.torrent"),
    ("dl", "http://dl.invalid/ä b.torrent"),
    ("dt", "http://dt.invalid/b\\a"),
    ("cm", "http://cm.invalid:80/b\\a"),
    ("cm", "http://CM.invalid/ä b"),
    ("po", "https://img.invalid/b\\a.jpg"),
    ("po", "ftp://img.invalid/b\\a.jpg"),
    ("po", "ws://img.invalid/b\\a"),
    ("po", "gopher://img.invalid/b\\a"),
    ("po", "xy://img.invalid/b\\a"),
    ("po", "HTTP://img.invalid/b\\a.jpg"),
    ("po", "http://ŒUF.invalid/a.jpg"),
    ("po", "http://ДОМ.invalid/a.jpg"),
    ("po", "http://ÀÞ.invalid/a.jpg"),
    ("po", "http://Σα.invalid/a.jpg"),
    ("po", "http://ДОМ.INVALID/a.jpg"),
    ("po", "http://ДОМa.invalid/a.jpg"),
    ("po", "http://ДОМA.invalid/a.jpg"),
    ("po", "http://İSTANBUL.invalid/a.jpg"),
    ("po", "http://ÄÖ.invalid/a.jpg"),
    ("po", "http://u:P@ДОМ.invalid/a.jpg"),
    ("po", "telnet://img.invalid/b\\a"),
    ("po", "ldap://img.invalid/b\\a"),
    ("po", "nntp://img.invalid/b\\a"),
    ("po", "news://img.invalid/b\\a"),
    ("po", "wss://img.invalid/b\\a"),
    ("po", "gopher://img.invalid/b\\a?x=\\y"),
];

/// Rows of `dredgrprobenolinkreq` (a required `infohash`), one per page: an empty hash is written
/// when the field is required (not when it is optional, `dredgrprobenolink`).
const NOLINK_REQ_PROBES: &[&str] = &[r#"{"ih": "", "dt": "details.php?id=1"}"#];

/// Rows of `dredgrprobedefault`, one per page: a size of 0, a `default` naming a missing field.
const DEFAULT_PROBES: &[&str] = &[
    r#"{"s": "0", "d": "x"}"#,
    r#"{"s": "1 GB"}"#,
    r#"{"s": "1 GB", "d": "x"}"#,
    r#"{"d": "x"}"#,
    r#"{"s": "1 GB", "d": "x", "nos": "2 GB"}"#,
];

/// Seeders and leechers of `dredgrprobepeers`, one row per page: the 5,000,000 cap and peers.
const PEERS_PROBES: &[(&str, &str)] = &[
    ("1", "6000000"),
    ("10", "4999999"),
    ("5000000", "5000000"),
    ("0", "5000000"),
    ("3", "4999999"),
    ("4999999", "4999999"),
    ("6000000", "2"),
];

/// JSON numbers as a site writes them, read by `dredgrprobenum` into the title and the download
/// factor: one indexer per page, one row per number (a number Prowlarr cannot read fails its page).
const NUMBER_PROBES: &[&[&str]] = &[
    &[
        "0.00001",
        "1e-5",
        "1E-05",
        "0.000015",
        "0.0001",
        "0.00009999",
        "1.5e-7",
        "-0.00001",
        "0.5",
        "2.50",
        "12",
        "1.0",
        "1e2",
        "-0.0",
        "123456789012345.6",
        "1234567890123456.0",
        "1e15",
        "1e16",
        "1e21",
        "12345678901234567890.0",
        "0",
        "1e17",
        "1.5e17",
        "123456789012345678.0",
        "1e-4",
        "1.7976931348623157e308",
        "5e-324",
        "0.1",
        "-1.5e-10",
    ],
    &["9223372036854775807", "-9223372036854775808"],
    &["9223372036854775808"],
    &["-9223372036854775809"],
    &["100000000000000000000"],
];

/// Rows of `dredgrprobefilter`, one per page: date filters and readers on text that HTML corpus
/// pages give them, and a tracker category id in another case.
const FILTER_PROBES: &[&str] = &[
    r#"{"fz": "Today 22:30 +08:00"}"#,
    r#"{"fz": "Yesterday 22:30 +08:00"}"#,
    r#"{"fz": "Today 22:30:05 +08:00"}"#,
    r#"{"fz": "Today 22:30"}"#,
    r#"{"fz": "Yesterday 22:30"}"#,
    r#"{"fz": "Today, 22:30"}"#,
    r#"{"fz": "Today at 22:30"}"#,
    r#"{"fz": "today 08:05 -07:00"}"#,
    r#"{"fz": "yesterday"}"#,
    r#"{"fz": "today"}"#,
    r#"{"fz": "Tomorrow"}"#,
    r#"{"tp": "X 08:05"}"#,
    r#"{"tp": "X08:05"}"#,
    r#"{"tp": "X 8:05"}"#,
    r#"{"dt": "Today 22:30+01:00"}"#,
    r#"{"dt": "Today 13:30:04+01:00"}"#,
    r#"{"dt": "Yesterday 09:10:10+01:00"}"#,
    r#"{"dt": "Today 22:30"}"#,
    r#"{"dt": "Yesterday 22:30 +01:00"}"#,
    r#"{"dp": "X 08:05"}"#,
    r#"{"dp": "X 8:05"}"#,
    r#"{"dt": "Today 22:30+08:00"}"#,
    r#"{"dt": "Yesterday 10:00 -05:00"}"#,
    r#"{"ct": "other"}"#,
    r#"{"ct": "OTHER"}"#,
    r#"{"ct": "Other"}"#,
    r#"{"cd": "Séries HD"}"#,
    r#"{"cd": "séries hd"}"#,
    r#"{"cd": "SéRIES HD"}"#,
    r#"{"cd": "SÉRIES HD"}"#,
    r#"{"ct": "Ärger"}"#,
    r#"{"ct": "ärger"}"#,
    r#"{"ct": "ÄRGER"}"#,
    // Which case fold: `ß` against `SS` and the capital `ẞ`, dotless `ı` and dotted `İ` against
    // `I`, the long `ſ` against `S`, the Kelvin sign against `K`.
    r#"{"ct": "STRASSE"}"#,
    r#"{"ct": "Strasse"}"#,
    r#"{"ct": "straße"}"#,
    r#"{"ct": "STRAẞE"}"#,
    r#"{"ct": "ıris"}"#,
    r#"{"ct": "İRİS"}"#,
    r#"{"ct": "iris"}"#,
    r#"{"ct": "ſub"}"#,
    r#"{"ct": "\u212aino"}"#,
    // `timeago`: calendar or 30-day months and 365-day years, exact durations or the
    // wall clock across the end of summer time (late October), texts without an amount, words
    // it does not know; and the general date reader on the same texts.
    r#"{"ta": "2 months ago"}"#,
    r#"{"ta": "1 month ago"}"#,
    r#"{"ta": "1 year ago"}"#,
    r#"{"ta": "8 weeks ago"}"#,
    r#"{"ta": "4.1 weeks ago"}"#,
    r#"{"ta": "60 days ago"}"#,
    r#"{"ta": "3 hours ago"}"#,
    r#"{"ta": "1 day 2 hours ago"}"#,
    r#"{"ta": "an hour ago"}"#,
    r#"{"ta": "2 mo ago"}"#,
    r#"{"ta": "1.5 months ago"}"#,
    r#"{"ta": "yesterday"}"#,
    r#"{"ta": "sometime"}"#,
    r#"{"ta": "just now"}"#,
    r#"{"ta": "2 parsecs ago"}"#,
    r#"{"ta": "Uploaded 3 days ago"}"#,
    r#"{"ta": "3 days"}"#,
    r#"{"dt": "2 months ago"}"#,
    r#"{"dt": "8 weeks ago"}"#,
    r#"{"dt": "yesterday"}"#,
    // Which texts the general reader and `fuzzytime` take as time-ago texts, and how.
    r#"{"dt": "an hour ago"}"#,
    r#"{"dt": "1.5 months ago"}"#,
    r#"{"dt": "2 parsecs ago"}"#,
    r#"{"dt": "Uploaded 3 days ago"}"#,
    r#"{"dt": "3 days"}"#,
    r#"{"dt": "sometime"}"#,
    r#"{"dt": "2 mo ago"}"#,
    r#"{"dt": "1 day 2 hours ago"}"#,
    r#"{"dt": "just now"}"#,
    r#"{"dt": "4.1 weeks ago"}"#,
    r#"{"dt": "3 hours"}"#,
    r#"{"fa": "2 months ago"}"#,
    r#"{"fa": "an hour ago"}"#,
    r#"{"fa": "1.5 months ago"}"#,
    r#"{"fa": "2 parsecs ago"}"#,
    r#"{"fa": "8 weeks ago"}"#,
    r#"{"fa": "3 days"}"#,
    r#"{"fa": "Uploaded 3 days ago"}"#,
    r#"{"fa": "sometime"}"#,
];

/// Texts of the `diacritics` probe, one row each on one page: what the filter removes
/// (Cyrillic `й`/`ё`, two marks on a letter, Greek, Hebrew and Arabic points, Thai and Japanese
/// voicing marks), what it keeps or should not touch (letters without a decomposition,
/// compatibility forms, spacing marks of Indic scripts, enclosing marks, marks outside the BMP,
/// variation selectors), canonical singletons (Angstrom, Ohm, Kelvin, a CJK compatibility
/// ideograph), text not in NFC (decomposed letters, a lone mark first, Hangul jamo, Indic two-part
/// vowels, also with a removed mark between the parts) and marks assigned in Unicode 15.0 (U+0ECE)
/// and 16.0 (U+0897), which tell the Unicode version of Prowlarr's tables.
const DIACRITICS_PROBES: &[&str] = &[
    "Ёлка йод ЙЁ ёжик Йошкар-Ола",
    "Café naïve résumé Åström Ñandú ŠĐČŽšđčćž",
    "Đorđe Øresund Łódź straße æœ ı ħ ŧ",
    "ﬁ ² ½ Ⅻ ｶﾞ ㌀",
    "Tiếng Việt ệ ỗ ẫ",
    "άέήίόύώ ΐ ΰ Ϊ",
    "שָׁלוֹם",
    "مُحَمَّد",
    "हिन्दी क़ ज़",
    "বাংলা ো \u{09C7}\u{09BE} கொ \u{0BC6}\u{0BBE}",
    "a\u{20DD} 1\u{FE0F}\u{20E3} ❤\u{FE0F} ❤\u{FE0E}",
    "a\u{1D167}b \u{11001}x \u{E0100}y 👍🏽",
    "한국어 \u{1100}\u{1161}\u{11A8} \u{AC00}\u{11A8}",
    "e\u{0301} \u{0301}abc x \u{0301} A\u{030A}\u{0301}",
    "ภาษาไทย น้ำ",
    "\u{0344} \u{0F73} \u{0387} \u{212B} \u{2126} \u{212A} \u{F900}",
    "ガギグ パピプ ヴ が ぱ",
    "\u{302E}가 \u{1D15E} \u{1D160}",
    "Ölçek 2024 S01E02 1080p",
    "\u{0897}a \u{0898}b \u{1AB0}c \u{0315}\u{0300}",
    "ǅ ǈ Ǆ ǲ",
    "o\u{0328}\u{0304} \u{01ED} q\u{0307}\u{0323} \u{1E0B}\u{0323}",
    "\u{0ECE}a \u{0CF3}b \u{1DFA}c \u{09C7}\u{0981}\u{09BE} \u{1100}\u{0301}\u{1161} \u{AC00}\u{0301}\u{11A8}",
];

/// `andmatch` probes: the definitions, each its own indexer on the one page of
/// [`ANDMATCH_TITLES`].
const ANDMATCH_PROBES: &[&str] = &["dredgrprobeandmatch", "dredgrprobeandmatchn", "dredgrprobeandmatchkw"];

/// The titles of the `andmatch` probes' page, made so that each query below keeps a different
/// set under the row filter alone and under the row filter followed by the term filter of
/// Prowlarr's native trackers (`term::Words`): word order, words run together, short and common
/// words, a word changed by `keywordsfilters`, case outside ASCII, punctuation.
const ANDMATCH_TITLES: &[&str] = &[
    "Hello World 1080p",
    "hello.world.S01E02.720p",
    "World Hello",
    "HelloWorld",
    "Hello",
    "Bonjour World",
    "Hello Bonjour World",
    "The Show S01E02 720p",
    "The Show S03 1080p",
    "Daily Show 2024.01.15",
    "The Matrix 1999",
    "Matrix Reloaded",
    "Spider-Man 2002",
    "Ünïcode Hello World 2024 more's",
    "x264 release",
    "Of The An",
    "CAFÉ Straße",
    "a b c release",
    "Alpha Beta",
    "Spider Man Homecoming",
    "spiderman",
];

/// The `andmatch` probes' own queries (beside the matrix's keyword cases, which they also run):
/// only short words, only common words, three words of which a title holds two, a hyphen, case
/// and `ß` outside ASCII, one word, words with their order changed.
fn andmatch_cases() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        ("and-short", vec![("t", "search"), ("q", "a b")]),
        ("and-common", vec![("t", "search"), ("q", "the of")]),
        ("and-three", vec![("t", "search"), ("q", "hello world bonjour")]),
        ("and-dash", vec![("t", "search"), ("q", "Spider-Man")]),
        ("and-case", vec![("t", "search"), ("q", "CAFÉ strasse")]),
        ("and-one", vec![("t", "search"), ("q", "matrix")]),
        ("and-order", vec![("t", "search"), ("q", "world HELLO")]),
        ("and-shortmix", vec![("t", "search"), ("q", "a matrix")]),
    ]
}

/// The `maxage` cases, on [`MAXAGE_SITE`] only (beside its RSS case): a keyword search and an
/// RSS one, a TV search, and `maxage=0`.
fn maxage_cases() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        ("maxage-1", vec![("t", "search"), ("q", "x"), ("maxage", "1")]),
        ("maxage-rss", vec![("t", "search"), ("maxage", "3")]),
        ("maxage-tv", vec![("t", "tvsearch"), ("q", "x"), ("maxage", "2")]),
        ("maxage-0", vec![("t", "search"), ("q", "x"), ("maxage", "0")]),
    ]
}

/// The site of the `maxage` cases: `dredgrbenchjson` on a page whose rows are dated relative to
/// the recording's start ([`MAXAGE_AGES`]).
const MAXAGE_SITE: &str = "cmpmaxage";

/// The ages of [`MAXAGE_SITE`]'s rows in seconds, one row each (negative: in the future). Each
/// at least 30 min from a whole number of days and from that plus an hour (Prowlarr's cut, the
/// rig zone's offset: [`OLDER_WHERE_PROWLARR_KEEPS`]), so the minutes the run takes to reach the
/// cases move none across a boundary; one row inside that hour for each of 1, 2 and 3 days.
const MAXAGE_AGES: &[i64] = &[
    -7_200, 3_600, 82_800, 84_600, 88_200, 91_800, 169_200, 174_600, 178_200, 255_600, 261_000, 264_600, 864_000,
    34_560_000,
];

/// Rows Prowlarr keeps and dredgr drops as older than `maxage` days, by title
/// (`verify/EXPLAINED.toml` `maxage-whole-days`): Prowlarr cuts an hour past `maxage`
/// days, the rig zone's offset from UTC.
const OLDER_WHERE_PROWLARR_KEEPS: &[(&str, &str)] = &[
    ("maxage-1 on cmpmaxage", "Aged Release 5 x 1080p"),
    ("maxage-tv on cmpmaxage", "Aged Release 8 x 1080p"),
    ("maxage-rss on cmpmaxage", "Aged Release 11 x 1080p"),
];

/// Prowlarr's `items` for `case` without the rows [`OLDER_WHERE_PROWLARR_KEEPS`] holds for it;
/// an error when one is not among them or not in the hour before `maxage`'s cut at `clock`.
fn without_kept_older(case: &str, mut items: Vec<Item>, query: &Query, clock: &Clock<'_>) -> Result<Vec<Item>, String> {
    for &(_, title) in OLDER_WHERE_PROWLARR_KEEPS.iter().filter(|(c, _)| *c == case) {
        let Some(i) = items.iter().position(|it| it.get("title").map(String::as_str) == Some(title)) else {
            return Err(format!("{case}: in OLDER_WHERE_PROWLARR_KEEPS, but Prowlarr dropped {title}"));
        };
        let published = items[i].get("pubDate").and_then(|d| date::parse_loose(d, clock).ok()).map(|t| t.0);
        let cut = query.oldest(clock.now).map(|t| t.0);
        match (published, cut) {
            (Some(p), Some(c)) if p < c && p >= c - 3_600 => _ = items.remove(i),
            _ => {
                return Err(format!(
                    "{case}: {title} (published {published:?}) is not in the hour before the cut at {cut:?}"
                ));
            }
        }
    }
    Ok(items)
}

/// [`MAXAGE_SITE`]'s page: [`MAXAGE_AGES`] before `now`, in the bench site's JSON.
fn maxage_page(now: i64) -> String {
    let rows: Vec<String> = MAXAGE_AGES
        .iter()
        .enumerate()
        .map(|(i, age)| {
            let id = i + 1;
            format!("{{\"id\":{id},\"name\":\"Aged Release {id} x 1080p\",\"size\":{},\"seeders\":{id},\"leechers\":1,\"completed\":2,\"created_unix\":{},\"category_id\":{},\"info_hash\":\"{:040x}\",\"freeleech\":0}}", 1_000_000_000 + id, now - age, 1 + i % 2, id)
        })
        .collect();
    format!("{{\"data\":[{}],\"total\":{}}}", rows.join(","), rows.len())
}

/// The matrix's cases the `andmatch` probes run besides their own.
const ANDMATCH_MATRIX: &[&str] = &[
    "rss",
    "keyword",
    "punctuation",
    "tv-episode",
    "tv-season",
    "tv-daily",
    "movie-ids",
    "movie-keyword",
    "cat-parent",
];

/// Rows of `dredgrprobeqs`, one per page: a `querystring` whose key the link lacks.
const QS_PROBES: &[&str] = &[
    r#"{}"#,
    r#"{"q1": "x.php?b=1"}"#,
    r#"{"q1": "x.php"}"#,
    r#"{"q1": "x.php?a="}"#,
    r#"{"q2": "x.php?b=1"}"#,
    r#"{"q2": "x.php?b=1&a=5"}"#,
    r#"{"sz": "x.php?t=1"}"#,
    r#"{"sz": "x.php?s=2%20GB"}"#,
    r#"{"se": "x.php?t=1"}"#,
    r#"{"se": "x.php?s="}"#,
];

/// HTML probe definitions and their modes, each with the page it is served
/// (`rig/pages/<probe>-<page>.html`). While Prowlarr adds the indexers, every mode is served the
/// first page of its definition, because Prowlarr refuses an indexer whose add-time search fails
/// or finds nothing; the pages under test are put in place afterwards.
const HTML_PROBES: &[(&str, &[(&str, &str)])] = &[
    (
        "dredgrprobehtml",
        &[
            ("main", "main"),
            ("emptyreq", "main"),
            ("noattrreq", "main"),
            ("error", "error"),
            ("error2", "error2"),
            ("errornorows", "errornorows"),
            ("norows", "norows"),
            ("garbage", "garbage"),
        ],
    ),
    ("dredgrprobeafter", &[("even", "even"), ("odd", "odd")]),
    ("dredgrprobedh", &[("plain", "plain"), ("orphan", "orphan"), ("both", "both"), ("nonsib", "nonsib")]),
    ("dredgrprobedate", &[("iso", "iso"), ("rfc", "rfc"), ("other", "other")]),
    ("dredgrprobeselres", &[("main", "main")]),
    ("dredgrprobepre", &[("main", "main"), ("nomatch", "nomatch"), ("empty", "empty")]),
    ("dredgrprobepretpl", &[("main", "main"), ("nrraw", "nrraw"), ("nrpre", "nrpre")]),
    ("dredgrprobedom", &[("main", "main"), ("deep", "deep"), ("shadow", "shadow"), ("xmp", "xmp")]),
    (
        "dredgrprobenest",
        &[
            ("main", "main"),
            ("a510", "a510"),
            ("a509", "a509"),
            ("a511", "a511"),
            ("a600", "a600"),
            ("b510", "b510"),
            ("b505", "b505"),
            ("c510", "c510"),
            ("e510", "e510"),
            ("e505", "e505"),
            ("f505", "f505"),
            ("f508", "f508"),
            ("f510", "f510"),
            ("g506", "g506"),
            ("h506", "h506"),
        ],
    ),
];

/// A row of `dredgrprobecats`: the members it sets, with their values.
type CatsRow = &'static [(&'static str, &'static str)];

/// The sites of `dredgrprobecats`, RSS only, each with its rows: the members `c` and `c2` (its
/// `category` fields), `d` and `d2` (its `categorydesc` ones), `t2` (`title|append`) a row sets.
/// `probecatscomma`: a description holding a comma that a mapping has whole; `probecatswhole`,
/// searched before it, its twin ([`TWINS`]).
const CATS_PROBES: &[(&str, &[CatsRow])] = &[
    (
        "probecats",
        &[
            &[("c", "1,2")],
            &[("c", " 1 , 2 ")],
            &[("c", "1,1")],
            &[("c", "1,9")],
            &[("c", "9")],
            &[("c", ",")],
            &[("c", "1,,2")],
            &[("c", "1"), ("c2", "2"), ("t2", " more")],
            &[("c", "1,2"), ("c2", "2,3")],
            &[("c2", "2")],
            &[("d", "Films,Series")],
            &[("d", " Films , Series ")],
            &[("d", "Films,Films")],
            &[("d", "Films,Nope")],
            &[("d", "Nope")],
            &[("d", "Films"), ("d2", "Series")],
            &[("c", "1"), ("d", "Series")],
            &[("c", "2"), ("d", "Nope")],
            &[("c", "9"), ("d", "Films")],
        ],
    ),
    ("probecatswhole", &[&[("d", "Retro Classic")], &[("c", "1"), ("d", "Retro Classic")]]),
    ("probecatscomma", &[&[("d", "Retro, Classic")], &[("c", "1"), ("d", "Retro, Classic")]]),
];

/// One-indexer probes of `preprocessingfilters` and `noResultsMessage`, RSS only: the
/// definition, the page it is added with, the page it is searched on and their content type.
/// `preprocessingfilters` on a JSON and an XML path; `noResultsMessage` on an HTML and an XML
/// page that has rows and the message.
const ONE_PAGE_PROBES: &[(&str, &str, &str, &str)] = &[
    ("dredgrprobeprejson", "probeprejson-main.json", "probeprejson-main.json", "application/json"),
    ("dredgrprobeprexml", "probeprexml-main.xml", "probeprexml-main.xml", "application/rss+xml; charset=utf-8"),
    ("dredgrprobenrhtml", "probenr-main.html", "probenr-msg.html", "text/html; charset=utf-8"),
    ("dredgrprobenrxml", "probenr-main.xml", "probenr-msg.xml", "application/rss+xml; charset=utf-8"),
    ("dredgrprobeif", "probeif-main.json", "probeif-main.json", "application/json"),
];

/// Modes of the XML probe (`dredgrprobexml`), each served `rig/pages/probexml-<mode>.xml` as
/// `application/rss+xml`; while Prowlarr adds the indexers every mode is served `main`.
const XML_PROBE_MODES: &[&str] = &[
    "main",
    "nbsp",
    "amp",
    "html",
    "truncated",
    "mismatch",
    "trailing",
    "leadws",
    "bom",
    "defns",
    "nodecl",
    "doctype",
    "doctypepub",
    "doctypeint",
    "ctrl",
    "ctrlref",
    "dupattr",
    "unquoted",
    "ltattr",
    "undeclns",
    "errorpage",
    "errorrows",
    "norows",
    "garbage",
    "empty",
    "deep",
    "deeper",
    "entityfit",
    "entitybig",
];

/// Cases where Prowlarr fails the search and dredgr deliberately reads the page, with the number
/// of releases dredgr must find instead (`verify/EXPLAINED.toml`): well-formed XML that
/// starts with a byte order mark.
const READ_WHERE_PROWLARR_FAILS: &[(&str, usize)] = &[("rss on probexmlbom", 2)];

/// Cases whose Prowlarr items hold a text that dredgr deliberately reads otherwise
/// (`verify/EXPLAINED.toml`): (case, Prowlarr's text, dredgr's). Prowlarr's items must hold the
/// text, else the entry is stale.
/// - `xml-entity-char-ref`: a general entity of the DOCTYPE's internal subset, whose character
///   references Prowlarr leaves as text and dredgr expands where the entity is declared, as XML
///   1.0 (4.5) has it.
/// - `contains-cdata`: `:contains("720p")` on an element whose text is CDATA (row 1's `cdc`),
///   which Prowlarr 3.1 does not see: its field is `NONE` and its `case` falls to `*` (`sd`).
/// - `querystring-site-encoding`: a `querystring` value with escapes that are not UTF-8 on a
///   single-byte site (the encoding probe's `q`), which Prowlarr leaves as written and dredgr
///   reads in the site's encoding.
#[cfg(test)]
const TEXT_WHERE_PROWLARR_DIFFERS: &[(&str, &str, &str)] = &[
    ("rss on probexmldoctype", "&#160;", "\u{a0}"),
    ("rss on probexmlmain", "|NONE|sd", "|a 720p|hd"),
    ("keyword on probexmlmain", "|NONE|sd", "|a 720p|hd"),
    ("rss on probeencdec", "q=%CF%F0%E8 %E2%E5%F2", "q=При вет"),
    ("rss on probeencdec", "q=%DE%F3%DF", "q=ЮуЯ"),
    ("rss on probeencdec", "q=%C3x%C3(", "q=ГxГ("),
    ("rss on probeenclatin1dec", "q=%CF%F0%E8 %E2%E5%F2", "q=Ïðè âåò"),
    ("rss on probeenclatin1dec", "q=%DE%F3%DF", "q=Þóß"),
    ("rss on probeenclatin1dec", "q=%C3x%C3(", "q=ÃxÃ("),
    ("rss on probeenclatin2dec", "q=%CF%F0%E8 %E2%E5%F2", "q=Ďđč âĺň"),
    ("rss on probeenclatin2dec", "q=%DE%F3%DF", "q=Ţóß"),
    ("rss on probeenclatin2dec", "q=%C3x%C3(", "q=ĂxĂ("),
];

/// Prowlarr's `items` of `case` with each text [`TEXT_WHERE_PROWLARR_DIFFERS`] holds for it
/// replaced by dredgr's.
#[cfg(test)]
fn with_declared_text(case: &str, mut items: Vec<Item>) -> Result<Vec<Item>, String> {
    for &(_, theirs, ours) in TEXT_WHERE_PROWLARR_DIFFERS.iter().filter(|(c, _, _)| *c == case) {
        if !items.iter().any(|i| i.values().any(|v| v.contains(theirs))) {
            return Err(format!("{case}: in TEXT_WHERE_PROWLARR_DIFFERS, but Prowlarr's items lack {theirs:?}"));
        }
        items = items.into_iter().map(|i| i.into_iter().map(|(k, v)| (k, v.replace(theirs, ours))).collect()).collect();
    }
    Ok(items)
}

/// Cases where Prowlarr fails the search on a row it cannot read and dredgr deliberately leaves
/// such rows out and answers the others (`verify/EXPLAINED.toml` `rows-left-out`):
/// (case, releases dredgr keeps, rows it leaves out). `probefailfield`: a required field that
/// finds something on one row of twelve (Prowlarr refuses even to add the indexer).
/// `probeafterodd`: `rows.after: 1` and a last torrent without its second row.
const LEFT_OUT_WHERE_PROWLARR_FAILS: &[(&str, usize, usize)] =
    &[("rss on probefailfield", 1, 11), ("rss on probeafterodd", 2, 1)];

/// Whether dredgr's answer is the one [`READ_WHERE_PROWLARR_FAILS`] or
/// [`LEFT_OUT_WHERE_PROWLARR_FAILS`] holds for `case`, where Prowlarr failed; `None` when the case
/// is in neither.
fn read_as_declared(case: &str, o: &dredgr_engine::search::Outcome) -> Option<Result<(), String>> {
    let left_out = o.unread.as_ref().map_or(0, |u| u.rows);
    let (kept, left) = READ_WHERE_PROWLARR_FAILS
        .iter()
        .find(|(l, _)| *l == case)
        .map(|&(_, n)| (n, 0))
        .or_else(|| LEFT_OUT_WHERE_PROWLARR_FAILS.iter().find(|(l, ..)| *l == case).map(|&(_, n, u)| (n, u)))?;
    Some(if (o.releases.len(), left_out) == (kept, left) {
        Ok(())
    } else {
        Err(format!(
            "{case}: dredgr read {} releases and left out {left_out} rows where Prowlarr fails, {kept} and {left} expected",
            o.releases.len()
        ))
    })
}

/// Cases where Prowlarr answers "no results" and dredgr deliberately fails the search, with the
/// failure dredgr must give instead (`verify/EXPLAINED.toml`): a page without rows
/// whose `search.error` check matches, or an XML path's Torznab `<error>` alone.
const FAILED_WHERE_PROWLARR_FINDS_NOTHING: &[(&str, &str)] = &[
    ("rss on probexmlerrorpage", "the site says: Incorrect user credentials"),
    ("rss on probehtmlerrornorows", "the site says: No results for this search"),
];

/// Whether dredgr's failure is the one [`FAILED_WHERE_PROWLARR_FINDS_NOTHING`] holds for `case`
/// where Prowlarr found `items` items; `None` when the case is not listed there.
fn failed_as_declared(case: &str, items: usize, e: &dredgr_engine::search::SearchError) -> Option<Result<(), String>> {
    let &(_, want) = FAILED_WHERE_PROWLARR_FINDS_NOTHING.iter().find(|(l, _)| *l == case)?;
    Some(match e {
        _ if items != 0 => Err(format!("{case}: Prowlarr found {items} items where it should find none")),
        dredgr_engine::search::SearchError::SiteSays(_) if e.to_string() == want => Ok(()),
        _ => Err(format!("{case}: dredgr failed with `{e}`, `{want}` expected")),
    })
}

/// Sites whose answer from Prowlarr is deliberately not dredgr's, each with its twin, a site
/// serving the same in a form Prowlarr reads right: dredgr's items must be the twin's Prowlarr
/// items moved to this site ([`as_twin_reads`]), and Prowlarr's own must differ from them (else
/// the declaration is stale).
/// - Encoding probe modes whose page says it is UTF-8 and is (a UTF-8 `Content-Type` charset, a
///   UTF-8 byte order mark), which Prowlarr still reads in the definition's windows-1251 (garbled
///   text) and dredgr reads as UTF-8 (`verify/EXPLAINED.toml` `utf8-page-says-so`); the twin
///   serves the same text in windows-1251.
/// - A `categorydesc` holding a comma that a mapping has whole, which Prowlarr splits into pieces
///   that map to nothing and dredgr maps (`verify/EXPLAINED.toml` `category-desc-with-comma`);
///   the twin's description has no comma and maps to the same category.
const TWINS: &[(&str, &str)] =
    &[("probeencutf8hdr", "probeencplain"), ("probeencutf8bom", "probeencplain"), ("probecatscomma", "probecatswhole")];

/// The site whose Prowlarr items [`TWINS`] holds `site`'s to, if any.
fn twin_of(site: &str) -> Option<&'static str> {
    TWINS.iter().find(|(s, _)| *s == site).map(|(_, twin)| *twin)
}

/// The twin's items as they read on `site`: its address, mode path and name replaced.
fn as_twin_reads(items: &[Item], twin: (&str, &str), site: (&str, &str)) -> Vec<Item> {
    let mode = |s: &str| format!("/probe/{}/", s.strip_prefix("probeenc").unwrap_or(s));
    items
        .iter()
        .map(|i| {
            i.iter()
                .map(|(k, v)| {
                    (k.clone(), v.replace(twin.1, site.1).replace(&mode(twin.0), &mode(site.0)).replace(twin.0, site.0))
                })
                .collect()
        })
        .collect()
}

/// The multi-path probe (`dredgrprobepaths`): per mode, the page each of its three paths is served
/// (`rig/pages/probepaths-<page>.html`). While Prowlarr adds the indexers every path is served `a`.
const PATH_PROBES: &[(&str, [&str; 3])] = &[
    ("full", ["a", "b", "c"]),
    ("gap", ["a", "empty", "c"]),
    ("late", ["empty", "b", "c"]),
    ("same", ["a", "a", "a"]),
];

/// The encoding probe (`dredgrprobeenc`, windows-1251) and its variants, one per encoding an
/// upstream definition names: (definition, encoding, its modes; the first is the main one,
/// which also answers the keyword search `enc-keyword`). A variant is `dredgrprobeenc.yml` with
/// its `id`, `name` and `encoding` replaced ([`definition_text`]).
const ENC_PROBES: &[(&str, &str, &[&str])] = &[
    (
        "dredgrprobeenc",
        "windows-1251",
        &[
            "plain",
            "hdrutf8",
            "hdrlatin2",
            "hdrbogus",
            "hdrquoted",
            "utf8hdr",
            "utf8bare",
            "utf8bom",
            "metautf8",
            "meta1252",
            "bytes",
            "dec",
        ],
    ),
    ("dredgrprobeenclatin1", "ISO-8859-1", &["bytes", "dec"]),
    ("dredgrprobeenclatin1l", "iso-8859-1", &["bytes"]),
    ("dredgrprobeenclatin2", "ISO-8859-2", &["bytes", "dec"]),
    ("dredgrprobeenc1250", "windows-1250", &["bytes"]),
    ("dredgrprobeenc1252", "windows-1252", &["bytes"]),
    ("dredgrprobeenc1255", "windows-1255", &["bytes"]),
    ("dredgrprobeenc1256", "windows-1256", &["bytes"]),
    ("dredgrprobeenc874", "windows-874", &["bytes"]),
    ("dredgrprobeenctis620", "tis-620", &["bytes"]),
    ("dredgrprobeencutf8", "UTF-8", &["hdr1251", "bare1251", "meta1251", "dec"]),
];

/// The page (`rig/pages/probeenc-<page>.html`, bytes in the encoding it is named after) and the
/// `Content-Type` each mode of the encoding probe is served with.
fn enc_mode_page(mode: &str) -> (Vec<u8>, &'static str) {
    let page =
        |name: &str| std::fs::read(rig::root().join(format!("rig/pages/probeenc-{name}.html"))).expect("probe page");
    match mode {
        "plain" | "bare1251" => (page("1251"), "text/html"),
        "hdrutf8" => (page("1251"), "text/html; charset=utf-8"),
        "hdrlatin2" => (page("1251"), "text/html; charset=iso-8859-2"),
        "hdrbogus" => (page("1251"), "text/html; charset=x-bogus"),
        "hdrquoted" => (page("1251"), "text/html; charset=\"utf-8\""),
        "hdr1251" => (page("1251"), "text/html; charset=windows-1251"),
        "utf8hdr" => (page("utf8"), "text/html; charset=utf-8"),
        "utf8bare" => (page("utf8"), "text/html"),
        "utf8bom" => ([&b"\xEF\xBB\xBF"[..], &page("utf8")].concat(), "text/html"),
        "metautf8" => (page("1251-metautf8"), "text/html"),
        "meta1252" => (page("1251-meta1252"), "text/html"),
        "meta1251" => (page("1251-meta1251"), "text/html"),
        "bytes" => (page("bytes"), "text/html"),
        "fit" => (fit_page().into_bytes(), "text/html"),
        _ => panic!("no page for encoding probe mode {mode}"),
    }
}

/// The page of the encoding probe's mode `dec` in encoding `enc`: per row a URL-like
/// text in `td.dec` (`x.php?n=<value>&m=1`) whose value `urldecode` and `querystring` read; the
/// page's own characters as its bytes, others as character references (`corpus_search::in_encoding`).
fn dec_page(enc: &str) -> Vec<u8> {
    const VALUES: &[&str] = &[
        // windows-1251 bytes of `При вет`, UTF-8 bytes of `При`, ISO-8859-1 bytes of `Þóß`.
        "%CF%F0%E8+%E2%E5%F2",
        "%D0%9F%D1%80%D0%B8",
        "%DE%F3%DF",
        // Characters as they stand: the page's own bytes where it has them.
        "Ёж Þó Łą",
        // Characters few of these encodings have: €, 日, 😀, Ü (best fit `U` in windows-1251).
        "&#8364; &#26085; &#128512; &#220;",
        // `%2B`, `%25`, a malformed and a dangling escape; UTF-8 bytes of `€`; a lone lead byte.
        "a%2Bb+c%25d%zz%",
        "%E2%82%AC",
        "%C3x%C3%28",
    ];
    let mut out = String::from("<!DOCTYPE html>\n<html><head><title>Dec</title></head><body>\n<table id=\"t\">\n");
    for (i, v) in VALUES.iter().enumerate() {
        out.push_str(&format!(
            "<tr class=\"r\"><td><a class=\"t\" href=\"details.php?id={n}\">dec {n}</a></td><td class=\"dec\">x.php?n={v}&amp;m=1</td><td><a class=\"dl\" href=\"dl.php?id={n}\">get</a></td></tr>\n",
            n = i + 1
        ));
    }
    out.push_str("</table>\n</body></html>\n");
    crate::corpus_search::in_encoding(enc, &out).1
}

/// The page of the encoding probe's mode `fit`: every character from U+00A0 to U+FFFD but the
/// surrogates, as a character reference followed by `!`, 4096 to a row in `td.fit`.
fn fit_page() -> String {
    let chars: Vec<u32> = (0xA0..=0xFFFD).filter(|c| !(0xD800..0xE000).contains(c)).collect();
    let mut out = String::from("<!DOCTYPE html>\n<html><head><title>Fit</title></head><body>\n<table id=\"t\">\n");
    for (i, row) in chars.chunks(4096).enumerate() {
        let first = row[0];
        out.push_str(&format!(
            "<tr class=\"r\"><td><a class=\"t\" href=\"details.php?id={}\">fit {first:04X}</a></td><td class=\"fit\">",
            i + 1
        ));
        for c in row {
            out.push_str(&format!("&#x{c:X};!"));
        }
        out.push_str(&format!("</td><td><a class=\"dl\" href=\"dl.php?id={}\">get</a></td></tr>\n", i + 1));
    }
    out.push_str("</table>\n</body></html>\n");
    out
}

/// A rig definition's text: `rig/defs/<name>.yml`, or for a variant of the encoding probe that
/// file with `id`, `name` and `encoding` replaced.
pub(crate) fn definition_text(name: &str) -> String {
    let read = |n: &str| {
        std::fs::read_to_string(rig::root().join(format!("rig/defs/{n}.yml")))
            .unwrap_or_else(|e| panic!("definition {n}: {e}"))
    };
    match ENC_PROBES.iter().find(|(d, _, _)| *d == name) {
        Some((d, enc, _)) if *d != "dredgrprobeenc" => {
            let text = read("dredgrprobeenc");
            let out = text
                .replacen("id: dredgrprobeenc\n", &format!("id: {d}\n"), 1)
                .replacen("name: dredgr probe enc\n", &format!("name: {d}\n"), 1)
                .replacen("encoding: windows-1251\n", &format!("encoding: {enc}\n"), 1);
            assert!(
                out.contains(&format!("id: {d}\n")) && out.contains(&format!("encoding: {enc}\n")),
                "{d}: variant lines not found"
            );
            out
        }
        _ => read(name),
    }
}

pub(crate) fn mock(method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(method, &rig::mock_url(path), &[], body, 10).unwrap_or_else(|e| panic!("mock {method} {path}: {e}"))
}

/// The mock's next log sequence number: what it logs from now on has this one or a later one
/// (a recorder reads its own case's requests from here instead of clearing the shared log).
pub(crate) fn mock_seq() -> u64 {
    mock("GET", "/__mock/stats", None).json()["requests"].as_u64().expect("the mock's request count")
}

/// The mock's log entries for `site` from sequence number `since` on.
pub(crate) fn mock_log(site: &str, since: u64) -> Vec<Value> {
    mock("GET", &format!("/__mock/log?since={since}&site={site}"), None).json().as_array().cloned().unwrap_or_default()
}

pub(crate) fn api(key: &str, method: &str, path: &str, body: Option<&str>) -> Reply {
    http::request(
        method,
        &rig::prowlarr_url(path),
        &[("X-Api-Key", key), ("Content-Type", "application/json")],
        body,
        60,
    )
    .unwrap_or_else(|e| panic!("Prowlarr {method} {path}: {e}"))
}

/// A golden recording of `verify/golden/prowlarr-<pin>/`, read by its path under that folder;
/// `command` names the `cargo xt compare` run that writes it.
#[cfg(test)]
pub(crate) fn golden_json(file: &str, command: &str) -> Value {
    let version = rig::pin("PROWLARR_VERSION");
    let path = rig::root().join(format!("verify/golden/prowlarr-{version}/{file}"));
    serde_json::from_str(
        &std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("{} is missing: run `cargo xt compare {command}`", path.display())),
    )
    .expect("json")
}

/// A validation or error answer of Prowlarr's API as the golden keeps it.
pub(crate) fn errors(body: &str) -> Value {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(a)) => Value::Array(
            a.iter().map(|e| json!({"propertyName": e["propertyName"], "errorMessage": e["errorMessage"]})).collect(),
        ),
        Ok(v) => v.get("message").cloned().unwrap_or(v),
        Err(_) => json!(body),
    }
}

/// A GET to Prowlarr with the API key in the query.
pub(crate) fn get_keyed(key: &str, path: &str) -> Reply {
    let sep = if path.contains('?') { '&' } else { '?' };
    http::get(&rig::prowlarr_url(&format!("{path}{sep}apikey={key}")), 120).unwrap_or_else(|e| panic!("{path}: {e}"))
}

pub(crate) fn add_tag(key: &str, label: &str) -> u64 {
    let r = api(key, "POST", "/api/v1/tag", Some(&json!({"label": label}).to_string()));
    assert_eq!(r.status, 201, "tag {label}: {}", r.body);
    r.json()["id"].as_u64().expect("tag id")
}

/// The machine's (and so Prowlarr's) offset from UTC at `t`, in seconds, through `date(1)`.
pub(crate) fn local_offset(t: i64) -> i64 {
    let out = std::process::Command::new("date").arg("-d").arg(format!("@{t}")).arg("+%z").output().expect("date");
    let z = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let sign = if z.starts_with('-') { -1 } else { 1 };
    let digits: i64 = z.trim_start_matches(['+', '-']).parse().unwrap_or(0);
    sign * ((digits / 100) * 3600 + (digits % 100) * 60)
}

/// The site's requests in the mock's log: (method, URI, status).
pub(crate) fn upstream(site: &str) -> Vec<Value> {
    let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
    log.into_iter()
        .filter(|e| e["site"] == site)
        .map(|e| json!({"method": e["method"], "uri": e["uri"], "status": e["status"]}))
        .collect()
}

/// The native API asked in process: status and JSON answer.
#[cfg(test)]
pub(crate) async fn native(
    state: &std::sync::Arc<dredgr_server::api::State>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    use http_body_util::BodyExt as _;
    let mut req = hyper::Request::builder()
        .method(method)
        .uri(format!("/dredgr/v1{path}"))
        .header("host", "localhost:9696")
        .header("X-Api-Key", "k");
    if body.is_some() {
        req = req.header("Content-Type", "application/json");
    }
    let req = req
        .body(http_body_util::Full::new(hyper::body::Bytes::from(body.map(|b| b.to_string()).unwrap_or_default())))
        .expect("request");
    let answer = dredgr_server::api::handle(std::sync::Arc::clone(state), req).await;
    let status = answer.status().as_u16();
    let bytes = answer.into_body().collect().await.expect("body").to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// The local zone of this machine, which is Prowlarr's zone too, read through `date(1)` and
/// cached per hour. Good enough for a developer tool; the engine itself never reads it.
pub(crate) struct SystemZone {
    cache: Mutex<HashMap<i64, i32>>,
}

impl SystemZone {
    pub(crate) fn new() -> SystemZone {
        SystemZone { cache: Mutex::new(HashMap::new()) }
    }
}

impl Zone for SystemZone {
    fn offset_at(&self, utc: i64) -> i32 {
        let hour = utc.div_euclid(3600);
        if let Some(o) = self.cache.lock().unwrap().get(&hour) {
            return *o;
        }
        let out =
            std::process::Command::new("date").args(["-d", &format!("@{utc}"), "+%z"]).output().expect("run date");
        let z = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let sign = if z.starts_with('-') { -1 } else { 1 };
        let digits = z.trim_start_matches(['+', '-']);
        // `+0100`, or `+001932` for a local mean time with seconds.
        let part = |r: std::ops::Range<usize>| digits.get(r).and_then(|d| d.parse::<i32>().ok()).unwrap_or(0);
        let offset = sign * (part(0..2) * 3600 + part(2..4) * 60 + part(4..6));
        self.cache.lock().unwrap().insert(hour, offset);
        offset
    }
}

/// A response body as kept in a golden file: the text when it is UTF-8, otherwise
/// `{"latin1": ...}` with one character per byte (a page in a legacy encoding).
pub(crate) fn golden_body(body: &[u8]) -> Value {
    match std::str::from_utf8(body) {
        Ok(text) => json!(text),
        Err(_) => json!({"latin1": body.iter().map(|&b| char::from(b)).collect::<String>()}),
    }
}

/// A body from the mock's log (`body` or `resp_body` of an entry) in [`golden_body`]'s form: the
/// mock writes a body that is not UTF-8 one character per byte and flags it (`<key>_latin1`).
pub(crate) fn logged_body(entry: &Value, key: &str) -> Value {
    match &entry[key] {
        Value::String(text) if entry[format!("{key}_latin1")] == true => json!({"latin1": text}),
        other => other.clone(),
    }
}

/// The bytes of a body kept by [`golden_body`].
pub(crate) fn golden_body_bytes(v: &Value) -> Vec<u8> {
    match v.as_str() {
        Some(text) => text.as_bytes().to_vec(),
        None => v["latin1"]
            .as_str()
            .expect("a text or {\"latin1\": ...}")
            .chars()
            .map(|c| u8::try_from(u32::from(c)).expect("latin1 body"))
            .collect(),
    }
}

/// The query matrix. Each entry is a name and the Torznab parameters a client would send.
pub(crate) fn matrix() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        ("rss", vec![("t", "search")]),
        ("keyword", vec![("t", "search"), ("q", "hello world")]),
        ("punctuation", vec![("t", "search"), ("q", "Hello, World! (2024) - Ünïcode & more's")]),
        (
            "tv-episode",
            vec![
                ("t", "tvsearch"),
                ("q", "The Show"),
                ("season", "1"),
                ("ep", "2"),
                ("imdbid", "tt0944947"),
                ("tvdbid", "121361"),
            ],
        ),
        ("tv-season", vec![("t", "tvsearch"), ("q", "The Show"), ("season", "3")]),
        ("tv-daily", vec![("t", "tvsearch"), ("q", "Daily Show"), ("season", "2024"), ("ep", "01/15")]),
        ("tv-ids-only", vec![("t", "tvsearch"), ("tvdbid", "121361"), ("season", "1"), ("ep", "2")]),
        ("tv-rss", vec![("t", "tvsearch")]),
        ("movie-ids", vec![("t", "movie"), ("imdbid", "0133093"), ("tmdbid", "603"), ("year", "1999")]),
        ("movie-keyword", vec![("t", "movie"), ("q", "The Matrix")]),
        ("cat-parent", vec![("t", "search"), ("q", "x"), ("cat", "5000")]),
        ("cat-child", vec![("t", "search"), ("q", "x"), ("cat", "5040")]),
        ("cat-mixed", vec![("t", "search"), ("q", "x"), ("cat", "2000,100001")]),
        ("cat-custom", vec![("t", "search"), ("q", "x"), ("cat", "100003")]),
        ("cat-unmapped", vec![("t", "search"), ("q", "x"), ("cat", "7000")]),
        ("limit", vec![("t", "search"), ("q", "x"), ("limit", "50"), ("offset", "0")]),
        // `limit` below the number of rows the site gives (30 on the bench sites, 12 on the probe).
        ("limit-below", vec![("t", "search"), ("q", "x"), ("limit", "10"), ("offset", "0")]),
        ("rss-limit-below", vec![("t", "search"), ("limit", "10")]),
        // Modes the definitions do not declare: Prowlarr still searches (observed with t=music).
        ("music-keyword", vec![("t", "music"), ("q", "x"), ("artist", "An Artist"), ("album", "An Album")]),
        ("book-keyword", vec![("t", "book"), ("q", "x"), ("author", "An Author"), ("title", "A Title")]),
        ("music-q", vec![("t", "music"), ("q", "x")]),
        ("book-q", vec![("t", "book"), ("q", "x")]),
        // Parameters the mode does not take, alone or next to ones it does.
        ("movie-genre", vec![("t", "movie"), ("q", "x"), ("genre", "Action")]),
        ("movie-year", vec![("t", "movie"), ("q", "x"), ("year", "1999")]),
        ("tv-partial-ids", vec![("t", "tvsearch"), ("q", "x"), ("imdbid", "tt0944947"), ("tvmazeid", "82")]),
        // Characters with a meaning in a URL, for `dredgrprobepathenc` only (the http crate the
        // mock is built on refuses `| ^ { } " < > \` and the backtick in a request target).
        ("path-chars", vec![("t", "search"), ("q", "a b,c&d'e+f~g!h*i(j)k$l;m:n@o=p[q]r/s?t#u%v Ü€")]),
        // For the encoding probes only: letters each encoding has and lacks (Cyrillic,
        // German, Polish, Hebrew, Arabic, Thai, CJK), signs windows code pages add (`€ … —`), a
        // fraction and a character outside the Basic Multilingual Plane.
        ("enc-keyword", vec![("t", "search"), ("q", "Привет Ёё Üß é € … — ½ Łąś שלום سلام ไทย 日本 😀")]),
    ]
}

pub(crate) fn query_from(params: &[(&str, &str)]) -> Query {
    let get = |k: &str| params.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
    Query {
        kind: match get("t").as_deref() {
            Some("tvsearch") => SearchType::Tv,
            Some("movie") => SearchType::Movie,
            Some("music") => SearchType::Music,
            Some("book") => SearchType::Book,
            _ => SearchType::Search,
        },
        q: get("q"),
        artist: get("artist"),
        album: get("album"),
        author: get("author"),
        title: get("title"),
        categories: get("cat").map(|c| c.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
        season: get("season"),
        ep: get("ep"),
        imdbid: get("imdbid"),
        tvdbid: get("tvdbid"),
        tmdbid: get("tmdbid"),
        year: get("year"),
        genre: get("genre"),
        tvmazeid: get("tvmazeid"),
        rid: get("rid"),
        limit: get("limit").and_then(|v| v.parse().ok()),
        offset: get("offset").and_then(|v| v.parse().ok()),
        maxage: get("maxage").and_then(|v| v.parse().ok()),
        ..Query::default()
    }
}

pub(crate) fn encode(params: &[(&str, &str)]) -> String {
    params.iter().map(|(k, v)| format!("{k}={}", dredgr_engine::filter::url_encode(v))).collect::<Vec<_>>().join("&")
}

/// Write the rig definitions into Prowlarr's custom definitions folder, each pointing at the first
/// target that uses it (the base URL is set per indexer anyway).
fn install(data: &Path, targets: &[Target]) {
    let links: Vec<(&str, &str)> = targets.iter().map(|t| (t.def_name, t.url.as_str())).collect();
    install_defs(
        data,
        &[
            "dredgrbenchjson",
            "dredgrprobejson",
            "dredgrfeedfull",
            "dredgrfeedmagnet",
            "dredgrfeedbare",
            "dredgrfeedhash",
            "dredgrproberesult",
            "dredgrprobecats",
            "dredgrprobefwd",
            "dredgrprobefwdthen",
            "dredgrprobefwdelse",
            "dredgrprobefwdcond",
            "dredgrprobenum",
            "dredgrbenchhtml",
            "dredgrprobehtml",
            "dredgrprobeafter",
            "dredgrprobedh",
            "dredgrprobedate",
            "dredgrprobepaths",
            "dredgrprobepathenc",
            "dredgrprobemagnet",
            "dredgrprobenolink",
            "dredgrprobenolinkreq",
            "dredgrprobenolinkpub",
            "dredgrprobenolinksemi",
            "dredgrprobelinks",
            "dredgrprobeqs",
            "dredgrprobedefault",
            "dredgrprobepeers",
            "dredgrprobefilter",
            "dredgrprobeselres",
            "dredgrprobexml",
            "dredgrprobepre",
            "dredgrprobepretpl",
            "dredgrprobedom",
            "dredgrprobenest",
            "dredgrprobediacritics",
        ]
        .into_iter()
        .chain(ENC_PROBES.iter().map(|(d, _, _)| *d))
        .chain(ONE_PAGE_PROBES.iter().map(|(d, _, _, _)| *d))
        .chain(ANDMATCH_PROBES.iter().copied())
        .collect::<Vec<_>>(),
        &links,
    );
}

/// Write rig definitions into Prowlarr's custom definitions folder, with the `links` of each set
/// to the given (definition, URL) pairs (the base URL is set per indexer anyway).
pub(crate) fn install_defs(data: &Path, names: &[&str], targets: &[(&str, &str)]) {
    let dir = data.join("Definitions/Custom");
    std::fs::create_dir_all(&dir).expect("custom definitions dir");
    for &name in names {
        let text = definition_text(name);
        let links: String = targets.iter().filter(|(d, _)| *d == name).map(|(_, url)| format!("  - {url}\n")).collect();
        let mut out = String::new();
        let mut replaced = false;
        for line in text.lines() {
            if line.starts_with("  - http://127.0.0.1:") && !links.is_empty() {
                out.push_str(&links);
                replaced = true;
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        assert!(replaced || links.is_empty(), "{name}: no link line to replace");
        std::fs::write(dir.join(format!("{name}.yml")), out).expect("write definition");
    }
}

fn add_indexer(key: &str, schema: &[Value], t: &Target) -> Result<u64, String> {
    // `forceSave`: a value probe whose search fails would otherwise not be added; the failure is
    // the answer.
    let mut item = schema
        .iter()
        .find(|s| s["definitionName"] == t.def_name)
        .ok_or_else(|| {
            format!("{} is not in Prowlarr's schema: Prowlarr did not load it (see .rig/run/prowlarr.log)", t.def_name)
        })?
        .clone();
    item["enable"] = json!(true);
    item["appProfileId"] = json!(1);
    item["priority"] = json!(25);
    item["name"] = json!(t.site);
    for field in item["fields"].as_array_mut().expect("fields") {
        if field["name"] == "baseUrl" {
            field["value"] = json!(t.url);
        }
        for (name, value) in &t.settings {
            if field["name"] != *name {
                continue;
            }
            if let Some(options) = field["selectOptions"].as_array() {
                let option = options
                    .iter()
                    .find(|o| o["name"] == value.as_str())
                    .unwrap_or_else(|| panic!("no select option {value}: {field}"));
                field["value"] = option["value"].clone();
            } else {
                field["value"] = json!(value);
            }
        }
    }
    let r = api(key, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
    if r.status == 400 {
        let v = r.json();
        let message = v[0]["errorMessage"].as_str().unwrap_or(&r.body).to_string();
        let detail = v[0]["detailedDescription"].as_str().unwrap_or("").to_string();
        return Err(if detail.is_empty() { message } else { format!("{message} [{detail}]") });
    }
    assert_eq!(r.status, 201, "adding {} failed: {} {:.600}", t.site, r.status, r.body);
    Ok(r.json()["id"].as_u64().expect("indexer id"))
}

/// How Prowlarr answers requests outside the happy path, which the apps react to: wrong or
/// missing API key, unknown indexer, unknown or unsupported function, paging, the alternative
/// feed path, and an upstream failure with the back-off that follows. Each answer is written to
/// `feed/contract-<name>.json`.
fn contract_probes(prowlarr: &rig::Prowlarr, targets: &[Target], feed_dir: &Path, version: &str) {
    let bench = targets.iter().find(|t| t.site == "cmpbench").expect("cmpbench");
    let fail = targets.iter().find(|t| t.site == "cmpfail").expect("cmpfail");
    let key = prowlarr.key.as_str();
    let (b, f) = (bench.prowlarr_id, fail.prowlarr_id);
    let save = |name: &str, path: &str, extra: Value| {
        let url = rig::prowlarr_url(&path.replace("{KEY}", key));
        let started = Instant::now();
        let reply = http::get(&url, 120).unwrap_or_else(|e| panic!("contract probe {name}: {e}"));
        let doc = json!({
            "prowlarr": version,
            "probe": name,
            "request": path.replace("{KEY}", "{APIKEY}"),
            "status": reply.status,
            "headers": kept_headers(&reply),
            "body": scrub_key(&reply.body, key),
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "note": extra,
        });
        std::fs::write(
            feed_dir.join(format!("contract-{name}.json")),
            serde_json::to_string_pretty(&doc).expect("json") + "\n",
        )
        .expect("write contract");
        reply
    };
    std::thread::sleep(HOST_SPACING);
    save("caps-wrong-key", &format!("/{b}/api?t=caps&apikey=wrongkey"), Value::Null);
    save("caps-no-key", &format!("/{b}/api?t=caps"), Value::Null);
    save("caps-unknown-indexer", "/999/api?t=caps&apikey={KEY}", Value::Null);
    save("search-unknown-indexer", "/999/api?t=search&q=x&apikey={KEY}", Value::Null);
    save("unknown-function", &format!("/{b}/api?t=nonsense&apikey={{KEY}}"), Value::Null);
    save("no-function", &format!("/{b}/api?apikey={{KEY}}"), Value::Null);
    save("caps-newznab-path", &format!("/api/v1/indexer/{b}/newznab?t=caps&apikey={{KEY}}"), Value::Null);
    let r = http::request("GET", &rig::prowlarr_url(&format!("/{b}/api?t=caps")), &[("X-Api-Key", key)], None, 30)
        .expect("caps with key header");
    std::fs::write(
        feed_dir.join("contract-caps-key-header.json"),
        serde_json::to_string_pretty(&json!({"prowlarr": version, "probe": "caps-key-header", "request": format!("/{b}/api?t=caps with X-Api-Key"), "status": r.status, "headers": kept_headers(&r), "body": scrub_key(&r.body, key)})).expect("json") + "\n",
    )
    .expect("write contract");
    mock("DELETE", "/__mock/log", None);
    save("music-unsupported-mode", &format!("/{b}/api?t=music&q=x&apikey={{KEY}}"), Value::Null);
    std::thread::sleep(HOST_SPACING);
    save("book-unsupported-mode", &format!("/{b}/api?t=book&q=x&apikey={{KEY}}"), Value::Null);
    std::thread::sleep(HOST_SPACING);
    save("offset-past-first-page", &format!("/{b}/api?t=search&q=x&offset=100&limit=100&apikey={{KEY}}"), Value::Null);
    let upstream_unsupported = mock("GET", "/__mock/log", None)
        .json()
        .as_array()
        .map_or(0, |l| l.iter().filter(|e| e["site"] == "cmpbench").count());
    let doc_path = feed_dir.join("contract-upstream-for-unsupported-and-offset.json");
    std::fs::write(&doc_path, serde_json::to_string_pretty(&json!({"prowlarr": version, "upstream_requests": upstream_unsupported, "note": "requests the mock saw for music, book and offset=100 together"})).expect("json") + "\n")
        .expect("write");
    std::thread::sleep(HOST_SPACING);
    save(
        "rss-newznab-path",
        &format!("/api/v1/indexer/{b}/newznab?t=search&apikey={{KEY}}"),
        json!("RSS through the alternative path"),
    );

    let r = mock(
        "PUT",
        &format!("/__mock/sites/{}", fail.site),
        Some(&json!({"kind": "json", "total": 30, "status": 500}).to_string()),
    );
    assert_eq!(r.status, 200);
    std::thread::sleep(HOST_SPACING);
    save(
        "upstream-500",
        &format!("/{f}/api?t=search&q=x&apikey={{KEY}}"),
        json!("the site answers 500; the first failure"),
    );
    save("backoff-search", &format!("/{f}/api?t=search&q=y&apikey={{KEY}}"), json!("straight after the failure"));
    save("backoff-caps", &format!("/{f}/api?t=caps&apikey={{KEY}}"), json!("caps straight after the failure"));
}

/// The rig instance's API key is random per run; documents keep a placeholder instead.
pub(crate) fn scrub_key(body: &str, key: &str) -> String {
    body.replace(key, "{APIKEY}")
}

/// Response headers that belong to the contract (not `Date`, not the connection's).
pub(crate) fn kept_headers(reply: &Reply) -> Vec<Value> {
    let mut h: Vec<Value> = reply
        .headers
        .iter()
        .filter(|(k, _)| {
            !matches!(
                k.to_ascii_lowercase().as_str(),
                "date" | "connection" | "keep-alive" | "transfer-encoding" | "content-length"
            )
        })
        .map(|(k, v)| json!([k.to_ascii_lowercase(), v]))
        .collect();
    h.sort_by(|a, b| a[0].as_str().cmp(&b[0].as_str()));
    h
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn attr<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let i = element.find(&key)? + key.len();
    let j = element[i..].find('"')?;
    Some(&element[i..i + j])
}

/// The child elements of a feed item in order, as (name, start tag, text content). Items are flat
/// (no element inside an element's text), and text may span lines.
fn item_elements(chunk: &str) -> Vec<(&str, &str, &str)> {
    let mut out = Vec::new();
    let mut rest = chunk;
    while let Some(i) = rest.find('<') {
        rest = &rest[i..];
        let Some(close) = rest.find('>') else { break };
        let start = &rest[..=close];
        let name_len = start[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == ':')).unwrap_or(0);
        let name = &start[1..1 + name_len];
        if name.is_empty() {
            rest = &rest[1..];
            continue;
        }
        if start.ends_with("/>") {
            out.push((name, start, ""));
            rest = &rest[close + 1..];
            continue;
        }
        let end_tag = format!("</{name}>");
        let body = &rest[close + 1..];
        let Some(j) = body.find(&end_tag) else { break };
        out.push((name, start, &body[..j]));
        rest = &body[j + end_tag.len()..];
    }
    out
}

/// A feed item as comparable key/value text: every element and attribute value, and `order`, the
/// sequence of element and attribute names as written. Repeated attributes (`tag`) are joined
/// with `,`; the download link and enclosure URL are left out (each system mints its own).
pub(crate) type Item = BTreeMap<String, String>;

pub(crate) fn feed_items(body: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for chunk in body.split("<item>").skip(1) {
        let chunk = chunk.split("</item>").next().unwrap_or("");
        let mut item = Item::new();
        let mut order: Vec<String> = Vec::new();
        let mut cats: Vec<String> = Vec::new();
        let mut repeated: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, start, text) in item_elements(chunk) {
            if name == "torznab:attr" || name == "newznab:attr" {
                let (Some(n), Some(v)) = (attr(start, "name"), attr(start, "value")) else { continue };
                // Prowlarr writes Usenet releases with `newznab:attr` (Generic Newznab).
                let key = if name == "torznab:attr" { format!("attr:{n}") } else { format!("newznab:attr:{n}") };
                order.push(key.clone());
                if n != "category" {
                    repeated.entry(key).or_default().push(unescape(v));
                }
                continue;
            }
            order.push(name.to_string());
            match name {
                "category" => cats.push(unescape(text)),
                "link" => {}
                "enclosure" => {
                    item.insert(
                        "enclosure".into(),
                        format!(
                            "length={} type={}",
                            attr(start, "length").unwrap_or("-"),
                            attr(start, "type").unwrap_or("-")
                        ),
                    );
                }
                "prowlarrindexer" => {
                    item.insert(
                        "prowlarrindexer".into(),
                        format!("type={} {}", attr(start, "type").unwrap_or("-"), unescape(text)),
                    );
                }
                _ => {
                    item.insert(name.to_string(), unescape(text));
                }
            }
        }
        item.insert("category".into(), cats.join(","));
        for (k, v) in repeated {
            item.insert(k, v.join(","));
        }
        item.insert("order".into(), order.join(" "));
        items.push(item);
    }
    items
}

/// dredgr's feed for the releases, written by the server's Torznab writer, as items.
pub(crate) fn dredgr_items(
    releases: &Releases,
    site: &str,
    indexer_id: u64,
    privacy: Option<dredgr_engine::definition::Privacy>,
    zone: &dyn Zone,
) -> Vec<Item> {
    dredgr_items_of(releases, site, indexer_id, privacy, dredgr_engine::newznab::Protocol::Torrent, zone)
}

/// [`dredgr_items`] for releases of either protocol (Usenet ones written as Newznab items).
pub(crate) fn dredgr_items_of(
    releases: &Releases,
    site: &str,
    indexer_id: u64,
    privacy: Option<dredgr_engine::definition::Privacy>,
    protocol: dredgr_engine::newznab::Protocol,
    zone: &dyn Zone,
) -> Vec<Item> {
    let indexer = torznab::FeedIndexer { id: indexer_id as u32, name: site, privacy, protocol };
    let mut out = String::new();
    torznab::write_feed(&mut out, &indexer, releases, &mut |_, l| l.push_str("http://dredgr.invalid/download"), zone);
    feed_items(&out)
}

/// Differences between Prowlarr's item and dredgr's, as `key: prowlarr | dredgr` lines. Dates are
/// compared as instants (Prowlarr writes `now` in UTC and parsed dates in local time), `slack`
/// seconds apart at most (relative dates depend on each side's clock).
pub(crate) fn diff_items(p: &Item, d: &Item, clock: &Clock<'_>, slack: i64) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut keys: Vec<&String> = p.keys().chain(d.keys()).collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        if k == "pubDate" {
            continue;
        }
        let (pv, dv) = (p.get(k).map(String::as_str), d.get(k).map(String::as_str));
        if pv != dv {
            out.push((k.clone(), format!("prowlarr {pv:?} | dredgr {dv:?}")));
        }
    }
    // Relative dates (`2 hours ago`, `now`) depend on each side's clock: a few seconds apart.
    let instant = |i: &Item| i.get("pubDate").and_then(|t| date::parse_loose(t, clock).ok());
    let (pd, dd) = (instant(p), instant(d));
    let close = matches!((pd, dd), (Some(a), Some(b)) if (a.0 - b.0).abs() <= slack);
    if !close {
        out.push((
            "pubDate".into(),
            format!(
                "prowlarr {:?} ({:?}) | dredgr {:?} ({:?})",
                p.get("pubDate"),
                pd.map(|t| t.0),
                d.get("pubDate"),
                dd.map(|t| t.0)
            ),
        ));
    }
    out
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let version = rig::pin("PROWLARR_VERSION");
    let load = |name: &str| {
        let text = definition_text(name);
        CompiledDefinition::compile(&text).unwrap_or_else(|d| panic!("{name} does not load in dredgr: {d:#?}"))
    };
    let mut targets = vec![Target {
        def_name: "dredgrbenchjson",
        site: "cmpbench".into(),
        url: format!("http://127.0.3.1:{}/site/cmpbench/", rig::MOCK_PORT),
        settings: Vec::new(),
        probe: None,
        prowlarr_id: 0,
        add_error: None,
        compiled: load("dredgrbenchjson"),
        mock: json!({"kind": "json", "total": 30}),
        add_mock: None,
    }];
    targets.push(Target {
        def_name: "dredgrbenchjson",
        site: "cmpfail".into(),
        url: format!("http://127.0.3.2:{}/site/cmpfail/", rig::MOCK_PORT),
        settings: Vec::new(),
        probe: None,
        prowlarr_id: 0,
        add_error: None,
        compiled: load("dredgrbenchjson"),
        mock: json!({"kind": "json", "total": 30}),
        add_mock: None,
    });
    targets.push(Target {
        def_name: "dredgrbenchjson",
        site: MAXAGE_SITE.into(),
        url: format!("http://127.0.3.3:{}/site/{MAXAGE_SITE}/", rig::MOCK_PORT),
        settings: Vec::new(),
        probe: None,
        prowlarr_id: 0,
        add_error: None,
        compiled: load("dredgrbenchjson"),
        mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/torrents", "content_type": "application/json", "body": maxage_page(http::now_us() as i64 / 1_000_000)}]}),
        add_mock: None,
    });
    for (i, mode) in ["main", "failfield"].into_iter().enumerate() {
        let site = format!("probe{mode}");
        targets.push(Target {
            def_name: "dredgrprobejson",
            url: format!("http://127.0.3.{}:{}/site/{site}/", 10 + i, rig::MOCK_PORT),
            site,
            settings: vec![("mode", mode.to_string())],
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobejson"),
            mock: json!({"kind": "json", "total": 12}),
            add_mock: None,
        });
    }
    for (i, (def_name, site)) in [
        ("dredgrfeedfull", "feedfull"),
        ("dredgrfeedmagnet", "feedmagnet"),
        ("dredgrfeedbare", "feedbare"),
        ("dredgrprobefwd", "probefwd"),
        ("dredgrprobefwdthen", "probefwdthen"),
        ("dredgrprobefwdelse", "probefwdelse"),
        ("dredgrprobefwdcond", "probefwdcond"),
    ]
    .into_iter()
    .enumerate()
    {
        let site = site.to_string();
        targets.push(Target {
            def_name,
            url: format!("http://127.0.3.{}:{}/site/{site}/", 20 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load(def_name),
            mock: json!({"kind": "json", "total": 12}),
            add_mock: None,
        });
    }
    let hash_page = |mode: &str| {
        std::fs::read_to_string(rig::root().join(format!("rig/pages/feedhash-{mode}.json"))).expect("feedhash page")
    };
    const HASH_MODES: [&str; 7] = ["main", "b32", "short", "nothex", "spaces", "empty", "dlshort"];
    let hash_routes: Vec<Value> = HASH_MODES
        .iter()
        .map(|m| json!({"path": format!("api/hash/{m}"), "content_type": "application/json", "body": hash_page(m)}))
        .collect();
    let hash_add_routes: Vec<Value> = HASH_MODES
        .iter()
        .map(
            |m| json!({"path": format!("api/hash/{m}"), "content_type": "application/json", "body": hash_page("main")}),
        )
        .collect();
    for (i, mode) in HASH_MODES.into_iter().enumerate() {
        let site = format!("feedhash{mode}");
        targets.push(Target {
            def_name: "dredgrfeedhash",
            url: format!("http://127.0.3.{}:{}/site/{site}/", 60 + i, rig::MOCK_PORT),
            site,
            settings: vec![("mode", mode.to_string())],
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrfeedhash"),
            mock: json!({"kind": "json", "total": 0, "routes": hash_routes}),
            add_mock: Some(json!({"kind": "json", "total": 0, "routes": hash_add_routes})),
        });
    }
    for (i, mode) in ["plain", "odd"].into_iter().enumerate() {
        let site = format!("result{mode}");
        targets.push(Target {
            def_name: "dredgrproberesult",
            url: format!("http://127.0.3.{}:{}/site/{site}/", 70 + i, rig::MOCK_PORT),
            site,
            settings: vec![("mode", mode.to_string())],
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrproberesult"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/result", "content_type": "application/json", "body": "{\"data\":[{\"id\":1,\"category_id\":1}]}"}]}),
            add_mock: None,
        });
    }
    for (i, (site, rows)) in CATS_PROBES.iter().enumerate() {
        let rows: Vec<Value> = rows
            .iter()
            .enumerate()
            .map(|(n, row)| {
                let mut r = json!({"id": n + 1});
                for (k, v) in *row {
                    r[*k] = json!(v);
                }
                r
            })
            .collect();
        targets.push(Target {
            def_name: "dredgrprobecats",
            url: format!("http://127.0.3.{}:{}/site/{site}/", 80 + i, rig::MOCK_PORT),
            site: site.to_string(),
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobecats"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/cats", "content_type": "application/json", "body": json!({"data": rows}).to_string()}]}),
            add_mock: None,
        });
    }
    for (i, (member, link)) in MAGNET_PROBES.iter().enumerate() {
        let site = format!("probemagnet{}", i + 1);
        let row = json!({"data": [{"id": 1, "category_id": 1, *member: link}]});
        targets.push(Target {
            def_name: "dredgrprobemagnet",
            url: format!("http://127.0.7.{}:{}/site/{site}/", i + 1, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobemagnet"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/magnet", "content_type": "application/json", "body": row.to_string()}]}),
            add_mock: None,
        });
    }
    for (i, extra) in NOLINK_PROBES.iter().enumerate() {
        let site = format!("probenolink{}", i + 1);
        let mut row: Value = serde_json::from_str(extra).expect("row");
        row["id"] = json!(1);
        row["category_id"] = json!(1);
        let page = json!({"data": [row]});
        targets.push(Target {
            def_name: "dredgrprobenolink",
            url: format!("http://127.0.7.{}:{}/site/{site}/", 40 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobenolink"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/nolink", "content_type": "application/json", "body": page.to_string()}]}),
            add_mock: None,
        });
    }
    for (def_name, base) in NOLINK_TWINS {
        for (i, extra) in NOLINK_PROBES.iter().enumerate() {
            let site = format!("{}{}", def_name.trim_start_matches("dredgr"), i + 1);
            let mut row: Value = serde_json::from_str(extra).expect("row");
            row["id"] = json!(1);
            row["category_id"] = json!(1);
            let page = json!({"data": [row]});
            targets.push(Target {
                def_name,
                url: format!("http://127.0.9.{}:{}/site/{site}/", *base as usize + i, rig::MOCK_PORT),
                site,
                settings: Vec::new(),
                probe: None,
                prowlarr_id: 0,
                add_error: None,
                compiled: load(def_name),
                mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/nolink", "content_type": "application/json", "body": page.to_string()}]}),
                add_mock: None,
            });
        }
    }
    for (i, extra) in QS_PROBES.iter().enumerate() {
        let site = format!("probeqs{}", i + 1);
        let mut row: Value = serde_json::from_str(extra).expect("row");
        row["id"] = json!(1);
        row["category_id"] = json!(1);
        let page = json!({"data": [row]});
        targets.push(Target {
            def_name: "dredgrprobeqs",
            url: format!("http://127.0.9.{}:{}/site/{site}/", 60 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobeqs"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/qs", "content_type": "application/json", "body": page.to_string()}]}),
            add_mock: None,
        });
    }
    for (i, (member, link)) in LINK_PROBES.iter().enumerate() {
        let site = format!("probelinks{}", i + 1);
        let mut row = json!({"id": 1, "category_id": 1, *member: link});
        if *member != "dt" {
            row["dt"] = json!("details.php?id=1");
        }
        targets.push(Target {
            def_name: "dredgrprobelinks",
            url: format!("http://127.0.9.{}:{}/site/{site}/", 100 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobelinks"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/links", "content_type": "application/json", "body": json!({"data": [row]}).to_string()}]}),
            add_mock: None,
        });
    }
    for (i, extra) in NOLINK_REQ_PROBES.iter().enumerate() {
        let site = format!("probenolinkreq{}", i + 1);
        let mut row: Value = serde_json::from_str(extra).expect("row");
        row["id"] = json!(1);
        row["category_id"] = json!(1);
        let page = json!({"data": [row]});
        targets.push(Target {
            def_name: "dredgrprobenolinkreq",
            url: format!("http://127.0.7.{}:{}/site/{site}/", 80 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobenolinkreq"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/nolink", "content_type": "application/json", "body": page.to_string()}]}),
            add_mock: None,
        });
    }
    for (i, extra) in DEFAULT_PROBES.iter().enumerate() {
        let site = format!("probedefault{}", i + 1);
        let mut row: Value = serde_json::from_str(extra).expect("row");
        row["id"] = json!(1);
        row["category_id"] = json!(1);
        let page = json!({"data": [row]});
        targets.push(Target {
            def_name: "dredgrprobedefault",
            url: format!("http://127.0.7.{}:{}/site/{site}/", 110 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobedefault"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/default", "content_type": "application/json", "body": page.to_string()}]}),
            add_mock: None,
        });
    }
    for (i, extra) in FILTER_PROBES.iter().enumerate() {
        let site = format!("probefilter{}", i + 1);
        let mut row: Value = serde_json::from_str(extra).expect("row");
        row["id"] = json!(1);
        if row.get("ct").is_none() {
            row["ct"] = json!(1);
        }
        let page = json!({"data": [row]});
        targets.push(Target {
            def_name: "dredgrprobefilter",
            url: format!("http://127.0.8.{}:{}/site/{site}/", 1 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobefilter"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/filter", "content_type": "application/json", "body": page.to_string()}]}),
            add_mock: None,
        });
    }
    for (i, (seeders, leechers)) in PEERS_PROBES.iter().enumerate() {
        let site = format!("probepeers{}", i + 1);
        let page = json!({"data": [{"id": 1, "category_id": 1, "s": seeders, "l": leechers}]});
        targets.push(Target {
            def_name: "dredgrprobepeers",
            url: format!("http://127.0.7.{}:{}/site/{site}/", 60 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobepeers"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/peers", "content_type": "application/json", "body": page.to_string()}]}),
            add_mock: None,
        });
    }
    for (i, page) in NUMBER_PROBES.iter().enumerate() {
        let rows: Vec<String> =
            page.iter().enumerate().map(|(k, n)| format!("{{\"id\":{},\"n\":{n}}}", k + 1)).collect();
        let site = format!("probenum{}", i + 1);
        targets.push(Target {
            def_name: "dredgrprobenum",
            url: format!("http://127.0.3.{}:{}/site/{site}/", 30 + i, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobenum"),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/numbers", "content_type": "application/json", "body": format!("{{\"data\":[{}]}}", rows.join(","))}]}),
            add_mock: None,
        });
    }
    let mut n = 0;
    for (setting, field, values) in VALUE_PROBES {
        for value in *values {
            n += 1;
            let site = format!("value{n}");
            targets.push(Target {
                def_name: "dredgrprobejson",
                url: format!("http://127.0.4.{n}:{}/site/{site}/", rig::MOCK_PORT),
                site,
                settings: vec![(setting, value.to_string())],
                probe: Some((setting, field)),
                prowlarr_id: 0,
                add_error: None,
                compiled: load("dredgrprobejson"),
                mock: json!({"kind": "json", "total": 12}),
                add_mock: None,
            });
        }
    }
    targets.push(Target {
        def_name: "dredgrbenchhtml",
        site: "cmpbenchhtml".into(),
        url: format!("http://127.0.5.1:{}/site/cmpbenchhtml/", rig::MOCK_PORT),
        settings: Vec::new(),
        probe: None,
        prowlarr_id: 0,
        add_error: None,
        compiled: load("dredgrbenchhtml"),
        mock: json!({"kind": "html", "total": 30}),
        add_mock: None,
    });
    let mut n = 10;
    for (def_name, modes) in HTML_PROBES {
        let short = def_name.trim_start_matches("dredgr");
        let page = |name: &str| {
            std::fs::read_to_string(rig::root().join(format!("rig/pages/{short}-{name}.html"))).expect("probe page")
        };
        let routes: Vec<Value> = modes
            .iter()
            .map(|&(mode, name)| json!({"path": format!("probe/{mode}.php"), "body": page(name)}))
            .collect();
        let add_routes: Vec<Value> = modes
            .iter()
            .map(|&(mode, _)| json!({"path": format!("probe/{mode}.php"), "body": page(modes[0].1)}))
            .collect();
        for &(mode, _) in *modes {
            n += 1;
            let site = format!("{short}{mode}");
            targets.push(Target {
                def_name,
                url: format!("http://127.0.5.{n}:{}/site/{site}/", rig::MOCK_PORT),
                site,
                settings: vec![("mode", mode.to_string())],
                probe: None,
                prowlarr_id: 0,
                add_error: None,
                compiled: load(def_name),
                mock: json!({"kind": "html", "total": 0, "routes": routes}),
                add_mock: Some(json!({"kind": "html", "total": 0, "routes": add_routes})),
            });
        }
    }
    let page = |name: &str| {
        std::fs::read_to_string(rig::root().join(format!("rig/pages/probepaths-{name}.html"))).expect("probe page")
    };
    for (k, (mode, pages)) in PATH_PROBES.iter().enumerate() {
        let site = format!("paths{mode}");
        let routes: Vec<Value> = pages
            .iter()
            .enumerate()
            .map(|(i, p)| json!({"path": format!("probe/{mode}-{}.php", i + 1), "body": page(p)}))
            .collect();
        let add_routes: Vec<Value> =
            (1..=3).map(|i| json!({"path": format!("probe/{mode}-{i}.php"), "body": page("a")})).collect();
        targets.push(Target {
            def_name: "dredgrprobepaths",
            url: format!("http://127.0.5.{}:{}/site/{site}/", 40 + k, rig::MOCK_PORT),
            site,
            settings: vec![("mode", mode.to_string())],
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobepaths"),
            mock: json!({"kind": "html", "total": 0, "routes": routes}),
            add_mock: Some(json!({"kind": "html", "total": 0, "routes": add_routes})),
        });
    }
    let xml_page = |name: &str| {
        std::fs::read_to_string(rig::root().join(format!("rig/pages/probexml-{name}.xml"))).expect("probe page")
    };
    let xml_route = |mode: &str, page: &str| json!({"path": format!("probe/{mode}.php"), "content_type": "application/rss+xml; charset=utf-8", "body": xml_page(page)});
    let xml_routes: Vec<Value> = XML_PROBE_MODES.iter().map(|m| xml_route(m, m)).collect();
    let xml_add_routes: Vec<Value> = XML_PROBE_MODES.iter().map(|m| xml_route(m, "main")).collect();
    for (k, mode) in XML_PROBE_MODES.iter().enumerate() {
        let site = format!("probexml{mode}");
        targets.push(Target {
            def_name: "dredgrprobexml",
            url: format!("http://127.0.7.{}:{}/site/{site}/", 10 + k, rig::MOCK_PORT),
            site,
            settings: vec![("mode", mode.to_string())],
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load("dredgrprobexml"),
            mock: json!({"kind": "xml", "total": 0, "routes": xml_routes}),
            add_mock: Some(json!({"kind": "xml", "total": 0, "routes": xml_add_routes})),
        });
    }
    // COMPARE_ENC_FIT=1 adds mode `fit` to every legacy encoding (a 600 kB page, a 200 kB feed).
    let fit = std::env::var("COMPARE_ENC_FIT").is_ok_and(|v| v == "1");
    for (j, (def_name, enc, modes)) in ENC_PROBES.iter().enumerate() {
        let fit_mode: &[&str] = if fit && *enc != "UTF-8" { &["fit"] } else { &[] };
        for (k, mode) in modes.iter().chain(fit_mode).enumerate() {
            let site = format!("{def_name}{mode}").replacen("dredgrprobe", "probe", 1);
            // Every byte as one character: the mock sends it back as that byte.
            let route = |mode: &str| {
                let (bytes, content_type) =
                    if mode == "dec" { (dec_page(enc), "text/html") } else { enc_mode_page(mode) };
                json!({"path": "", "content_type": content_type, "body": bytes.iter().map(|&b| char::from(b)).collect::<String>(), "body_latin1": true})
            };
            targets.push(Target {
                def_name,
                url: format!("http://127.0.8.{}:{}/site/{site}/", 10 + 16 * j + k, rig::MOCK_PORT),
                site,
                settings: vec![("mode", mode.to_string())],
                probe: None,
                prowlarr_id: 0,
                add_error: None,
                compiled: load(def_name),
                mock: json!({"kind": "html", "total": 0, "fallback": route(mode)}),
                add_mock: Some(json!({"kind": "html", "total": 0, "fallback": route(modes[0])})),
            });
        }
    }
    for (k, (def_name, add_page, page, content_type)) in ONE_PAGE_PROBES.iter().enumerate() {
        let body =
            |page: &str| std::fs::read_to_string(rig::root().join(format!("rig/pages/{page}"))).expect("probe page");
        let site = def_name.trim_start_matches("dredgr").to_string();
        targets.push(Target {
            def_name,
            url: format!("http://127.0.9.{}:{}/site/{site}/", 10 + k, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load(def_name),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/pre", "content_type": content_type, "body": body(page)}, {"path": "api/nr", "content_type": content_type, "body": body(page)}]}),
            add_mock: Some(json!({"kind": "json", "total": 0, "routes": [{"path": "api/pre", "content_type": content_type, "body": body(add_page)}, {"path": "api/nr", "content_type": content_type, "body": body(add_page)}]})),
        });
    }
    let andmatch_page = json!({"data": ANDMATCH_TITLES.iter().enumerate().map(|(i, t)| json!({"id": i + 1, "t": t})).collect::<Vec<_>>()});
    for (k, def_name) in ANDMATCH_PROBES.iter().enumerate() {
        let site = def_name.trim_start_matches("dredgr").to_string();
        targets.push(Target {
            def_name,
            url: format!("http://127.0.9.{}:{}/site/{site}/", 200 + k, rig::MOCK_PORT),
            site,
            settings: Vec::new(),
            probe: None,
            prowlarr_id: 0,
            add_error: None,
            compiled: load(def_name),
            mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/andmatch", "content_type": "application/json", "body": andmatch_page.to_string()}]}),
            add_mock: None,
        });
    }
    let diacritics_page = json!({"data": DIACRITICS_PROBES.iter().enumerate().map(|(i, t)| json!({"id": i + 1, "di": t})).collect::<Vec<_>>()});
    targets.push(Target {
        def_name: "dredgrprobediacritics",
        site: "probediacritics".into(),
        url: format!("http://127.0.9.210:{}/site/probediacritics/", rig::MOCK_PORT),
        settings: Vec::new(),
        probe: None,
        prowlarr_id: 0,
        add_error: None,
        compiled: load("dredgrprobediacritics"),
        mock: json!({"kind": "json", "total": 0, "routes": [{"path": "api/diacritics", "content_type": "application/json", "body": diacritics_page.to_string()}]}),
        add_mock: None,
    });
    targets.push(Target {
        def_name: "dredgrprobepathenc",
        site: "probepathenc".into(),
        url: format!("http://127.0.5.50:{}/site/probepathenc/", rig::MOCK_PORT),
        settings: Vec::new(),
        probe: None,
        prowlarr_id: 0,
        add_error: None,
        compiled: load("dredgrprobepathenc"),
        mock: json!({"kind": "json", "total": 12}),
        add_mock: None,
    });
    // `COMPARE_ONLY=a,b`: only the definitions whose names start with one of these, nothing
    // written (goldens, feeds and contract probes stay as they are).
    let only: Option<Vec<String>> =
        std::env::var("COMPARE_ONLY").ok().map(|v| v.split(',').map(str::to_string).collect());
    if let Some(only) = &only {
        targets.retain(|t| only.iter().any(|o| t.def_name.starts_with(o.as_str())));
        assert!(!targets.is_empty(), "COMPARE_ONLY matches no definition");
        eprintln!("COMPARE_ONLY: {} indexers, nothing written", targets.len());
    }
    let write = only.is_none();
    for t in &targets {
        let r = mock(
            "PUT",
            &format!("/__mock/sites/{}", t.site),
            Some(&t.add_mock.as_ref().unwrap_or(&t.mock).to_string()),
        );
        assert_eq!(r.status, 200, "mock rejected site {}: {}", t.site, r.body);
    }

    let data = rig::run_dir().join("prowlarr-compare");
    let _ = std::fs::remove_dir_all(&data);
    install(&data, &targets);
    let prowlarr = rig::start_prowlarr_at(&data);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let schema =
        api(&prowlarr.key, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    for t in &mut targets {
        mock("DELETE", "/__mock/log", None);
        match add_indexer(&prowlarr.key, &schema, t) {
            Ok(id) => t.prowlarr_id = id,
            Err(e) => {
                let log = mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default();
                let upstream = log.into_iter().filter(|e| e["site"] == t.site.as_str()).collect();
                t.add_error = Some((e, upstream));
            }
        }
    }
    // Adding an indexer makes Prowlarr test it with a search of its own; let those finish.
    std::thread::sleep(HOST_SPACING);
    for t in targets.iter().filter(|t| t.add_mock.is_some()) {
        let r = mock("PUT", &format!("/__mock/sites/{}", t.site), Some(&t.mock.to_string()));
        assert_eq!(r.status, 200, "mock rejected site {}: {}", t.site, r.body);
    }

    let zone = SystemZone { cache: Mutex::new(HashMap::new()) };
    let golden_dir = rig::root().join(format!("verify/golden/prowlarr-{version}/search"));
    if write {
        let _ = std::fs::remove_dir_all(&golden_dir);
        std::fs::create_dir_all(&golden_dir).expect("golden dir");
    }

    // Prowlarr's documents as the apps receive them: caps per definition, and below, the raw feed
    // of every case. The feed writer of the server is checked against these.
    let feed_dir = rig::root().join(format!("verify/golden/prowlarr-{version}/feed"));
    if write {
        let _ = std::fs::remove_dir_all(&feed_dir);
        std::fs::create_dir_all(&feed_dir).expect("feed dir");
    }
    let mut caps_done: Vec<&str> = Vec::new();
    for t in &targets {
        if t.add_error.is_some() || caps_done.contains(&t.def_name) {
            continue;
        }
        caps_done.push(t.def_name);
        let url = rig::prowlarr_url(&format!("/{}/api?t=caps&apikey={}", t.prowlarr_id, prowlarr.key));
        let reply = http::get(&url, 30).unwrap_or_else(|e| panic!("caps of {}: {e}", t.site));
        let doc = json!({
            "prowlarr": version,
            "definition": t.def_name,
            "indexer_id": t.prowlarr_id,
            "status": reply.status,
            "headers": kept_headers(&reply),
            "body": scrub_key(&reply.body, &prowlarr.key),
        });
        if write {
            std::fs::write(
                feed_dir.join(format!("caps-{}.json", t.def_name)),
                serde_json::to_string_pretty(&doc).expect("json") + "\n",
            )
            .expect("write caps");
        }
    }
    let mut last_hit: HashMap<u64, Instant> = HashMap::new();
    let mut request_diffs: Vec<String> = Vec::new();
    let mut field_diffs: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut outcome_diffs: Vec<String> = Vec::new();
    let mut cases = 0usize;
    let mut value_table: Vec<String> = Vec::new();
    let mut items_compared = 0usize;
    let mut twins_read: HashMap<String, (String, Vec<Item>)> = HashMap::new();

    for (case, params) in matrix().into_iter().chain(andmatch_cases()).chain(maxage_cases()) {
        for t in &targets {
            if (t.site == MAXAGE_SITE) != case.starts_with("maxage") && !(t.site == MAXAGE_SITE && case == "rss") {
                continue;
            }
            let andmatch = ANDMATCH_PROBES.contains(&t.def_name);
            if andmatch != case.starts_with("and-") && !(andmatch && ANDMATCH_MATRIX.contains(&case)) {
                continue;
            }
            let main = t.settings.iter().any(|(k, v)| *k == "mode" && v == "main");
            if t.def_name == "dredgrprobejson" && !main && case != "rss" {
                continue;
            }
            if t.def_name.starts_with("dredgrbench")
                && t.site != MAXAGE_SITE
                && !matches!(
                    case,
                    "rss"
                        | "keyword"
                        | "tv-episode"
                        | "limit-below"
                        | "rss-limit-below"
                        | "cat-parent"
                        | "cat-mixed"
                        | "music-keyword"
                        | "book-keyword"
                        | "music-q"
                        | "book-q"
                        | "movie-genre"
                        | "movie-year"
                        | "tv-partial-ids"
                )
            {
                continue;
            }
            if t.site == "cmpfail" {
                continue;
            }
            if matches!(
                t.def_name,
                "dredgrprobecats"
                    | "dredgrprobefwd"
                    | "dredgrprobefwdthen"
                    | "dredgrprobefwdelse"
                    | "dredgrprobefwdcond"
                    | "dredgrprobenum"
                    | "dredgrprobemagnet"
                    | "dredgrprobenolink"
                    | "dredgrprobenolinkreq"
                    | "dredgrprobenolinkpub"
                    | "dredgrprobenolinksemi"
                    | "dredgrprobelinks"
                    | "dredgrprobeqs"
                    | "dredgrprobedefault"
                    | "dredgrprobepeers"
                    | "dredgrprobefilter"
                    | "dredgrprobediacritics"
                    | "dredgrprobeprejson"
                    | "dredgrprobeprexml"
                    | "dredgrprobenrhtml"
                    | "dredgrprobenrxml"
            ) && case != "rss"
            {
                continue;
            }
            let html_probe = HTML_PROBES.iter().any(|(d, _)| *d == t.def_name) || t.def_name == "dredgrprobexml";
            if html_probe && !(case == "rss" || (main && case == "keyword")) {
                continue;
            }
            if t.def_name == "dredgrprobepaths" && !matches!(case, "rss" | "keyword") {
                continue;
            }
            let enc = ENC_PROBES.iter().find(|(d, _, _)| *d == t.def_name);
            let enc_main =
                enc.is_some_and(|(_, _, modes)| t.settings.iter().any(|(k, v)| *k == "mode" && v == modes[0]));
            if enc.is_some() && !(case == "rss" || (enc_main && case == "enc-keyword"))
                || (case == "enc-keyword" && enc.is_none())
            {
                continue;
            }
            let pathenc = t.def_name == "dredgrprobepathenc";
            if (case == "path-chars" && !pathenc)
                || (pathenc && !matches!(case, "rss" | "keyword" | "punctuation" | "path-chars"))
            {
                continue;
            }
            if t.def_name.starts_with("dredgrfeed") && !matches!(case, "rss" | "keyword" | "punctuation") {
                continue;
            }
            // The odd hashes fail the search, and Prowlarr's back-off answers what follows.
            if ((t.def_name == "dredgrfeedhash" && !main) || t.def_name == "dredgrproberesult") && case != "rss" {
                continue;
            }
            if let Some(last) = last_hit.get(&t.prowlarr_id)
                && last.elapsed() < HOST_SPACING
            {
                std::thread::sleep(HOST_SPACING - last.elapsed());
            }
            cases += 1;
            let label = format!("{case} on {}", t.site);
            let (reply, log) = match &t.add_error {
                // The add-time test search is an RSS search; only the RSS case runs for these.
                Some((e, upstream)) => (
                    Reply {
                        status: 0,
                        headers: Vec::new(),
                        body: format!("add-time test failed: {e}"),
                        sent_us: 0,
                        done_us: 0,
                    },
                    upstream.clone(),
                ),
                None => {
                    mock("DELETE", "/__mock/log", None);
                    let feed_url = rig::prowlarr_url(&format!(
                        "/{}/api?{}&extended=1&apikey={}",
                        t.prowlarr_id,
                        encode(&params),
                        prowlarr.key
                    ));
                    let reply = http::get(&feed_url, 120).unwrap_or_else(|e| panic!("{label}: Prowlarr feed: {e}"));
                    last_hit.insert(t.prowlarr_id, Instant::now());
                    (reply, mock("GET", "/__mock/log", None).json().as_array().cloned().unwrap_or_default())
                }
            };
            let upstream: Vec<&Value> = log.iter().filter(|e| e["site"] == t.site.as_str()).collect();

            let mut config = Config::new(&t.compiled.definition, &t.url);
            for (k, v) in &t.settings {
                config.set(k, v);
            }
            let query = query_from(&params);
            let clock = Clock { now: Timestamp(http::now_us() as i64 / 1_000_000), zone: &zone };
            let mut sent: Vec<Request> = Vec::new();
            let mut responses: Vec<Value> = Vec::new();
            let mut content_types: Vec<Value> = Vec::new();
            let mut session = Session::new();
            let outcome = run_blocking(t.compiled.search(&config, &mut session, &query, clock), |req| {
                sent.push(req.clone());
                let method = if req.method == Method::Post { "POST" } else { "GET" };
                let headers: Vec<(&str, &str)> = req.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                match http::request_bytes(method, &req.url, &headers, req.body.as_deref(), 30) {
                    Ok((r, body)) => {
                        assert_eq!(r.status, 200, "{label}: the mock answered {}", r.status);
                        responses.push(golden_body(&body));
                        content_types.push(json!(r.header("content-type")));
                        Response { status: r.status, headers: r.headers.clone(), body }
                    }
                    Err(e) => panic!("{label}: dredgr request to the mock failed: {e}"),
                }
            });
            let outcome = outcome.map(|mut o| {
                dredgr_server::indexer::after_search(&mut o.releases, &query, clock.now);
                o
            });

            if upstream.len() != sent.len() {
                request_diffs.push(format!(
                    "{label}: Prowlarr sent {} request(s), dredgr {}",
                    upstream.len(),
                    sent.len()
                ));
            }
            for (p, d) in upstream.iter().zip(&sent) {
                let d_uri = d.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
                let p_uri = p["uri"].as_str().unwrap_or("");
                if p_uri != d_uri {
                    request_diffs.push(format!("{label}: uri\n      prowlarr {p_uri}\n      dredgr   {d_uri}"));
                }
                let d_method = if d.method == Method::Post { "POST" } else { "GET" };
                if p["method"] != d_method {
                    request_diffs.push(format!("{label}: method prowlarr {} dredgr {d_method}", p["method"]));
                }
                if p["body"].as_str().unwrap_or("") != d.body.as_deref().unwrap_or("") {
                    request_diffs.push(format!("{label}: body prowlarr {:?} dredgr {:?}", p["body"], d.body));
                }
                let p_headers: Vec<(String, String)> = p["headers"]
                    .as_array()
                    .map(|h| {
                        h.iter()
                            .filter_map(|kv| Some((kv[0].as_str()?.to_ascii_lowercase(), kv[1].as_str()?.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                for (name, value) in &d.headers {
                    let found =
                        p_headers.iter().find(|(n, _)| *n == name.to_ascii_lowercase()).map(|(_, v)| v.as_str());
                    if found != Some(value.as_str()) {
                        request_diffs.push(format!("{label}: header {name}: prowlarr {found:?} dredgr {value:?}"));
                    }
                }
            }

            let p_items = if reply.status == 200 { feed_items(&reply.body) } else { Vec::new() };
            let want = match twin_of(&t.site) {
                Some(twin) => match twins_read.get(&format!("{case} on {twin}")) {
                    Some((twin_url, items)) => {
                        let moved = as_twin_reads(items, (twin, twin_url), (&t.site, &t.url));
                        if moved == p_items {
                            outcome_diffs.push(format!("{label}: in TWINS, but Prowlarr reads it as dredgr"));
                        }
                        moved
                    }
                    None => {
                        outcome_diffs.push(format!("{label}: its twin {twin} was not searched first"));
                        p_items.clone()
                    }
                },
                None => p_items.clone(),
            };
            let want = without_kept_older(&label, want, &query, &clock).unwrap_or_else(|why| {
                outcome_diffs.push(why);
                p_items.clone()
            });
            if TWINS.iter().any(|(_, twin)| *twin == t.site) {
                twins_read.insert(label.clone(), (t.url.clone(), p_items.clone()));
            }
            if let Some((setting, field)) = t.probe {
                let value = &t.settings[0].1;
                let p_repr = if reply.status != 200 {
                    format!("HTTP {} {:.150}", reply.status, reply.body)
                } else {
                    match p_items.first() {
                        None => "no items".into(),
                        Some(item) if field == "published" => item.get("pubDate").map_or("-".into(), |d| {
                            format!("{} ({})", d, date::parse_loose(d, &clock).map_or("?".into(), |t| t.0.to_string()))
                        }),
                        Some(item) => item.get(field).cloned().unwrap_or_else(|| "absent".into()),
                    }
                };
                let d_repr = match &outcome {
                    Err(e) => format!("error: {e}"),
                    Ok(o) => match o.releases.first() {
                        None => "no items".into(),
                        Some(r) if field == "published" => r.published.0.to_string(),
                        Some(_) => dredgr_items(
                            &{
                                let mut one = o.releases.clone();
                                one.truncate(1);
                                one
                            },
                            &t.site,
                            t.prowlarr_id,
                            t.compiled.definition.privacy,
                            &zone,
                        )[0]
                        .get(field)
                        .cloned()
                        .unwrap_or_else(|| "absent".into()),
                    },
                };
                value_table.push(format!("{setting:<9} {value:>32?}  prowlarr {p_repr:<40} dredgr {d_repr}"));
            }
            match &outcome {
                Err(e) if reply.status == 200 => match failed_as_declared(&label, p_items.len(), e) {
                    Some(Ok(())) => {}
                    Some(Err(why)) => outcome_diffs.push(why),
                    None => outcome_diffs.push(format!(
                        "{label}: Prowlarr answered 200 with {} items, dredgr failed: {e}",
                        p_items.len()
                    )),
                },
                Err(_) => {}
                Ok(o) if reply.status != 200 => match read_as_declared(&label, o) {
                    Some(Ok(())) => {}
                    Some(Err(why)) => outcome_diffs.push(why),
                    None => outcome_diffs.push(format!(
                        "{label}: Prowlarr answered {} ({:.200}), dredgr succeeded",
                        reply.status, reply.body
                    )),
                },
                Ok(o) => {
                    if want.len() != o.releases.len() {
                        outcome_diffs.push(format!(
                            "{label}: Prowlarr {} items, dredgr {} releases",
                            want.len(),
                            o.releases.len()
                        ));
                    }
                    let d_items =
                        dredgr_items(&o.releases, &t.site, t.prowlarr_id, t.compiled.definition.privacy, &zone);
                    for (i, p) in want.iter().enumerate() {
                        let key = |it: &Item| it.get("guid").cloned().unwrap_or_default();
                        let d = d_items.iter().find(|d| key(d) == key(p)).or_else(|| d_items.get(i));
                        let Some(d) = d else { continue };
                        items_compared += 1;
                        for (k, what) in diff_items(p, d, &clock, 5) {
                            let e = field_diffs.entry(format!("{}: {k}", t.def_name)).or_insert((0, String::new()));
                            e.0 += 1;
                            if e.1.is_empty() {
                                e.1 = format!("{label}, item {i}: {what}");
                            }
                        }
                    }
                }
            }

            let golden = json!({
                "prowlarr": version,
                "definition": t.def_name,
                "url": t.url,
                "settings": t.settings.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "now": clock.now.0,
                "zone": "the rig's local zone, Central European time",
                "responses": responses,
                "content_types": content_types,
                "case": case,
                "params": params.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "status": reply.status,
                "upstream": upstream.iter().map(|e| json!({"method": e["method"], "uri": e["uri"], "body": logged_body(e, "body"),
                    "headers": e["headers"].as_array().map(|h| h.iter().filter(|kv| !matches!(kv[0].as_str(), Some("traceparent" | "user-agent" | "host"))).cloned().collect::<Vec<_>>())})).collect::<Vec<_>>(),
                "items": if reply.status == 200 { json!(p_items) } else { json!(reply.body) },
            });
            let file = golden_dir.join(format!("{}-{case}.json", t.site));
            if write {
                std::fs::write(&file, serde_json::to_string_pretty(&golden).expect("json") + "\n")
                    .expect("write golden");
            } else if let Ok(dir) = std::env::var("COMPARE_DUMP") {
                // With COMPARE_ONLY: Prowlarr's side of each case and its raw feed, for reading.
                let mut doc = golden.clone();
                doc["feed"] = json!(reply.body);
                std::fs::create_dir_all(&dir).expect("dump dir");
                std::fs::write(
                    Path::new(&dir).join(format!("{}-{case}.json", t.site)),
                    serde_json::to_string_pretty(&doc).expect("json") + "\n",
                )
                .expect("write dump");
            }
            if write && t.add_error.is_none() {
                let doc = json!({
                    "prowlarr": version,
                    "definition": t.def_name,
                    "site": t.site,
                    "case": case,
                    "indexer_id": t.prowlarr_id,
                    "query": format!("/{}/api?{}&extended=1&apikey={{APIKEY}}", t.prowlarr_id, encode(&params)),
                    "status": reply.status,
                    "headers": kept_headers(&reply),
                    "body": scrub_key(&reply.body, &prowlarr.key),
                });
                std::fs::write(
                    feed_dir.join(format!("{}-{case}.json", t.site)),
                    serde_json::to_string_pretty(&doc).expect("json") + "\n",
                )
                .expect("write feed");
            }
        }
    }

    if write {
        contract_probes(&prowlarr, &targets, &feed_dir, &version);
    }

    println!("compare: {cases} cases, {items_compared} items compared against Prowlarr {version}");
    println!("\nrequests: {} difference(s)", request_diffs.len());
    for d in &request_diffs {
        println!("  {d}");
    }
    println!("\noutcomes: {} difference(s)", outcome_diffs.len());
    for d in &outcome_diffs {
        println!("  {d}");
    }
    println!("\nfields: {} kind(s) of difference", field_diffs.len());
    for (k, (n, example)) in &field_diffs {
        println!("  x{n:<4} {k}\n         e.g. {example}");
    }
    println!("\nvalue probes (first item of each search):");
    for line in &value_table {
        println!("  {line}");
    }
    println!("\nProwlarr's answers are in {}", golden_dir.display());
    request_diffs.is_empty() && outcome_diffs.is_empty() && field_diffs.is_empty()
}

/// Central European time (+01:00, +02:00 from the last Sunday of March to the last Sunday of
/// October, switching at 01:00 UTC): the rig's zone when the golden answers were recorded.
#[cfg(test)]
pub(crate) struct CentralEurope;

#[cfg(test)]
impl Zone for CentralEurope {
    fn offset_at(&self, utc: i64) -> i32 {
        // The rig's zone, Europe/Amsterdam: summer time since 1977, from the first Sunday of April
        // until 1980 and the last of March since, to the last Sunday of September until 1995 and
        // of October since, changing at 01:00 UTC (a value probe dates a row in July 1970).
        let (year, _, _) = date::civil_from_days(utc.div_euclid(86_400));
        if year < 1977 {
            return 3600;
        }
        let thursday_1970_01_01_days_after_sunday = 4;
        let last_sunday = |month: u32, days: u32| {
            let last = date::days_from_civil(year, month, days);
            last - (last + thursday_1970_01_01_days_after_sunday).rem_euclid(7)
        };
        let start = if year <= 1980 { last_sunday(4, 7) } else { last_sunday(3, 31) } * 86_400 + 3600;
        let end = if year <= 1995 { last_sunday(9, 30) } else { last_sunday(10, 31) } * 86_400 + 3600;
        if (start..end).contains(&utc) { 7200 } else { 3600 }
    }
}

/// Replays Prowlarr's recorded answers (`verify/golden/`) through dredgr's engine: the same
/// queries against the same mock pages must give the same upstream requests and the same
/// releases. This keeps every behaviour learned from Prowlarr under test without running it.
#[cfg(test)]
mod replay {
    use super::*;

    #[test]
    fn golden_answers_replay_without_differences() {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/search"));
        let Ok(entries) = std::fs::read_dir(&dir) else {
            panic!("{} is missing: run `cargo xtask compare`", dir.display());
        };
        let mut defs: HashMap<String, CompiledDefinition> = HashMap::new();
        let mut failures: Vec<String> = Vec::new();
        let mut cases = 0;
        let mut answers = crate::feeds::Answers::new("search");
        for entry in entries {
            let path = entry.expect("entry").path();
            let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("golden json");
            let label = path.file_name().unwrap().to_string_lossy().into_owned();
            let def_name = g["definition"].as_str().expect("definition").to_string();
            let compiled = defs
                .entry(def_name.clone())
                .or_insert_with(|| CompiledDefinition::compile(&definition_text(&def_name)).expect("compiles"));
            let mut config = Config::new(&compiled.definition, g["url"].as_str().expect("url"));
            for kv in g["settings"].as_array().expect("settings") {
                config.set(kv[0].as_str().unwrap(), kv[1].as_str().unwrap());
            }
            let params: Vec<(String, String)> = g["params"]
                .as_array()
                .expect("params")
                .iter()
                .map(|kv| (kv[0].as_str().unwrap().to_string(), kv[1].as_str().unwrap().to_string()))
                .collect();
            let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let clock = Clock { now: Timestamp(g["now"].as_i64().expect("now")), zone: &CentralEurope };
            let responses: Vec<Vec<u8>> =
                g["responses"].as_array().expect("responses").iter().map(golden_body_bytes).collect();
            // Absent from golden answers whose pages are all `text/html` or JSON in UTF-8.
            let content_types: Vec<Option<String>> = g["content_types"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let mut sent: Vec<Request> = Vec::new();
            let mut session = Session::new();
            let query = query_from(&params);
            let outcome = run_blocking(compiled.search(&config, &mut session, &query, clock), |req| {
                let body = responses.get(sent.len()).cloned().unwrap_or_default();
                let headers = content_types
                    .get(sent.len())
                    .cloned()
                    .flatten()
                    .map(|v| vec![("content-type".to_string(), v)])
                    .unwrap_or_default();
                sent.push(req.clone());
                Response { status: 200, headers, body }
            });
            let outcome = outcome.map(|mut o| {
                dredgr_server::indexer::after_search(&mut o.releases, &query, clock.now);
                o
            });
            cases += 1;
            let indexer = torznab::FeedIndexer {
                id: 1,
                name: &def_name,
                privacy: compiled.definition.privacy,
                protocol: dredgr_engine::newznab::Protocol::Torrent,
            };
            let error = outcome.as_ref().err().map(ToString::to_string);
            answers.feed(
                label.trim_end_matches(".json"),
                &indexer,
                g["url"].as_str().expect("url"),
                false,
                outcome.as_ref().map(|o| &o.releases).map_err(|_| error.as_deref().unwrap_or_default()),
                &CentralEurope,
            );
            let upstream = g["upstream"].as_array().expect("upstream");
            if upstream.len() != sent.len() {
                failures.push(format!("{label}: Prowlarr sent {} request(s), dredgr {}", upstream.len(), sent.len()));
            }
            for (p, d) in upstream.iter().zip(&sent) {
                let d_uri = d.url.splitn(4, '/').nth(3).map(|rest| format!("/{rest}")).unwrap_or_default();
                if p["uri"].as_str() != Some(d_uri.as_str()) {
                    failures.push(format!("{label}: uri\n  prowlarr {}\n  dredgr   {d_uri}", p["uri"]));
                }
            }
            match (g["status"].as_u64(), &outcome) {
                (Some(200), Err(e)) => {
                    let case = g["case"].as_str().unwrap_or("");
                    let case = format!("{case} on {}", label.strip_suffix(&format!("-{case}.json")).unwrap_or(""));
                    let feed_path = dir.with_file_name("feed").join(&label);
                    let items = std::fs::read_to_string(&feed_path)
                        .ok()
                        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                        .map(|f| feed_items(f["body"].as_str().unwrap_or("")).len());
                    match failed_as_declared(&case, items.unwrap_or(usize::MAX), e) {
                        Some(Ok(())) => {}
                        Some(Err(why)) => failures.push(why),
                        None => failures.push(format!("{label}: Prowlarr succeeded, dredgr failed: {e}")),
                    }
                }
                (Some(200), Ok(o)) => {
                    let feed_path = dir.with_file_name("feed").join(&label);
                    let feed: Value = serde_json::from_str(
                        &std::fs::read_to_string(&feed_path).unwrap_or_else(|e| panic!("{}: {e}", feed_path.display())),
                    )
                    .expect("feed json");
                    let mut items = feed_items(feed["body"].as_str().expect("feed body"));
                    if let Some(twin) = twin_of(feed["site"].as_str().expect("site")) {
                        let twin_label = label.replacen(feed["site"].as_str().unwrap(), twin, 1);
                        let twin_feed: Value = serde_json::from_str(
                            &std::fs::read_to_string(dir.with_file_name("feed").join(&twin_label))
                                .expect("twin's feed"),
                        )
                        .expect("feed json");
                        let twin_golden: Value = serde_json::from_str(
                            &std::fs::read_to_string(dir.join(&twin_label)).expect("twin's golden"),
                        )
                        .expect("golden json");
                        let moved = as_twin_reads(
                            &feed_items(twin_feed["body"].as_str().expect("feed body")),
                            (twin, twin_golden["url"].as_str().expect("url")),
                            (feed["site"].as_str().unwrap(), g["url"].as_str().expect("url")),
                        );
                        if moved == items {
                            failures.push(format!("{label}: in TWINS, but Prowlarr reads it as dredgr"));
                        }
                        items = moved;
                    }
                    let case =
                        format!("{} on {}", g["case"].as_str().unwrap_or(""), feed["site"].as_str().expect("site"));
                    let items = without_kept_older(&case, items, &query, &clock).unwrap_or_else(|why| {
                        failures.push(why);
                        Vec::new()
                    });
                    let items = with_declared_text(&case, items).unwrap_or_else(|why| {
                        failures.push(why);
                        Vec::new()
                    });
                    if items.len() != o.releases.len() {
                        failures.push(format!("{label}: Prowlarr {} items, dredgr {}", items.len(), o.releases.len()));
                    }
                    let site = feed["site"].as_str().expect("site");
                    let ours = dredgr_items(
                        &o.releases,
                        site,
                        feed["indexer_id"].as_u64().expect("indexer id"),
                        compiled.definition.privacy,
                        &CentralEurope,
                    );
                    for (p, d) in items.iter().zip(&ours) {
                        for (k, what) in diff_items(p, d, &clock, 5) {
                            failures.push(format!("{label}: {k}: {what}"));
                        }
                    }
                }
                (_, Ok(o)) => {
                    let case = g["case"].as_str().unwrap_or("");
                    let case = format!("{case} on {}", label.strip_suffix(&format!("-{case}.json")).unwrap_or(""));
                    match read_as_declared(&case, o) {
                        Some(Ok(())) => {}
                        Some(Err(why)) => failures.push(format!("{label}: {why}")),
                        None => failures.push(format!("{label}: Prowlarr failed ({}), dredgr succeeded", g["items"])),
                    }
                }
                (_, Err(_)) => {}
            }
        }
        assert!(cases > 0, "no golden answers in {}", dir.display());
        failures.extend(answers.check(failures.is_empty()));
        assert!(
            failures.is_empty(),
            "{} difference(s) in {cases} recorded cases:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// dredgr's caps documents equal Prowlarr's, character for character, apart from the
    /// server title and the order of custom categories (both declared in
    /// `verify/EXPLAINED.toml`; `dredgrprobepre` has upstream amigosshare's custom categories).
    #[test]
    fn caps_equal_prowlarrs() {
        let version = rig::pin("PROWLARR_VERSION");
        let dir = rig::root().join(format!("verify/golden/prowlarr-{version}/feed"));
        let mut n = 0;
        for entry in std::fs::read_dir(&dir).expect("feed dir") {
            let path = entry.expect("entry").path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.starts_with("caps-") {
                continue;
            }
            let g: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
            let def_name = g["definition"].as_str().expect("definition");
            let compiled = CompiledDefinition::compile(&definition_text(def_name)).expect("compiles");
            let mut ours = String::new();
            torznab::write_caps(&mut ours, &compiled.definition, &compiled.categories);
            let ours = ours
                .replace(&format!("<server title=\"{}\" />", torznab::SERVER_TITLE), "<server title=\"Prowlarr\" />");
            if let Err(first) = crate::corpus::caps_compare(g["body"].as_str().expect("body"), &ours) {
                panic!("{name}: {first}");
            }
            n += 1;
        }
        assert!(n >= 4, "caps documents missing in {}", dir.display());
    }

    #[test]
    fn central_european_offsets() {
        let z = CentralEurope;
        assert_eq!(z.offset_at(1_730_973_600), 3600, "November");
        assert_eq!(z.offset_at(1_720_684_800), 7200, "July");
        assert_eq!(z.offset_at(1_711_846_799), 3600, "2024-03-31 00:59:59 UTC");
        assert_eq!(z.offset_at(1_711_846_800), 7200, "2024-03-31 01:00:00 UTC");
        assert_eq!(z.offset_at(1_729_990_799), 7200, "2024-10-27 00:59:59 UTC");
        assert_eq!(z.offset_at(1_729_990_800), 3600, "2024-10-27 01:00:00 UTC");
        assert_eq!(z.offset_at(17_309_736), 3600, "July 1970, before summer time");
        assert_eq!(z.offset_at(811_000_000), 7200, "13 September 1995");
        assert_eq!(z.offset_at(812_000_000), 3600, "25 September 1995: summer time had ended");
    }
}
