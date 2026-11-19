# Research: Prowlarr's Torrent RSS Feed indexer (session 223, D-297)

Two sources. **Read**: Prowlarr 2.7.0.5723's own implementation of this custom-code indexer
(`src/NzbDrone.Core/Indexers/Definitions/TorrentRss/*.cs`, `Indexers/TorrentRssParser.cs`,
`EzrssTorrentRssParser.cs`, `RssParser.cs`, `XmlCleaner.cs`, `XElementExtensions.cs`; in
`vendor/prowlarr-src/`, never committed), to learn the protocol and its edge cases (AGENTS.md's
rule for custom-code indexers). **Observed**: `cargo xt compare native torrentrss` (golden
`verify/golden/prowlarr-2.7.0.5723/native/torrentrss.json` and `torrentrss-clock.json`; case
table `xtask/src/compare_native/torrentrss.rs`). Tags: **[R]** read, **[O]** observed. dredgr's
design is its own (TR-b).

## Settings and the indexer [R]

- Implementation `TorrentRssIndexer`, two default definitions in the schema: `showRSS`
  (`https://showrss.info/other/all.rss`, Allow Zero Size on, Default Release Size 512) and
  `Torrent RSS Feed` (empty URL). Public, torrent, RSS only (`SupportsSearch` false), page size 0.
- Settings: `baseUrl` (the feed's full URL; a valid root URL), `cookie` (sent as cookies, parsed
  as `name=value; ...`), `allowZeroSize` (checkbox), `defaultReleaseSize` (MB, a double, advanced),
  plus the usual base and torrent settings.
- Caps: `q` for TV, movie, music and book searches; one category, site id 1 = Other (8000).

## Requests [R]

- Only an RSS search (no term, no ids) sends anything: one `GET` of `baseUrl` trimmed of spaces
  and trailing slashes, `Accept` of RSS, the cookie. A search with a term or an id sends nothing.
- The test (add, test action) is that RSS search; no releases is a failure ("Query successful,
  but no results were returned ...").

## The feed's shape, guessed [R]

The parser's settings are guessed from one fetch of the feed (a request of its own, before the
search's own), kept 7 days per settings (the settings' JSON is the key: any change guesses
again). No guess fails the search ("Could not parse feed from ..."). In order:

1. EZRSS: the root's `torrent` prefix is `http://xmlns.ezrss.it/0.1/`, or the DOCTYPE's system id
   is `http://xmlns.ezrss.it/0.1/dtd/`, or any element's default namespace is the former. Its
   parser (enclosure URL, guid as the details link, `contentLength`, `infoHash`, `magnetURI`,
   `seeds`, `peers`) is kept if its releases pass the checks below and the size checks;
   a single item titled `No items exist - Try again later` is an error.
2. Otherwise the generic parser, first with enclosure URL and length and seeders in the
   description; no item at all is "Empty feed". No `enclosure` element on the first item: the
   item's `link` is the download URL.
3. Seeders in the description are kept only if some release got a number from it.
4. Sizes: kept from the enclosure if no release is under 2 MiB; else a `size`, then a `Size`
   element (text read as a size) if none under 2 MiB; else sizes in the description if more
   than half of the releases have one of 2 MiB or more; else no size (refused unless Allow Zero
   Size).

Checks on the releases at each turn: none ("Empty feed"), a title empty or spaces ("Feed contains
releases without title."), a download URL not starting `magnet:`, `http:` or `https:` ("Failed to
find a valid download url in the feed."), two equal guids ("Feed contains releases with same
guid"); the size checks: a size of 0 without Allow Zero Size ("Feed doesn't contain the release
content size."), a size above 0 and under 2 MiB ("Size of one or more releases lower than ...").

## Items [R]

- Items are `rss/channel/item` (any root, its `channel`, its `item`s); the text first has HTML
  named entities turned into numeric ones and characters XML does not allow dropped.
- guid: `guid`, else a new random GUID each parse; title: `title`, else `Unknown`; date: `pubDate`
  read by .NET's `DateTime.TryParse` (invariant, as UTC), then again without a trailing 2 to 4
  letter zone; none is an error that fails the whole parse; one that cannot be read drops the
  item (logged).
- Download URL: the enclosure's (a torrent or magnet type only: `application/x-bittorrent` first,
  then `application/x-bittorrent;x-scheme-handler/magnet`; other types none) or `link`; made
  absolute against the feed's URL. Comments: `comments`, absolute. Details: none (EZRSS: guid).
