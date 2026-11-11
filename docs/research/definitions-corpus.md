# Research: the Cardigann definition corpus

Source: `github.com/Prowlarr/Indexers` at commit `25d3299` (2026-11-10), directories
`definitions/v11` (581 files) and `definitions/v12` (1 file). Format reference:
`wiki.servarr.com/prowlarr/cardigann-yml-definition`. Numbers below are **measured** with
`tools/corpus-stats/analyze_defs.py <defs_dir>...` and will drift as upstream changes; re-run
rather than trust them.

Note on provenance: the wiki format reference is itself synced from Jackett's wiki. It was read as
the published description of the definition format (the contract), not as a description of how any
engine is built. See `docs/DECISIONS.md` D-014.

## Versions

- `VERSIONS` file: `CURRENT_VERSION=11`, `MAX_VERSION=12`, `MIN_VERSION=11`, `NEXT_VERSION=13`.
- v1 to v10 directories hold only a `schema.json`; all live definitions are v11. v12 adds the
  `base64decode` / `base64encode` filters (one definition uses it so far).
- A Prowlarr build falls back to an older version directory if it does not support the newest.
  A new schema version normally means engine changes are needed. dredgr must detect an unknown
  version or unknown key loudly rather than load and silently misbehave.
- Upstream is synced daily from Jackett by script, with a blocklist. Definitions change constantly.

## Shape of the corpus (582 definitions, 3.57 MB of YAML, median 5.6 kB, max 54 kB)

| Dimension | Counts |
|---|---|
| Privacy | private 442, public 81, semi-private 59 |
| Response type | HTML 412, JSON 143, XML 27 (never mixed within one definition) |
| Login method | get 148, cookie 141, form 124, post 85, no login block 83, block without method 1 |
| Login extras | image captcha 43, `selectorinputs` 21, `cookies` 11, `submitpath` 8, `selectors` 5, `headers` 1 |
| Search paths per definition | one 536, two 35, three or more 11 |
| `requestDelay` set | 76 (2 s in 54 of them; range 0.5 to 10.1 s) |
| Encoding | UTF-8 540; windows-1251 17; ISO-8859-2 9; ISO-8859-1 7; windows-1252/1250/1256/1255/874, TIS-620 the rest |
| Language | en-US 201, zh-CN 141, ru-RU 48, de-DE 28, hu-HU 28, fr-FR 21, 32 others |
| `download` block | 69 (`selectors` 55, `before` 15, `infohash` 8, `headers` 2, `method` 1) |
| Other header keys | `legacylinks` 199, `replaces` 32, `certificates` 15, `followredirect: true` 11, `testlinktorrent: false` 6 |
| Caps | all have `modes.search`; tv-search 471, movie-search 453, music-search 413, book-search 334; `allowrawsearch` 23, `allowtvsearchimdb` 15 |
| Category mappings | 18,668 entries in total; 13 definitions have 200 or more |
| Settings types | select 916, info 788, checkbox 622, text 596, password 207, info_cookie 141, info_flaresolverr 57, info_useragent 17, info_category_8000 11 |

Tracker software families, from the trailing comment in each file: about 180 are a handful of
engines (NexusPHP roughly 125 including its JSON API, UNIT3D JSON API 78, then XBTIT, TS Special
Edition, Luminance, TSUE, TorrentPier, TBDev, Gazelle-likes, Torznab-XML passthroughs 25). About
150 are tagged "engine n/a/tbd". Engine families matter for verification: one realistic fixture
set per family covers many definitions.

## What the engine has to implement (frequency = occurrences across the corpus)

**Filters (23 distinct):** re_replace 1615, replace 866, dateparse 594, append 587, regexp 317,
querystring 278, andmatch 57 (rows only), prepend 41, split 40, trim 32, timeago 28, fuzzytime 21,
diacritics 14, validate 14, htmldecode 13, validfilename 8, urldecode 5, tolower 5, toupper 3,
urlencode 3, jsonjoinarray 2, timeparse 1, base64decode 1. Documented but unused today:
htmlencode, reltime, hexdump, strdump, base64encode.

