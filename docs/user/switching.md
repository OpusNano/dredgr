# Switching from Prowlarr

dredgr takes over from Prowlarr without changing anything in Sonarr, Radarr, Lidarr or
Whisparr: it imports Prowlarr's backup, then answers on Prowlarr's address with Prowlarr's API
key and indexer ids, so the entries the apps hold keep working. The switch takes a few minutes.

## Before you start

- **Pending releases go through.** Releases an app holds back (a delay profile, Activity,
  Queue, "Pending") and its interactive-search results of the last 30 minutes point at
  Prowlarr's download links. The import takes the key Prowlarr made them with, so dredgr opens
  them and those grabs go through as they would have with Prowlarr, as long as dredgr answers
  on Prowlarr's address with Prowlarr's API key (the links carry both). With an API key of your
  own they fail: the app drops the release without counting it against the indexer and finds it
  again at the next RSS sync while it is in the site's latest releases (the Torrent Blackhole
  download client records such a failed grab as done without a file, as it does with Prowlarr).
- **Custom definitions.** Prowlarr's backup does not hold the files in its own
  `Definitions/Custom` folder. Copy them into dredgr's data directory first, under
  `definitions/custom/`, so the indexers made from them are imported.
- dredgr reads Prowlarr's SQLite backup; a Prowlarr running on PostgreSQL is refused (its
  backup holds no database).

## The switch

1. **Back up Prowlarr**: System, Backup, "Backup Now", then download the zip it lists. (Its
   scheduled backups, in Prowlarr's data folder under `Backups/`, work too, but take a fresh
   one.)
2. **Stop Prowlarr**, and keep it from starting again (disable its service or container): two
   managers on one address, or both syncing the apps, do not mix.
3. **Import the backup** into a new data directory, with dredgr not running:

   ```sh
   dredgr import prowlarr_backup_<date>.zip --data-dir /var/lib/dredgr
   ```

   The import writes everything in one go or nothing at all, and prints a report: what it took,
   what it changed, and what it did not take, each with the reason. If an indexer's definition
   is not downloaded yet, dredgr downloads the definitions first (Prowlarr's source, through
   Prowlarr's proxy settings).
4. **Start dredgr** with the same data directory, and nothing else:

   ```sh
   dredgr --data-dir /var/lib/dredgr
   ```

   It listens on Prowlarr's port and address (`BindAddress`, `*` meaning every address), with
   its URL base and API key. A setting you give at start (`DREDGR_LISTEN`, a config file) wins
   over the imported one, and the report says so.
5. **Check the apps**: in each, Settings, Indexers, "Test All". dredgr syncs the apps after
   every change and every 6 hours, as Prowlarr does (`POST /dredgr/v1/apps/<id>/sync` syncs
   one now); where an app already holds what dredgr would write, it writes nothing.

If dredgr runs in a container, map the same port Prowlarr's container used and, if the apps
reach it by a container name, give dredgr's container that name.

## Dashboards and mobile apps

Tools that read Prowlarr's own API (Homepage, Homarr, mobile apps such as nzb360 or LunaSea)
keep working on dredgr's address with its API key (`X-Api-Key` or `?apikey=`). dredgr answers,
in Prowlarr's shapes:

- `GET /ping`, `GET /api`, `GET /api/v1/system/status`
- `GET /api/v1/indexer` (the list), `GET /api/v1/indexerstatus`, `POST /api/v1/indexer/testall`
- `GET /api/v1/health`, `GET /api/v1/indexerstats`
- `GET /api/v1/search` (`query`, with Prowlarr's `{ImdbId:tt0111161}` tokens; `type`,
  `indexerIds`, `categories`, `limit`, `offset`)
- `GET /api/v1/system/backup` (the backups' folder), `DELETE /api/v1/system/backup/{id}`,
  `POST /api/v1/system/backup/restore/{id}` (dredgr starts again with it by itself), and each
  backup's file at the `path` the list gives (with the API key)

Not served: sending a release to a download client (`POST /api/v1/search`; dredgr has none, the
release's `downloadUrl` gets the file), restoring an uploaded backup through Prowlarr's form
(`POST /dredgr/v1/restore` takes the archive), and adding or editing indexers, apps and settings through
Prowlarr's routes: use dredgr's own API (`/dredgr/v1`, described at `/dredgr/v1/openapi.json`)
or its web interface.

## What carries over

- Indexers, with their ids, names, settings, credentials, tags, sync profiles, priority, query
  and grab limits, redirect and torrent options, VIP expiry (a date written `YYYY-MM-DD`;
  another form is reported, to be set again). The ids are what the apps' entries hold
  (`http://prowlarr:9696/<id>/api`).
- Login sessions of definition indexers that had not expired: the sites see no new login, and a
  site with a captcha needs no answer.
- Apps (Sonarr, Radarr, Lidarr, Whisparr) with their sync level, categories, tags and API keys,
  and which app entry belongs to which indexer.
- Sync profiles, tags, indexer proxies and FlareSolverr, the global proxy.
- Webhook notifications, with their address, method, user name, password, tags, health events
  (issue, restored, warnings too) and grab events: dredgr sends them its health and grab events
  in Prowlarr's shape.
- Settings: API key, port, bind address, URL base, log level, certificate validation, days of
  history kept, days between scheduled backups and days they are kept.
- The web interface's sign-in: the user and its password (you sign in as on Prowlarr; Basic
  becomes the sign-in page), whether local addresses need it, and the allowed host names.
- The last day's queries and grabs, so query and grab limits go on counting.
- The key of Prowlarr's download links, so the grabs the apps still hold from Prowlarr go
  through dredgr.

## What does not

The report lists each of these that your Prowlarr held:

- Download clients: dredgr hands grabs to the apps only.
- Update events of a webhook: dredgr does not update itself.
- Notifications other than webhooks (Discord, Telegram, email, ...): point a webhook at a bridge
  such as Apprise ([configuration.md](configuration.md), Webhooks).
- Trusted networks of the sign-in: dredgr lets in local addresses only (when set so).
- A password an older Prowlarr kept unsalted: the GUI asks you to set a login (the API key opens
  it until then).
- HTTPS served by Prowlarr itself (one line, only when Prowlarr had it on): dredgr serves plain
  HTTP; put a reverse proxy in front for HTTPS ([install.md](install.md#https-and-reverse-proxies)).
- Prowlarr's custom filters, instance name, update branch.
- Prowlarr's backup folder, when not its default: a folder on Prowlarr's side; dredgr's are in
  `backups/` in its data directory unless `backup_folder` says otherwise. Prowlarr's backups
  stay where they are.
- Indexer failures and back-off: dredgr starts without them; the apps keep their own.
- Login sessions of native trackers (AvistaZ and its family log in once more).
- History older than a day.

## dredgr on another address

When dredgr cannot take Prowlarr's address (it runs on another machine or port), tell dredgr
where the apps reach it, for each app:

```sh
curl -X PUT -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' \
  http://<dredgr>/dredgr/v1/apps/<id> -d '{"name": "Sonarr", "kind": "sonarr", "baseUrl": "http://sonarr:8989", "dredgrUrl": "http://<dredgr>:9696"}'
```

(`GET /dredgr/v1/apps/<id>` shows the app's current values; send them all, since what a `PUT`
leaves out takes its default. The app's API key is kept.) An app at `fullSync` then has its
entries pointed at the new address; at `addOnly`, change each entry's URL in the app.

## Going back

The import reads Prowlarr's backup and changes nothing of Prowlarr's. To go back, stop dredgr
and start Prowlarr. Indexers added or changed in dredgr since are not in Prowlarr.
