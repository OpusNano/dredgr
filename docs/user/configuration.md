# Set up dredgr

You do almost everything on dredgr's web page: `http://<server>:9696`.

| I want to | Go to |
|---|---|
| Add a tracker or Usenet indexer | [Indexers](#indexers) |
| Connect Sonarr, Radarr, Lidarr, Whisparr or Readarr | [Apps](#apps) |
| Send an indexer through a proxy or FlareSolverr | [Proxies](#proxies) |
| Get a message when something breaks | [Notifications](#notifications) |
| Set a username and password | [Sign-in](#sign-in) |
| Back up or restore | [Backups](#backups) |
| Use my own definition files, or other sources | [Definitions](#definitions) |
| Set things at start (Docker, service) | [Start-up settings](#start-up-settings) |
| Script it | [The API](#the-api) |

## Indexers

**Add one:**

1. Go to **Indexers → Add indexer**.
2. Type the site's name in **Find a site or a kind**. Click it.
   Not in the list? Pick **Generic Torznab** or **Generic Newznab**.
3. Fill in the fields under **Settings**: usually your username and password, or an API key.
4. Click **Save**. dredgr tests the site first.
   The test fails because the site is down for now? Click **Save without testing**.
   To try the settings without saving anything yet, click **Test**.

The site asks for a captcha? dredgr shows the image. Type it in **Characters in the image** and
click **Log in**.

**Change one:** click its row. Then **Test**, **Edit** or **Delete indexer**.
To change many at once, tick them and use the bar at the bottom.

**More options** in the form holds priority, sync profile, query and grab limits, seeding
rules and the VIP expiry date. dredgr warns 7 days before a VIP status expires.

The apps find each indexer at `http://<server>:9696/<id>/api`. dredgr fills this in for them.

## Apps

dredgr adds its indexers to your apps and keeps them up to date.

1. Go to **Apps → Add app**. Pick the app.
2. Fill in:
   - **App address**: such as `http://sonarr:8989`
   - **API key**: in the app, **Settings → General**, under **API Key**
   - **dredgr address**: how the app reaches dredgr, such as `http://dredgr:9696`.
     Leave it empty if the app reaches dredgr at `localhost`.
3. Click **Save**. dredgr tests the app first.

**Sync:**

- **Full sync** (default): dredgr adds, changes and removes the app's indexers. It also
  undoes changes made in the app.
- **Add and remove**: dredgr adds and removes. It leaves changes made in the app.
- **Off**: dredgr does not touch the app.

dredgr syncs after every change and every 6 hours. **Sync now** on the app does it at once.

**Mylar** (0.5.9 and later; through the API for now, `kind` `mylar`, address
`http://localhost:8090` if left out): dredgr adds its indexers that have comics (category 7030)
as Mylar's Newznab and Torznab providers, named like `Name (dredgr)` without a space after a
comma (Mylar cannot keep one). Mylar has no priority, seed settings or separate RSS, automatic
and interactive switches: an indexer is on or off. Mylar searches these providers only when its
own switches are on, which dredgr cannot set: in Mylar, **Settings → Search providers**, turn on
**Use Newznab**, and **Torrents** with **Enable Torznab**.

**LazyLibrarian** (through the API for now, `kind` `lazylibrarian`, address
`http://localhost:5299` if left out): dredgr adds its indexers that have books, audiobooks,
magazines or comics (categories 3030 and 7000 to 7060) as LazyLibrarian's Newznab and Torznab
providers, named like `Name (dredgr)`, with the indexer's priority (LazyLibrarian's search
priority, 51 minus dredgr's) and, for torrents, its minimum seeders, seed ratio and seed time.
An indexer is on or off: on when its sync profile has any search on. LazyLibrarian reads each
provider's categories from dredgr itself; if it cannot reach dredgr at the dredgr address set for
the app, the sync warns. The API key must be LazyLibrarian's full one, not the read-only key.

**Only some indexers for an app?** Give the app and those indexers the same tag (**Tags**).

**Sync profiles** (on the **Apps** page) choose which searches an indexer serves: RSS,
automatic or interactive. Pick one per indexer in **More options → Sync profile**.

## Proxies

1. Go to **Indexer proxies → Add proxy** (HTTP, SOCKS4, SOCKS5) or **Add FlareSolverr**.
2. Fill in the address. Give it a tag.
3. Give the same tag to the indexers that need it.

**One proxy for everything:** **Settings → Global proxy**. It carries every indexer without a
proxy of its own.

## Notifications

dredgr sends webhooks in Prowlarr's format. ntfy, Apprise and scripts made for Prowlarr work.
For Discord, Telegram or email, send the webhook to Apprise.

1. Go to **Settings → Webhooks → Add webhook**.
2. Fill in **URL**.
3. Tick the **Events**: **Grabs**, **Health issues**, **Health restored**, **Warnings too**.
4. Click **Save**. dredgr sends a test first.

dredgr sends a health message once per problem, not in the first 15 minutes after a start.

## Sign-in

By default the web page asks for the API key. For a username and password:

1. Go to **Settings → Sign-in**.
2. **How to sign in**: **Username and password**.
3. Fill in **Username** and **New password**. Click **Save**.

- **Required → Not for local addresses**: no sign-in from your own network.
- **A reverse proxy**: your proxy does the sign-in (Authelia, Authentik).
- The apps never need the sign-in. They use the API key.

**Locked out?** Start dredgr once with `DREDGR_AUTHENTICATION_METHOD=external`. The page then
asks for the API key again.

## Backups

Go to **Settings → Backups**.

- **Download backup**: a zip of everything.
- **Restore a backup…**: put a zip back. dredgr restarts with it.
- **Scheduled backups**: every 7 days, kept 28 days, in `backups/` in the data folder. Change
  it there. Put the **Folder** on another disk to survive a broken disk.

Without the web page, with dredgr stopped: `dredgr restore <backup>.zip`.

## Definitions

dredgr runs Cardigann definitions: `.yml` files in the format the Prowlarr/Indexers project and
Jackett use. It does not write or ship any. Put your own in `definitions/custom/` in the data
folder. A file with the same id as a downloaded one replaces it.

dredgr downloads the other definitions every day from the sources in **Definitions sources**, in
order. By default these are the two projects that write them, straight from GitHub:
[Prowlarr/Indexers](https://github.com/Prowlarr/Indexers) first, then
[Jackett](https://github.com/Jackett/Jackett). Prowlarr/Indexers is itself synced from Jackett
every day. The definitions are the work of both projects' contributors; the NOTICE file that
comes with dredgr gives credit and licences. dredgr keeps updating as long as either one is
there. For a definition that several hold, the custom folder wins, then the sources in the
listed order.
Jackett's definitions that Prowlarr/Indexers leaves out on purpose (its blocklist) are not taken,
unless **Offer blocklisted definitions** is on. Changing that setting downloads Jackett's archive
again at once; turned off, a blocklisted definition an indexer uses is kept for it but no longer
offered.

A source is one of:

- a zip of `.yml` files, such as Prowlarr's `https://indexers.prowlarr.com/master/12/package.zip`;
- GitHub's zip of Prowlarr/Indexers (a fork or another branch too);
- GitHub's zip of Jackett.

Each source has its own folder in `definitions/`. One that is down holds up no other, and what it
gave before stays in use. When a source drops a definition an indexer uses, the indexer moves to
the same definition from another source, or keeps the old file while none has it.

**Settings → Definitions** shows each source and lists every file and whether it loaded.
**Refresh now** asks every source at once.

## Start-up settings

Use these for things you set once, in Docker, a service or a script. Everything set here is
locked on the web page.

Three ways, all optional:

- A variable: `DREDGR_LOG_LEVEL=debug`
- A flag: `dredgr --log-level debug`
- A config file: give its path in `--config` or `DREDGR_CONFIG`. See
  [The config file](#the-config-file).

A flag wins over a variable, a variable over the file, the file over the web page.

**Always needed:**

| What | Config file | Variable | Flag |
|---|---|---|---|
| The data folder | `data_dir` | `DREDGR_DATA_DIR` | `--data-dir` |
| The API key | `api_key` | `DREDGR_API_KEY` | none |

- The API key is never a flag: anyone on the machine can read a command line.
- After a Prowlarr import you need no key: dredgr uses Prowlarr's.
- An empty `DREDGR_API_KEY` counts as none.
- A misspelt `DREDGR_` variable gets a warning at start.

**Everything else** (also on the web page, in **Settings**):

| Setting | Config file | Variable | Flag | API name | Default | Takes effect |
|---|---|---|---|---|---|---|
| Address and port | `listen` | `DREDGR_LISTEN` | `--listen` | `listen` | `127.0.0.1:9696` | next start |
| URL base | `url_base` | `DREDGR_URL_BASE` | `--url-base` | `urlBase` | none | next start |
| Request deadline, seconds | `deadline_s` | `DREDGR_DEADLINE_S` | `--deadline-s` | `deadlineSeconds` | `95` | at once |
| Certificate validation | `certificate_validation` | `DREDGR_CERTIFICATE_VALIDATION` | `--certificate-validation` | `certificateValidation` | `enabled` | at once |
| Global proxy | `global_proxy` | `DREDGR_GLOBAL_PROXY` | `--global-proxy` | `globalProxy` | none | at once |
| Definitions sources | `definitions_url` | `DREDGR_DEFINITIONS_URL` | `--definitions-url` | `definitionsUrl` | `https://codeload.github.com/Prowlarr/Indexers/zip/refs/heads/master https://codeload.github.com/Jackett/Jackett/zip/refs/heads/master` | at once |
| Days of history kept | `history_days` | `DREDGR_HISTORY_DAYS` | `--history-days` | `historyDays` | `30` | at once |
| Log level | `log_level` | `DREDGR_LOG_LEVEL` | `--log-level` | `logLevel` | `info` | at once |
| Backup folder | `backup_folder` | `DREDGR_BACKUP_FOLDER` | `--backup-folder` | `backupFolder` | none | at once |
| Days between backups | `backup_interval_days` | `DREDGR_BACKUP_INTERVAL_DAYS` | `--backup-interval-days` | `backupIntervalDays` | `7` | at once |
| Days a backup is kept | `backup_retention_days` | `DREDGR_BACKUP_RETENTION_DAYS` | `--backup-retention-days` | `backupRetentionDays` | `28` | at once |
| Sign-in method | `authentication_method` | `DREDGR_AUTHENTICATION_METHOD` | `--authentication-method` | `authenticationMethod` | `none` | at once |
| When sign-in is needed | `authentication_required` | `DREDGR_AUTHENTICATION_REQUIRED` | `--authentication-required` | `authenticationRequired` | `enabled` | at once |
| Allowed host names | `allowed_hosts` | `DREDGR_ALLOWED_HOSTS` | `--allowed-hosts` | `allowedHosts` | none | at once |
| 100.64.0.0/10 is local | `trust_cgnat_ip_addresses` | `DREDGR_TRUST_CGNAT_IP_ADDRESSES` | `--trust-cgnat-ip-addresses` | `trustCgnatIpAddresses` | `false` | at once |
| Offer blocklisted definitions | `offer_blocklisted_definitions` | `DREDGR_OFFER_BLOCKLISTED_DEFINITIONS` | `--offer-blocklisted-definitions` | `offerBlocklistedDefinitions` | `false` | at once |

The values:

| Setting | Values |
|---|---|
| Address and port | `127.0.0.1:9696` answers this machine only. `0.0.0.0:9696` answers every IPv4 address, `[::]:9696` every address. |
| URL base | `/dredgr` when a reverse proxy serves dredgr at `https://example.org/dredgr/`. |
| Request deadline | 1 to 600. Keep it under 100: the apps give up at 100. |
| Certificate validation | `enabled`, `disabledForLocalAddresses` or `disabled`. `localhost` is never checked. |
| Global proxy | JSON, see below. Put a password in the variable or the file, never in a flag. |
| Definitions sources | Addresses in order, apart by spaces; in the config file also a list. See [Definitions](#definitions). `""` downloads none. |
| Days of history kept | `0` keeps everything. |
| Log level | `error`, `warn`, `info` or `debug`. |
| Backup folder | Empty means `backups/` in the data folder. |
| Days between backups | `0` to `365`. `0` makes none. |
| Days a backup is kept | `1` to `3650`. The newest is always kept. |
| Sign-in method | `none` (the API key), `forms` (username and password) or `external` (a reverse proxy). |
| When sign-in is needed | `enabled` or `disabledForLocalAddresses`. |
| Allowed host names | Names that count as local, such as `nas.lan,dredgr`. In the file, a list. |
| 100.64.0.0/10 is local | `true` for Tailscale and other carrier-grade NAT. |
| Offer blocklisted definitions | `true` also offers Jackett's definitions that Prowlarr/Indexers' blocklist leaves out. See [Definitions](#definitions). |

The global proxy:

```json
{"global_proxy": {"kind": "http", "host": "proxy.lan", "port": 3128, "username": "", "password": "", "bypass": ["*.example.org"], "bypass_local": true}}
```

`kind` is `http`, `socks4` or `socks5`. `bypass` lists hosts that go direct (`*` matches
anything). `bypass_local` (default `true`) sends local addresses direct.

### The config file

A JSON file. Every key is optional. An unknown key stops dredgr at start, so a typo never goes
unnoticed. If it holds the API key, make it readable by dredgr's user only.

```json
{
  "data_dir": "/var/lib/dredgr",
  "api_key": "<your key>",
  "listen": "0.0.0.0:9696",
  "log_level": "info",
  "definitions": ["/srv/my-definitions"]
}
```

`definitions` adds folders of definition files. A path is relative to the config file.

### Indexers in the config file

For a set-up kept in Git. Indexers and proxies in the file are written at every start. The web
page shows them but cannot change them. A file with indexers cannot take a Prowlarr import.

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

| Key | What |
|---|---|
| `id` | The indexer's number. Its feed is `/<id>/api`. |
| `definition`, `torznab`, `newznab` or `native` | Exactly one. `definition` is a file path. `native` is the tracker's id. |
| `settings` | Pairs of name and text. `true`/`false` for checkboxes. Commas between choices. |
| `request_timeout_s` | A fixed time limit per request to the site. |
| `options` | `enable`, `priority`, `minimum_seeders`, `seed_ratio`, `seed_time_minutes`, `pack_seed_time_minutes`, `prefer_magnet_url`, `query_limit`, `grab_limit`, `limits_unit` (`hour` or `day`), `redirect`, `vip_expiration` (`YYYY-MM-DD`). |
| A proxy | `id`, `name`, `kind` and `indexers`. `http`, `socks4`, `socks5`: `host`, `port`, `username`, `password`. `flaresolverr`: `url`, `timeout` in seconds. |

## The API

Everything on the web page also works through the API at `/dredgr/v1`. Send the API key in the
`X-Api-Key` header. Full list: [api.md](api.md).

```sh
KEY=<your key>
API=http://127.0.0.1:9696/dredgr/v1
```

Add an indexer from a definition (`GET $API/definitions` lists them; `GET
$API/definitions/<id>` shows its fields):

```sh
curl -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' $API/indexers -d '{
  "name": "My tracker",
  "kind": "definition",
  "definition": "<id from /definitions>",
  "settings": [{"name": "username", "value": "me"}, {"name": "password", "value": "secret"}]
}'
```

Add a Torznab site:

```sh
curl -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' $API/indexers -d '{
  "name": "My Torznab",
  "kind": "torznab",
  "baseUrl": "https://torznab.example/",
  "generic": {"apiPath": "/api", "apiKey": "<key>"}
}'
```

Add an app:

```sh
curl -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' $API/apps -d '{
  "name": "Sonarr",
  "kind": "sonarr",
  "baseUrl": "http://sonarr:8989",
  "apiKey": "<Sonarr API key>",
  "dredgrUrl": "http://dredgr:9696"
}'
```

Add a webhook:

```sh
curl -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' $API/webhooks -d '{
  "name": "ntfy", "url": "http://ntfy.local/dredgr", "includeHealthWarnings": true
}'
```

Good to know:

- dredgr tests an indexer, app or webhook before it saves it. Add `?forceSave=true` to save
  anyway.
- Passwords, API keys and cookies are never shown again. Leave one out of a change to keep it.
- `PATCH $API/settings` with `{"historyDays": 7}` changes a setting.
  `DELETE $API/settings/<name>` sets it back to the default.