**Template actions:** 12,296 `{{ }}` actions. Functions used: if / else / end (about 2,000 each),
eq 520, and 448, range 407, or 344, join 31, re_replace 20, ne 7. No pipelines, no variable
declarations other than the documented `range $i, $e :=` form, no `with`/`not`/`len`/`index`.
Variables: `.Config.*` 2699, `.Result.*` 2497, `.Keywords` 716, `.Query.IMDBID` 683, `.False` 549,
`.Categories` 466, `.Query.DoubanID` 342, `.True` 157, `.Query.TMDBID` 106, `.Query.Season`/`.Ep`
101 each, `.Query.IMDBIDShort` 91, `.Query.TVDBID` 89, `.Today.Year` 35, `.Query.Type` 25, then
Artist, Genre, Album, Year, Author, Title, Keywords, and `.DownloadUri.*` (14 uses).
96 selectors are themselves templated.

**Selectors:** 7,344 field selectors. Pseudo-classes used: nth-child 1593, contains 654, has 652,
not 316, nth-last-child 274, root 165, nth-of-type 40, last-child 34, nth-last-of-type 20,
last-of-type 19, first-child 18, scope 8, first-of-type 6, empty 3. `:contains` and `:has` are not
standard CSS in the form used here, so an off-the-shelf CSS engine is not enough. JSON and XML
definitions use a separate path mini-language (dotted paths, `$` root, `..` parent prefix,
`:has()`, `:not()`, `:contains()`).

**Field keys:** selector 7344, attribute 2114, text 1974, filters 1749, optional 1064, case 914,
default 497, remove 154. Row keys: selector, attribute 86, filters 57, after 13, count 11,
dateheaders 2, missingAttributeEqualsNoResults 2, multiple 2.

**Regular expressions:** 1,932 patterns, documented as .NET regular expressions. Inline flags in
1127 (mostly `(?i)`), lazy quantifiers 342, lookahead 49, Unicode classes 35, lookbehind 11,
backreference 1, and one pattern (`hawke-uno.yml`) using .NET balancing groups, an atomic group,
a conditional and a variable-length lookbehind. Consequences: a linear-time engine alone cannot
run the corpus; replacement strings use .NET syntax (`$1`); .NET-only constructs exist in the wild.

**Dates:** 594 `dateparse` uses with 82 distinct .NET custom format strings. Tokens used: yyyy,
yy, MMMM, MMM, MM, M, dddd, ddd, dd, d, HH, hh, h, mm, ss, tt, zzz. 497 of them carry `zzz`,
usually after an `append` of a fixed offset; the rest are zone-less, so the result depends on how
Prowlarr treats a date with no zone (to be established by differential testing). `timeago` and
`fuzzytime` are free-text parsers with no formal grammar; `fuzzytime` ignores its argument in
Prowlarr per the wiki.

## Known Prowlarr-specific deviations stated in the wiki

- XML response parsing is Prowlarr-only.
- `multi-select` settings throw at runtime in Prowlarr.
- The `.Query.Is*Search` family is not populated in Prowlarr templates (always empty).
- `fuzzytime` ignores its "UK" argument.
- `.Query.Series` and `.Query.Movie` always return null.

## Implications carried into the design

1. Template, filter, selector, regex, date and size semantics all have .NET-flavoured edge cases
   that are not written down anywhere. They are the main correctness risk and need a systematic
   oracle (the probe harness in `docs/VERIFICATION.md`).
2. 76% of definitions are for private trackers and 86% need a login. Proof that a definition
   works cannot come mainly from live traffic; it has to come from request equivalence, synthetic
   and engine-family fixtures, and whatever the user can record with their own accounts.
3. Definitions are small and regular. Compiling one (templates, selectors, regexes) ahead of
   time is cheap, so per-search work should be execution only.
4. Legacy encodings affect both directions: response decoding and query-string encoding.
