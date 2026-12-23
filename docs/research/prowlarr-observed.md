# Research: Prowlarr's behaviour as observed from outside

Black-box observations of Prowlarr **2.7.0.5723** (master branch, default configuration) running
in the rig namespace against `dredgr-mock`. No Prowlarr source was read for any of this. Each item
says how it was observed; items with numbers are reproducible with `cargo xtask baseline`, and
"Timing" below gives them with their date and machine. Re-check after every change of the
Prowlarr pin.

## Upstream behaviour (what a tracker sees)

| Observation | How observed |
|---|---|
| Every upstream request carries `Connection: close` and arrives on a new connection. Nothing is reused, even 1 s apart | Mock request log: connection number increments, request index on the connection is always 0 (bench row C1) |
| Request headers sent: `Host`, `User-Agent: Prowlarr/<version> (<os>)`, `Connection: close`, `Accept-Encoding: gzip, br`, `traceparent` | Mock request log |
| Requests to one **host** start at least 2.000 s apart, even with no `requestDelay` in the definition. Two indexers on the same host share that queue; indexers on different hosts do not | Back-to-back and concurrent searches: upstream arrivals at 0.03, 2.03, 4.03 s; alternating two indexers on one host also queued |
| Concurrent client requests for one indexer are served one after another, 2 s apart | Three simultaneous searches returned after 0.05, 2.05 and 4.05 s (bench row F1) |
| Adding an indexer sends one search request to the site immediately (the test) | Mock log during `POST /api/v1/indexer` |
| An empty search term is omitted from the upstream query string entirely | `GET /site/.../api/torrents` with no `q` on RSS and on the add-time test |
| Spaces in keywords go upstream as `+` | `q=hello+world` |
| A failing upstream (HTTP 500) is retried: three requests, 2 s apart, before giving up; a POST (login, download block) is not retried (cases `post-500`, `dl-before-500`, `dl-post-500`) | Mock log for one client request: statuses 500, 500, 500 |

## What the client sees

- Caps: `<server title="Prowlarr"/>`, `<limits default="100" max="100"/>`, all five search
  elements plus a `music-search` twin of `audio-search`, standard categories followed by custom
  ones, and an empty `<tags/>`. Custom category id = 100000 + the tracker's numeric category id.
- Feed: `<rss version="1.0">` with the `atom` and `torznab` namespaces, `<atom:link rel="self">`,
  channel title `Prowlarr`. No response-count element.
