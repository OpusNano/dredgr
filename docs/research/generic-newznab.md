# Research: Prowlarr's Generic Torznab and Generic Newznab

Two sources. **Read**: Prowlarr 2.7.0.5723's own implementation of these custom-code indexers
(`src/NzbDrone.Core/Indexers/Definitions/Newznab/*.cs`, `Torznab/*.cs`, `Indexers/RssParser.cs`,
`TorrentRssParser.cs`; fetched into `vendor/prowlarr-src/`, never committed), to learn the
protocol and its edge cases (AGENTS.md's rule for custom-code indexers). **Observed**: `cargo xtask
compare newznab` (36 mock sites, 253 cases, `verify/golden/prowlarr-2.7.0.5723/newznab/`). Tags:
**[R]** read in the source, **[O]** observed in the recording. dredgr's design is its own.

## Settings and adding

- Settings: base URL, API path (default `/api`), API key, additional parameters (raw text
  appended to every search URL, `&a=b` form), VIP expiry; torrents add the usual seed settings
  [R]. Caps are fetched from `{base}{apiPath}?t=caps[&apikey=K]` at add time, kept in the
  indexer's stored settings and cached in memory for 7 days per settings [R]; adding also runs one
  RSS search (`t=search&extended=1`) [O] and refuses an indexer whose caps allow no search Prowlarr
  can use (`q` in search, or tv-search with `q`/an id and both `season` and `ep`, or ...) [R].
- Caps parsing [R]: `limits default/max`; per mode `available="yes"` and `supportedParams`
  (absent: `q` only; mode absent or not available: nothing); `searchEngine="raw"`. Both
  `music-search` and `audio-search` are read as music (only `audio-search` in the code; the
  `tzcapsall` recording shows what Prowlarr made of each).
- Categories [R, O]: each caps category maps to a standard one by name (parent names: equal,
  ignoring case; then an `AllCats` entry with the same id whose name contains it; then a standard
  parent name contained in it; then the standard parent with the same id; else Other 8000);
  subcats by `Parent/Sub` name, then by id, then `Parent/Other`, else Other/Misc 8010. Every site
  category also becomes a custom category `100000 + site id` named as on the site (`tv/Weird`
  is 105999; site id 100001 becomes 200001) [O, `add-tzcustom.json`]. Items carry both ids.

## Requests [R, O]

- `{base}{apiPath}?t=<mode>&extended=1`, then `&cat=` (the site's ids for the asked categories,
  children before parents: `cat=5000` asks `cat=5040,5000`), then the additional parameters
  as written, then `&apikey=`, then the query parameters in this order: ids, season, ep, `q`,
  `limit`, `offset`, `minage`, `maxage`, `minsize`, `maxsize`. Values form-encoded (`+` for space).
- A mode is used only with an id parameter the caps support; without one the search is sent as
  `t=search` with `q` only (`movie-keyword` sends `t=search&q=The+Matrix`); an id the caps do not
  support makes Prowlarr skip the indexer (empty answer, nothing sent: `tv-episode` with `imdbid`
  on caps without it) [O].
- `limit` and `offset` go upstream only when the app sent them (`limit=0` not at all), unclamped
  (`limit=500` with caps max 50) [O]. Paging reaches the site: `offset=100` returns items 101 to
  150 (unlike definition indexers, which ask the site once: all on the first page, an empty
  second) [O].
- `season=0` is sent as `00`; an IMDb id loses `tt` [O]. A `+` in the app's term becomes `%2520`
  upstream (`NewsnabifyTitle` writes `%20`, then the query is encoded again) [R, O].
- `maxage` goes upstream and Prowlarr also drops older items itself [O].
- Headers: `Accept: application/rss+xml, text/rss+xml, application/xml, text/xml`,
  `Accept-Encoding: gzip, br` [O].

## Answers [R, O]

- An `<error code= description=>` anywhere in the document fails the search: 100 to 199 as an
  authentication failure; `Missing parameter` (Newznab also any description containing `apikey`)
  without an API key in the URL as "requires an API key"; `Request limit reached` as a request
  limit (1 h back-off, `Retry-After: 3600`); anything else as an indexer error [R]. Every failure
  is answered to the app as Prowlarr's 429 "disabled" document, 60 s the first time [O].
- HTTP: a non-200 that is not XML fails the search; an HTTP 500 is tried three times about 2 s
  apart (4.3 s); 404 fails at once; 429 with `Retry-After: 120` gives `Retry-After: 300` [O].
- XML that does not parse fails the search (garbage, empty body, a byte order mark); a 200 HTML
  page that happens to be well-formed XML gives 0 items [O].
- Items: `channel/item`. A whole feed fails when an item has no `pubDate` (or `usenetdate`) [R,
  O]; an item whose fields throw is dropped alone: a non-numeric `seeders`, a `pubDate` with the
  wrong weekday (.NET checks it) [O].
- Torznab: download URL from the preferred enclosure (`application/x-bittorrent`, then the magnet
  type), else from the first enclosure's URL; size from the `size` attribute (an integer), else
  from that enclosure's length; info hash only from the `infohash` attribute (never from a magnet
  link); peers from `peers`, else seeders + leechers; flags from the factors (2 upload: double
  upload; 0.5 download: half leech; 0: freeleech) and `internal`/`scene` tags; ids from
  `imdb`/`imdbid`, `tmdbid`/`tmdb`, `tvdbid`/`tvdb`, `tvmazeid`/`tvmaze`, `traktid`/`trakt`,
  `rageid` (integers only); poster from `coverurl`; languages from `language` attributes (else
  elements). Attribute names compared ignoring case; any prefix bound to the Torznab namespace.
  `minimumratio`, `minimumseedtime`, `magneturl` and the site's own tags are not passed on [O].
- Newznab: an item needs an enclosure of type `application/x-nzb` or without a type; the date is
  `usenetdate` when present; language attributes split at commas [R, O].
- A feed whose enclosures are all of the other protocol gives no items (a warning only) [R, O].
- Categories of an item: the `category` attributes (else `<category>` elements) through the caps
  mapping; an item left without a category is not answered (`tzcapsmin`: caps without categories
  answer nothing) [O].
- Relative links resolve against the request URL [R, O]; a missing title becomes `Unknown` [R, O];
  a missing guid becomes a random one [R].

## Where Prowlarr's answer looks wrong for the user

All seven are changed in dredgr (`verify/EXPLAINED.toml`, replayed in
`compare_newznab.rs`'s `replay`): (1) answered empty without asking; (2) standard ids kept;
(3) `tt` read; (4) `+` sent as a space; (5) nzb-only items left out, a typeless enclosure is the
torrent with its length; (6) RFC 822 zone names read; (7) the magnet's hash kept. Also changed:
Newznab-namespace `attr` elements read, a byte order mark read past, a non-RSS page (login page)
a failure, a missing guid the download link, `music-search` read when `audio-search` is absent.
Kept as Prowlarr: an item with a non-numeric `seeders`/`peers`/`leechers` or a wrong weekday is
left out alone, one without `pubDate` fails the feed, items without an enclosure are left out,
`genre`, `minimumratio`, `minimumseedtime` and the site's own tags are not passed on, `year` is
not sent upstream, an unsupported id makes the search answer empty.

1. A keyword search on a site whose caps say `search available="no"` is sent without `q` and
   answers the latest items as if they matched (`tzcapsnosearch-keyword`).
2. An item whose only categories are standard ids the caps do not list is dropped; caps without
   categories answer nothing at all (`tzcapsmin`, `tzcapsbig`).
3. `imdbid="tt0944947"` is read as no IMDb id (`int.TryParse` of `tt...`), item 01 of `tzitems`.
4. A `+` in a search term reaches the site as `%20` text (`plus`).
5. A torrent item with only an nzb enclosure, or an enclosure without a type, is answered with
   size 0 and the enclosure's link (items 17 and 19 of `tzitems`).
6. A named zone such as `EST` in `pubDate` is read as UTC (item 11).
7. A magnet-only item loses its info hash (item 4).

## Generic Newznab in dredgr

The same indexer as Torznab with a protocol: requests, caps and failures follow the same rules
(the `nz*` recording shows no difference). Usenet items: the nzb (or typeless) enclosure,
`usenetdate` first, no torrent fields, languages split at commas; written as Newznab items.
Carried over from the Torznab changes above: `tt` ids read, `+` as a space, and the mirror of the
namespace rule (Torznab `attr` elements in a Newznab feed are read, `nzitems` 10).
