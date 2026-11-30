# Configuring dredgr

dredgr is configured in three places, each for its own kind of thing:

- **At start**: the data directory, the API key and the service settings, from command-line
  flags, `DREDGR_*` environment variables or a config file (all optional but the data
  directory and, unless a Prowlarr import brought one, the API key).
- **Through the API, while it runs**: indexers, apps, tags, sync profiles, proxies, and any
  service setting not fixed at start. These are kept in the store in the data directory.
- **Definition files**: the sites a definition indexer can be made for. dredgr downloads
  Prowlarr's every 24 h; your own go in `definitions/custom/` in the data directory.

## At start

```sh
dredgr [--config <file.json>] [flags]
dredgr import <prowlarr-backup.zip> [--config <file.json>] [flags]
dredgr restore <dredgr-backup.zip> [--config <file.json>] [flags]
dredgr --version
dredgr --help
```

Where the same thing is given twice, a flag wins over a variable, a variable over the config
file, the config file over what was set through the API, and that over the default. A setting
given at start is fixed while dredgr runs: the API shows it and where it comes from, and refuses
to change it.

| What | Config file | Variable | Flag |
|---|---|---|---|
| The config file | | `DREDGR_CONFIG` | `--config` |
| The data directory (required) | `data_dir` | `DREDGR_DATA_DIR` | `--data-dir` |
| The API key | `api_key` | `DREDGR_API_KEY` | none |

The API key is never taken as a flag: every user of the machine can read a process's command
line. Without one at start, dredgr uses the key an import of a Prowlarr backup stored; with
neither it does not start. An empty `DREDGR_API_KEY` counts as none, as container managers
pass a field left blank (Unraid does).

A `DREDGR_` variable that is no setting (a misspelt name) is named in a warning at start.

### The service settings

Each can be given in the config file, as a variable or as a flag, or set through the API
(`PATCH /dredgr/v1/settings`, by its API name) when none of those gives it.

| Setting | Config file | Variable | Flag | API name | Default | Takes effect |
|---|---|---|---|---|---|---|
| Address and port to listen on | `listen` | `DREDGR_LISTEN` | `--listen` | `listen` | `127.0.0.1:9696` | next start |
| Path prefix behind a reverse proxy | `url_base` | `DREDGR_URL_BASE` | `--url-base` | `urlBase` | none | next start |
| Deadline of a request, in seconds | `deadline_s` | `DREDGR_DEADLINE_S` | `--deadline-s` | `deadlineSeconds` | `95` | at once |
| Which sites' certificates are checked | `certificate_validation` | `DREDGR_CERTIFICATE_VALIDATION` | `--certificate-validation` | `certificateValidation` | `enabled` | at once |
| The global proxy | `global_proxy` | `DREDGR_GLOBAL_PROXY` | `--global-proxy` | `globalProxy` | none | at once |
| Where definitions are downloaded from | `definitions_url` | `DREDGR_DEFINITIONS_URL` | `--definitions-url` | `definitionsUrl` | `https://indexers.prowlarr.com/master/12/package.zip` | at once |
| Days of history kept | `history_days` | `DREDGR_HISTORY_DAYS` | `--history-days` | `historyDays` | `30` | at once |
| How much is logged | `log_level` | `DREDGR_LOG_LEVEL` | `--log-level` | `logLevel` | `info` | at once |
| Folder of scheduled backups | `backup_folder` | `DREDGR_BACKUP_FOLDER` | `--backup-folder` | `backupFolder` | none | at once |
| Days between scheduled backups | `backup_interval_days` | `DREDGR_BACKUP_INTERVAL_DAYS` | `--backup-interval-days` | `backupIntervalDays` | `7` | at once |
| Days a scheduled backup is kept | `backup_retention_days` | `DREDGR_BACKUP_RETENTION_DAYS` | `--backup-retention-days` | `backupRetentionDays` | `28` | at once |
| How the GUI signs in | `authentication_method` | `DREDGR_AUTHENTICATION_METHOD` | `--authentication-method` | `authenticationMethod` | `none` | at once |
| When the login is asked for | `authentication_required` | `DREDGR_AUTHENTICATION_REQUIRED` | `--authentication-required` | `authenticationRequired` | `enabled` | at once |
| Host names a local request may use | `allowed_hosts` | `DREDGR_ALLOWED_HOSTS` | `--allowed-hosts` | `allowedHosts` | none | at once |
| 100.64.0.0/10 counts as local | `trust_cgnat_ip_addresses` | `DREDGR_TRUST_CGNAT_IP_ADDRESSES` | `--trust-cgnat-ip-addresses` | `trustCgnatIpAddresses` | `false` | at once |