- Item: `title`, empty `description`, `guid` (the site's download URL), a non-standard
  `<prowlarrindexer id type>` element, `comments` (details URL), `pubDate` in the **server's
  local time zone** (`+0100` here), `size`, `link` and `enclosure` (both the proxied download
  URL), `category` elements and matching `torznab:attr category`, then attrs `genre` (empty),
  `seeders`, `grabs`, `peers`, `infohash`, `downloadvolumefactor`, `uploadvolumefactor`.
- Download link shape: `http://host:9696/{id}/download?apikey={KEY}&link={base64}&file={title}`.
  The API key is embedded in every link handed to the apps. The `link` value is encrypted and
  **different on every request** for the same release (seen 2026-11-11 in two feeds a minute
  apart), so link equality cannot tell the apps where an RSS sync left off; they fall back to
  dates. The host is the one the client used; `file` is the form-encoded title.
- Response headers on a feed, caps and error documents at `/{id}/api`: `Content-Type:
  application/rss+xml`, `Cache-Control: max-age=31536000, public`, a `Last-Modified` with the
  build date. At `/api/v1/indexer/{id}/newznab` the same documents come with `no-cache, no-store`.
- The full item and caps shape, and how each field is written, are in "Primitive semantics, as probed"
  below ("Feed and caps"); the raw documents are in `verify/golden/prowlarr-3.2.1.5871/feed/`.
- `limit` is ignored for definition-based indexers: a site page with 150 results came back as 150
  items for `limit=100`.
- `offset` greater than 0 returns an empty feed in about 6 ms **without contacting the site**.
  So an app that pages (it does when a page is full) costs one extra cheap round trip, not an
  extra tracker hit.
- An indexer in back-off answers in about 3 ms with HTTP 429, `Retry-After: <seconds left>` and
  `<error code="429" description="Indexer is disabled till ... due to recent failures."/>`,
  without contacting the site. The first failure disables the indexer for 60 s.

## Failure signals

One fresh indexer per case, one search, then a second search straight after. From the `X` rows of
the baseline run of 2026-11-10 (the cases ran side by side, so the millisecond figures include
some contention; the statuses, headers and request counts are the point).

| Upstream behaviour | Answer to the client | Client waited | Upstream requests | Back-off after |
|---|---|---|---|---|
| HTTP 500 | HTTP 429, `Retry-After: 60`, `<error code="429">` | 4.1 s | 3, two seconds apart | 60 s |
| HTTP 503 | same | 4.3 s | 3, two seconds apart | 60 s |
| HTTP 429 with `Retry-After: 120` | HTTP 429, `Retry-After: 300` | 0.16 s | 1 | 5 min (120 s rounded up to the next ladder step) |
| HTTP 429 without `Retry-After` | HTTP 429, `Retry-After: 3600` | 0.15 s | 1 | 1 h |
| HTTP 404, 403, 401 | HTTP 429, `Retry-After: 60` | 0.19 s | 1 | 60 s |
| Connection reset | HTTP 429, `Retry-After: 60` | 0.21 s | 4, within 80 ms (no spacing) | 60 s |
| Body truncated | HTTP 429, `Retry-After: 60` | 0.21 s | 4, within 80 ms (no spacing) | 60 s |
| Cloudflare-style challenge (403) | HTTP 429, `Retry-After: 60` | 0.16 s | 1 | 60 s |
| Never answers | HTTP 429, `Retry-After: 60` | **100.1 s** | 1 | 60 s |
| Garbage body with status 200 | **HTTP 200, empty feed, no failure recorded** | 0.16 s | 1 | none |
| Zero results | HTTP 200, empty feed | 0.16 s | 1 | none |

Readings:

- Every failure reaches the app as HTTP 429 with `Retry-After` and the error text "Indexer is
  disabled till ... due to recent failures." The apps honour `Retry-After` on 429, so the app's
  own back-off follows Prowlarr's.
- The upstream timeout is 100 s, the same as the apps' own client timeout. An app waiting on a
  hung tracker therefore times out at about the moment Prowlarr would have answered.
- A page that is not a results page at all is indistinguishable from "no results". This is the
  silent-failure mode: the indexer looks healthy and returns nothing.
- Connection-level failures are retried at once, outside the 2 s spacing.
- An indexer in back-off answers in about 1 ms without touching the site (bench row D4).

## Timing

Distributions from two full baseline runs (`cargo xtask baseline`) on 2026-11-10, on an x86_64 VM
with 4 vCPU (AMD Ryzen 9 9955HX); they agree within a few percent.

| What | Measured |
|---|---|
| Process start to first `/ping` answer, 76 indexers configured | p50 1.85 s |
| Process start to first successful `t=caps` | p50 1.97 s, p99 2.01 s |
| `t=caps` | p50 1.1 ms, p99 2.8 ms |
| Local time per search, JSON definition, 100 rows | p50 35 ms, p99 66 to 75 ms; about 11 ms before the upstream request, 23 ms after; 33 ms CPU |
| Local time per search, HTML definition, 100 rows (168 kB) | p50 40 ms, p99 75 ms; about 11 ms before, 28 ms after; 36 ms CPU |
| The same, when 50 indexers are queried at once | p50 650 to 676 ms, p99 1.08 to 1.27 s per answer |
| Answer from an indexer in back-off | p50 1.0 ms |
| Resident memory | 229 to 233 MB idle, 313 to 317 MB peak |
| Install size | 216 MB |

One more behaviour found through a harness mistake: while an indexer is in back-off, **`t=caps`
is refused with HTTP 429 too**, not only searches. An app that restarts (and so refetches caps)
during a back-off sees a caps failure.

## Definition engine (from `cargo xtask compare`, 2026-11-11)

The rig's probe definition (`rig/defs/dredgrprobejson.yml`) echoes template variables into the
upstream query and reads the mock's rows through field options and value settings; Prowlarr's
answers are kept in `verify/golden/prowlarr-3.2.1.5871/search/`. The full list of what was settled
is in "Primitive semantics, as probed" below. The behaviours most likely to surprise:

- **One bad row fails the whole search.** A field that is not optional and finds nothing, or a
  date that cannot be read, makes the search fail ("Error while parsing field=..."). In a feed
  that becomes an indexer failure, with back-off.
- **The add-time test is a real search** and must succeed: `forceSave=true` does not get past a
  failing test, and its error text comes back in the API's validation message, including the .NET
  exception and the file and line it was thrown from (black-box output; no source was opened).
- **Template engine quirks:** an `if` inside an `if` is left unevaluated in the output; `eq` with
  `""` is "not implemented"; `join` or `range` over a null list (`.Query.Categories` when the
  client sent no categories) throws, even inside an `if` that is not taken; a ticked checkbox
  reads as the text `.True`.
- **Searches answered without a request:** categories the definition does not map, or ids the
  search mode does not take, give an empty feed and no upstream request. Results outside the
  requested categories are dropped.
- **Dates in the `date` field:** `Z` and `GMT` are ignored (read as local time), `+02:00` is
  honoured; `yesterday` is local midnight; 13-digit (millisecond) timestamps fail.
  `today`, `yesterday` and `tomorrow` count from the **UTC** date, read in local wall time:
  at 2026-11-11 23:23 UTC (00:23 on Nov 12 at +0100) `today` was `Wed, 11 Nov 2026 00:00:00
  +0100`; a time may follow (`yesterday 10:00`, `today at 23:30`, read on that day); `now` is
  written in UTC (`+0000`) where other dates carry the local offset.
- **Definition updates:** at start Prowlarr tries to download definition updates; inside the rig
  this fails ("Definition update failed", "fallback to reading from disk"), as it must.

## HTML definitions (from `cargo xtask compare`, 2026-11-11)

Three probe definitions (`rig/defs/dredgrprobe{html,after,dh}.yml`, pages in `rig/pages/`); the
full list is in "Primitive semantics, as probed" below. The surprises:

- **`search.error` does nothing on a search.** A 200 page whose error selector matches is read
  for rows as usual; with no rows it is "no results". Nothing is logged. A tracker's "search
  failed" or "too many requests" page is an empty answer to the apps, not a failure (dredgr
  reports it as a failure: `site-says-failed` in `verify/EXPLAINED.toml`).
