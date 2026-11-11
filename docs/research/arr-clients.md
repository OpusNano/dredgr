# Research: how the *arr apps call Torznab/Newznab endpoints

Read from the client apps' own source on 2026-11-10: Sonarr (develop c018578 and main bc54afb),
Radarr (develop 7e3f80c), Lidarr (develop 28ab333), Readarr (develop 0b79d30). Everything is read
from code unless marked **Inferred**. The apps' release-name parser was not read (one accidental
three-line exposure is logged in `docs/DECISIONS.md` D-015). File references are to Sonarr;
the other apps mirror the layout.

## What this means for dredgr (summary)

1. Client timeout is **100 s** for every indexer request. dredgr must answer before that.
2. The apps fetch all indexers **in parallel** and wait for each. Fan-out is client-side.
3. An `<error>` document is only read on **HTTP 200**. Any status ≥ 400 becomes a generic failure
   before parsing. HTTP 429 with `Retry-After` is the one status with special handling.
4. Each failure moves the app's own back-off ladder for that indexer. What dredgr returns when an
   upstream is down, rate-limited or in back-off decides how long the app ignores the indexer.
5. Paging: the app keeps requesting pages while a page comes back full. A proxy that ignores
   `offset` gets **up to 10 identical requests** per query.
6. RSS gap detection needs newest-first order, real `pubDate`s, and **download URLs that are
   stable across requests**. Links minted by dredgr must be deterministic.
7. The indexer Test (which app sync triggers) requires **at least one release** on the first RSS
   page in the configured categories.
8. If a release carries `magneturl`, the app sends the magnet to the download client and never
   fetches the proxy's download link.
9. There is no Prowlarr-specific code in the apps. `{Name} (Prowlarr)` is only a convention.

## 1. Capabilities (`Indexers/Newznab/NewznabCapabilitiesProvider.cs`)

- Request: `GET {baseUrl}{apiPath}?t=caps[&apikey=KEY]`.
- Cached in memory for 7 days, keyed by the full settings JSON. Any settings change or an app
  restart refetches. Fetched lazily on first use.
- Parsed: root must be an un-namespaced `<caps>`; `limits@default`, `limits@max`;
  `searching/search`, and the app's own mode element (`tv-search` Sonarr, `movie-search` Radarr,
  `audio-search` Lidarr, `book-search` Readarr) with `@available`, `@supportedParams`,
  `@searchEngine`; `categories/category@id,@name` and `subcat@id,@name`.
- Defaults when absent: page size 100/100; search `[q]`; Sonarr tv `[q,rid,season,ep]`; Radarr
  movie `[q,imdbid,imdbtitle,imdbyear]`; Lidarr audio `[q,artist,album]`; Readarr book
  `[q,author,title]`. `available != "yes"` or a missing element means the mode is unsupported.
- If `supportedParams` is present on the tv/movie element, the app sends all supported ids in one
  request ("aggregate id search").
- Failures: HTTP ≥ 400, malformed XML, wrong root, or `<error>` code 100-199 are rethrown and not
  cached. Other parse problems (missing `available`, non-integer limits, category without id or
  name) silently cache the defaults until the app restarts.
- Page size: `Clamp(default, min(100, max), max)`; max 30 pages.

## 2. Request shapes

Parameter order is fixed:

```
{baseUrl}{apiPath}?t={type}&cat={c1,c2}&extended=1{additionalParameters}&apikey={key}&offset={page*size}&limit={size}{extra}
```

- Categories comma-joined, unencoded. The API key is always a query parameter, never a header.
- Paging continues while a page returns at least `limit` parsed items, up to 1000 results per
  query.
- The app spaces its own requests to one indexer 2 s apart.

**Sonarr**

| Operation | Request |
|---|---|
| RSS | `t=tvsearch`, categories ∪ anime categories, no other parameters |
| Episode | `t=tvsearch&tvdbid=..&imdbid=tt..&rid=..&tvmazeid=..&tmdbid=..&season=S&ep=E` (imdbid keeps `tt`) |
| Season | same without `ep` |
| Daily | `&season=YYYY&ep=MM/DD` (literal slash) |
| Anime | `t=tvsearch&{ids}&q=NN`, then per title `t=search&q={title}+NN`; optionally standard-format queries too |
| Special | `t=search&q={series} {episode title}` with spaces as `+` |