- **listen**: an address and port, `0.0.0.0:9696` for every IPv4 address, `[::]:9696` for every
  address. The default answers this machine only.
- **url_base**: `/dredgr` when a reverse proxy serves dredgr at `https://example.org/dredgr/`.
  The apps' feed URLs and the API then start with it.
- **deadline_s**: how long a feed request, a grab or a test may take before dredgr answers
  with a failure, 1 to 600. The apps give up after 100 s; under that, they hear why.
- **certificate_validation**: `enabled`, `disabledForLocalAddresses` (sites reached at a local
  address, your own servers on the LAN, are not checked) or `disabled` (Prowlarr's setting and values). Sites addressed as
  this machine (`localhost`, `127.0.0.1`, `[::1]`) are never checked.
- **global_proxy**: carries the requests of every indexer without a proxy of its own, as JSON:
  `{"kind": "http", "host": "proxy.lan", "port": 3128, "username": "", "password": "",
  "bypass": ["*.example.org"], "bypass_local": true}`. `kind` is `http`, `socks4` or `socks5`;
  `bypass` lists hosts it does not carry (`*` for any run of characters); `bypass_local`
  (default true) skips local addresses. A flag may not hold a password (the command line is
  readable by every user): give that one in the variable or the file.
- **definitions_url**: a zip of `<id>.yml` definition files, kept in the data directory and
  checked for changes every 24 h (offline, again after 5 min, then less often); `""` downloads
  none.
- **history_days**: `0` keeps everything.
- **log_level**: `error`, `warn`, `info` or `debug`.
- **backup_folder**: none is `backups/` in the data directory; a relative path is relative to
  the data directory. Put it on another disk to survive the loss of this one.
- **backup_interval_days**: `0` makes none; at most `365`. **backup_retention_days**: `1` to
  `3650`. See [Backups](#backups).
- **authentication_method**: how dredgr's GUI signs you in: `none` (it asks for the API key),
  `forms` (a login page, with the username and password set in the GUI's Settings > General,
  "Sign-in", or through `PUT /dredgr/v1/auth`) or
  `external` (a reverse proxy in front of dredgr signs you in; the GUI asks for the API key).
  Prowlarr's `basic` is no longer supported. The apps' feeds and every request with the API
  key never need a login. Locked out: start dredgr once with
  `DREDGR_AUTHENTICATION_METHOD=external`, which brings back the key gate.
- **authentication_required**: `enabled`, or `disabledForLocalAddresses` (no login from this
  machine or the LAN, when the GUI is opened by IP address, `localhost` or one of
  `allowed_hosts`, and not through a proxy).
- **allowed_hosts**: host names joined by `,` (`nas.lan,dredgr`), in the file a list.
- **trust_cgnat_ip_addresses**: `true` counts 100.64.0.0/10 (carrier-grade NAT, Tailscale) as
  local.
- The four are changed together with the username and password in Settings > General,
  "Sign-in" (one `PUT /dredgr/v1/auth`). Signed in with the login, any change there needs the
  current password; a change of the username, the password or the method signs out every other
  browser, and keeps the one that made it signed in. With the API key no current password is
  asked, so the key always gets you back in.

### The config file

A JSON file, every key optional. Only what you want fixed at start belongs in it:

```json
{
  "data_dir": "/var/lib/dredgr",
  "api_key": "<your key>",
  "listen": "0.0.0.0:9696",
  "url_base": "/dredgr",
  "deadline_s": 95,
  "certificate_validation": "enabled",
  "global_proxy": {"kind": "socks5", "host": "10.0.0.2", "port": 1080},
  "definitions_url": "https://indexers.prowlarr.com/master/12/package.zip",
  "history_days": 30,
  "log_level": "info",
  "definitions": ["/srv/my-definitions"]
}
```

A key dredgr does not know is refused at start, with its name: a misspelt setting never goes
unnoticed. Keep the file readable by dredgr's user only when it holds the API key.

- **definitions**: more folders of definition files, after `definitions/custom/` and the
  downloaded ones. A definition in an earlier folder hides one of the same id in a later one.
  Relative paths are relative to the config file.
- **indexers** and **proxies**: see [Indexers in the config file](#indexers-in-the-config-file).

## Through the API

Everything else is set through dredgr's API under `/dredgr/v1`, with the API key in the
`X-Api-Key` header. The full reference: [api.md](api.md). The examples use:

```sh
KEY=<your key>
API=http://127.0.0.1:9696/dredgr/v1
```

### Indexers

The sites dredgr can search: `GET $API/definitions` lists them (definition files, the native
trackers, Generic Torznab and Newznab); `GET $API/definitions/<id>` shows the settings one takes.

```sh
curl -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' $API/indexers -d '{
  "name": "My tracker",
  "kind": "definition",
  "definition": "<id from /definitions>",
  "settings": [{"name": "username", "value": "me"}, {"name": "password", "value": "secret"}]
}'
```

- `kind` is `definition` (a definition file), `native` (a tracker dredgr runs from its own code:
  BakaBT,
  AvistaZ and its family, PassThePopcorn, BroadcasTheNet, HDBits, BeyondHD, FileList,
  IPTorrents, TorrentDay, AnimeBytes, Nebulance, M-Team - TP, GreatPosterWall, Redacted, Orpheus, Secret Cinema, DICMusic, BrokenStones), `torznab` or `newznab` (a site or tool that answers the
  Torznab or Newznab API itself; give `baseUrl` and `generic`: `{"apiPath": "/api", "apiKey":
  "..."}`; `GET $API/presets` lists the Usenet sites known by name).
- `baseUrl` picks a mirror; left out, the definition's first address.
- Options as in Prowlarr: `enable`, `priority` (1 to 50, default 25), `tags`, `syncProfileId`,
  `queryLimit` and `grabLimit` per `limitsUnit` (`hour` or `day`), `redirect`, `torrent`
  (minimum seeders, seed ratio and times, magnet links), `requestTimeoutSeconds`,
  `vipExpiration` (the day a paid VIP standing at the site expires, `YYYY-MM-DD`: the health
  checks warn in the 7 days before and report it expired from that day on; any kind of
  indexer).
- An enabled indexer is tested before it is added or changed, as in Prowlarr: when the site
  turns the login away or the search fails, nothing is saved and the answer says why. Add
  `?forceSave=true` to the URL to save it untested (a site that is down for now). A site that
  answers with no releases is saved.
- `POST $API/indexers/<id>/test` tests one. A site with a captcha: add it with
  `?forceSave=true`, then `POST $API/indexers/<id>/captcha` shows it; answer it with
  `POST $API/indexers/<id>/captcha/answer`.
- Secrets (passwords, API keys, cookies) are written, never shown again: a change that leaves
  one out keeps it.

Each indexer's feed is at `http://<dredgr>/<id>/api` (Torznab or Newznab, as Prowlarr's), which
is what the apps are given.

### Apps

dredgr keeps Sonarr, Radarr, Lidarr and Whisparr in step with its indexers, as Prowlarr does:
it adds an entry for each indexer the app should have (named `<indexer> (dredgr)`), changes and
removes them.

```sh
curl -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' $API/apps -d '{
  "name": "Sonarr",
  "kind": "sonarr",
  "baseUrl": "http://sonarr:8989",
  "apiKey": "<Sonarr API key: its Settings, General>",
  "dredgrUrl": "http://dredgr:9696"
}'
```

- `dredgrUrl` is dredgr's address as the app reaches it (left out: `http://localhost:<port>`).
- `syncLevel`: `fullSync` (default; dredgr also corrects entries changed in the app), `addOnly`
  (adds and removes, leaves entries as the app has them) or `disabled`.
- `tags`: an app with tags gets only the indexers sharing one; `syncCategories` decide which
  indexers suit it.
- Sync profiles (`$API/syncprofiles`) say which of the apps' searches an indexer serves (RSS,
  automatic, interactive) and its minimum seeders.

### Proxies

`$API/proxies` holds HTTP, SOCKS4 and SOCKS5 proxies and FlareSolverr, each carrying the
indexers that share a tag with it; `POST $API/proxies/<id>/test` tests one. Indexers without a
proxy go through the global proxy, if one is set.

### Webhooks

`$API/webhooks` holds the addresses dredgr sends its health and grab events to, in the shape of
Prowlarr's Webhook notification, so a receiver made for Prowlarr's (ntfy, Apprise, a script)
keeps working:

```sh
curl -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' $API/webhooks -d '{
  "name": "ntfy", "url": "http://ntfy.local/dredgr", "includeHealthWarnings": true
}'
```

A webhook is sent a `Test` event before it is saved (`?forceSave=true` saves it anyway) and by
`POST $API/webhooks/<id>/test`. Then `Health` when a health check (`$API/health/checks`) starts
finding an issue and `HealthRestored` when it stops: errors always, warnings with
`includeHealthWarnings`; `onHealthIssue` and `onHealthRestored` switch either off. An issue that
stands is sent once, also when its message changes; dredgr looks every 15 seconds, and not in the
first 15 minutes after a start, then sends what stands. With `"onGrab": true`, `Grab` after each
grab through an indexer's download link, a failed one too: the release's title, the indexer's
name, who grabbed it (`source`: `Sonarr`, `Radarr`, ...) and from where (`host`); a webhook
with `tags` gets only the grabs of indexers sharing one of them. A webhook that fails is not
sent the event again; dredgr's log says so, and the health check `webhooksFailing` names it.
`method` (`POST` or `PUT`), `username` and `password` (Basic authentication) are as in
Prowlarr; the import brings Prowlarr's Webhook notifications.

### Settings

`GET $API/settings` shows every service setting, its value and where it comes from;
`PATCH $API/settings` with `{"historyDays": 7}` changes those not fixed at start;
`DELETE $API/settings/<name>` sets one back to its default.

### Backups

`GET $API/backup` is a zip of everything a restore needs: the store, the download-link key,
your and the downloaded definitions, the config file. It is compressed (the store to about a
quarter of its size). `POST $API/restore` with that zip, or
`dredgr restore <zip>` with dredgr stopped, puts it back.

dredgr also writes that zip to `backup_folder` on its own every `backup_interval_days` days
(every 7 by default, as Prowlarr) and removes those older than `backup_retention_days` (28),
always keeping the newest. It checks once an hour, the first time at start, and a backup is due
when none in the folder was made within the interval. The files are named
`dredgr_backup_v<version>_<UTC date>_<UTC time>.zip`; nothing else in the folder is touched. A
failure is logged as an error and tried again an hour later. With `0` days no backup is made and
none is removed.

## Definition files

`definitions/custom/` in the data directory takes your own definition files (Prowlarr's
Cardigann YAML format, as its own custom definitions folder); one there with the id of a
downloaded definition is used instead of it. `GET $API/definition-files` shows every file and
whether it loaded; `POST $API/definition-refresh` downloads the upstream definitions now.

## Indexers in the config file

The config file can also list indexers and proxies. These are written to the store at every
start, and the file stays their authority: the API shows them but refuses to change or delete
them. This suits a set-up kept in version control or generated; for anything else the API is
simpler. A file that lists indexers cannot take an import.

```json
{
  "data_dir": "/var/lib/dredgr",
  "indexers": [
    {
      "id": 1,
      "name": "My tracker",
      "definition": "definitions/mytracker.yml",
      "base_url": "https://mytracker.example/",
      "settings": [["username", "me"], ["password", "secret"]],
      "options": {"priority": 10, "minimum_seeders": 2}
    },
    {
      "id": 2,
      "name": "My Torznab",
      "torznab": {"api_path": "/api", "api_key": "<key>", "additional_parameters": "&extended=1"},
      "base_url": "https://torznab.example/"
    },
    {
      "id": 3,
      "name": "PTP",
      "native": "ptp",
      "base_url": "https://passthepopcorn.me/",
      "settings": [["apiUser", "<user>"], ["apiKey", "<key>"]]
    }
  ],
  "proxies": [
    {"id": 1, "name": "fs", "kind": "flaresolverr", "url": "http://localhost:8191/", "timeout": 60, "indexers": [1]}
  ]
}
```

- Each indexer has an `id` (its feed is `/<id>/api`), a `name`, a `base_url`, and exactly one
  of `definition` (a file's path), `torznab`, `newznab` or `native` (the tracker's id, as
  `/definitions` lists it).
- `settings` are pairs of name and text (`true`/`false` for checkboxes, commas between the
  choices of a multi-select).
- `request_timeout_s`: a fixed limit on each request to the site, instead of the one dredgr
  learns from its answers.
- `options`: `enable`, `priority`, `minimum_seeders`, `seed_ratio`, `seed_time_minutes`,
  `pack_seed_time_minutes`, `prefer_magnet_url`, `query_limit`, `grab_limit`, `limits_unit`
  (`hour` or `day`), `redirect`, `vip_expiration` (`YYYY-MM-DD`).
- A proxy has an `id`, a `name`, a `kind` (`http`, `socks4`, `socks5` with `host`, `port`,
  `username`, `password`; `flaresolverr` with `url` and `timeout` in seconds) and the
  `indexers` of the file it carries.