- Magnet: the download URL when it starts `magnet:`; the info hash from it (v1 or v2, hex).
- Seeders: from the description (`Seeders: N` or `N seeders`; else peers less leechers), else a
  seeds element (none named), else 1; peers likewise (`Peers: N`, `N peers`; else seeders plus
  leechers), else 1.
- Size: enclosure length, or `size`/`Size` element, or the description (`(\d+,)*\d+(\.\d{1,3})?`
  then `KB|MB|GB|KiB|MiB|GiB`, any case, K/M/G as 1024 powers; all digits: bytes), else the
  default size in MB times 1024 * 1024, else 0.
- Category: Other (8000) for every release.

## Observed (55 groups and 4 clocked; checked by `compare_native::torrentrss::tests`) [O]

- The add fetches the feed twice (the guess, then the test's search); every later RSS search
  once (the guess kept, also by the test action). `Accept: application/rss+xml, text/rss+xml,
  application/xml, text/xml`; the cookie as written (`Cookie: uid=1; pass=...`); a feed URL with a
  query sent as written; `feed/` asked as `/feed`; a URL with a leading space refused before any
  request (`BaseUrl`: "must be valid URL that starts with http(s)://").
- Searches with a term or an id, an offset, or only categories other than 8000 ask nothing and
  answer an empty feed; `limit=10` is not applied (130 items); `maxage` filters by date.
- Every refused add is refused with `forceSave` too: the guess runs when the indexer is saved.
  The messages: the list in `torrentrss_refuses_prowlarrs_feeds`. A 200 HTML page that is
  well-formed XML is "Empty feed"; RSS served as `text/html` is refused (the parser's HTML check),
  as `text/plain` read; a feed with a UTF-8 byte order mark is refused as not XML; a cookie
  without `=` fails with .NET's "Index was outside the bounds of the array"; 404 and 500 at the
  add: "Could not parse feed from <url>".
- Fields: the release's size from the shape guessed (enclosure; `size`/`Size` text through the
  size reader: `700 MiB` 734003200, `3,000 MB` 3145728000); descriptions: `Size: 1,234.5 MB`
  1294467072, `4.2GB`, `Size:1.1GB` and `1.5 gb` read; `2.5 TB`, `1 468 006 400 bytes` and
  `1.2345 GB` (four decimals) give 0; the first size of the text is taken (`1024 KB and 3.4 GB`
  is 1 MiB). Default size 0.5 MB is 524288. Seeders/peers by the patterns: `Seeds: 7 Peers: 9`
  gives seeders 1 and peers 7 (`7 Peers` matches first); none gives 1 and 1. A magnet's info hash
  upper case; a magnet grab answered 301 to it. EZRSS' seeds, peers, hash and length read; its
  guid becomes `comments` (the details link); a plain feed's `comments` element is not written.
- Dates: `10 Nov 2025 12:00:00 EST` read as 12:00 UTC (the zone dropped); `11/10/2025 12:00:00`
  as 10 November; `Sun, 10 Nov 2025` (a wrong weekday) and a Unix time leave the item out, as
  does `not a date`; the rest of the feed is answered.
- Titles: entities decoded (`&nbsp;` kept as U+00A0, `&bogus;` becomes `&`), control characters
  dropped, spaces kept as sent; a missing title `Unknown`; no guid gives a new random one each
  answer.
- The guess is kept: a feed whose items lose their enclosure after the add is read with the
  old shape (sizes 0) by searches and the test until the settings change or 7 days pass.
- Failures after the add (stepped clock): a 500 asked three times; a 500, a 200 HTML page or
  garbage back off 60 s, a 429 with `Retry-After: 120` 300 s; held searches (with a term too)
  answered Prowlarr's 429 document without asking; the next search after the back-off asks.

## For TR-b (to decide with this evidence; each difference in `verify/EXPLAINED.toml`)

Candidates where Prowlarr's answer looks wrong for the user: the byte order mark refused; a zone
abbreviation dropped (EST read as UTC); the shape guessed once and kept for 7 days though the
feed changed; `limit` not applied; random guids for items without one (the apps see a new
release each fetch); `2.5 TB` and four decimals giving 0; the forced save refused.