Tier 0 is the id query; tier 1 is one text query per scene title and runs only if tier 0 returned
no valid release. Without aggregate support only the first of tvdb, imdb, rage, maze, tmdb is sent.
`title` in supportedParams switches text search from `q=` to `title=`. Typical episode search: one
request; worst case one plus one per alias, each up to 10 pages.

**Radarr:** RSS `t=movie`. Search tier 0 `t=movie&tmdbid=N&imdbid=1234567` (the `tt` is stripped);
tier 1 `t=search&q={title}%20{year}` per title.

**Lidarr:** RSS `t=music`. Album search `t=music&q=&artist=A&album=B` (the empty `q=` is real),
then `t=search&q=A%20B`.

**Readarr:** RSS `t=book`. Torznab only: `t=book&author=A&title=T`, then `t=book&title=T`, then
text searches.

## 3. Response parsing (`Indexers/RssParser.cs`, `Torznab/TorznabRssParser.cs`)

- Items at `rss/channel/item`. Content-Type is not checked.
- Error document: any `<error>` element anywhere, with `code` and `description`. Code 100-199 is an
  API key error. Description exactly `Request limit reached` is a rate-limit error with a 1 h
  minimum back-off. Anything else is a generic indexer error.

| Field | Source | If missing or bad |
|---|---|---|
| `title` | element | empty title drops the release |
| `guid` | element text | random guid; results are de-duplicated per indexer by guid |
| `pubDate` | element | missing fails the whole fetch and the Test; unparseable skips the item |
| download URL | `<enclosure url>` only; `<link>` is never used | no enclosure skips the item |
| size | `torznab:attr size`, else enclosure `length`, else 0 (unknown) | |
| `comments` | element | info URL |
| `infohash`, `magneturl` | attrs | optional |
| `seeders`, `peers` | attrs, integer | non-integer skips the item; below minimum seeders rejects; absent is not rejected |
| `downloadvolumefactor` | attr | 0 freeleech, 0.5 half, 0.75 and 0.25 partial |
| `uploadvolumefactor` | attr | 2 double upload |
| `tag` | repeated attr | `internal`, `scene` set flags |
| ids | attrs | Sonarr `tvdbid`, `rageid`, `imdb` (integer); Radarr `tmdbid`, `imdb`; Lidarr `artist`, `album`; Readarr `author`, `booktitle` |

- Torznab enclosure: the one typed `application/x-bittorrent` (or the magnet variant) is used,
  else the first. If a page's enclosures are all `application/x-nzb`, the whole page is discarded.
- Attribute elements must be in the exact Torznab or Newznab namespace; names are case-insensitive.
- Radarr skips an item if a matching attr has no `value`.

## 4. Failure handling (`Common/Http/HttpClient.cs`, `ThingiProvider/Status/EscalationBackOff.cs`)

- Timeout 100 s.
- 429: `Retry-After` (seconds or HTTP date) is honoured; without it, 1 h.
- Other ≥ 400: a recorded failure. 403 with a Cloudflare challenge marker in the body becomes a
  Cloudflare error.
- Back-off ladder in seconds: `0, 60, 300, 900, 1800, 3600, 10800, 21600, 43200, 86400`. Each
  failure raises the level by one; each success lowers it by one. A minimum back-off raises the
  level until the period covers it. In the first 15 minutes after app start there is no escalation
  and the disable is capped at 5 minutes. DNS and connect errors do not escalate.
- While disabled, the indexer is skipped for RSS and all searches, logged only at debug level.
- A 200 with zero items is a success.

## 5. Grab path (`Download/TorrentClientBase.cs`, `Download/UsenetClientBase.cs`)

- Magnet first if present (except Torrent Blackhole).
- `.torrent`: `GET {enclosure url}` with auto-redirect off. 301, 302, 303 are followed manually; a
  `Location` starting with `magnet:` is used as a magnet. **307 and 308 are not handled.** The body
  must parse as a torrent; Content-Type is ignored.
