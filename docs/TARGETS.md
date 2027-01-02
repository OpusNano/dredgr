# Performance targets

Each target is about 1.5 times the measured cost floor of the work (the parse and request path
measured alone, `cargo xtask floor`), up or down, not "better than Prowlarr". A target is never
relaxed to fit a result: a miss means the design has to get there. Row ids are those `cargo xtask
bench` prints and appends to its bench log.

The floor as last measured (2026-12-11, `cargo xtask floor` on v1.4.2's code, one core of an x86_64
VM with 8 vCPU, AMD Ryzen 9 9955HX): one search over a 100-row page and its Torznab feed, p50
109 µs (p99 138 µs) for the JSON page and p50 477 µs (p99 549 µs) for the HTML page (168 kB);
the search alone p50 77 µs and 442 µs. Against v1.4.1's floor in alternating rounds (`cargo
xtask floor-ab`, 8 rounds), search and feed took 6.6% less on the JSON page and 4.6% less on
the HTML page.

Two profile-guided builds of one commit are not the same binary: the training run differs. As
last measured (2026-12-06, the same machine, `cargo xtask pgo --rebuild`, then `cargo xtask ab`
and 3 rounds of `bench d6` per build), they differed by 1.5 and 1.8% in the JSON and HTML
search's p50, 1% in idle memory, and in peak memory with 200 indexers by less than one build's
own spread over its rounds (43.9 to 47.1 MB). A gap of that size between two profile-guided builds
of different commits is no evidence: compare the plain release builds (`bench --ab`), or one
cached build against itself for the run-to-run spread.

| Row | Measured, scenario | Target |
|---|---|---|
| A1 | exec to first `t=caps`; 76 indexers, warm disk | p50 ≤ 200 ms |
| A2 | same; 500 indexers (250 JSON, 250 HTML), first caps of the last created | p50 ≤ 500 ms |
| A3 | exec to listening socket (also A3-ping, A3-caps); cold page cache, 76 indexers | ≤ 300 ms |
| B1 | local overhead per search, JSON definition, 100 rows; sequential | p50 ≤ 0.5 ms, p99 ≤ 2 ms |
| B2 | same, HTML definition, 100 rows, 168 kB page | p50 ≤ 1.5 ms, p99 ≤ 4 ms |
| B3 | Generic Torznab passthrough, 100 items; also B3-first, B3-paged, B3-restart | p50 ≤ 2 ms, p99 ≤ 8 ms; B3-first no slower than Prowlarr |
| B6 | native tracker (PassThePopcorn JSON API), 100 torrents | B1's |
| B1-tls, B2-tls | B1, B2 over HTTPS, connections kept; B1-tls-resumed/-full reported only | B1's, B2's |
| B1-gz, B1-br, B2-gz, B2-br | B1, B2 with gzip and br pages, plain as control; D1-z, G2-z alike | B1's, B2's; D1-z D1's |
| B1-px-http, B1-px-socks5 | B1 through an HTTP or SOCKS5 proxy with login; direct as control | B1's |
| B4 | `t=caps`; sequential | p50 ≤ 0.3 ms |
| B5 | CPU time per 1,000 searches; B2 workload | ≤ 1.5 s |
| C1 | connections opened per 100 searches to one indexer, 2.1 s apart | 1 |
| C1-tls, C3-tls | C1, C3 over HTTPS; new connections cost 150 ms | C1's, C3's |
| C3-tls-idle | TLS handshakes resumed per 100 after 95 s idle | 100 |
| C2 | logins and session checks per 100 searches (also C2-empty, C2-expired) | 1 login, 0 extra checks; C2-expired 1 login per burst |
| C3 | search latency with 150 ms connection setup, 2nd and later searches | setup paid once, not per search |
| C4 | upstream requests per client request; whole query matrix | never more than Prowlarr |
| D1 | burst, 50 healthy indexers at 200 ms | overhead p50 ≤ 3 ms, p99 ≤ 10 ms; all done ≤ 210 ms |
| D2 | burst, 20% of indexers hang | healthy ones: D1's absolute numbers |
| D3 | hung indexer, one row per hang kind | answer before the apps' 100 s timeout with a failure signal; connect failed ≤ 10 s, stalled body ≤ 30 s after last byte, known indexer within its learned deadline |
| D4 | indexer in back-off | answer ≤ 2 ms, zero upstream requests |
| D5 | 429 with `Retry-After` (seconds; D5-date: HTTP date); two bursts of 20 | zero requests inside the retry window; correct signal to the client |
| D6 | burst, 200 indexers (100 JSON, 100 HTML), mixed latency 60 ms to 1.5 s | overhead p99 ≤ 20 ms |
| D7 | B2 and D1 limited to one core | reported beside the 4-core rows; B2 CPU per search as on 4 cores |
| D8 | untrusted certificate (other CA, self-signed, expired, wrong name) | ≤ 1 handshake per search, none in back-off; app told the indexer failed, site told why, reason logged |
| D8t | a definition's listed `certificates` | the listed certificate accepted for that indexer only; all else refused as D8 |
| D8v | certificate validation setting per host kind | loopback never checked; local peers unchecked under "local"; nothing under "disabled"; else as D8 |
| D9 | compressed answers, well-formed and broken codings | every well-formed coding decoded; broken or cut stream a reported failure, never a partial page |
| E1 | aggregate search over 50 indexers, mixed latency (also E1-hang) | slowest healthy indexer + ≤ 20 ms, bounded by deadline; every failed or skipped indexer named |
| E2 | time to first streamed result; same | fastest indexer + ≤ 5 ms |
| F1 | 3 apps asking one indexer for the same feed at once | 1 upstream request; all answered in upstream time + B overhead |
| F2 | paged search as the apps page it, site returns 150 in one page | 1 upstream request, all 150 on the first page, empty second page |
| F3 | Sonarr/Radarr end-to-end search and RSS, 20 indexers | reported beside Prowlarr; every answer complete and from the right site |
| public-first | search of six public definitions at once (`bench public`), each term for the first time, 5 s apart | none yet; floor: the slowest site's 400 ms |
| public-repeat | same, one term repeated, 0.5 s after the last answer | none yet |
| public-nopause | same, different terms back to back | none yet |
| public-cpu, public-mem | CPU time and peak resident memory over the three rows above | reported only; one build's runs differ by up to 44% and 5% |
| G1 | resident memory idle, 76 indexers, 30 s after setup | ≤ 30 MB |
| G2 | peak resident memory, whole baseline run | ≤ 120 MB |
| G3 | binary size, stripped static release | ≤ 20 MB |
| G4 | runtime dependencies | none |
| G5 | direct crate dependencies | tracked per release, each justified |
| H1 | download proxy overhead, 50 kB torrent, mock latency 0 | p50 ≤ 2 ms |
| H1-dl | grab through a definition's `download` block | p50 ≤ 3 ms |
| I1 | soak with fault mix, every indexer kind | zero panics, same process, every answer as expected; descriptors and threads steady; heap in use within 100 kB per judged hour (at least 512 kB), RssAnon within 2 MB |

The public rows run alone (`cargo xtask bench public`, `public-prowlarr`, `bench --ab <A> <B>
public`): the pinned definitions of The Pirate Bay, Nyaa.si, YTS, LimeTorrents, World-torrent and
Internet Archive against stand-ins in the mock that answer after 120, 60, 200, 250, 200 and
400 ms (assumed latencies, not measured at the sites). Each search asks all six and is timed until
its whole answer, which must hold every release of every site. The log has each row's mean, p95
and requests per search at each site. The Pirate Bay and YTS write an `https` address whose host
setting takes no port, so every system gets a copy of these two with only that address changed.
Four runs of one release build (2027-01-02, an x86_64 VM with 8 vCPU, AMD Ryzen 9 9955HX) differed
by less than 0.5% in the p50 of the three search rows, but gave 334 to 481 ms of CPU time and 31.2 to 32.9 MB
of peak memory: compare those two over several rounds only.

Jackett runs these rows too, with the same definitions, stand-ins and terms, asked through its `all`
indexer, in two columns that must not be mixed up (both need `rig/fetch.sh jackett`):

- `cargo xtask bench public-jackett`, "Jackett" in the log and the table: as it ships, with its
  result cache on. A repeated search is answered from its memory, so `public-repeat` is not the time
  of a search there.
- `cargo xtask bench public-jackett-nocache`, "Jackett, cache off": every search reaches the sites.

A run fails when the sites' requests for the repeated term do not fit the cache setting. As with
Prowlarr, run them again only when Jackett's pin or the scenario changes.

## What would count as losing

- If Prowlarr's own overhead turns out a small part of what clients see and its connection
  handling is already efficient, dredgr's win is tail latency, isolation, startup and memory, not
  median search latency; the bench must show this either way.
- Correctness is reported beside every performance row: unexplained differences must be 0.