- **Selectors see the element they start from.** `tr.r` from a row finds the row itself; a `case`
  key `td.c` matches the selected `td.c`, and `*` matches any selected element.
- **`case` without a match is null**, not the selected text (JSON keeps the text).
- **`attribute` is not a template**, and a missing attribute is null, not a failure.
- **`after` with an odd number of rows fails the search** with "Index was out of range".
- **`dateheaders` looks back through the whole document** (an earlier `tbody` counts) and rows
  before the first header are silently dropped.
- **An empty HTML page means "log in".** For a definition with a login, a 200 `text/html` page
  without rows (login form, maintenance notice, or a real empty result) makes Prowlarr log in and
  search again; every empty search on a private HTML tracker costs a login (a later
  probe: only a page without the element of the definition's login test does).
- **The add-time test refuses an indexer whose search finds nothing** ("Query successful, but no
  results were returned"), so the harness serves a page with rows while adding and switches to
  the page under test afterwards.

## Login (from `cargo xtask login`, 2026-11-11)

Four probe definitions (`rig/defs/dredgrlogin{post,get,form,cookie}.yml`, JSON search paths) ran
against mock sites that require a session: a cookie handed out by the login answer, or a bearer
header. 29 scenarios; requests and answers are kept in `verify/golden/prowlarr-3.2.1.5871/login/`.
What Prowlarr 2.7.0 does:

- **The search goes first.** Prowlarr never logs in up front. It sends the search; only when the
  site turns it away does it log in, once, and send the same search again. "Turned away" is any
  status outside 2xx (302 to anywhere, 401, 403, 404, 429, and 500 after its three HTTP
  attempts) or a `Content-Type: text/html` answer on a JSON path, whatever the body. A 200 JSON
  answer never triggers a login, even with no rows or the wrong shape. A 201 fails the search
  ("Unexpected response status Created") without a login.
- **After adding an indexer, the first search logs in again.** The session from the add-time
  test is not kept; the next search starts without cookies. Later searches reuse the session
  until the site turns one away.
- **The `Test` action** is a search like any other: with a valid session, no login.
- **`post` and `get`:** inputs form-encoded (`pa ss&word` as `pa+ss%26word`), in the body or the
  query. The login requests carry the search block's headers (an `Authorization: Bearer` on a
  `get` login, an `X-...` header on a `post` one) and `Referer: <site link>`. The cookie jar is
  emptied when the login starts.
- **Redirects of the login answer are followed** (a 302 then a 303 in a chain), as GETs, with the
  cookies collected so far and the same `Referer`. Search answers' redirects are not followed;
  they trigger the login.
- **`form`:** the login page is fetched (`Referer: <site link>`), the form found by `login.form`,
  and submitted as a POST to its `action` (`Referer: <login page URL>`, on the redirects too).
  Sent: the form's `input` fields in document order, checkboxes only when `checked`, hidden and
  submit inputs included; `select` and `textarea` are not sent. A configured input replaces the
  field of the same name in place; others are appended. Cookies the login page sets (`pre=1`) go
  with the POST and stay in the jar before the session cookie (`pre=1; sid=good1`).
- **`cookie`:** the configured text is sent as the `Cookie` header from the very first request,
  verbatim (`sid=good1; theme=dark`). When the site turns a search away, Prowlarr "logs in"
  without a request and repeats the search once; if that is turned away too, the search fails
  with "We are being redirected to the login page...".
- **Login failures.** A login answer outside 2xx is an HTTP failure ("HTTP request failed:
  [401:Unauthorized]"), before any `error` check (the 401 body would have matched one). An
  `error` selector that matches the final page fails the login with: the rendered `message.text`,
  or the text the `message.selector` finds, or the matched element's text, trimmed (`<b>Login
  failed:</b> <span>Wrong password</span>` gave `Login failed: Wrong password`). A login that is
  redirected back to the login page with no error match counts as done; the repeated search is
  then turned away and fails.
- **`login.test` is never requested** in any of these flows: not after a login, not on add, not
  on the `Test` action. A test selector that would not have matched, or a test path that
  redirects, changed nothing.
- **Error checks see HTML.** `:root:contains("Unauthenticated")` matched a JSON body: the answer
  is parsed as an HTML document whatever its type.
- Prowlarr's log names `CardigannRequestGenerator.DoLogin` and `CheckForError` in the stack traces
  of failed logins (black-box output; no source was opened).

## Primitive semantics, as probed

Moved from the verification plan when the planning docs were removed.

The format's edge cases (.NET regex, .NET date formats, template truthiness, selector extensions,
size and number parsing, encodings) are not specified anywhere. Probe definitions, loaded into
Prowlarr as custom definitions, apply one primitive to each row of a mock-served table and expose
the result as the release title. One search returns hundreds of answers from Prowlarr's real
engine. The answers are stored as golden tables under `verify/probes/` and replayed against dredgr
in ordinary unit tests, so the oracle is only needed when tables are extended. Seed inputs: every
regex, date format, selector and template in the corpus, plus generated edge cases.

This is the first tool for any "what does this mean" question. Reading Prowlarr's engine source is
the fallback when a probe cannot answer, and each such read is noted in the commit message.

Open questions the probes must answer, collected as the primitives are written (each is marked
**Probe** in the code where dredgr currently makes a provisional choice):

| Primitive | Question | dredgr's provisional answer |
|---|---|---|
| Template truth | Are `"False"`, `"0"` and whitespace-only strings true? | Only null, `""` and the empty list are false |
| Template `eq` | Does null equal a non-empty string? (Null equals `.False` and absent ids are null: settled below. `eq` with `""` fails in Prowlarr.) | Null equals only null |
| Template strings | Are backslash escapes in `"..."` processed (`"\s+"`, `"\""`)? | No: a backslash is an ordinary character, the string ends at the next `"` |
| Template `range` | Over a string or null? | A string is one element, null none (not used by the corpus) |
| Template eagerness | Do other failing variables (`join` of null) also fail inside an `if` that is not taken, as `.Result` does? | Only `.Result` is read up front |
| Template `re_replace` | Of a null variable? | Null |
| Regex options | Does Prowlarr build filter and template regexes with any `RegexOptions` (IgnoreCase, Multiline, CultureInvariant)? | None |
| Regex `$` | Before a final `\n` (the .NET rule)? Are field values trimmed before filters so it rarely matters? | .NET rule implemented |
| Regex replacement | `$12` with fewer than 12 groups, `${name}`, `$+`, unmatched groups | .NET documentation rules implemented |
| `dateparse` | `ParseExact` with the invariant culture and no style flags (exact spaces, no surrounding whitespace)? Two-digit year window? Day-name check? | Yes to all; years 00-49 are 2000-2049 |
| Zone-less dates | Read in Prowlarr's host zone or in UTC? Same for "today" when a format has no date | Host zone (the caller's `Clock`); a time without a date is on the local date; the day words of the `date` field and of `fuzzytime` count from the UTC date (both observed, `cargo xt compare daywords`; dredgr counts from the local one, EXPLAINED `day-words-local-day`); a numeric offset after the time only turns it into local time of day, the day stays (observed; dredgr counts the day at that offset, EXPLAINED `stated-zone-day`) |
| Date filter output | The text `dateparse`/`timeago`/`fuzzytime` leave in a field (seen only if a template copies it) | RFC 1123 in UTC, `+0000` |
| `timeago` | Unknown words (`Added 2 hours ago`), `a`/`an`, fractions, months and years as calendar steps or fixed lengths | Unknown words fail; `a`/`an` are 1; fractions only below months; calendar steps |
| `fuzzytime` | Order of attempts; all-digit text; `01-31`; weekday plus time; general date shapes | See `date::fuzzytime` and `date::parse_loose` |
| `querystring` | Key case, repeated keys, missing key, text without `?` | Case-insensitive, values joined by `,`, empty |
| `split` | Negative index; index out of range | From the end; error |
| `regexp` | Pattern without a group; no match; group that did not take part | Whole match; empty; empty |
| `validate` | Argument list split on the same delimiters as the value? Output case and separator | Same delimiters; lower case joined by `, `, `_` restored to space |
| `urlencode` | Upper or lower case hex (`WebUtility` or `HttpUtility`)? Site encoding or UTF-8? | Upper case, UTF-8 |
| `validfilename` | Which characters (the .NET list is per operating system) | Windows' list plus control characters |
| `htmldecode` | HTML 4 entity set only? Numeric references to C1 controls | HTML 4 plus `apos`; taken literally |
| `diacritics` | Which characters lose what: `й`/`ё` (Cyrillic, 7 definitions), letters without a decomposition (`Đ`, `Ø`), non-spacing versus spacing marks | Observed (`dredgrprobediacritics`): NFD, the BMP's non-spacing marks (Mn) removed, NFC, at Unicode 15.0 in 2.7 and 16.0 in 3.1 (.NET 10); spacing, enclosing and non-BMP marks stay |
| `tolower`/`toupper` | Culture; one-to-many mappings (`ß`) | Invariant, one-to-one only |
| JSON values | Text of numbers (`1.0`, `1e20`), booleans (`True`?), null, arrays and objects; ISO dates with an offset (converted to host local time?) | Newtonsoft `ToString()` reading, see `json.rs` |
| JSON null | Does a member holding `null` count as present for `:has()`, `optional` and defaults? | Present, text `""` |
| JSON `:contains("a")` | Are the quotes part of the text? | No, they are stripped |
| JSON strictness | Comments, trailing commas, single quotes, nesting beyond 64 | Rejected |
| `jsonjoinarray` | A selected value that is not an array; nothing selected | Its text; empty |
| Template `range` | Over `.Query.Categories` when the client sent none | Unknown: Prowlarr's search fails (NullReference) and the corpus never does it |
| Template `join` | Of a string | Kept as is |
| Search inputs | `$raw` written after other inputs | Still first |
| Search paths | `categories` lists when the search has no tracker categories | Every path is used |
| Search paths | Results of other paths when one path fails | The search fails, later paths are not requested |
| Search keywords | The year in TV, music and book searches; how the term is cleaned | Not added; not cleaned |
| Categories | A release in a child category for a request of its parent (2040 for 2000); order of reported categories | Matches; standard then custom |
| Categories | Custom ids for negative or very large numeric ids; a tracker id mapped twice with one description; caps order of non-ASCII custom names | `100000 + n` saturating; listed once; lower-cased text order |
| Categories | `categorydesc` matching | Exact |
| JSON rows | `missingAttributeEqualsNoResults` per row or for the whole response; a count that is missing or not a number | Per row; ignored |
| Fields | `default` without `optional`; a selected value that holds `{{` | Default used; not rendered |
| Fields | A row without download link, magnet or infohash | Fails the search like a field error |
| Release | No `date` field, or a null one; `tomorrow` | Now; midnight tomorrow |
| Release | Infohash of a base32 or upper-case magnet; whether magnet links pass through `Uri` | Taken as written; not normalised |
| Feed | Tags for factors other than 0, 0.5 and an upload factor of 2; guid of a release with only a details page; characters XML cannot hold | None; the details URL; dropped |
| HTML parse | AngleSharp's scripting flag (`<noscript>` content as text or as markup); `<hr>` inside `<select>` (2023 rule); the 2025 relaxed `<select>` rules (not followed) | On; kept; not followed |
| Release | Sizes: units beyond B to PB, unit words in other languages | Not recognised: read as bytes |
| Release | Ids: links holding several numbers | First run of digits (`tt` digits for IMDb) |
| Login trigger | An HTML page without a content type (XML paths settled: status only; `noResultsMessage` does not count on HTML pages) | No login |
| HTML fields | `remove` matching the selected element itself; `case` with no match and a `default`, or filters after it; a `dateheaders` attribute the header lacks; an ancestor of a row as its header | Removed; null, no filters; empty text; never |
| HTML text | Text that is not UTF-8 in a UTF-8 definition | Replacement characters (.NET's decoder default) |
| HTML errors | Whether `search.error` picks the message of a non-200 answer | Not applied at all |
| Login trigger | A second path turned away after the login of the first | Fails the search: one login per search |
| Login | `login.headers` (one definition); order against the search headers | Sent after the search headers |
| Login | Inputs that render empty | Sent |
| Login redirects | How many are followed; 307/308 | 10; method and body kept |
| Login `form` | `disabled` fields, `button` elements, a checkbox without `value`, the form's own `method` and an empty `action` | Sent; not sent; `""`; always POST; the login page URL |
| Login `form` | `selectorinputs` order against configured inputs; `getselectorinputs` encoding | After them; form-encoded into the query |
| Login `cookie` | Inputs other than `cookie`; cookies the site sets on search answers | Ignored; kept |
| Cookies | `Expires`, `Domain`, `Path`; a cookie set again (position in the header) | Ignored (every cookie is site-wide, only `Max-Age<=0` removes); keeps its place |
| Error checks | Whitespace inside a matched element's text (inner runs collapsed?); `message.selector` searched in the whole page or inside the matched element | Trimmed only; whole page |
| CSS | A compound followed directly by a type selector (`a:not(x)a`, one corpus definition), which dredgr refuses | Compile error |
| CSS | `:contains()` against text in `<script>`/`<style>`; case of attribute values like `type` | Included; case-sensitive except with `i` |

Settled against Prowlarr 2.7.0 by `cargo xtask compare` (2026-11-11), each now asserted by the
golden replay test (`xtask/src/compare.rs`, data in `verify/golden/`) and removed from the open
list above where it was there:

- **HTML pages** (`dredgrprobe{html,after,dh}`). Text is `textContent` trimmed
  at both ends (no-break spaces too), inner whitespace kept, script and style text included,
  comments and `<br>` adding nothing; entities decoded; empty or whitespace-only text is found, not
  missing; selected text is not rendered as a template. A field's selector and a `case` key can
  match the selected element itself (`tr.r` from a row finds the row). `case` with no match gives
  null (a factor is then absent from the feed). `attribute` is literal; a missing one gives null
  without failing, and `default` applies. `remove` is for good: later fields no longer find the
  removed elements. Without `selector` a field starts from the row. `after: 1` moves the next row's
  children into the row (`td:nth-child(5)` reaches the second row's first cell); an incomplete last
  group fails the search ("Index was out of range"). `dateheaders` finds the last matching element
  before the row in document order (across `tbody`), rows with no header before them are dropped,
  and a `date` field wins over the header. A page without rows, or not HTML at all, is no results.
  `search.error` checks do not fail the search, with rows or without; nothing is logged. Relative
  links resolve against the page, as for JSON. Login (`cargo xtask login`, `html-relogin-*`): for
  a definition with a login, a status outside 2xx or a 200 `text/html` page without rows makes
  Prowlarr log in and search again, once; the same page as `application/json` does not.
- **Request building.** `$raw` comes first and as written; other inputs follow as `name=value`,
  each joined with `&` unless the text so far is empty or ends with `&`. Values are form-encoded
  (space as `+`, upper-case hex, `-_.!*()` kept); names go out as written. The whole URL then
  passes through .NET `Uri` normalisation: space and other characters a URI cannot hold become
  `%XX` (`sp ace` became `sp%20ace`), `[]` stays, and an encoded unreserved character is decoded
  (`%7E` became `~`). Empty inputs are left out. Definition headers are sent as rendered.
- **Query variables.** `.Query.Q` is the raw term, `.Query.Keywords` the term plus ` S01E02`,
  ` S03` or ` 2024.01.15` (daily, from `ep=01/15`) for TV and plus the year for movies; `.Keywords`
  is that after `keywordsfilters`. `.Query.IMDBID` always has `tt`, `.Query.IMDBIDShort` never;
  absent ids are null (`eq .Query.Ep .False` is true). `.Query.Categories` is null when the
  client sent none, and `join` of null fails the search. `.Categories` holds the tracker ids:
  defaults when nothing was asked for, a parent selects its children, custom ids map back.
- **Templates.** `eq` with an empty string literal fails the search ("not implemented"); an `if`
  inside an `if` is not evaluated (its text is left in the output). dredgr refuses both at load
  time; the corpus uses neither. A ticked checkbox reads as the text `.True`, an unticked one as
  null; `.True` renders `True`, `.False` is false.
- **Answers without a request.** Categories none of which the definition maps, or ids none of
  which the search mode supports: no request, empty feed. Results outside the requested
  categories are dropped (`cat=5000` kept 66 of 100 rows).
- **Fields.** A missing optional field is null and false; `default` is rendered and not filtered;
  `case` keeps the value when no key matches, `*` matches anything, numeric keys compare as text;
  filters run after `case`. A field that is not optional and finds nothing fails the whole
  search ("Error while parsing field=...").
- **Login** (`cargo xtask login`, 29 scenarios, replayed by `xtask/src/login.rs` from
  `verify/golden/prowlarr-3.2.1.5871/login/`): the search is sent first; a status outside 2xx or
  a `text/html` answer on a JSON path triggers one login and one repeat of the search; a 201
  fails without a login. The jar is emptied when a login starts; login answers' redirects are
  followed as GETs with the same `Referer` (site link for `get`/`post`, login page for `form`);
  login requests carry the search headers. `form` sends the form's `input` fields (checked boxes
  only, no `select`/`textarea`) with configured inputs replacing in place. A non-2xx login answer
  fails before the `error` checks; the first matching check gives the message. `login.test` is
  never requested. The `cookie` method's text is sent verbatim from the first request.
- **Feed and caps** (`verify/golden/prowlarr-3.2.1.5871/feed/`, compared by the replay with the
  server's writer): item elements `title`, `description` (empty element when none), `guid` (the
  site's download link, else the magnet), `prowlarrindexer`, `comments` (only with a details
  page), `pubDate`, `size`, `link`, `category`..., `enclosure` (always `application/x-bittorrent`),
  then attributes `category`..., `tag` (`freeleech` for factor 0, `halfleech` 0.5, `doubleupload`
  for an upload factor of 2), `genre` (always, empty when none), `rageid`, `tvdbid`, `imdb` (7
  digits), `tmdbid`, `traktid`, `tvmazeid`, `doubanid`, `seeders`, `files`, `grabs`, `peers`,
  `year`, `author`, `booktitle`, `artist`, `album`, `label`, `track`, `infohash`, `minimumratio`,
  `minimumseedtime`, `downloadvolumefactor`, `uploadvolumefactor`, `coverurl` (the poster). Not
  written: `publisher`, `magneturl`, factors the definition does not set, counts it does not set.
  Escaping: `&<>` in text, quotes kept. Caps: mode parameters in a fixed order per mode whatever
  the definition's order; an undeclared mode is `available="no" supportedParams="q"`;
  `audio-search` repeats `music-search`; standard categories by id with their mapped children
  (a parent appears for a mapped child); custom categories (mappings with a description) sorted
  by name, case only as a tie-break with lower case first; a non-numeric tracker id gets
  `100000` plus the first two bytes (little-endian) of the SHA-1 of the id.
- **Search parameters.** Every non-empty parameter the client sends must be one the search mode
  takes, or the answer is empty and nothing is sent (`year` on a movie mode without it, `imdbid`
  plus an unsupported `tvmazeid`); a mode the definition does not declare takes only `q`, so
  `t=music&q=x` is searched with `.Query.Type` `music`.
- **Templates read `.Result` eagerly.** A `.Result.<name>` of a field not evaluated yet fails the
  search even inside an `if` that is not taken (`dredgrprobefwd`).
- **Links and hashes.** Download, details and poster links get the `Uri` normalisation of requests
  (`Full 1 é` as `Full%201%20%C3%A9`); a magnet's `xt=urn:btih:` value is the infohash when the
  definition has no `infohash` field.
- **Answers outside the happy path** (`feed/contract-*.json`): wrong or missing API key 401 with an
  empty body; unknown indexer 404; no `t` 400 with error 200 "Missing parameter (t)"; unknown `t`
  400 with error 202 "No such function (x)"; a site answering 500 gives, after three attempts
  2 s apart, 429 with `Retry-After: 60` and `Indexer is disabled till MM/dd/yyyy HH:mm:ss due to
  recent failures.` (local time); caps during back-off the same; `offset=100` an empty feed
  without a request; the `/api/v1/indexer/{id}/newznab` path answers the same documents.
- **Release values.** Sizes: the last `.` or `,` is the decimal point and other separators are
  dropped, units are powers of 1024 (`Gb` too), the result is truncated, unreadable text is 0.
  Counts: the digits of the text, unreadable text 0. Factors: decimal comma allowed, unreadable
  text 0. Dates: all digits are Unix seconds (beyond the year 9999 fails), `yesterday` is local
  midnight of the day before the UTC date (`today`, `tomorrow` alike, also through `fuzzytime`; a time of day may follow,
  `yesterday 10:00`, `today at 23:30`; probed between local and UTC midnight), `Z`/`GMT` are ignored and read as local time, numeric offsets are honoured,
  `07.11.2024` is month first, an empty date fails the search. Relative links resolve against the
  page's URL, not the site link. `peers` is seeders plus leechers; `imdb` is written with 7
  digits; a download factor of 0 or 0.5 adds the tag `freeleech` or `halfleech`.