- `.nzb`: redirects followed (max 5); body must be XML with root `nzb`.
- 2 retries on 5xx or 408. 404/410 means "release unavailable" with no indexer failure; 429 is a
  grab-limit failure honouring `Retry-After`; other errors escalate the indexer's back-off.
- One grab per 2 s per URL host, so all indexers behind one manager host share that pacing.

## 6. RSS sync (`Indexers/HttpIndexerBase.cs`)

- Default interval 15 min (Sonarr, Lidarr, Readarr), 30 min (Radarr); minimum 10.
- The newest release by `pubDate` is remembered per indexer. Later syncs page while pages are full
  until a page contains an older item or one with the same download URL. Hard cap 30 pages.

## 7. Indexer Test and creation through the app's API

1. `t=caps` if not cached.
2. First RSS page: must parse to at least one release, else "Query successful, but no results in
   the configured categories".
3. Capabilities check. Sonarr: search has `q`, or tv-search has (`q` or `tvdbid` or `rid`) with
   `season` and `ep`. Radarr: a configured category exists in caps and search has `q` or
   movie-search has (`q` or `tmdbid` or `imdbid`). Lidarr: search has `q`, or audio-search has
   `artist` and `album`.

`POST /api/v3/indexer` runs the Test whenever any enable flag is true, even with
`?forceSave=true`. `PUT` runs it only if enabled, changed and not forced.

## 8. What a syncing manager sends to the app

- Resource: `name` (unique), `implementation` (`Torznab` / `Newznab`), `configContract`
  (`TorznabSettings` / `NewznabSettings`), `enableRss`, `enableAutomaticSearch`,
  `enableInteractiveSearch`, `priority` (1-50, default 25), `tags`, `fields: [{name, value}]`.
- Field names, matched exactly:
  - Sonarr: `baseUrl, apiPath, apiKey, categories, animeCategories, animeStandardFormatSearch,
    additionalParameters, multiLanguages, failDownloads, minimumSeeders, seedCriteria.seedRatio,
    seedCriteria.seedTime, seedCriteria.seasonPackSeedTime,
    rejectBlocklistedTorrentHashesWhileGrabbing` (v5 adds `seedCriteria.seasonPackSeedGoal`,
    `seedCriteria.seasonPackSeedRatio`, `rejectTorrentFilesWithBlockedExtensionsWhileGrabbing`).
  - Radarr: `baseUrl, apiPath, apiKey, categories, additionalParameters, multiLanguages,
    failDownloads, removeYear, minimumSeeders, seedCriteria.seedRatio, seedCriteria.seedTime,
    rejectBlocklistedTorrentHashesWhileGrabbing, requiredFlags`.
  - Lidarr, Readarr (API v1): `baseUrl, apiPath, apiKey, categories, earlyReleaseLimit,
    additionalParameters, minimumSeeders, seedCriteria.seedRatio, seedCriteria.seedTime,
    seedCriteria.discographySeedTime, rejectBlocklistedTorrentHashesWhileGrabbing`.
- Default categories: Sonarr 5030, 5040; Radarr 2000-2060; Lidarr 3000, 3010, 3030, 3040; Readarr
  3030, 7020, 8010.
- Auth to the app: `X-Api-Key` header.
- The app's requests to the manager carry `User-Agent: Sonarr/{version} (...)` (app name varies),
  accept gzip and brotli, and use HTTP/2 with downgrade.

## 9. Differences between apps

| | Sonarr | Radarr | Lidarr | Readarr |
|---|---|---|---|---|
| RSS / search type | `tvsearch` | `movie` | `music` | `book` |
| `imdbid` sent as | `tt1234567` | `1234567` | | |
| RSS default interval | 15 min | 30 min | 15 min | 15 min |
| App API version | v3 (v5 on develop) | v3 | v1 | v1 |

Back-off ladder, 429 handling, grab redirect logic, timeout, paging and RSS gap logic are the same
in all four.
