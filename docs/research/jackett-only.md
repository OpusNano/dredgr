# Research: trackers only Jackett supports

Reviewed 2026-12-06 against Jackett/Jackett master and Prowlarr/Indexers, from GitHub (files,
commits, issues) and public pages about the sites; nothing was sent to the sites themselves, so
"alive" means alive by that evidence, not checked. A later review compares against these lists:
a tracker or definition missing here is new upstream.

Decisions: **native** (a tracker in `crates/dredgr-native`, recorded against Jackett since
Prowlarr has none), **source** (taken from Jackett's definitions), **blocked** (left out by
default), **skip** (not added), **covered** (dredgr has it already).

## Jackett's native trackers that dredgr lacks

Jackett `src/Jackett.Common/Indexers/Definitions/<Name>.cs`. None has a Cardigann definition in
Jackett or Prowlarr/Indexers, and none is a native indexer in Prowlarr.

| Tracker | Kind | Decision | Reason |
|---|---|---|---|
| Anilibria | public, Russian anime | native, #49 | Alive (aniliberty.top), clean JSON API; Prowlarr dropped its definition in 2025 and the request to bring it back is open. |
| AudioBookBay | public, audiobooks | native, #50 | The main audiobook source for Readarr; Prowlarr removed it in 2024 over a user-agent block that names Prowlarr. |
| BigBbs | private, Polish | skip | Added to Jackett 2026-10 on one user's request; niche, no other sign of demand. Revisit on request. |
| Crumbs | private, music (Gazelle) | skip | Opened 2026-12 and added to Jackett 2026-12-06 on one contributor's request (Jackett issue #17311); no track record, no Prowlarr definition or request. Revisit on request or once established. |
| DivxTotal | public, Spanish | skip | Unstable: removed from Jackett 2026-05 and restored, blocked by Spanish ISPs, needs Cloudflare solving; DonTorrent and MejorTorrent serve the same users. |
| DonTorrent | public, Spanish | native, #52 | The leading Spanish public site, alive and actively maintained in Jackett. |
| EpubLibre | public, Spanish ebooks | skip | Reported down or intermittent since 2024; no fix in Jackett since then. |
| EraiRaws | semi-private, anime | skip | Only a filtered personal RSS feed behind DDoS-Guard; the same releases are on Nyaa, which dredgr reads. |
| HDRTorrent | public, Brazilian | skip | Small and new (2025-10), fake seeder counts, sibling sites on the same parser broken in Jackett. |
| LostFilm | semi-private, Russian TV | native, #53 | Alive and actively maintained; unique Russian TV source. Captcha login, a chain of pages per release. |
| Magnetico | self-hosted DHT crawler | skip | Few users, unverified names without categories; the original project is archived. Cheap to add on request (one JSON route). |
| MejorTorrent | public, Spanish | native, #51 | Alive, maintained in Jackett, never in Prowlarr. |
| RevoPeers | private | covered | RevolutionTT renamed (revopeers.me); dredgr's `revolutiontt` speaks to it at the new address (#46). |
| Simurg | private, ebooks and audiobooks | native, #47 | New (2026-08) and maintained; a Gazelle API, cheap on dredgr's Gazelle base. |
| TamilMV | public, Tamil and Indian | native, #54 | Alive and maintained; the only source of these. Weekly domain changes, one page per topic. |
| TorrentNetwork | private, German | native, #48 | Alive (back after each outage, latest 2026-10); a small JSON API. |
| TVStore | private, Hungarian TV | skip | No sign of life or maintenance since 2022–2024; a request per result. |

The native trackers are recorded against Jackett in the rig: `cargo xt compare jackett`.

## Jackett definitions Prowlarr/Indexers blocklists

Jackett `src/Jackett.Common/Definitions/<id>.yml`, listed in Prowlarr/Indexers
`scripts/blocklist.txt`.

| Definition | Kind | Decision | Reason |
|---|---|---|---|
| anirena | public, anime | source, #45 | Blocked 2024-12 for a user-agent block on Prowlarr; dredgr is not Prowlarr. Maintained in Jackett. |
| ildragonero | semi-private, Italian | blocked | The site's staff shut indexer managers out on purpose (Prowlarr/Indexers#860); left to the opt-in (#43). |
| magnetz | semi-private, meta-search | source, #45 | Blocked 2026-05 for a user-agent block on `/search`, which Jackett's definition no longer uses (the site's Torznab API since 2026-11). |
| rutracker-ru | public, Russian | source, #45 | Blocked 2026-05 for a user-agent block on Prowlarr; rutracker.ru is a separate site from rutracker.org (the native RuTracker). |
| therarbg | public, RARBG knock-off | blocked | Blocked 2025-10 for bad and duplicate releases that broke Sonarr and Radarr; still reported. Left to the opt-in (#43). |
| torrentgalaxyclone | public, unofficial clone | blocked | Unknown operator, domains keep changing, unverified as safe. Left to the opt-in (#43). |
