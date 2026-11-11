# Research: Torznab and Newznab wire specs

Sources read (2026-11-10): Torznab spec 1.3 draft and its revision pages
(`torznab.github.io/spec-1.3-draft/`), the Newznab API (`newznab.readthedocs.io/en/latest/misc/api.html`,
RST source), and the older snapshot at `inhies.github.io/Newznab-API/`. Tags: **[E]** explicit in a
spec, **[I]** inferred.

**Headline:** the specs cover less than the *arr apps use. `tmdbid`, `traktid`, `doubanid`,
`imdbid` on tvsearch, `year` on tv/movie, `publisher` on book, any JSON schema, and a Torznab
response-count element are not defined in either spec. Those are pinned down from client behaviour
(`arr-clients.md`) and from Prowlarr's actual output (differential testing).

## Transport and functions

- HTTP GET `/api?t=<function>&...`; `t` mandatory; parameter names case-insensitive [E].
- `apikey` may be required; for `caps` usually not [E].
- Functions in both specs: `caps`, `search`, `tvsearch`, `movie`, `music`, `book`. Newznab-only:
  `details`, `getnfo`, `get`, cart, comment, `register`, `user`, `nzbadd`.
- A conforming service supports `caps` and `search`; anything else may answer error 203 [E].

## Parameters

Common to all searches:

| Param | Semantics |
|---|---|
| `cat` | comma list of ints, OR filter; malformed gives 201; unknown ids ignored; absent means all [E] |
| `q` | free text, UTF-8, URL-encoded, case-insensitive; empty `q` returns latest items (the RSS mode) [E] |
| `offset` | 0-based, default 0; offset beyond total returns an empty set, not an error [E] |
| `limit` | default and max come from caps `<limits>`; clamp to max [E] |
| `extended` | `1` returns all extended attributes, overrides `attrs` [E] |
| `attrs` | comma list of attribute names to include [E] |
| `o` | `json` or `xml`, default xml; Newznab only, no schema defined [E] |
| `maxage` | days; Newznab only; meaning for torrents undefined [E] |

Per function (all optional): `tvsearch`: `q`, `rid`, `tvdbid`, `tvmazeid`, `season` ("S13" or
"13"), `ep` ("E13" or "13"). `movie`: `q`, `imdbid` (no `tt` in the examples), `genre`. `music`:
`album`, `artist`, `label`, `track`, `year`, `genre`. `book`: `title`, `author`. Torznab adds `tag`
(comma list, `-` prefix excludes). Multiple id parameters combine with OR [E, Torznab rev 1.1]. A
service that does not support a supplied parameter "shall return an empty result" [E, rev 1.1].

## Caps document

```xml
<?xml version="1.0" encoding="UTF-8"?>
<caps>
  <server version="1.1" title="..." strapline="..." email="..." url="..." image="..."/>
  <limits max="100" default="50"/>
  <registration available="yes" open="yes"/>
  <searching>
    <search available="yes" supportedParams="q"/>
    <tv-search available="yes" supportedParams="q,rid,tvdbid,season,ep"/>
    <movie-search available="no" supportedParams="q,imdbid,genre"/>
    <audio-search available="no" supportedParams="q"/>
    <book-search available="no" supportedParams="q"/>
  </searching>
  <categories>
    <category id="2000" name="Movies"><subcat id="2010" name="Foreign"/></category>
  </categories>
  <tags><tag name="anonymous" description="..."/></tags>
</caps>
```

Client defaults when `supportedParams` is absent [E, rev 1.1]: search `q`; tv-search
`q,rid,season,ep`; movie-search `q,imdbid`; audio-search `q`; book-search `q`.

## Result feed

- Namespaces: `xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"`,
  `xmlns:torznab="http://torznab.com/schemas/2015/feed"` [E].
- `<rss version="2.0"><channel>` with title, description,
  `<newznab:response offset="0" total="N"/>`, then `<item>` elements. Which prefix a Torznab feed
  uses for the response element is unspecified.
- Item: `title`, `guid`, `link` (download URL), `comments`, `pubDate` (RFC 822), `category`,
  `description`, `enclosure url length type`.
- Enclosure type: `application/x-nzb` (Newznab); `application/x-bittorrent` or
  `application/x-bittorrent;x-scheme-handler/magnet` (Torznab). Enclosure `length` is ambiguous, so
  the `size` attribute is authoritative. The download URL must not need extra authentication [E].
- Attributes: `<torznab:attr name="..." value="..."/>`, repeatable. Mandatory: `size`, `category`.
  Torznab-specific: `seeders`, `leechers`, `peers` (= seeders + leechers), `infohash` (lower-case
  hex), `magneturl`, `minimumratio`, `minimumseedtime` (seconds), `downloadvolumefactor`,
  `uploadvolumefactor`, `seedtype`, `tag`. Shared: `files`, `grabs`, `poster`, `imdb`, `tvdbid`,
  `rageid`, `tvmazeid`, `season`, `episode`, `genre`, `year`, `language`, `subs`, `artist`,
  `album`, `author`, `booktitle`, `publisher`, and more. No attribute is defined for tmdb, trakt or
  douban ids.

## Errors

`<error code="100" description="Incorrect user credentials"/>`; Newznab says implementations
"always respond with HTTP 200 OK". Ranges: 100-199 account (100 bad credentials, 101 suspended,
102 not authorised), 200-299 API call (200 missing parameter, 201 incorrect parameter, 202 no such
function, 203 function not available), 300-399 content (300 no such item), 900 unknown, 910 API
disabled. What HTTP status and body Prowlarr actually emits for rate limits, disabled indexers and
upstream failures is not in any spec and must be captured from Prowlarr.

## Categories

1000 Console, 2000 Movies, 3000 Audio, 4000 PC, 5000 TV, 6000 XXX, 7000 Books, 8000 Other;
sub-categories in tens; 100000 and up are site-specific custom categories declared in caps. The
table dredgr must match is the one in the Cardigann wiki (see `definitions-corpus.md` source),
which differs slightly from both Newznab versions.

## Ambiguities to resolve against Prowlarr's real output

`id` vs `guid` parameter naming; `backdropurl` vs `backdropcoverurl`; `booktitle` vs `title`;
`apilimits` attribute casing; response Content-Type; JSON output shape; how unsupported parameters
are treated in practice; whether both parent and sub category ids are emitted per item.
