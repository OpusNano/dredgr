# dredgr's API

<!-- Written from crates/dredgr-server/src/openapi.json by `DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native`; a test fails when it differs. Do not edit. -->

dredgr's own API: everything dredgr does.

Every route but the public ones takes the API key, as the feeds do: the `X-Api-Key` header or the `apikey` query parameter. Under the login method `forms`, the cookie `DredgrAuth` of a login (`POST /auth/login`) opens them too (never the feeds or `/api/v1`); a `POST`, `PUT`, `PATCH` or `DELETE` signed in with it also sends the header `X-Dredgr-Csrf` with the session's `csrf` (`GET /auth`). Errors are RFC 9457 problem details (`application/problem+json`). A JSON answer of 1460 bytes or more is sent gzipped (`Content-Encoding: gzip`) to a client whose `Accept-Encoding` takes gzip.

Every path below is under `/dredgr/v1`, after the URL base when one is set (with `--url-base /x`, `/x/dredgr/v1`). The same API as an OpenAPI 3.1 document, for tools that generate clients: `GET /dredgr/v1/openapi.json`. Version 1.4.5.

## Contents

- [System](#routes-system)
  - [`GET /auth`](#get-auth): How the GUI signs in (no API key needed).
  - [`PUT /auth`](#put-auth): Set the login method and the user.
  - [`POST /auth/login`](#post-authlogin): Sign in to the GUI (method `forms`).
  - [`POST /auth/logout`](#post-authlogout): Sign out of the GUI.
  - [`GET /backup`](#get-backup): A backup of dredgr: everything a restore needs, as a zip archive.
  - [`GET /backups`](#get-backups): The backups dredgr made on its schedule, newest first.
  - [`POST /backups`](#post-backups): Make a backup now, into the backups' folder.
  - [`GET /backups/schedule`](#get-backupsschedule): The backups' schedule and how its last run went.
  - [`GET /backups/{name}`](#get-backupsname): A backup dredgr made on its schedule, as it was written.
  - [`DELETE /backups/{name}`](#delete-backupsname): Delete a backup in the backups' folder.
  - [`POST /backups/{name}/restore`](#post-backupsnamerestore): Make dredgr what a backup in the backups' folder holds, then start again.
  - [`GET /events`](#get-events): What changes, as it changes (server-sent events).
  - [`GET /health`](#get-health): Whether dredgr can do its work (no API key needed).
  - [`GET /health/checks`](#get-healthchecks): What keeps dredgr, an indexer or a definition from working.
  - [`GET /logs`](#get-logs): dredgr's log, newest first.
  - [`GET /metrics`](#get-metrics): Metrics for Prometheus, in its text format.
  - [`GET /openapi.json`](#get-openapijson): This API's description (no API key needed).
  - [`POST /restore`](#post-restore): Make dredgr what a backup holds, then start again.
  - [`GET /settings`](#get-settings): The service settings, and where each comes from.
  - [`PATCH /settings`](#patch-settings): Change service settings.
  - [`DELETE /settings/{name}`](#delete-settingsname): Set a setting back to its default.
  - [`GET /system/status`](#get-systemstatus): What runs, and since when.
- [Indexers](#routes-indexers)
  - [`POST /indexer-test`](#post-indexer-test): Test an indexer before saving it.
  - [`GET /indexers`](#get-indexers): Every configured indexer.
  - [`POST /indexers`](#post-indexers): Add an indexer.
  - [`PATCH /indexers`](#patch-indexers): Change several indexers at once.
  - [`DELETE /indexers`](#delete-indexers): Delete several indexers at once.
  - [`POST /indexers/test`](#post-indexerstest): Test several indexers now.
  - [`GET /indexers/{id}`](#get-indexersid): One indexer.
  - [`PUT /indexers/{id}`](#put-indexersid): Change an indexer.
  - [`PATCH /indexers/{id}`](#patch-indexersid): Change some of an indexer's values.
  - [`DELETE /indexers/{id}`](#delete-indexersid): Delete an indexer.
  - [`GET /indexers/{id}/captcha`](#get-indexersidcaptcha): The captcha waiting for an answer.
  - [`POST /indexers/{id}/captcha`](#post-indexersidcaptcha): Fetch the site's login page and its captcha now.
  - [`POST /indexers/{id}/captcha/answer`](#post-indexersidcaptchaanswer): Answer the captcha and log in with it.
  - [`POST /indexers/{id}/test`](#post-indexersidtest): Test an indexer now.
- [Definitions](#routes-definitions)
  - [`GET /definition-files`](#get-definition-files): Every file in the definition folders, and what became of it.
  - [`GET /definition-refresh`](#get-definition-refresh): The downloaded definitions' refresh: each source's folder, schedule, last outcome.
  - [`POST /definition-refresh`](#post-definition-refresh): Refresh the downloaded definitions now.
  - [`GET /definitions`](#get-definitions): The definitions indexers can be made of.
  - [`GET /definitions/{id}`](#get-definitionsid): One definition and the settings it takes.
  - [`GET /presets`](#get-presets): The Generic Newznab and Torznab sites dredgr knows by name.
- [Search](#routes-search)
  - [`GET /search`](#get-search): Search many indexers at once, each part sent as it is there.
- [Apps](#routes-apps)
  - [`GET /apps`](#get-apps): The apps dredgr keeps in step with its indexers.
  - [`POST /apps`](#post-apps): Add an app.
  - [`GET /apps/{id}`](#get-appsid): One app.
  - [`PUT /apps/{id}`](#put-appsid): Change an app.
  - [`DELETE /apps/{id}`](#delete-appsid): Delete an app.
  - [`POST /apps/{id}/sync`](#post-appsidsync): Sync an app now.
  - [`POST /apps/{id}/test`](#post-appsidtest): Test an app now.
  - [`POST /apptests`](#post-apptests): Test every app now, all at once.
  - [`GET /sync/targets`](#get-synctargets): Where each indexer goes: the apps a sync sends it to.
- [Sync profiles](#routes-sync-profiles)
  - [`GET /syncprofiles`](#get-syncprofiles): Every sync profile, with the indexers that hold it.
  - [`POST /syncprofiles`](#post-syncprofiles): Add a sync profile.
  - [`GET /syncprofiles/{id}`](#get-syncprofilesid): One sync profile.
  - [`PUT /syncprofiles/{id}`](#put-syncprofilesid): Change a sync profile.
  - [`DELETE /syncprofiles/{id}`](#delete-syncprofilesid): Delete a sync profile no indexer holds.
- [Tags](#routes-tags)
  - [`GET /tags`](#get-tags): Every tag, with what holds it.
  - [`POST /tags`](#post-tags): Add a tag, or find the one with this label.
  - [`GET /tags/{id}`](#get-tagsid): One tag, with what holds it.
  - [`PUT /tags/{id}`](#put-tagsid): Rename a tag.
  - [`DELETE /tags/{id}`](#delete-tagsid): Delete a tag nothing holds.
- [Proxies](#routes-proxies)
  - [`GET /proxies`](#get-proxies): Every proxy, with the indexers it carries.
  - [`POST /proxies`](#post-proxies): Add a proxy.
  - [`GET /proxies/{id}`](#get-proxiesid): One proxy.
  - [`PUT /proxies/{id}`](#put-proxiesid): Change a proxy.
  - [`DELETE /proxies/{id}`](#delete-proxiesid): Delete a proxy.
  - [`POST /proxies/{id}/test`](#post-proxiesidtest): Test a proxy now.
- [History](#routes-history)
  - [`GET /history`](#get-history): What the indexers were asked, newest first.
  - [`GET /stats`](#get-stats): The history summed by indexer and by app.
- [Import](#routes-import)
  - [`POST /import`](#post-import): Make dredgr what a Prowlarr backup holds.
- [Webhooks](#routes-webhooks)
  - [`GET /webhooks`](#get-webhooks): The webhooks dredgr sends its health events to.
  - [`POST /webhooks`](#post-webhooks): Add a webhook.
  - [`GET /webhooks/{id}`](#get-webhooksid): One webhook.
  - [`PUT /webhooks/{id}`](#put-webhooksid): Change a webhook.
  - [`DELETE /webhooks/{id}`](#delete-webhooksid): Delete a webhook.
  - [`POST /webhooks/{id}/test`](#post-webhooksidtest): Test a webhook now.
- [Types](#types)

## Routes: system

### GET /auth

**How the GUI signs in (no API key needed).**

The login method (`none`, `forms` or `external`), when the login is asked for, and whether one is set, so the GUI knows whether to show its login page or ask for the API key. Signed in (the API key, a login's cookie, or as local) it also names the user. Under `forms` with `disabledForLocalAddresses`, a request to this API is let in as local without a login when it comes from a local address (loopback, the private ranges, link-local, IPv6 unique-local; `100.64.0.0/10` only with `trustCgnatIpAddresses`), sends no `X-Forwarded-For`, `Forwarded` or `X-Real-IP`, and its `Host` is an IP address, `localhost` or one of `allowedHosts`; its changes send `csrf` (a token of this run of dredgr's) in `X-Dredgr-Csrf`. The feeds, `/api/v1` and every request with the API key never need a login. Never shows the password or its hash.

Open: no API key needed.

Answers:

- `200`: Success ([Auth](#auth) as `application/json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PUT /auth

**Set the login method and the user.**

Sets what is given and keeps the rest; all or none. The method, `required`, `allowedHosts` and `trustCgnatIpAddresses` are the settings of those names (`authenticationMethod`, `authenticationRequired`; also in `GET /settings`), here so that a change of the login and of the local rule is one request, checked with `currentPassword`. One user: a first one needs a username and a password; then either alone changes it. `forms` is refused while no user is set. Signed in with a login (not the key), it also needs `currentPassword`. A change of the user, the password or the method ends every login session; the request's own gets a new cookie (`Set-Cookie`). Locked out: start dredgr with `DREDGR_AUTHENTICATION_METHOD=external` (or send this with the API key). The answer is `GET /auth`'s.

Body (`application/json`): [AuthInput](#authinput)

Answers:

- `200`: Success ([Auth](#auth) as `application/json`)
  - header `Set-Cookie`: A new `DredgrAuth`, for a request signed in with a login whose change ended its session.
- `400`: The body is not a login, or a value is refused (`basic`, a username or password out of bounds, `forms` without a user, a first user without a password); the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `403`: Signed in with a login (or let in as local): `currentPassword` is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: The method, `required`, `allowedHosts` or `trustCgnatIpAddresses` is set at start (the config file, a DREDGR_* environment variable or a flag) ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `429`: Too many wrong `currentPassword`s from this client (`too-many-logins`): `Retry-After` gives the seconds to wait ([Problem](#problem) as `application/problem+json`)
- `500`: The password could not be hashed ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /auth/login

**Sign in to the GUI (method `forms`).**

Checks the username (any letter case) and password and opens a session: its cookie `DredgrAuth` (`HttpOnly; SameSite=Strict`, the URL base's path, `Secure` behind a proxy that says `https`) lasts 7 days with `rememberMe`, else the browser's session. A session ends at its logout, after 7 days unused, 30 days after its login, at any change of the user, the password or the method, and at a restore. The cookie authorises this API only, never the feeds or `/api/v1`. A change (`POST`, `PUT`, `PATCH`, `DELETE`) signed in with it needs the header `X-Dredgr-Csrf` with the session's `csrf`, given here and by `GET /auth`. The body is JSON only. Failed logins are slowed per client: 3 are free, each further one makes it wait 2^(n-3) s (at most 5 min, 429 `too-many-logins`). The answer is `GET /auth`'s as the new session sees it.

Open: no API key needed.

Body (`application/json`): [LoginInput](#logininput)

Answers:

- `200`: Success ([Auth](#auth) as `application/json`)
  - header `Set-Cookie`: The session's cookie, `DredgrAuth`.
- `400`: The body is not a login, or the method is not `forms` (or no user is set): the detail says which ([Problem](#problem) as `application/problem+json`)
- `401`: The username or password is wrong (`login-failed`) ([Problem](#problem) as `application/problem+json`)
- `403`: The request's `Origin` is another site's ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `429`: Too many failed logins from this client (`too-many-logins`): nothing was checked; `Retry-After` gives the seconds to wait ([Problem](#problem) as `application/problem+json`)
- `500`: The password could not be checked, or no session could be made; dredgr's log says why ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: no session can be kept ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /auth/logout

**Sign out of the GUI.**

Ends the session of the request's cookie, when it has one, and clears the cookie. With the API key alone it ends nothing. The answer is `GET /auth`'s as the request is signed in now.

Answers:

- `200`: Success ([Auth](#auth) as `application/json`)
  - header `Set-Cookie`: `DredgrAuth`, cleared.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /backup

**A backup of dredgr: everything a restore needs, as a zip archive.**

Made now: a consistent copy of the store (indexers with their credentials, apps, tags, sync profiles, proxies, the settings set through the API, sessions, back-off, history, the limits' counts), with what was waiting to be stored; the download-link key, so the links the apps hold work after a restore; the config file; the custom definitions and the downloaded definitions the indexers run on (one its source has dropped since is in no later download). Sent as it is read, with its length; while the store is copied (a second or so for a large history) changes through the API wait. The archive holds every credential dredgr holds: keep it as safe as the data directory. `POST /restore` takes it back.

Answers:

- `200`: Success (string as `application/zip`)
  - header `Content-Disposition`: `attachment; filename="dredgr_backup_v<version>_<UTC date>_<UTC time>.zip"`: the name a scheduled backup made then would have.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `500`: The backup could not be made (the data directory could not be read or written); the detail says why ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /backups

**The backups dredgr made on its schedule, newest first.**

Every `backupIntervalDays` days dredgr writes a backup, the archive `GET /backup` sends, to the folder in use (`backupFolderInUse` in `GET /settings`) and removes those older than `backupRetentionDays`, the newest always kept. These are the backups in that folder now, read from their names (other files there are not listed, nor one still being written); the folder absent: none. One is sent by `GET /backups/{name}`.

Answers:

- `200`: Success (array of [ScheduledBackup](#scheduledbackup) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `500`: The folder could not be read; the detail says why ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /backups

**Make a backup now, into the backups' folder.**

Writes a backup, the archive `GET /backup` sends, to the folder in use as the schedule does, also when none is due or the schedule is off (`backupIntervalDays` 0), and answers it as `GET /backups` lists it. It counts as the schedule's last backup (the next is due an interval after it); with the schedule on, the backups past their retention are then removed, the newest kept. One made in the same second as another replaces it. It works: the health check `backupFailing` ends.

Answers:

- `201`: Created ([ScheduledBackup](#scheduledbackup) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `500`: The backup could not be made or written (the folder cannot be made or written, the disk is full); the detail says why, and the health check `backupFailing` reports it ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /backups/schedule

**The backups' schedule and how its last run went.**

The settings that make it (`backupIntervalDays`, `backupRetentionDays`, the folder in use), the newest backup, when dredgr last checked (once an hour, first at start) and why that failed, and when the next backup is due.

Answers:

- `200`: Success ([BackupSchedule](#backupschedule) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /backups/{name}

**A backup dredgr made on its schedule, as it was written.**

The file, as `GET /backups` lists it: a backup as `GET /backup` sends one, made when its name says. `POST /restore` takes it. It holds every credential dredgr held then.

Parameters:

- `name` (path, string, required): The backup's file name, as `GET /backups` gives it.

Answers:

- `200`: Success (string as `application/zip`)
  - header `Content-Disposition`: `attachment; filename="<name>"`.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No backup in the folder in use has this name ([Problem](#problem) as `application/problem+json`)
- `500`: The folder or the file could not be read; the detail says why ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /backups/{name}

**Delete a backup in the backups' folder.**

Removes the file `GET /backups` lists under this name; only such a name is taken, never a path, and no other file in the folder is touched.

Parameters:

- `name` (path, string, required): The backup's file name, as `GET /backups` gives it.

Answers:

- `204`: Done; nothing to send.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No backup in the folder in use has this name ([Problem](#problem) as `application/problem+json`)
- `500`: The file could not be removed; the detail says why ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /backups/{name}/restore

**Make dredgr what a backup in the backups' folder holds, then start again.**

As `POST /restore` with the file `GET /backups/{name}` sends as the body: checked first, staged, and dredgr starts again with it once this answer is sent; nothing is changed when it is refused.

Parameters:

- `name` (path, string, required): The backup's file name, as `GET /backups` gives it.

Answers:

- `200`: Success ([RestoreReport](#restorereport) as `application/json`)
- `400`: The file is not a dredgr backup, or one this dredgr cannot take; the detail says why. Nothing was changed ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No backup in the folder in use has this name ([Problem](#problem) as `application/problem+json`)
- `409`: dredgr would not start with this backup and the config file as they are; the detail says why. Nothing was changed ([Problem](#problem) as `application/problem+json`)
- `413`: The file, or what its files unpack to, is larger than a restore through the API reads: restore from the command line ([Problem](#problem) as `application/problem+json`)
- `500`: The folder could not be read or the data directory written; the detail says why. Nothing was changed ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /events

**What changes, as it changes (server-sent events).**

A stream that stays open and says what changed, so a client reads a list again only when it changed instead of asking every few seconds: `changed` names the lists (`indexers` also when an indexer's status changes, `health` also when an issue comes or goes with time, `history` when a query or grab is recorded), at once and then at most once a second, many changes in one event. `sync` gives each sync of an app as it ends; with `log`, every line of the log as it is written. Events are not kept for a client that is not connected: `ready`, sent first and again when a slow client missed some, means read again what is shown. The stream ends when dredgr starts again (a restore); connect again then.

Parameters:

- `log` (query, [Level](#level)): Follow the log too: each line written at this level or a more severe one, as a `log` event. Left out: no lines (the `logLevel` setting says what is written at all).

Answers:

- `200`: Success (string as `text/event-stream`)
- `400`: `log` is not a level; the detail says so ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /health

**Whether dredgr can do its work (no API key needed).**

For a container's or a supervisor's health check: 200 while dredgr serves and can save what changes, 503 when it cannot (its store has stopped). Says nothing more, so it needs no API key.

Open: no API key needed.

Answers:

- `200`: Success ([Health](#health) as `application/json`)
- `503`: dredgr cannot do its work; the detail says why ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /health/checks

**What keeps dredgr, an indexer or a definition from working.**

Every issue the health checks find now, most severe first; empty when there is none. Reads the definition folders as `/definitions` does: the first answer after a start, or after the files change, takes longer.

Answers:

- `200`: Success (array of [HealthIssue](#healthissue) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /logs

**dredgr's log, newest first.**

The entries of the log as written to its file (`logFile` in `GET /system/status`) and to stdout: what failed, what changed and, at `debug`, every request, query and grab (the `logLevel` setting says how much is written). Read from the file and the 4 older ones kept (about 5 MiB in all), so what the process wrote to stdout only (the file could not be written) is not here. Newest first, `limit` at a time; `next` asks for the page after, and goes on where this page ended however many entries were written meanwhile.

Parameters:

- `level` (query, [Level](#level)): The least severe level wanted: `error` only errors, `warn` warnings and errors, `info` also what changed. Left out: every entry.
- `before` (query, string): Only the entries older than where a page ended: its `next`.
- `limit` (query, integer): Entries in the answer, 1 to 1000; 100 when left out.

Answers:

- `200`: Success ([Logs](#logs) as `application/json`)
- `400`: A parameter's value is not one it takes; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `500`: The log files could not be read; the detail says why ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /metrics

**Metrics for Prometheus, in its text format.**

Since dredgr started, per indexer: its queries, RSS searches and grabs (those that count against its limits, as the history keeps them) by outcome, with a histogram of their times; and at the time of the scrape whether it is switched on, the seconds left in its back-off and whether it is failing. Then the HTTP requests served, memory (resident, the allocator's bytes in use and free) and the start time. A scraper sends the API key as the `apikey` query parameter (Prometheus: `params: { apikey: [...] }`) or in the `X-Api-Key` header.

Answers:

- `200`: Success (string as `text/plain; version=0.0.4; charset=utf-8`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /openapi.json

**This API's description (no API key needed).**

The OpenAPI 3.1 document of every route, generated from the code that serves them. The same for every installation of a version, so it needs no API key. Sent with `Cache-Control: no-cache` and an ETag: a request whose `If-None-Match` names it is answered 304 with no body.

Open: no API key needed.

Answers:

- `200`: Success (object as `application/json`)
  - header `ETag`: The document's tag, another one for the gzipped answer: sent back in `If-None-Match`.
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /restore

**Make dredgr what a backup holds, then start again.**

The body is a backup `GET /backup` made, by this dredgr or another (another data directory too: the definitions' paths are moved to this one's). It is checked first: its store must be dredgr's, undamaged and not from a newer dredgr (an older one is migrated), and dredgr must be able to start with it and the config file as it is now (the file's indexers and proxies against the backup's, an API key from the file or the backup). Then, once this answer is sent, dredgr starts again (the same process, the same arguments) and takes it: the store, the download-link key and the custom definitions replaced, the downloaded definitions the backup's indexers run on put back where missing. The replaced files are kept beside, named `*.before-restore-<time>`, until the next restore. The config file is never written: the file's settings stay over the backup's, and the file's indexers replace the backup's file indexers, as at every start; the answer says whether the backup's copy of the file differs. Changes through the API wait from the check to the new start. The API key in use after is the config file's, else the backup's. From the command line, with dredgr stopped: `dredgr restore <backup.zip> --config <file>`.

Body (`application/zip`): any

Answers:

- `200`: Success ([RestoreReport](#restorereport) as `application/json`)
- `400`: The body is not a dredgr backup, or one this dredgr cannot take (its store is damaged, not dredgr's or from a newer dredgr); the detail says why. Nothing was changed ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: dredgr would not start with this backup and the config file as they are (the file's indexers clash with the backup's, no API key, the file names another data directory or does not load); the detail says why. Nothing was changed ([Problem](#problem) as `application/problem+json`)
- `413`: The body, or what its files unpack to, is larger than the route takes: restore from the command line ([Problem](#problem) as `application/problem+json`)
- `500`: The data directory could not be written; the detail says why. Nothing was changed ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /settings

**The service settings, and where each comes from.**

Each setting's value and its source: dredgr's default, the config file, or this API. The deadline and the certificate validation are in use as shown; the address and URL base take effect at the next start, and the ones in use until then are shown beside them. The API key is never shown.

Answers:

- `200`: Success ([Settings](#settings) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PATCH /settings

**Change service settings.**

Sets the settings given and keeps the others; all or none (one value refused changes nothing). The deadline and the certificate validation take effect at once (a request under way keeps its deadline; a connection made without the check a new validation asks for is not used again), the address and URL base at the next start. A setting the config file sets is the file's: change it there. The answer is the settings as `GET /settings` shows them.

Body (`application/json`): [SettingsInput](#settingsinput)

Answers:

- `200`: Success ([Settings](#settings) as `application/json`)
- `400`: The body is not settings, or a value is not one the setting takes; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: A setting given is set at start (the config file, a DREDGR_* environment variable or a flag); the detail names it ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /settings/{name}

**Set a setting back to its default.**

Forgets the value set through the API: the setting takes dredgr's default, at once or at the next start as for a change. The answer is the settings as `GET /settings` shows them.

Parameters:

- `name` (path, string, required): The setting's name, as `GET /settings` gives it (`deadlineSeconds`).

Answers:

- `200`: Success ([Settings](#settings) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No setting has this name ([Problem](#problem) as `application/problem+json`)
- `409`: The setting is set at start (the config file, a DREDGR_* environment variable or a flag) ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /system/status

**What runs, and since when.**

dredgr's version, the platform, when the process started, its URL base and data directory, and how many indexers are configured.

Answers:

- `200`: Success ([SystemStatus](#systemstatus) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: indexers

### POST /indexer-test

**Test an indexer before saving it.**

Tests the indexer the body gives, as `POST /indexers` would before saving it, and saves nothing: the same search as `POST /indexers/{id}/test` sends, through the proxy its tags pick, and the same answer, also when the test fails (`ok` false and the reason). Its values are checked as for `POST /indexers`, except the name against the other indexers' and the tags and sync profile against those that exist. Tested whether `enable` is true or not. Nothing outlives the test: no session is kept and no back-off started (`disabledUntil` is null), and a captcha at the site's login is told in `reason` (`captcha` is null): only a saved indexer can answer one (save it with `forceSave`, then `POST /indexers/{id}/captcha`). Takes as long as the site does, up to the search deadline.

Body (`application/json`): [IndexerInput](#indexerinput)

Answers:

- `200`: Success ([IndexerTest](#indexertest) as `application/json`)
- `400`: The body is not an indexer, or a value is not one the indexer takes; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /indexers

**Every configured indexer.**

The indexers dredgr serves, from the config file and the API, by id. Secret settings are never shown: only whether they are set.

Answers:

- `200`: Success (array of [Indexer](#indexer) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /indexers

**Add an indexer.**

Saves a new indexer and serves it at once; its id is given by dredgr and never given again, even after it is deleted. A definition or native indexer's settings are checked against its definition. An indexer that is enabled is tested first, as `POST /indexers/{id}/test` does, and not saved when the test fails (the detail says why; a site that answers with no releases worked), unless `forceSave` is true; the session of its test's login is kept. A site whose login shows a captcha is saved with `forceSave`, then its captcha answered (`/indexers/{id}/captcha`). Every app not disabled is then synced in the background (`POST /apps/{id}/sync`). The answer is the indexer as `GET /indexers/{id}` shows it.

Parameters:

- `forceSave` (query, boolean): Save the indexer without testing it. Left out: false.

Body (`application/json`): [IndexerInput](#indexerinput)

Answers:

- `201`: Created ([Indexer](#indexer) as `application/json`)
- `400`: The body is not an indexer, a value is not one the indexer takes, or a native tracker's test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: Another indexer has this name ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PATCH /indexers

**Change several indexers at once.**

Sets the values the body gives (enabled, priority, tags added and taken off) on every indexer it names and keeps their other values, each as `PATCH /indexers/{id}` would: as the indexer is when it is changed, and an indexer that is enabled by the change, or stays enabled, is tested first and not changed when its test fails, unless `forceSave` is true. Tests run several at once. Answers each indexer in the order named, with the indexer as it is after or why it was not changed: one refused leaves the others changed. When any changed, every app not disabled is synced once, in the background.

Parameters:

- `forceSave` (query, boolean): Change the indexers without testing them. Left out: false.

Body (`application/json`): [IndexersChange](#indexerschange)

Answers:

- `200`: Success (array of [IndexerChanged](#indexerchanged) as `application/json`)
- `400`: The body names no indexer, one twice, no change, a priority out of range, a tag both added and taken off, or a tag to add that does not exist; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /indexers

**Delete several indexers at once.**

Deletes each indexer the body names, as `DELETE /indexers/{id}` does, in one write to the store. Answers each indexer in the order named, deleted or why not (one the config file lists, an unknown id): those are left and the others deleted. When any was deleted, every app not disabled is synced once, in the background.

Body (`application/json`): [IndexerIds](#indexerids)

Answers:

- `200`: Success (array of [IndexerDeleted](#indexerdeleted) as `application/json`)
- `400`: The body names no indexer, or one twice ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /indexers/test

**Test several indexers now.**

Tests each indexer the body names as `POST /indexers/{id}/test` does, several at once, and answers each in the order named: what its test found, or why it was not tested (an unknown id). Takes as long as the slowest sites do, each up to the search deadline.

Body (`application/json`): [IndexerIds](#indexerids)

Answers:

- `200`: Success (array of [IndexerTested](#indexertested) as `application/json`)
- `400`: The body names no indexer, or one twice ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /indexers/{id}

**One indexer.**

The indexer `id` as dredgr serves it. Secret settings are never shown: only whether they are set.

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).

Answers:

- `200`: Success ([Indexer](#indexer) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PUT /indexers/{id}

**Change an indexer.**

Saves the indexer as the body gives it and serves it so at once: values left out take their default, except secrets (secret settings and the API key), which keep their value unless given. Unless the body changes nothing, an indexer that is enabled is tested first and not saved when the test fails, unless `forceSave` is true, as for `POST /indexers`. A search under way finishes as it started. The session is kept only while the definition, base URL and settings stay the same, and so is a back-off the site caused. An indexer the config file lists is changed in the file, not here. When anything changed, every app not disabled is then synced in the background.

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).
- `forceSave` (query, boolean): Save the indexer without testing it. Left out: false.

Body (`application/json`): [IndexerInput](#indexerinput)

Answers:

- `200`: Success ([Indexer](#indexer) as `application/json`)
- `400`: The body is not an indexer, a value is not one the indexer takes, or a native tracker's test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- `409`: The config file lists this indexer, another indexer has this name, or another request changed the indexer while a native tracker's test ran ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PATCH /indexers/{id}

**Change some of an indexer's values.**

Changes only the values the body gives (a JSON merge patch, RFC 7396, sent as `application/merge-patch+json` or `application/json`) and keeps the others, as the indexer is when the change is made: a change another client made meanwhile is kept. `settings` names only the settings that change. Then as `PUT /indexers/{id}`: unless the patch changes nothing, an indexer that is enabled is tested first and not saved when the test fails, unless `forceSave` is true; when anything changed, every app not disabled is synced in the background. The answer is the indexer as `GET /indexers/{id}` shows it.

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).
- `forceSave` (query, boolean): Save the indexer without testing it. Left out: false.

Body (`application/json`): [IndexerPatch](#indexerpatch)

Answers:

- `200`: Success ([Indexer](#indexer) as `application/json`)
- `400`: The body is not a patch of an indexer, a value is not one the indexer takes, or its test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- `409`: The config file lists this indexer, another indexer has this name, or other requests changed the indexer while this one tested or applied it ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /indexers/{id}

**Delete an indexer.**

Deletes the indexer and its saved session; its feed answers 404 from then on, and its id is never given to another indexer. A search under way finishes. An indexer the config file lists is removed from the file, not here. Every app not disabled is then synced in the background (its entry deleted).

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).

Answers:

- `204`: Done; nothing to send.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- `409`: The config file lists this indexer ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /indexers/{id}/captcha

**The captcha waiting for an answer.**

For an indexer whose login can show a captcha (a definition's, or LostFilm's): the captcha its last login met (a search, a grab or a test, which then failed) or the last `POST /indexers/{id}/captcha` fetched, until it is answered or replaced; null when none waits. Nothing is asked of the site.

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).

Answers:

- `200`: Success ([CaptchaCheck](#captchacheck) as `application/json`)
- `400`: The indexer's login shows no captcha (a Torznab or Newznab feed, a definition without one, a tracker written in code other than LostFilm), or the indexer cannot be used ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /indexers/{id}/captcha

**Fetch the site's login page and its captcha now.**

Asks the site for its login page and the captcha image it shows, and keeps both in the indexer's session in place of any captcha kept before; the indexer's cookies stay as they were. The next login (`POST /indexers/{id}/captcha/answer`, or a search when the session ends) submits that page with the answer, without asking for the page again. Null when the page shows no captcha this time: the next login then submits it as it is. Sent even while the indexer is in back-off, and changes no back-off. Use it when an indexer is added (dredgr saves a definition's indexer without logging in) or when the captcha shown is unreadable.

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).

Answers:

- `200`: Success ([CaptchaCheck](#captchacheck) as `application/json`)
- `400`: The indexer's login shows no captcha (a Torznab or Newznab feed, a definition without one, a tracker written in code other than LostFilm), or the indexer cannot be used ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- `502`: The site did not give the login page or the image; the detail says why ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /indexers/{id}/captcha/answer

**Answer the captcha and log in with it.**

Takes the answer to the captcha waiting under `captchaId`, then tests the indexer at once as `POST /indexers/{id}/test` does: the test's login submits the kept login page with the answer, and the session it gets is the indexer's from then on (kept and saved, so its searches need no new login until the site ends the session). The answer is the test's; when the site refused the answer, the test failed and, if the site showed a new captcha, it is in `captcha`.

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).

Body (`application/json`): [CaptchaAnswer](#captchaanswer)

Answers:

- `200`: Success ([IndexerTest](#indexertest) as `application/json`)
- `400`: The body is not an answer, the answer is empty, or the indexer's login shows no captcha ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- `409`: The captcha `captchaId` names waits no more: another login met a new one, or it was answered. Nothing was sent; the detail says what to do ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /indexers/{id}/test

**Test an indexer now.**

Asks the site what an app's RSS check asks (a search without terms) and answers whether it gave releases, also when the test fails (`ok` false and the reason). Sent even while the indexer is in back-off: a test that works ends the back-off, one that fails starts one. A Generic Torznab or Newznab site's capabilities are fetched again first. When the site's login shows a captcha, the answer carries it (`captcha`): answer it with `POST /indexers/{id}/captcha/answer`. Takes as long as the site does, up to the search deadline.

Parameters:

- `id` (path, integer, required): The indexer's id, as in its feed's URL (`/{id}/api`).

Answers:

- `200`: Success ([IndexerTest](#indexertest) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No indexer has this id ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: definitions

### GET /definition-files

**Every file in the definition folders, and what became of it.**

Each `.yml` file of the definition folders, by id and then in the folders' order: offered, refused by dredgr's loader (and why), hidden by a file of the same id in an earlier folder, or dropped by its source (kept while an indexer uses it). For finding out why a definition is not offered.

Answers:

- `200`: Success (array of [DefinitionFile](#definitionfile) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /definition-refresh

**The downloaded definitions' refresh: each source's folder, schedule, last outcome.**

The sources `definitionsUrl` lists (Prowlarr/Indexers', then Jackett's repository on GitHub by default) are each kept in a folder of their own in the data directory's `definitions` and asked for again every 24 h, with `If-None-Match` and `If-Modified-Since`; a failed ask is tried again after 5 min, doubling up to the 24 h, that folder kept meanwhile and the other sources unaffected. For an id that several folders hold, `definitions/custom` wins, then the sources in the listed order. A definition a source drops is no longer offered from it; an indexer that uses it moves to the file the folders offer for its id, or keeps it while none does. One a source changes is taken at once by the indexers that use it.

Answers:

- `200`: Success ([DefinitionRefresh](#definitionrefresh) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /definition-refresh

**Refresh the downloaded definitions now.**

Asks every source now, together (after the refresh under way, if one is), each conditionally on what its folder holds, and answers the refresh's state after it: a new archive is mirrored into its folder and taken at once by the indexers whose definition changed. A failure is answered in that source's state (`outcome` `failed`, `error`), not as an error; its folder stays as it was.

Answers:

- `200`: Success ([DefinitionRefresh](#definitionrefresh) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: No source is set: `definitionsUrl` is empty ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /definitions

**The definitions indexers can be made of.**

Every definition in the definition folders (the data directory's `definitions/custom` first, then the folders of the sources `definitionsUrl` lists in its order, then the configured ones; the first folder holding a name has it), by id, with the settings an indexer of it takes and how far it is verified. A file the loader refuses is not offered, nor one its source dropped (kept while an indexer uses it); `/definition-files` lists both. dredgr's native trackers (`kind` `native`, AvistaZ) are listed among them, at the level `prowlarrOnly`. Read when asked, not at start: the first answer after a start, or after the files change, takes longer.

Answers:

- `200`: Success (array of [Definition](#definition) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /definitions/{id}

**One definition and the settings it takes.**

The definition `id` as the definition folders offer it, or dredgr's native tracker of that id when no folder does. A folder's definition and a native tracker can share an id (`/definitions` lists both); `kind` picks one.

Parameters:

- `id` (path, string, required): The definition's id: its file's name without `.yml`, or a native tracker's id.
- `kind` (query, string): `definition` for the definition folders' only, `native` for dredgr's native tracker only. Left out: the folders' first, then the native tracker.

Answers:

- `200`: Success ([Definition](#definition) as `application/json`)
- `400`: `kind` is neither `definition` nor `native` ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: Neither a definition folder nor dredgr's native trackers offer this id (of this kind) ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /presets

**The Generic Newznab and Torznab sites dredgr knows by name.**

Presets: Usenet indexers (and three torrent sites) that answer the Newznab or Torznab API themselves, each with its base URL and API path. An indexer of one is a `newznab` or `torznab` indexer made with these values and the site's API key.

Answers:

- `200`: Success (array of [Preset](#preset) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: search

### GET /search

**Search many indexers at once, each part sent as it is there.**

Searches every indexer named (every one switched on when none is) at once, each as an app's feed request would search it: an indexer in back-off or at its query limit is not asked, identical searches share one request to the site, and every query let through counts against the indexer's limit. Each indexer's part (its releases, or why it has none) is sent the moment it is there, in the order they come: with `Accept: text/event-stream` as server-sent events, otherwise as one JSON object written as the parts come. The whole search ends at dredgr's deadline (`deadlineSeconds`); an indexer that has not answered by then is listed as `timedOut`. Every indexer searched is listed, also when it failed or was skipped.

Parameters:

- `query` (query, string): The search term. Left out: the indexers' latest releases (as an app's RSS sync asks).
- `type` (query, [SearchMode](#searchmode)): What the search looks for. Left out: `search`. A parameter below that the type does not take is refused.
- `indexerIds` (query, string): Indexer ids, separated by commas or one per parameter; `-1` names every usenet indexer switched on, `-2` every torrent one. Left out: every indexer switched on. An indexer switched off is searched only when named, and listed as `disabled`.
- `categories` (query, string): Category ids, separated by commas or one per parameter, sent to each indexer as an app's `cat` is.
- `limit` (query, integer): Releases each indexer is asked for, where the site takes it.
- `offset` (query, string): Releases each indexer skips, where the site pages: one number for every indexer, or an indexer's id, a colon and the number, separated by commas (`3:100,7:50`, each part's `nextOffset`), the two mixed (the number for every indexer not named). An indexer that does not page answers a page past the first empty, without asking its site.
- `imdbId` (query, string): IMDb id (`tt0133093`). Only with type=tvsearch or movie.
- `tmdbId` (query, string): TMDb id. Only with type=tvsearch or movie.
- `tvdbId` (query, string): TheTVDB id. Only with type=tvsearch.
- `tvMazeId` (query, string): TVmaze id. Only with type=tvsearch.
- `traktId` (query, string): Trakt id. Only with type=tvsearch or movie.
- `doubanId` (query, string): Douban id. Only with type=tvsearch or movie.
- `rId` (query, string): TVRage id. Only with type=tvsearch.
- `season` (query, string): Season. Only with type=tvsearch.
- `episode` (query, string): Episode. Only with type=tvsearch.
- `year` (query, string): Year. Only with type=tvsearch, movie, music or book.
- `genre` (query, string): Genre. Only with type=tvsearch, movie, music or book.
- `artist` (query, string): Artist. Only with type=music.
- `album` (query, string): Album. Only with type=music.
- `label` (query, string): Record label. Only with type=music.
- `track` (query, string): Track. Only with type=music.
- `author` (query, string): Author. Only with type=book.
- `title` (query, string): Book title. Only with type=book.
- `publisher` (query, string): Publisher. Only with type=book.

Answers:

- `200`: Success ([SearchAnswer](#searchanswer) as `application/json`, string as `text/event-stream`)
- `400`: A parameter is not one the search takes, or a value is not one it takes (an unknown type, a parameter the type does not take, an id or category that is not a number, an id no indexer has); the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: apps

### GET /apps

**The apps dredgr keeps in step with its indexers.**

Every app (Sonarr, Radarr), by id. Their API keys are never shown.

Answers:

- `200`: Success (array of [App](#app) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /apps

**Add an app.**

Saves a new app; its id is given by dredgr and never given again. Values left out take the defaults for the kind of app. Unless its sync level is `disabled`, the app is tested first, as `POST /apps/{id}/test` does, and not saved when the test fails (the detail says why), unless `forceSave` is true. Once saved, dredgr syncs it in the background (`POST /apps/{id}/sync`; dredgr's log says what was written). The answer is the app as `GET /apps/{id}` shows it.

Parameters:

- `forceSave` (query, boolean): Save the app even when its test fails. Left out: false.

Body (`application/json`): [AppInput](#appinput)

Answers:

- `201`: Created ([App](#app) as `application/json`)
- `400`: The body is not an app, a value is not one the app takes, or the app's test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: Another app has this name ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /apps/{id}

**One app.**

The app `id`. Its API key is never shown.

Parameters:

- `id` (path, integer, required): The app's id.

Answers:

- `200`: Success ([App](#app) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No app has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PUT /apps/{id}

**Change an app.**

Saves the app as the body gives it: values left out take their default, except the API key, which is kept unless given. Unless its sync level is `disabled`, the app is tested first and not saved when the test fails, unless `forceSave` is true; once saved, it is synced in the background, as for `POST /apps`.

Parameters:

- `id` (path, integer, required): The app's id.
- `forceSave` (query, boolean): Save the app even when its test fails. Left out: false.

Body (`application/json`): [AppInput](#appinput)

Answers:

- `200`: Success ([App](#app) as `application/json`)
- `400`: The body is not an app, a value is not one the app takes, or the app's test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No app has this id ([Problem](#problem) as `application/problem+json`)
- `409`: Another app has this name, or the app was changed by another request during the test (send the change again) ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /apps/{id}

**Delete an app.**

Forgets the app. The indexer entries dredgr made in it stay there; delete them in the app if they should go.

Parameters:

- `id` (path, integer, required): The app's id.

Answers:

- `204`: Done; nothing to send.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No app has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /apps/{id}/sync

**Sync an app now.**

Brings the app's indexer entries in line with dredgr's indexers at the app's sync level: adds an entry for each indexer the app should have (by its sync categories and tags), deletes dredgr's entries it should not, and at `fullSync` writes dredgr's values into dredgr's entries that differ. Entries dredgr did not make are never touched, but those at dredgr's feed URL, which dredgr adopts. Takes as long as the app does: the app tests each entry it is sent by searching dredgr. An entry the app refuses because its own test failed is saved anyway and named in `warnings`. Sent also while the app is in back-off (the automatic syncs wait); the outcome counts for its `status`.

Parameters:

- `id` (path, integer, required): The app's id.

Answers:

- `200`: Success ([SyncReport](#syncreport) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No app has this id ([Problem](#problem) as `application/problem+json`)
- `502`: The app could not be reached, refused dredgr's key for it, or is not Sonarr or Radarr 3 or later: nothing was written ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /apps/{id}/test

**Test an app now.**

Asks the app its version and has it test an indexer entry at dredgr's test feed (`{dredgrUrl}/0/api`): the answer says whether the app works with dredgr, also when it does not (`ok` false and the reason: the app cannot be reached, refuses the key, is not Sonarr or Radarr 3 or later, or cannot reach dredgr at `dredgrUrl`). Nothing is written into the app. Sent also while the app is in back-off; the outcome counts for its `status` (a pass ends the back-off and runs a sync it missed meanwhile).

Parameters:

- `id` (path, integer, required): The app's id.

Answers:

- `200`: Success ([AppTest](#apptest) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No app has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /apptests

**Test every app now, all at once.**

Tests each app as `POST /apps/{id}/test` does, all at the same time; the answer lists every app with its outcome, by id, also those that do not work (200 all the same). Each outcome counts for the app's `status`: a failure puts it in back-off, a pass ends it (and runs a sync it missed meanwhile). Nothing is written into the apps.

Answers:

- `200`: Success (array of [AppTested](#apptested) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /sync/targets

**Where each indexer goes: the apps a sync sends it to.**

For every indexer, the apps whose sync gives it an entry that searches, by the sync's own rules: the app's sync level is not `disabled`, the indexer is enabled, it shares one of the app's tags (an app without tags takes every indexer), and it has one of the app's sync categories (Sonarr's anime categories count too). An indexer goes to no app when none of these holds; a disabled indexer's entries stay in the apps with their searches off. No site is asked: while an app syncs, an enabled indexer whose categories cannot be known now (a Generic site whose caps were not read since dredgr started, a definition that cannot be used) is left out. The apps' own entries that dredgr did not make are not counted.

Answers:

- `200`: Success ([SyncTargets](#synctargets) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: sync profiles

### GET /syncprofiles

**Every sync profile, with the indexers that hold it.**

The sync profiles, by id. Profile 1 is the default: an indexer has it unless it names another.

Answers:

- `200`: Success (array of [SyncProfile](#syncprofile) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /syncprofiles

**Add a sync profile.**

Saves a new sync profile; its id is never given again. Values left out take the default profile's first values (every search on, one seeder).

Body (`application/json`): [SyncProfileInput](#syncprofileinput)

Answers:

- `201`: Created ([SyncProfile](#syncprofile) as `application/json`)
- `400`: The body is not a sync profile, or a value is not one it takes; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: Another sync profile has this name ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /syncprofiles/{id}

**One sync profile.**

The sync profile `id` and the indexers that hold it.

Parameters:

- `id` (path, integer, required): The profile's id.

Answers:

- `200`: Success ([SyncProfile](#syncprofile) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No sync profile has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PUT /syncprofiles/{id}

**Change a sync profile.**

Saves the profile as the body gives it (values left out take their default). The indexers holding it keep it; every app not disabled is then synced in the background.

Parameters:

- `id` (path, integer, required): The profile's id.

Body (`application/json`): [SyncProfileInput](#syncprofileinput)

Answers:

- `200`: Success ([SyncProfile](#syncprofile) as `application/json`)
- `400`: The body is not a sync profile, or a value is not one it takes; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No sync profile has this id ([Problem](#problem) as `application/problem+json`)
- `409`: Another sync profile has this name ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /syncprofiles/{id}

**Delete a sync profile no indexer holds.**

Deletes the profile; its id is never given again. The default profile (1) is never deleted, and a profile an indexer holds is not: give the indexers another first (the detail names them).

Parameters:

- `id` (path, integer, required): The profile's id.

Answers:

- `204`: Done; nothing to send.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No sync profile has this id ([Problem](#problem) as `application/problem+json`)
- `409`: It is the default profile, or an indexer holds it ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: tags

### GET /tags

**Every tag, with what holds it.**

The tags, by id, each with the indexers, the apps and the proxies that hold it. A tag binds what holds it: an app with tags gets the indexers that share one of them; an indexer reaches its site through the proxy of lowest id that shares one with it.

Answers:

- `200`: Success (array of [Tag](#tag) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /tags

**Add a tag, or find the one with this label.**

Saves a tag of this label, in lower case, and answers with it; when a tag has the label already (in any letter case), answers with that one and adds none. A tag's id is never given again, even after it is deleted.

Body (`application/json`): [TagInput](#taginput)

Answers:

- `201`: Created ([Tag](#tag) as `application/json`)
- `400`: The body is not a tag, or the label is empty or holds something but letters, digits and `-` ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /tags/{id}

**One tag, with what holds it.**

The tag `id` and the indexers, apps and proxies that hold it.

Parameters:

- `id` (path, integer, required): The tag's id.

Answers:

- `200`: Success ([Tag](#tag) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No tag has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PUT /tags/{id}

**Rename a tag.**

Gives the tag `id` the label, in lower case. What holds the tag keeps holding it.

Parameters:

- `id` (path, integer, required): The tag's id.

Body (`application/json`): [TagInput](#taginput)

Answers:

- `200`: Success ([Tag](#tag) as `application/json`)
- `400`: The body is not a tag, or the label is empty or holds something but letters, digits and `-` ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No tag has this id ([Problem](#problem) as `application/problem+json`)
- `409`: Another tag has this label ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /tags/{id}

**Delete a tag nothing holds.**

Deletes the tag; its id is never given again. A tag an indexer, an app or a proxy holds is not deleted: take it off them first (the detail names them).

Parameters:

- `id` (path, integer, required): The tag's id.

Answers:

- `204`: Done; nothing to send.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No tag has this id ([Problem](#problem) as `application/problem+json`)
- `409`: An indexer, an app or a proxy holds the tag ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: proxies

### GET /proxies

**Every proxy, with the indexers it carries.**

The proxies, by id. An indexer reaches its site (searches, logins, grabs, caps) through the proxy of lowest id that shares a tag with it, or, for the config file's indexers, that the file names it under; a proxy without tags carries nothing. A FlareSolverr is one of them, bound the same way: an indexer it carries has no proxy of its own, and its requests a site's bot check stops are solved by it. Passwords are never shown.

Answers:

- `200`: Success (array of [Proxy](#proxy) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /proxies

**Add a proxy.**

Saves a new proxy; its id is given by dredgr and never given again. It is tested first, as `POST /proxies/{id}/test` does, on the indexers it would carry, and not saved when the test fails (the detail says why), unless `forceSave` is true. The indexers sharing one of its tags, unless a proxy of lower id shares one too, reach their sites through it from their next request on (they keep their back-off, session and limits; their definitions are compiled again).

Parameters:

- `forceSave` (query, boolean): Save the proxy even when its test fails. Left out: false.

Body (`application/json`): [ProxyInput](#proxyinput)

Answers:

- `201`: Created ([Proxy](#proxy) as `application/json`)
- `400`: The body is not a proxy, a value is not one the proxy takes, a tag does not exist, or the proxy's test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: Another proxy has this name ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /proxies/{id}

**One proxy.**

The proxy `id` and the indexers it carries. Its password is never shown.

Parameters:

- `id` (path, integer, required): The proxy's id.

Answers:

- `200`: Success ([Proxy](#proxy) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No proxy has this id ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PUT /proxies/{id}

**Change a proxy.**

Saves the proxy as the body gives it: values left out take their default, except the password, which is kept unless given. Unless the body changes nothing, it is tested first and not saved when the test fails, unless `forceSave` is true, as for `POST /proxies`. The indexers whose proxy this changes go the new way from their next request on.

Parameters:

- `id` (path, integer, required): The proxy's id.
- `forceSave` (query, boolean): Save the proxy even when its test fails. Left out: false.

Body (`application/json`): [ProxyInput](#proxyinput)

Answers:

- `200`: Success ([Proxy](#proxy) as `application/json`)
- `400`: The body is not a proxy, a value is not one the proxy takes, a tag does not exist, or the proxy's test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No proxy has this id ([Problem](#problem) as `application/problem+json`)
- `409`: Another proxy has this name, the config file lists the proxy, or the proxy was changed by another request during the test (send the change again) ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /proxies/{id}

**Delete a proxy.**

Forgets the proxy; its id is never given again. The indexers it carried reach their sites through the next proxy they share a tag with, or straight, from their next request on.

Parameters:

- `id` (path, integer, required): The proxy's id.

Answers:

- `204`: Done; nothing to send.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No proxy has this id ([Problem](#problem) as `application/problem+json`)
- `409`: The config file lists the proxy ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /proxies/{id}/test

**Test a proxy now.**

Reaches, through the proxy, the site of each enabled indexer it carries, all at once, each within the connect limit (10 s): a tunnel to the site opened (TLS spoken with the site through it for HTTPS), without a request; a plain site through an HTTP proxy, which has no tunnel, is asked `HEAD` of the indexer's address through it. A proxy that carries no enabled indexer is tried alone: a connection to it (and SOCKS5's greeting with the credentials). A FlareSolverr is asked `sessions.list` through its API, within 10 s (or its timeout, if shorter), the way its calls go: no page is opened, so no site is asked. The answer says whether it works, also when it does not (`ok` false, the reason, the outcome per site). No third party is asked. Nothing is recorded for the indexers; what it found of the proxy itself is in its `status` and the health check `proxiesFailing`.

Parameters:

- `id` (path, integer, required): The proxy's id.

Answers:

- `200`: Success ([ProxyTest](#proxytest) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No proxy has this id ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: history

### GET /history

**What the indexers were asked, newest first.**

Every query and grab that counts against an indexer's limits, as it ended: who asked, what, what came of it, how long it took, and for a query that found nothing the site's last answer (to tell a true "nothing found" from a login page or a changed layout). Entries are kept for `historyDays` (30 by default), and go with their indexer. Newest first, `limit` at a time: `next` asks for the older page, `prev` for the newer one, and `total` says how many match.

Parameters:

- `indexerIds` (query, string): Indexer ids, separated by commas or one per parameter. Left out: every indexer.
- `events` (query, string): `query`, `rss`, `grab`, separated by commas or one per parameter. Left out: every one.
- `successful` (query, boolean): Only the entries that worked (`true`) or failed (`false`). Left out: both.
- `source` (query, string): Only the entries of these sources (`Sonarr`: as `source` gives them, by case), separated by commas or one per parameter; an empty one (`source=`) the entries that had none. Left out: every source.
- `before` (query, integer): Only the entries older than this id, newest first: the `next` of the page before.
- `after` (query, integer): Only the entries newer than this id, the `limit` just after it (not the newest), newest first: the `prev` of the page after. Not with `before`.
- `limit` (query, integer): Entries in the answer, 1 to 1000; 100 when left out.

Answers:

- `200`: Success ([History](#history) as `application/json`)
- `400`: A parameter's value is not one it takes; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: the history cannot be read ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /stats

**The history summed by indexer and by app.**

For each indexer and each app (the history's `source`: the product name of the request's `User-Agent`), its queries, RSS searches and grabs: how many, how many failed, and the mean and 95th percentile time of those that worked. Summed from the history (`GET /history`), so over at most the `historyDays` kept, and only entries of indexers still there.

Parameters:

- `since` (query, string): Only the entries that ended at or after this time (RFC 3339, `2026-11-16T00:00:00Z`). Left out: every entry kept.
- `until` (query, string): Only the entries that ended before this time (RFC 3339). Left out: now.
- `indexerIds` (query, string): Indexer ids, separated by commas or one per parameter. Left out: every indexer.

Answers:

- `200`: Success ([Stats](#stats) as `application/json`)
- `400`: A parameter's value is not one it takes, or `since` is not before `until`; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: the history cannot be read ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: import

### POST /import

**Make dredgr what a Prowlarr backup holds.**

The body is a backup Prowlarr made (System, Backup: the zip itself, as the file's bytes). Into a dredgr without indexers, apps, tags or sync profiles of its own, it writes Prowlarr's indexers, apps (with the indexer entries Prowlarr made in them, adopted at their first sync), tags, sync profiles, the last day's queries and grabs (counted against the indexers' limits), settings and the key of Prowlarr's download links (so the links the apps still hold from Prowlarr are served, given the API key as Prowlarr took them), every one with Prowlarr's id, in one go or not at all; then serves them at once. The deadline and certificate validation are in use at once; the address, the URL base and Prowlarr's API key from dredgr's next start (until then the key in use stays). What is not imported, or imported with a difference, is in the answer's notes. When indexers of the backup run on definitions dredgr does not have yet (none downloaded so far, or older ones), the definitions sources (`definitionsUrl`) are asked first, through the global proxy and under the certificate validation the import brings; with no source set, those indexers are not imported and the notes say so. No app is synced by the import: each is at its next scheduled sync, or `POST /apps/{id}/sync`. From the command line, with dredgr stopped: `dredgr import <backup.zip> --config <file>`.

Body (`application/zip`): any

Answers:

- `200`: Success ([ImportReport](#importreport) as `application/json`)
- `400`: The backup could not be read (not a Prowlarr backup, or from a Prowlarr on Postgres); the detail says why ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: dredgr already holds indexers, apps, tags or sync profiles (the detail names them): nothing was imported ([Problem](#problem) as `application/problem+json`)
- `413`: The body is larger than the import takes ([Problem](#problem) as `application/problem+json`)
- `502`: Indexers of the backup lack their definitions and downloading them from a definitions source failed (the detail names them and the reason): nothing was imported. Import again once the source answers, or set `definitionsUrl` to "" to import without them ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Routes: webhooks

### GET /webhooks

**The webhooks dredgr sends its health events to.**

Every webhook, by id. Their passwords are never shown.

Answers:

- `200`: Success (array of [Webhook](#webhook) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /webhooks

**Add a webhook.**

Saves a new webhook; its id is given by dredgr and never given again. It is sent a `Test` event first and not saved when that fails (no answer of 2xx; the detail says why), unless `forceSave` is true. When no other webhook wanted health events, the issues standing are sent to it at the next look (every 15 seconds, after the first 15 minutes of a start).

Parameters:

- `forceSave` (query, boolean): Save the webhook even when its test fails. Left out: false.

Body (`application/json`): [WebhookInput](#webhookinput)

Answers:

- `201`: Created ([Webhook](#webhook) as `application/json`)
- `400`: The body is not a webhook, a value is not one it takes, or its test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `409`: Another webhook has this name ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### GET /webhooks/{id}

**One webhook.**

The webhook `id`. Its password is never shown.

Parameters:

- `id` (path, integer, required): The webhook's id.

Answers:

- `200`: Success ([Webhook](#webhook) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No webhook has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### PUT /webhooks/{id}

**Change a webhook.**

Saves the webhook as the body gives it: values left out take their default, except the password, which is kept unless given. It is sent a `Test` event first and not saved when that fails, unless `forceSave` is true.

Parameters:

- `id` (path, integer, required): The webhook's id.
- `forceSave` (query, boolean): Save the webhook even when its test fails. Left out: false.

Body (`application/json`): [WebhookInput](#webhookinput)

Answers:

- `200`: Success ([Webhook](#webhook) as `application/json`)
- `400`: The body is not a webhook, a value is not one it takes, or its test failed; the detail names it ([Problem](#problem) as `application/problem+json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No webhook has this id ([Problem](#problem) as `application/problem+json`)
- `409`: Another webhook has this name ([Problem](#problem) as `application/problem+json`)
- `413`: The body is too large ([Problem](#problem) as `application/problem+json`)
- `415`: The body is not sent as JSON ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### DELETE /webhooks/{id}

**Delete a webhook.**

Forgets the webhook; its id is never given again.

Parameters:

- `id` (path, integer, required): The webhook's id.

Answers:

- `204`: Done; nothing to send.
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No webhook has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped: nothing can be changed ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

### POST /webhooks/{id}/test

**Test a webhook now.**

Sends the webhook a `Test` event (`{"applicationUrl": "", "eventType": "Test", "instanceName": "dredgr"}`); the answer says whether the receiver took it, also when it did not (200 all the same).

Parameters:

- `id` (path, integer, required): The webhook's id.

Answers:

- `200`: Success ([WebhookTest](#webhooktest) as `application/json`)
- `401`: The API key is missing or wrong ([Problem](#problem) as `application/problem+json`)
- `404`: No webhook has this id ([Problem](#problem) as `application/problem+json`)
- `503`: dredgr's store has stopped ([Problem](#problem) as `application/problem+json`)
- other: Any other failure, as RFC 9457 problem details ([Problem](#problem) as `application/problem+json`)

## Types

### App

An app dredgr keeps in step with its indexers: each indexer the app should use is an indexer entry in the app that searches through dredgr.

- `animeStandardFormatSearch` (boolean or null, always present): Sonarr's "anime standard format search" for the entries; null for the other apps.
- `animeSyncCategories` (array of integer or null, always present): Sonarr's anime categories; null for the other apps.
- `baseUrl` (string, always present): The app's address, as dredgr reaches it. The app's API key is never shown.
- `dredgrUrl` (string, always present): dredgr's address as the app reaches it, without a trailing `/`: the app's entries search `{dredgrUrl}/{indexer id}/api`.
- `id` (integer, always present): The app's id, given by dredgr and never given again.
- `kind` ([AppKind](#appkind), always present)
- `name` (string, always present)
- `rejectBlocklistedTorrentHashes` (boolean, always present): The entries' "reject blocklisted torrent hashes while grabbing" (torrent indexers; Mylar's and LazyLibrarian's entries, and Whisparr's before 2.3, have no such setting).
- `status` ([AppStatus](#appstatus), always present)
- `syncCategories` (array of integer, always present): The categories the app takes: an indexer that has none of them (and, for Sonarr, none of the anime ones) is not given to the app.
- `syncLevel` ([SyncLevel](#synclevel), always present)
- `tags` (array of integer, always present): The tags it holds, by id (`/tags`): with tags, the app gets only the indexers that share one of them; without, every indexer.

### AppInput

An app as it should be: a new one, or every value of one to change (what is left out takes its default), except the API key, which is kept unless given.

- `animeStandardFormatSearch` (boolean or null): Sonarr only; left out: true.
- `animeSyncCategories` (array of integer or null): Sonarr only; left out: 5070.
- `apiKey` (string or null): The app's API key (the app's Settings, General). Required for a new app; left out or null keeps the one the app has.
- `baseUrl` (string or null): The app's address (`http://` or `https://`, its URL base included). Left out: where the app listens by default (`http://localhost:8989` for Sonarr, `:7878` for Radarr, `:8686` for Lidarr, `:6969` for Whisparr, `:8787` for Readarr, `:8090` for Mylar, `:5299` for LazyLibrarian).
- `dredgrUrl` (string or null): dredgr's address as the app reaches it. Left out: `http://localhost:{port}{url base}` of the address and URL base dredgr runs with.
- `kind` ([AppKind](#appkind), always present): Which app it is; an app's kind cannot change.
- `name` (string, always present): What to call it; no other app may have the same name (letter case aside).
- `rejectBlocklistedTorrentHashes` (boolean or null): Left out: false. Mylar's and LazyLibrarian's entries, and Whisparr's before 2.3, have no such setting: kept, but not written.
- `syncCategories` (array of integer or null): Left out: the app's usual ones (Sonarr: 5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090; Radarr: 2000 to 2090; Lidarr: 3000, 3010, 3030, 3040, 3050, 3060; Whisparr: 6000 to 6090 but 6060; Readarr: 3030 and 7000 to 7060; Mylar: 7030; LazyLibrarian: as Readarr).
- `syncLevel` ([SyncLevel](#synclevel) or null): Left out: `fullSync`.
- `tags` (array of integer or null): Tag ids (`/tags`); each must exist. Left out for none.

### AppKind

Which app it is.

- `sonarr`
- `radarr`
- `lidarr`
- `whisparr`
- `readarr`
- `mylar`
- `lazylibrarian`

Type: string, one of `sonarr`, `radarr`, `lidarr`, `whisparr`, `readarr`, `mylar`, `lazylibrarian`

### AppStatus

How the app is doing since dredgr started: its back-off, its last failure and its schedule. A sync or test that fails puts the app in back-off (60 s, then 5 min, 15 min, 30 min, 1 h, 3 h, 6 h, 12 h and 24 h for failures in a row; none in the first 15 minutes after dredgr starts); a sync or test that works ends it.

- `disabledUntil` (string (date-time) or null, always present): Until when the automatic syncs (after changes, and the schedule) leave the app alone; the syncs they skip are made up for when it ends, or at once when a test of the app passes. A sync or test asked through the API is always sent. Null when the app is not in back-off.
- `failingSince` (string (date-time) or null, always present): The first failure since the app last worked: when it started failing; null while it works.
- `lastCheck` (string (date-time) or null, always present): When a sync or test of the app last came to an outcome (the test of a save that tested it too), passing or failing; null when none has since dredgr started or the app was last changed.
- `lastCheckOk` (boolean or null, always present): Whether that sync or test worked; null with `lastCheck`.
- `lastFailure` (string (date-time) or null, always present): When a sync or test of the app last failed, kept after it works again; null when none has failed since dredgr started.
- `lastFailureReason` (string or null, always present): Why it last failed; null with `lastFailure`.
- `lastSync` (string (date-time) or null, always present): When dredgr last synced the app (or tried to); null when it has not since it started.
- `nextSync` (string (date-time) or null, always present): When the schedule syncs the app next, whole (6 hours after its last sync, or after dredgr started); null while its sync level is `disabled`.

### AppSynced

`sync`: an app was synced (automatically, on its schedule, or through the API).

- `appId` (integer, always present)
- `failure` (string or null, always present): Why it failed, nothing written; null when it worked.
- `report` ([SyncReport](#syncreport) or null, always present): What the sync wrote; null when it failed.

### AppTest

What a test of an app found: whether it answers as the app it is said to be, at a version dredgr syncs (Sonarr 3.0.5 and later, Radarr 3.1.1 and later but 4.0.0 to 4.0.3, Lidarr 1.0.2 and later, any Whisparr or Readarr, Mylar 0.5.9 and later, any LazyLibrarian), takes its API key, and reaches dredgr (the app's own test of an indexer entry at dredgr's test feed, `{dredgrUrl}/0/api`; Mylar and LazyLibrarian have no such test: their provider list is asked for).

- `ok` (boolean, always present): Whether the app works with dredgr.
- `reason` (string or null, always present): Why the app does not work with dredgr, when it does not; null when it does.
- `version` (string or null, always present): The app's version, as it says it; null when it could not be asked or does not say (Mylar).

### AppTested

One app's test, in a test of every app.

- `id` (integer, always present): The app's id.
- `name` (string, always present)
- `ok` (boolean, always present): Whether the app works with dredgr.
- `reason` (string or null, always present): Why the app does not work with dredgr, when it does not; null when it does.
- `version` (string or null, always present): The app's version, as it says it; null when it could not be asked or does not say (Mylar).

### Auth

How the GUI signs in. Anyone may read it; the username only with the API key.

- `csrf` (string or null, always present): For a request signed in with a login: its session's CSRF token; let in as local: the token of this run of dredgr's. Every change (`POST`, `PUT`, `PATCH`, `DELETE`) sends it back in the header `X-Dredgr-Csrf`. Null otherwise (the API key needs none).
- `loginSet` (boolean, always present): Whether a login is set: true under `external` (a reverse proxy signs in), under `forms` once a user is set; false under `none`, and under `forms` with no user yet, when the GUI asks for the API key and then for a login.
- `method` ([Method](#method), always present)
- `passwordSet` (boolean, always present): Whether a password is set, for an authorised request (it is never shown); false otherwise.
- `required` ([Required](#required), always present)
- `signedIn` (boolean, always present): Whether this request is authorised: by the API key, a login's cookie, or as local (`disabledForLocalAddresses`).
- `username` (string or null, always present): The user's username (lower case), for an authorised request; null otherwise, or when no user is set.

### AuthInput

The login as it should be; what is left out (or null) stays as it is.

- `allowedHosts` (array of string or null): The setting `allowedHosts`: host names a local request may name in `Host` under `disabledForLocalAddresses` (also in `PATCH /settings`).
- `currentPassword` (string or null): The password as it is: needed when the request is signed in with a login or let in as local, not with the API key.
- `method` ([Method](#method) or null): `forms` only with a user, set before or in the same request. `basic` is no longer supported.
- `password` (string or null): 1 to 1024 bytes, no other rule. Hashed (PBKDF2-HMAC-SHA512) before it is kept.
- `required` ([Required](#required) or null)
- `trustCgnatIpAddresses` (boolean or null): The setting `trustCgnatIpAddresses`: whether 100.64.0.0/10 counts as local (also in `PATCH /settings`).
- `username` (string or null): 1 to 256 bytes, no control character and no space at either end; kept in lower case. A first user needs a password with it; a new username alone keeps the password.

### BackupSchedule

The schedule of the backups (`backupIntervalDays`, `backupRetentionDays`, `backupFolder` in `GET /settings`) and how its last run went.

- `failure` (string or null, always present): Why the last run failed, null when it worked: a backup that could not be made or written, expired ones that could not be removed, a folder that cannot be read. The health check `backupFailing` reports it.
- `folder` (string, always present): The folder in use.
- `intervalDays` (integer, always present): A backup every this many days; 0: none are made (those in the folder are kept).
- `lastBackup` (string (date-time) or null, always present): When the newest backup in the folder was made, as its name says; null for none (or a folder that cannot be read: `failure` says why).
- `lastRun` (string (date-time) or null, always present): When dredgr last checked whether one was due, or made one on request (it checks once an hour, first at start); null when it has not since it started.
- `nextDue` (string (date-time) or null, always present): When the next backup is due: the newest's time plus the interval (the start's time when the folder holds none); the hourly check makes it within the hour after. Null with the interval 0.
- `retentionDays` (integer, always present): Backups older than this many days are removed, the newest always kept.

### Captcha

A captcha the site's login page shows, waiting for the user's answer.

- `contentType` (string, always present): The image's type as the site sent it (`image/gif`): show `imageData` as a `data:` URL of this type.
- `id` (string, always present): Names this captcha (its page, cookies and image): the answer gives it back, and is taken only while this captcha still waits.
- `imageData` (string, always present): The image as the site sent it, in base64 (standard alphabet, padded).

### CaptchaAnswer

The answer to the captcha an indexer's login page shows.

- `answer` (string, always present): What the image shows, as the user read it.
- `captchaId` (string, always present): The captcha's `id`, as dredgr gave it with the image.

### CaptchaCheck

The captcha waiting for an answer, if any.

- `captcha` ([Captcha](#captcha) or null, always present): The captcha; null when none waits (or, after a fetch, when the login page shows none this time: the next login then sends that page without one).

### Changed

`changed`: these lists changed since the last `changed` (or `ready`); read them again.

- `lists` (array of [List](#list), always present)

### Definition

A definition: a site dredgr can search, and the settings an indexer of it takes. Most are definition files; a native tracker is one dredgr runs from its own code.

- `description` (string, always present)
- `grabLimit` (integer or null, always present): The grab limit offered for an indexer of it; null for none (no definition has one).
- `id` (string, always present): The definition's id: its file's name without `.yml`, or the native tracker's (`avistaz`). An indexer of it names it in `definition`.
- `kind` ([IndexerKind](#indexerkind), always present): `definition` for a definition file, `native` for a native tracker: the `kind` an indexer of it is made with.
- `language` (string, always present): The site's language, as the definition gives it (`en-US`).
- `limitsUnit` ([LimitsUnit](#limitsunit), always present): The window `queryLimit` and `grabLimit` are offered for: `hour` with a query limit, otherwise `day`, as an add that leaves `limitsUnit` out has.
- `links` (array of string, always present): The site's addresses, the first the usual one.
- `name` (string, always present): The site's name.
- `privacy` ([Privacy](#privacy) or null, always present): Who may use the site; null when the definition does not say.
- `queryLimit` (integer or null, always present): The query limit offered for an indexer of it, the site's own where dredgr knows one (PassThePopcorn, BroadcasTheNet, FileList: 150 an hour); null for none. Offered only: an add that leaves `queryLimit` out has no limit.
- `settings` (array of [DefinitionSetting](#definitionsetting), always present): The settings an indexer of it takes, in the definition's order.
- `verification` ([Verification](#verification), always present)

### DefinitionFile

A `.yml` file in the definition folders.

- `file` (string, always present)
- `id` (string, always present): The id it would offer: its file's name without `.yml`.
- `reason` (string or null, always present): For `refused`, the loader's errors with their lines; for `hidden`, the file used instead; for `dropped`, that its source dropped it; null for `offered`.
- `source` (string or null, always present): The source (`definitionsUrl`) it was downloaded from; null for the user's own files (`definitions/custom`, the config file's folders) and those of a source no longer listed.
- `state` ([DefinitionFileState](#definitionfilestate), always present)

### DefinitionFileState

What became of a file in the definition folders.

- `offered`: Read and offered under its id.
- `refused`: dredgr's loader refuses it (`reason` says why): its id is not offered, not from a later folder either.
- `hidden`: A file of the same id in an earlier folder is used instead (`reason` names it); this one is not read.
- `dropped`: The source it was downloaded from holds it no more: not offered, kept only while an indexer uses it (removed at the first refresh after none does).

Type: string, one of `offered`, `refused`, `hidden`, `dropped`

### DefinitionRefresh

The downloaded definitions' refresh: each source the `definitionsUrl` setting lists, in its order (the earlier one wins for an id that several hold).

- `sources` (array of [SourceRefresh](#sourcerefresh), always present): None when the setting is empty: no definitions are downloaded.

### DefinitionSetting

A setting a definition asks for.

- `default` (string or null, always present): The value an indexer that does not set it has, as text (`true` or `false` for a checkbox, values joined by commas for a multi-select); for `info`, the text to show. Null for a select whose definition gives as its default a value that is not one of its options: an indexer must choose one.
- `help` (string or null, always present): What to give, as the tracker's settings explain it; null for a definition's.
- `label` (string or null, always present): What to call it.
- `name` (string, always present): The name an indexer's settings use for it.
- `options` (array of [SettingOption](#settingoption), always present): For a select or a multi-select: the values it takes, in the definition's order.
- `required` (boolean, always present): Whether an indexer is refused without a value for it (a native tracker's credentials; a definition's settings never are).
- `secret` (boolean, always present): Whether its value is a secret: written, and never shown again (for a definition, every type but checkbox, select and multi-select; for a native tracker, passwords and keys).
- `type` (string, always present): The definition's type for it: `text`, `password`, `checkbox`, `select`, `multi-select`, `number` (a decimal number as text); `info` and its variants (`info_cookie`, `info_flaresolverr`, `info_useragent`, `info_category_8000`) are text to show the user and take no value.

### Event

What the indexer was asked.

- `query`: A search with something to search for: a term, an id, a season, an artist.
- `rss`: A search with nothing to search for but categories: the latest releases, as an app's RSS sync asks.
- `grab`: A release's file or magnet link, through its download link.

Type: string, one of `query`, `rss`, `grab`

### EventStats

The entries of one event (`query`, `rss` or `grab`, as the history names them).

- `averageMs` (integer or null, always present): The mean time of those that worked, from the request's arrival to its end, in milliseconds; null when none worked.
- `count` (integer, always present): Every one, whether it worked or not.
- `failed` (integer, always present): Those that failed.
- `p95Ms` (integer or null, always present): The 95th percentile time of those that worked (the smallest time at or above 95% of them), in milliseconds; null when none worked.

### GenericInput

A Generic Torznab or Newznab site's own settings, to make or change an indexer.

- `additionalParameters` (string or null): Text added to every search URL as written (`&extended=1`); left out for none.
- `apiKey` (string or null): The site's API key. Left out or null keeps the key the indexer has (none for a new one); an empty text removes it.
- `apiPath` (string or null): The API's path after the base URL, starting with `/`; `/api` when left out.

### GenericSettings

A Generic Torznab or Newznab site's own settings.

- `additionalParameters` (string or null, always present): Text added to every search URL as written (`&extended=1`), if any.
- `apiKeySet` (boolean, always present): Whether an API key for the site is set (it is never shown).
- `apiPath` (string, always present): The API's path after the base URL (`/api` unless set).

### GlobalProxy

The global proxy: it carries the requests (searches, logins, grabs, caps) of every indexer that no proxy of `/proxies` carries, except to the hosts it bypasses, which are reached straight; so are the calls to the apps and the download of the upstream definitions (`definitionsUrl`).

- `bypass` (array of string, always present): Hosts reached straight, not through it: names or addresses, `*` for any run of characters (`*.example.org`, `192.168.1.*`), letter case aside.
- `bypassLocal` (boolean, always present): Whether local addresses are reached straight too: loopback addresses and names without a dot (`localhost`, `tracker`).
- `host` (string, always present): A name or an IP address (an IPv6 one without brackets).
- `kind` ([ProxyKind](#proxykind), always present)
- `passwordSet` (boolean, always present): Whether a password is set (it is never shown).
- `port` (integer, always present)
- `status` ([ReachStatus](#reachstatus), always present): What dredgr's connections through it have found, as a proxy's (`/proxies`).
- `username` (string, always present): The user name sent to the proxy; empty: none.

### GlobalProxyInput

The global proxy as it should be, every value but the password, which is kept unless given. Not tested before it is saved. None: `DELETE /settings/globalProxy`.

- `bypass` (array of string or null): Hosts reached straight: names or addresses, `*` for any run of characters, no scheme, port or path. Left out: none.
- `bypassLocal` (boolean or null): Whether local addresses (loopback, names without a dot) are reached straight. Left out: true.
- `host` (string, always present): A name or an IP address, without a scheme, port or path.
- `kind` ([ProxyKind](#proxykind), always present)
- `password` (string or null): Left out or null keeps the one set while the user name stays the same (none otherwise); empty: none. SOCKS4 takes none; SOCKS5 takes a user name and a password together.
- `port` (integer, always present)
- `username` (string or null): Left out or empty: none. An HTTP proxy's cannot hold `:`.

### Health

dredgr serves and can save what changes.

- `status` (string, always present): Always `ok` (otherwise the answer is a 503 problem).

### HealthCheck

Which check found the issue.

- `storeStopped`: dredgr's store has stopped: nothing that changes is saved (indexers, sessions).
- `indexerDefinitionUnusable`: Indexers whose definition file is missing or refused by dredgr's loader: they cannot search at all.
- `noIndexersEnabled`: Every indexer is switched off (`enable` false): searches find nothing.
- `indexersFailingLong`: Indexers failing for 6 hours or more: their last request to the site failed, and none has worked since. Indexers switched off are left out (their back-off is kept, and still holds when they are switched on again).
- `indexersFailing`: Indexers failing: their last request to the site failed, and none has worked since. While one is in back-off, its searches are answered at once with the back-off notice the apps understand; its `status` says why it failed.
- `proxiesFailing`: Proxies failing: the last connection dredgr made through each failed at the proxy (no connection to it, no answer in time, credentials refused, an answer that is not its protocol), and none has worked through it since. The global proxy is named too. A site a working proxy cannot reach is that indexer's failure, not the proxy's. Seen on the connections the indexers and apps make anyway, never tested for the check; nothing is known of a proxy after a start until dredgr uses it. A FlareSolverr: its last call or test found it failing (not asked, no answer in its own time, an answer that is not FlareSolverr's, or an error to its test), and it has not answered as FlareSolverr since; a challenge it answered it cannot pass is that indexer's failure.
- `indexersVipExpired`: Indexers whose VIP (`vipExpiration`) has expired: the day it expires is today or before, in dredgr's host's zone. Searches may find less, or the site may limit the account. Indexers switched off are left out.
- `indexersVipExpiring`: Indexers whose VIP expires within a week: the day it expires is one of the next 7.
- `indexersLeavingRowsOut`: Indexers whose last search that worked left out rows of the site's answer that could not be read (a field that is not optional found nothing, a value that cannot be read), answering the rest; a page none of whose rows can be read fails the search instead. Often the definition (for a native tracker, dredgr's reader of the site's answer) no longer fits part of the site; dredgr's log names the row and why. Cleared by a search that reads every row; not kept across starts.
- `appsFailingLong`: Apps failing for 6 hours or more: their last sync or test failed, and none has worked since.
- `appsFailing`: Apps failing: their last sync or test failed, and none has worked since (each app that syncs is tested once at start). While one is in back-off, the automatic syncs leave it alone; its `status` says why it failed.
- `indexersNotSynced`: Indexers switched on that no app is sent: while an app syncs, every app that syncs leaves them out by its tags or sync categories (`/sync/targets`), so the apps never search them. Indexers whose categories cannot be known without asking the site are left out.
- `webhooksFailing`: Webhooks failing: the last sending of an event or test to each failed (no connection, no answer in time, an answer other than 2xx), and none has worked since; the events that failed are not sent again. An error when every webhook that wants events is failing. Not kept across starts.
- `backupFailing`: The last scheduled backup failed: it could not be made or written to the folder in use, or expired ones could not be removed; the message says why. dredgr tries again within the hour; cleared once a check or a backup made on request (`POST /backups`) works. Not kept across starts.
- `restartPending`: Settings saved that wait for a restart: the address dredgr listens on or the URL base differs from the one in use (`listen` and `listenInUse`, `urlBase` and `urlBaseInUse` of `/settings`).
- `definitionsRefused`: Files in the definition folders that dredgr's loader refuses: not offered (`/definition-files` says why). A warning when the custom folder (the user's own files) holds one, a notice when only downloaded ones or ones in a folder the config lists are refused.

Type: string, one of `storeStopped`, `indexerDefinitionUnusable`, `noIndexersEnabled`, `indexersFailingLong`, `indexersFailing`, `proxiesFailing`, `indexersVipExpired`, `indexersVipExpiring`, `indexersLeavingRowsOut`, `appsFailingLong`, `appsFailing`, `indexersNotSynced`, `webhooksFailing`, `backupFailing`, `restartPending`, `definitionsRefused`

### HealthIssue

Something that keeps dredgr, an indexer or a definition from working.

- `apps` (array of integer, always present): The apps it concerns, by id; empty when it concerns none.
- `check` ([HealthCheck](#healthcheck), always present)
- `definitions` (array of string, always present): The definitions it concerns, by id; empty when it concerns none.
- `indexers` (array of integer, always present): The indexers it concerns, by id; empty when it concerns none.
- `level` ([HealthLevel](#healthlevel), always present)
- `message` (string, always present): What is wrong, in a sentence that names what it concerns.
- `proxies` (array of integer, always present): The proxies it concerns, by id (`/proxies`; the global proxy has none); empty when it concerns none.
- `webhooks` (array of integer, always present): The webhooks it concerns, by id (`/webhooks`); empty when it concerns none.

### HealthLevel

How much the issue matters.

- `notice`: Worth knowing; nothing a user relies on is affected.
- `warning`: Something works less well than it should.
- `error`: Something does not work.

Type: string, one of `notice`, `warning`, `error`

### History

A page of the history, newest first.

- `entries` (array of [HistoryEntry](#historyentry), always present)
- `next` (integer or null, always present): The `before` that asks for the next (older) page; null when no older entry matches.
- `prev` (integer or null, always present): The `after` that asks for the page before (newer); null when no newer entry matches (a page asked without `before` or `after` is the newest).
- `total` (integer, always present): The entries that match the filters, on every page.

### HistoryAnswer

The site's last answer to a query that found nothing.

- `bytes` (integer, always present): The body's size in bytes, after content decoding.
- `contentType` (string, always present): Its `Content-Type`; empty when it sent none.
- `excerpt` (string, always present): The body's first 1024 bytes as text (bytes that are not UTF-8 replaced by U+FFFD), the indexer's secrets left out.
- `status` (integer, always present)

### HistoryEntry

One query or grab: each that counts against the indexer's query or grab limit is here (every search of every kind, RSS, paging, a failed one too; every grab of a file or a magnet link), none refused before the site was due (limit, back-off, switched off), no caps request and no test.

- `answer` ([HistoryAnswer](#historyanswer) or null, always present): A query that found nothing: the site's last answer, to tell a true "nothing found" from a page that was not a results page (a login form, a changed layout); null otherwise, and when the site was not asked.
- `at` (string (date-time), always present): When it ended.
- `elapsedMs` (integer, always present): From the request's arrival to its end, in milliseconds.
- `error` (string or null, always present): Why it failed, the indexer's secrets left out; null when it worked.
- `event` ([Event](#event), always present)
- `id` (integer, always present): Grows with every entry: newer entries have larger ids.
- `indexerId` (integer, always present)
- `query` (string, always present): A query's parameters as an app's feed request names them (`t=tvsearch&q=...&cat=5000&season=1&ep=2`, values form-encoded: a space is `+`); a grab's release title, as the app gave it in the link (empty when it gave none).
- `results` (integer or null, always present): The releases a query found (all of them, before the app's paging); null for a grab or a failure.
- `route` ([Route](#route), always present)
- `source` (string, always present): Who asked: the product name of the request's `User-Agent` (`Sonarr`, `Radarr`); empty when it sent none.
- `status` (integer or null, always present): The site's HTTP status in the answer that failed it, when one did; null otherwise.
- `successful` (boolean, always present): Whether it worked: the site's answer read (releases or none), the file or link handed out.
- `upstream` ([Upstream](#upstream), always present)

### ImportNote

One line of the import's report.

- `outcome` ([ImportOutcome](#importoutcome), always present)
- `subject` (string, always present): What it is about (`indexer 7 (FileList)`, `app 3 (Lidarr)`, `setting listen`).
- `why` (string, always present)

### ImportOutcome

What became of something in the backup.

- `notImported`: Not taken into dredgr.
- `changed`: Taken, with a difference the user should know of.

Type: string, one of `notImported`, `changed`

### ImportReport

What an import brought into dredgr, and what it did not.

- `apiKey` (boolean, always present): Whether Prowlarr's API key was stored. dredgr takes it at its next start, unless the config file sets `api_key`: until then the key in use stays.
- `appEntries` (integer, always present): How many indexer entries Prowlarr made in the apps dredgr now holds as its own (each app's next sync adopts them rather than adding the indexers again).
- `apps` (integer, always present): How many apps were imported.
- `indexers` (integer, always present): How many indexers were imported (`/indexers` lists them, with Prowlarr's ids).
- `notes` (array of [ImportNote](#importnote), always present): What was not imported, or imported with a difference, and why.
- `proxies` (integer, always present): How many proxies and FlareSolverrs were imported (`/proxies` lists them, with Prowlarr's ids).
- `sessions` (integer, always present): How many login sessions Prowlarr held were taken (its definition indexers' that it did not count expired): those indexers search without a new login until the site ends the session.
- `settings` (array of [ImportedSetting](#importedsetting), always present): The settings the backup set, as stored (the global proxy's password shown as `********`).
- `syncProfiles` (integer, always present): How many sync profiles were imported (Prowlarr's profile 1 replaced dredgr's default).
- `tags` (integer, always present): How many tags were imported.
- `uses` (integer, always present): How many queries and grabs of the last day count against the indexers' limits.
- `webhooks` (integer, always present): How many of Prowlarr's Webhook notifications were imported (`/webhooks` lists them, with Prowlarr's ids): they are sent dredgr's health events.

### ImportedSetting

A setting the import stored.

- `inUse` (boolean, always present): Whether dredgr uses the value now: false for the address and the URL base (from the next start) and for a setting the config file sets (the file's wins).
- `name` (string, always present): The setting's name, as `GET /settings` gives it.
- `value` (string, always present)

### Indexer

An indexer: a site dredgr searches, with its settings. Its feed is `/{id}/api`.

- `baseUrl` (string, always present): The site's address the indexer uses.
- `definition` (string or null, always present): For `definition`: the definition's id (its file's name without `.yml`); for `native`: the tracker's id (`avistaz`); otherwise null.
- `definitionFile` (string or null, always present): For `definition`: the definition's file; otherwise null.
- `enable` (boolean, always present): Whether the indexer is used. A disabled one is not added to the apps, and the entries they hold for it are kept with their searches switched off.
- `generic` ([GenericSettings](#genericsettings) or null, always present): For `torznab` and `newznab`: the site's own settings; otherwise null.
- `grabLimit` (integer or null, always present): At most this many grabs in the last `limitsUnit`, answered alike past it. Null: no limit.
- `id` (integer, always present): The indexer's id, as in its feed's URL.
- `kind` ([IndexerKind](#indexerkind), always present)
- `limitsUnit` ([LimitsUnit](#limitsunit), always present): The window both limits count back over from now.
- `name` (string, always present)
- `priority` (integer, always present): The priority the apps are given for it, to choose between equal releases: 1 (the first choice) to 50.
- `queryLimit` (integer or null, always present): At most this many queries (searches of every kind, RSS and paging, failed ones too; not caps) in the last `limitsUnit`; past it every feed request is answered 429 with a `Retry-After`, without asking the site. Null: no limit.
- `redirect` (boolean, always present): Whether a grab sends the app straight to the site's own link (301) instead of fetching the file through dredgr; the site is not asked, the grab still counts against `grabLimit`. Always true for `newznab`. Kept but without effect where `supportsRedirect` is false.
- `requestTimeoutSeconds` (integer or null, always present): A fixed limit on each request to the site, in seconds, instead of the one learned from its answers; null when not set.
- `settings` (array of [IndexerSetting](#indexersetting), always present): For `definition` and `native`: the settings set, in the order they are applied; settings not listed have the definition's default. Empty for the other kinds.
- `source` ([IndexerSource](#indexersource), always present)
- `status` ([IndexerStatus](#indexerstatus), always present)
- `supportsRedirect` (boolean, always present): Whether the indexer's kind honours `redirect`: true for `torznab` and `newznab`, false for `definition` (its grabs go through dredgr).
- `syncProfileId` (integer, always present): The sync profile that says which of the apps' searches it serves (`/syncprofiles`).
- `tags` (array of integer, always present): The tags it holds, by id, ascending (`/tags`).
- `torrent` ([TorrentOptions](#torrentoptions) or null, always present): For torrent indexers (`definition`, `torznab`): what the apps are told about its releases; null for `newznab`.
- `vipExpiration` (string or null, always present): The day the user's VIP (or other paid) standing at the site expires, `YYYY-MM-DD` in dredgr's host's zone; null when not set. `/health/checks` warns in the 7 days before (`indexersVipExpiring`) and reports it expired from that day on (`indexersVipExpired`); searches are not changed by it.

### IndexerChanged

What a bulk change did to one indexer.

- `id` (integer, always present): The indexer's id, as the request named it.
- `indexer` ([Indexer](#indexer) or null, always present): The indexer as `GET /indexers/{id}` shows it after the change (as it was when it already was as asked); null when it was not changed.
- `problem` ([Problem](#problem) or null, always present): Why it was not changed, as `PATCH /indexers/{id}` would have answered: 400 its test failed or a value is not one it takes, 404 no indexer has the id, 409 the config file lists it or other requests changed it meanwhile, 500 the store refused. Null when it was changed (or already as asked).

### IndexerDeleted

Whether one of several indexers was deleted.

- `id` (integer, always present): The indexer's id, as the request named it.
- `problem` ([Problem](#problem) or null, always present): Why it was not deleted (404: no indexer has the id; 409: the config file lists it); null when it was.

### IndexerIds

Several indexers named by their ids (`POST /indexers/test`, `DELETE /indexers`).

- `ids` (array of integer, always present): The indexers, each once, at least one.

### IndexerInput

An indexer as it should be: a new one, or every value of one to change (what is left out takes its default), except secrets, which are written and never shown: a secret setting left out or sent as null, and an API key left out, keep the value the indexer has.

- `baseUrl` (string or null): The site's address (`http://` or `https://`, no user name, query or fragment). For `definition` and `native`, left out for the definition's first link; required for the others.
- `definition` (string or null): For `definition` and `native`: the id `/definitions` lists (of that kind). Null otherwise.
- `enable` (boolean or null): Whether the indexer is used; left out: true.
- `generic` ([GenericInput](#genericinput) or null): For `torznab` and `newznab`: the site's own settings (left out: `/api`, no key, no additional parameters). Null for `definition`.
- `grabLimit` (integer or null): At most this many grabs in the last `limitsUnit` (1 to 2147483647); left out: no limit.
- `kind` ([IndexerKind](#indexerkind), always present): How dredgr searches the site; an indexer's kind cannot change.
- `limitsUnit` ([LimitsUnit](#limitsunit) or null): The window both limits count back over; left out: `day`.
- `name` (string, always present): What to call it; no other indexer may have the same name (letter case aside).
- `priority` (integer or null): The priority the apps are given for it, 1 (the first choice) to 50; left out: 25.
- `queryLimit` (integer or null): At most this many queries in the last `limitsUnit` (1 to 2147483647); left out: no limit.
- `redirect` (boolean or null): Whether a grab sends the app straight to the site's link; left out: true for `newznab` (which cannot have it false), false for the rest. Kept but without effect for `definition`.
- `requestTimeoutSeconds` (integer or null): A fixed limit on each request to the site, in seconds (1 to 86400), instead of the one learned from its answers; left out for none.
- `settings` (array of [SettingInput](#settinginput) or null): For `definition` and `native`: the settings to set, each named once; settings left out have the definition's default, but secrets left out keep their value; a native tracker's required settings must have a value that is not only spaces. Null or empty for the other kinds.
- `syncProfileId` (integer or null): The sync profile that says which of the apps' searches it serves (`/syncprofiles`); left out for the default profile (1).
- `tags` (array of integer or null): The tags it holds, by id (`/tags`); each must exist. Left out for none.
- `torrent` ([TorrentOptionsInput](#torrentoptionsinput) or null): For torrent indexers (`definition`, `torznab`): what the apps are told about its releases; left out for none set. Null or left out for `newznab`.
- `vipExpiration` (string or null): The day the user's VIP standing at the site expires, `YYYY-MM-DD`; left out or empty: none.

### IndexerKind

How dredgr searches the site.

- `definition`: Through a definition (a Cardigann YAML file).
- `torznab`: The site answers the Torznab API itself (Generic Torznab).
- `newznab`: The site answers the Newznab API itself (Generic Newznab, nzb files).
- `native`: A tracker dredgr runs from its own code (AvistaZ, PassThePopcorn and the others `/definitions` lists of this kind), verified against Prowlarr only.

Type: string, one of `definition`, `torznab`, `newznab`, `native`

### IndexerPatch

Some of an indexer's values to change, as a JSON merge patch (RFC 7396) of the indexer as `IndexerInput` gives it: a property left out keeps its value; null sets it as `PUT` leaving it out does (its default; a secret keeps its value); `generic` and `torrent` are merged property by property the same way. `settings` names only the settings that change, each once (a null value keeps it); the others keep their values.

- `baseUrl` (string or null): The site's address (`http://` or `https://`, no user name, query or fragment). For `definition` and `native`, left out for the definition's first link; required for the others.
- `definition` (string or null): For `definition` and `native`: the id `/definitions` lists (of that kind). Null otherwise.
- `enable` (boolean or null): Whether the indexer is used; left out: true.
- `generic` ([GenericInput](#genericinput) or null): For `torznab` and `newznab`: the site's own settings (left out: `/api`, no key, no additional parameters). Null for `definition`.
- `grabLimit` (integer or null): At most this many grabs in the last `limitsUnit` (1 to 2147483647); left out: no limit.
- `kind` ([IndexerKind](#indexerkind)): How dredgr searches the site; an indexer's kind cannot change.
- `limitsUnit` ([LimitsUnit](#limitsunit) or null): The window both limits count back over; left out: `day`.
- `name` (string): What to call it; no other indexer may have the same name (letter case aside).
- `priority` (integer or null): The priority the apps are given for it, 1 (the first choice) to 50; left out: 25.
- `queryLimit` (integer or null): At most this many queries in the last `limitsUnit` (1 to 2147483647); left out: no limit.
- `redirect` (boolean or null): Whether a grab sends the app straight to the site's link; left out: true for `newznab` (which cannot have it false), false for the rest. Kept but without effect for `definition`.
- `requestTimeoutSeconds` (integer or null): A fixed limit on each request to the site, in seconds (1 to 86400), instead of the one learned from its answers; left out for none.
- `settings` (array of [SettingInput](#settinginput) or null): For `definition` and `native`: the settings to set, each named once; settings left out have the definition's default, but secrets left out keep their value; a native tracker's required settings must have a value that is not only spaces. Null or empty for the other kinds.
- `syncProfileId` (integer or null): The sync profile that says which of the apps' searches it serves (`/syncprofiles`); left out for the default profile (1).
- `tags` (array of integer or null): The tags it holds, by id (`/tags`); each must exist. Left out for none.
- `torrent` ([TorrentOptionsInput](#torrentoptionsinput) or null): For torrent indexers (`definition`, `torznab`): what the apps are told about its releases; left out for none set. Null or left out for `newznab`.
- `vipExpiration` (string or null): The day the user's VIP standing at the site expires, `YYYY-MM-DD`; left out or empty: none.

### IndexerSetting

One setting of an indexer, as configured.

- `name` (string, always present): The setting's name.
- `secret` (boolean, always present): Whether the value is a secret (for a definition, every setting but a checkbox's or a select's, and every setting when the definition cannot be read; for a native tracker, its passwords and keys).
- `set` (boolean, always present): Whether it has a value that is not empty.
- `value` (string or null, always present): Its value as text; null when it is a secret, which is never shown.

### IndexerSource

Where the indexer was made, which decides where it is changed.

- `file`: Listed in the config file: changed there (the file is written to dredgr's store at each start, and wins for the indexers it lists).
- `api`: Added through this API.

Type: string, one of `file`, `api`

### IndexerStats

One indexer's entries, summed.

- `grabs` ([EventStats](#eventstats), always present)
- `indexerId` (integer, always present)
- `name` (string, always present): The indexer's name now.
- `queries` ([EventStats](#eventstats), always present)
- `rss` ([EventStats](#eventstats), always present)
- `sources` (array of [SourceStats](#sourcestats), always present): The same, by app, by name.

### IndexerStatus

How the indexer is doing: its back-off, its last failure and its last success.

- `captchaWaiting` (boolean, always present): Whether the site's login showed a captcha that waits for a person's answer (`GET /indexers/{id}/captcha` shows it): kept by the last login that met one (a search, a test, a grab, a fetch), false once answered. dredgr cannot log in until then. Always false for an indexer whose login shows no captcha.
- `disabledUntil` (string (date-time) or null, always present): Until when dredgr leaves the site alone after a failure (searches and caps are answered at once with the back-off notice the apps understand); null when it is not in back-off.
- `failingSince` (string (date-time) or null, always present): The first failure since the site last answered: when it started failing; null while it answers.
- `lastFailure` (string (date-time) or null, always present): When the site (or the definition) last failed, kept after it answers again; null when it has not failed since dredgr started.
- `lastFailureReason` (string or null, always present): Why it last failed, its secrets redacted; null with `lastFailure`.
- `lastSuccess` (string (date-time) or null, always present): When the site last answered (a search, an RSS query, its caps, a grab or a test): null when it has not since dredgr started (not kept across starts, unlike the failure; `GET /api/v1/indexerstatus`, in Prowlarr's shape, has none).

### IndexerTest

What a test of an indexer found: whether the site answered a search as the apps' RSS check asks it (`t=search` without terms) with releases.

- `captcha` ([Captcha](#captcha) or null, always present): The captcha the site's login showed, when the test met one: answer it with `POST /indexers/{id}/captcha/answer`. Null when none waits.
- `disabledUntil` (string (date-time) or null, always present): Until when dredgr leaves the site alone after the test (searches are answered with a back-off notice meanwhile); null when it is not in back-off. A test that works ends a back-off; one that fails starts one.
- `ok` (boolean, always present): Whether the indexer works: the site answered with at least one release.
- `reason` (string or null, always present): Why the indexer does not work, when it does not; null when it does.
- `releases` (integer, always present): How many releases the site's answer held.

### IndexerTested

What the test of one of several indexers found.

- `id` (integer, always present): The indexer's id, as the request named it.
- `problem` ([Problem](#problem) or null, always present): Why it was not tested (404: no indexer has the id); null when it was.
- `test` ([IndexerTest](#indexertest) or null, always present): What its test found, as `POST /indexers/{id}/test` answers; null when it was not tested.

### IndexersChange

One change for several indexers (`PATCH /indexers`): each value given is set on every indexer named, the others kept as each indexer has them.

- `enable` (boolean or null): Enable (true) or disable (false) them; left out: each keeps its own.
- `ids` (array of integer, always present): The indexers to change, each once, at least one.
- `priority` (integer or null): Their priority, 1 (the apps' first choice) to 50; left out: each keeps its own.
- `tagsAdded` (array of integer or null): Tags to add to each (ids `/tags` lists); the indexers' other tags are kept.
- `tagsRemoved` (array of integer or null): Tags to take off each; the indexers' other tags are kept.

### Level

How much dredgr logs: each level adds to the one before.

- `error`: Only what failed that the user must act on (the store, a start).
- `warn`: Also what failed that dredgr goes on from: a search, a grab, a sync, a definition.
- `info`: Also what changed: the start, the changes through the API, the apps' syncs.
- `debug`: Also every request served and every query and grab, with times.

Type: string, one of `error`, `warn`, `info`, `debug`

### LimitsUnit

The window an indexer's query and grab limits count back over from now (rolling, not the calendar hour or day).

- `hour`
- `day`

Type: string, one of `hour`, `day`

### List

A list of the API's that changed: read it again.

- `indexers`: `GET /indexers`: one was made, changed or removed, or its status changed (a failure, a back-off, a site answering again).
- `apps`: `GET /apps`: one was made, changed or removed, synced or tested.
- `syncProfiles`: `GET /syncprofiles`.
- `proxies`: `GET /proxies`.
- `tags`: `GET /tags`.
- `webhooks`: `GET /webhooks`: one was made, changed or removed, or sent an event.
- `settings`: `GET /settings`.
- `health`: `GET /health/checks`: what the checks find may have changed (looked at again every 15 s while a stream watches, as some issues come with time alone).
- `history`: `GET /history` and `GET /stats`: a query or a grab was recorded.
- `backups`: `GET /backups` and `GET /backups/schedule`: a backup was made or removed, or the schedule's hourly check ran.

Type: string, one of `indexers`, `apps`, `syncProfiles`, `proxies`, `tags`, `webhooks`, `settings`, `health`, `history`, `backups`

### ListAge

How long ago a list last changed.

- `list` ([List](#list), always present)
- `ms` (integer, always present): Milliseconds.

### LogEntry

One entry of the log, as written to its file and to stdout.

- `at` (string (date-time), always present): When it was written: RFC 3339 in UTC to the millisecond (`2026-11-18T12:34:56.789Z`), as in the file.
- `level` ([Level](#level), always present)
- `message` (string, always present): The message; a message of several lines has them separated by `\n`.

### LoginInput

A login (method `forms`).

- `password` (string, always present)
- `rememberMe` (boolean or null): Keep the cookie for 7 days (sliding with use) instead of the browser's session.
- `username` (string, always present): Any letter case.

### Logs

A page of the log, newest first.

- `entries` (array of [LogEntry](#logentry), always present)
- `next` (string or null, always present): The `before` that asks for the next (older) page; null when no older entry is left.

### Method

How the GUI signs in. The API key opens every route whichever is set.

- `none`: No login: the GUI asks for the API key (its key gate).
- `forms`: A login page: the username and password set with `PUT /auth`.
- `external`: A reverse proxy in front of dredgr signs users in; the GUI asks for the API key.

Type: string, one of `none`, `forms`, `external`

### Preset

A Generic Newznab or Torznab site dredgr knows by name: where an indexer of it starts. Make one with `kind`, `baseUrl`, `generic.apiPath` and `generic.additionalParameters` as given here and the site's API key; nothing of the preset is kept with it.

- `additionalParameters` (string or null, always present): The additional parameters an indexer of it starts with (appended to every request's query); null: none.
- `apiKeyRequired` (boolean, always present): Whether an indexer of it is refused without an API key.
- `apiPath` (string, always present): The API's path after the base URL.
- `baseUrl` (string, always present)
- `categories` (array of integer, always present): The standard categories the site is known for (each parent before its subcategories), to show before it is added; an indexer of it has the site's own.
- `description` (string, always present)
- `id` (string, always present): dredgr's id for it: its name in lower case, other characters as `-`.
- `kind` ([IndexerKind](#indexerkind), always present)
- `language` (string, always present): The site's language (`en-US`).
- `name` (string, always present)
- `privacy` ([Privacy](#privacy), always present): Who may use the site: an account is needed for every preset.

### Privacy

Who may use the site, as the definition says.

- `public`
- `semiPrivate`
- `private`

Type: string, one of `public`, `semiPrivate`, `private`

### Problem

An error, as RFC 9457 problem details (`application/problem+json`).

- `detail` (string, always present): What went wrong in this case.
- `reason` (string or null, always present): For `test-failed` and `captcha`: why the test failed, in the words of the site, app, proxy or webhook (secrets redacted), without dredgr's advice around it; null otherwise.
- `retryAfter` (integer or null, always present): For `too-many-logins`: the seconds to wait, as the header `Retry-After` says; null otherwise.
- `status` (integer, always present): The HTTP status code of the answer.
- `title` (string, always present): A short summary of the kind of problem (for `about:blank`, the status's reason phrase).
- `type` (string, always present): A URI naming the kind of problem: `about:blank` when the HTTP status says it all, else one of dredgr's problem types (`x-problemTypes`): `https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-` and the type's name. A client tells the kinds apart by this, never by the words.

#### Problem: test-failed

`type` `https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-test-failed`, `title` "The test failed". Status 400. An indexer, app, proxy or webhook that is tested before it is saved (or changed, alone or in a bulk change) was not saved because its test failed; `reason` says why, in the words of what was tested. The values may all be right (a site down for a while): the same request with `?forceSave=true` saves it untested.

#### Problem: captcha

`type` `https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-captcha`, `title` "The site's login asks for a captcha". Status 400. An indexer was not saved because its test met a captcha at the site's login, which only a person can answer; `reason` is the test's failure. Save it with `?forceSave=true`, then fetch the captcha (`POST /indexers/{id}/captcha`) and answer it (`POST /indexers/{id}/captcha/answer`); `captchaWaiting` in its status says one waits.

#### Problem: login-failed

`type` `https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-login-failed`, `title` "The username or password is wrong". Status 401. `POST /auth/login` was sent a username or password that is not the user's; which one is never said. Nothing else changed.

#### Problem: csrf

`type` `https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-csrf`, `title` "The change lacks the session's CSRF token". Status 403. A `POST`, `PUT`, `PATCH` or `DELETE` signed in with the login's cookie (not the API key) lacked the header `X-Dredgr-Csrf` with the session's `csrf` (`GET /auth` gives it), or its `Origin` was another site's. Nothing was changed. The API key needs neither.

#### Problem: too-many-logins

`type` `https://github.com/OpusNano/dredgr/blob/main/docs/user/api.md#problem-too-many-logins`, `title` "Too many failed logins". Status 429. Too many logins (or `currentPassword`s) from this client failed: 3 cost nothing, each further one makes it wait 2^(n-3) seconds, at most 5 minutes. The login was not checked. `retryAfter` and the header `Retry-After` give the seconds to wait. A good login clears the count; 15 minutes without a failure forget it. The client is the address (an IPv6 one by its /64), or the one a reverse proxy on dredgr's machine names last in `X-Forwarded-For` (else `Forwarded`).

### Proxy

A proxy that carries indexers' requests to their sites (searches, logins, grabs, caps), or a FlareSolverr that gets them past the sites' bot checks.

- `host` (string or null, always present): A proxy's host: a name or an IP address (an IPv6 one without brackets); null for a FlareSolverr.
- `id` (integer, always present): The proxy's id, given by dredgr (or the config file) and never given again: when several proxies (FlareSolverrs too) share tags with an indexer, the one of lowest id carries it.
- `indexerIds` (array of integer, always present): The indexers it carries now, by id: those it binds that no other of its kind (proxy or FlareSolverr) of lower id binds. An indexer can have one of each.
- `kind` ([ProxyOrSolverKind](#proxyorsolverkind), always present)
- `name` (string, always present)
- `namedIndexerIds` (array of integer, always present): The indexers the config file names for it (the file's indexers hold no tags); empty for the API's proxies.
- `passwordSet` (boolean, always present): Whether a password is set (it is never shown).
- `port` (integer or null, always present): A proxy's port; null for a FlareSolverr.
- `source` ([ProxySource](#proxysource), always present)
- `status` ([ReachStatus](#reachstatus), always present)
- `tags` (array of integer, always present): The tags it holds, by id (`/tags`): it carries the indexers sharing one of them.
- `timeoutSeconds` (integer or null, always present): How long a FlareSolverr may take to solve a challenge, in seconds; null for a proxy.
- `url` (string or null, always present): A FlareSolverr's base URL (its API's `v1` is under it); null for a proxy.
- `username` (string, always present): The user name sent to the proxy; empty: none (always, for a FlareSolverr).

### ProxyInput

A proxy or FlareSolverr as it should be: a new one, or every value of one to change, except the password, which is kept unless given.

- `host` (string or null): A proxy's: a name or an IP address, without a scheme, port or path. A FlareSolverr takes none.
- `kind` ([ProxyOrSolverKind](#proxyorsolverkind), always present)
- `name` (string, always present): What to call it; no other proxy may have the same name (letter case aside).
- `password` (string or null): Left out or null keeps the one the proxy has while its user name stays the same (none for a new proxy or another user name); empty: none. SOCKS4 takes none; SOCKS5 takes a user name and a password together.
- `port` (integer or null): A proxy's: its port. A FlareSolverr takes none.
- `tags` (array of integer or null): Tag ids (`/tags`); each must exist. Left out for none: a proxy without tags carries nothing.
- `timeoutSeconds` (integer or null): A FlareSolverr's: how long it may take to solve a challenge, 1 to 600 seconds; left out: 60. A proxy takes none.
- `url` (string or null): A FlareSolverr's: its base URL, `http://` or `https://` (`http://localhost:8191/`). A proxy takes none.
- `username` (string or null): Left out or empty: none. An HTTP proxy's cannot hold `:`.

### ProxyKind

The protocol the proxy speaks.

- `http`: An HTTP proxy: plain sites' requests in absolute form, HTTPS sites through `CONNECT`.
- `socks4`: SOCKS4: dredgr resolves the site's name (IPv4 only).
- `socks5`: SOCKS5: the proxy resolves the site's name.

Type: string, one of `http`, `socks4`, `socks5`

### ProxyOrSolverKind

What the proxy is: a proxy of one of three protocols, or a FlareSolverr.

- `http`: An HTTP proxy: plain sites' requests in absolute form, HTTPS sites through `CONNECT`.
- `socks4`: SOCKS4: dredgr resolves the site's name (IPv4 only).
- `socks5`: SOCKS5: the proxy resolves the site's name.
- `flaresolverr`: A FlareSolverr: the indexers it carries reach their sites without a proxy of their own (the global proxy's way); a request a site's bot check (Cloudflare's, DDoS-Guard's) stops is solved by it and sent again with its user agent and cookies.

Type: string, one of `http`, `socks4`, `socks5`, `flaresolverr`

### ProxySiteTest

One site tried through a proxy.

- `detail` (string, always present): What was done, or why it failed: a tunnel to the site opened through the proxy (and TLS spoken with the site through it, for HTTPS), without a request; or, for a plain site through an HTTP proxy, which has no tunnel, the status of the proxy's answer to `HEAD` of the indexer's address.
- `indexerIds` (array of integer, always present): The enabled indexers on this site that the proxy carries, by id.
- `ok` (boolean, always present): Whether the site was reached through the proxy.
- `site` (string, always present): The site: scheme, host and port, as `https://tracker.example:443`.

### ProxySource

Where the proxy was made, which decides where it is changed.

- `file`: Listed in the config file: changed there (written to dredgr's store at each start).
- `api`: Added through this API.

Type: string, one of `file`, `api`

### ProxyTest

What a test of a proxy found.

- `ok` (boolean, always present): Whether the proxy works: each site it carries was reached through it, or, when it carries none, the proxy itself; a FlareSolverr: it answered `sessions.list` with its status ok.
- `reason` (string or null, always present): Why it does not work, when it does not (the first site that failed, or the proxy); null when it works.
- `sites` (array of [ProxySiteTest](#proxysitetest), always present): The sites tried through it, each once: those of the enabled indexers it carries. Empty when it carries none: then only the proxy itself was tried (a connection to it, and SOCKS5's greeting with the credentials). Always empty for a FlareSolverr, whose test opens no page: only its API is asked.

### ReachStatus

What dredgr has seen of a proxy, FlareSolverr or webhook since it started (or since it was changed: a changed one starts unseen): from every connection through a proxy, every call to a FlareSolverr, every sending to a webhook, and their tests. A proxy fails when dredgr cannot get its way to the site through it (no connection, no answer in time, its credentials refused, an answer that is not its protocol); a site it refuses is the site's failure. Kept in memory only.

- `failingSince` (string (date-time) or null, always present): The first failure since it last worked; null while it works (or nothing was seen).
- `lastCheck` (string (date-time) or null, always present): When it was last seen working or failing; null when it has not been used or tested.
- `lastCheckOk` (boolean or null, always present): Whether it worked then; null with `lastCheck`.
- `lastFailure` (string (date-time) or null, always present): When it last failed, kept after it works again; null when it has not failed.
- `lastFailureReason` (string or null, always present): Why it last failed; null with `lastFailure`.

### Ready

`ready`: the stream is there. Changes before it were not announced on it: a client reads again each list it read longer ago than `ages` says the list changed; `missed`: every one.

- `ages` (array of [ListAge](#listage), always present): Each list, with how long ago it last changed (or dredgr started, when it has not since).
- `missed` (boolean, always present): True when the stream fell behind and events were dropped (not on the first `ready`).

### RefreshOutcome

What the last ask of a definitions source since dredgr started did.

- `installed`: A new archive was downloaded and mirrored into the folder.
- `unchanged`: The source answered that nothing changed since the last download.
- `failed`: The source could not be asked or answered otherwise (`error` says why); the folder stays as it was.

Type: string, one of `installed`, `unchanged`, `failed`

### Required

When the login is asked for.

- `enabled`: Always.
- `disabledForLocalAddresses`: Not from a local address (loopback and private ranges; 100.64.0.0/10 only with `trustCgnatIpAddresses`) when `Host` is an IP address, `localhost` or one of `allowedHosts`, and no proxy header is sent.

Type: string, one of `enabled`, `disabledForLocalAddresses`

### RestoreReport

What a staged restore brings; dredgr starts again with it once this answer is sent.

- `apps` (integer, always present): Its apps.
- `configFile` ([RestoredConfigFile](#restoredconfigfile), always present)
- `customDefinitions` (integer, always present): Custom definitions restored (those in the data directory now are replaced).
- `indexers` (integer, always present): The restored store's indexers, with the config file's written to it as at every start (the backup's file indexers the file no longer lists gone).
- `linkKey` (boolean, always present): Whether the backup brought the download-link key: links the apps hold from before keep working.
- `listen` (string, always present): The address and port it listens on then, by the same rule.
- `made` (string, always present): When the backup was made, as it says.
- `madeBy` (string, always present): The version of dredgr that made it.
- `proxies` (integer, always present): Its proxies and FlareSolverrs, the config file's as at every start.
- `tags` (integer, always present): Its tags.
- `upstreamDefinitions` (integer, always present): Downloaded definitions the backup's indexers run on that the data directory lacked, put back (one it holds is kept: the newer download).
- `urlBase` (string, always present): The URL base dredgr answers under once started again (the backup's, unless the config file, the environment or a flag sets it); empty for none.

### RestoredConfigFile

The config file in the backup against the one dredgr reads (a restore never writes it).

- `same`: The same bytes.
- `differs`: Different: the file as it is now stays in use; the backup's copy is in the archive.
- `absent`: The backup holds none.
- `noneInUse`: The backup holds one, but dredgr runs without a config file (its settings given by `DREDGR_*` variables and flags); the backup's copy is in the archive only.

Type: string, one of `same`, `differs`, `absent`, `noneInUse`

### Route

Which of dredgr's routes asked.

- `feed`: The indexer's feed (`/{id}/api`, `/api/v1/indexer/{id}/newznab`) or its download link: what the apps use.
- `search`: dredgr's own search over many indexers (`/dredgr/v1/search`).

Type: string, one of `feed`, `search`

### ScheduledBackup

A backup dredgr wrote on its schedule, in the folder in use (`backupFolderInUse` in `GET /settings`).

- `made` (string (date-time), always present): When it was made, as its name says.
- `name` (string, always present): Its file's name (`dredgr_backup_v<version>_<UTC date>_<UTC time>.zip`): `GET /backups/{name}` sends it.
- `size` (integer, always present): Its size in bytes.

### SearchAnswer

An aggregate search's answer as JSON: every indexer searched, in the order their parts came.

- `indexers` (array of [SearchIndexer](#searchindexer), always present)

### SearchEnd

The last event of an aggregate search's stream (`end`): every part has been sent.

- `indexers` (integer, always present): How many indexers were searched (as many `indexer` events came before).
- `releases` (integer, always present): How many releases they found together.

### SearchIndexer

One indexer's part of an aggregate search.

- `elapsedMs` (integer, always present): From the search's start to this part, in milliseconds.
- `id` (integer, always present): The indexer's id.
- `message` (string or null, always present): Why, when the status is not `ok` (secrets left out).
- `name` (string, always present)
- `nextOffset` (integer or null, always present): The `offset` that asks this indexer for its next releases (`offset=<id>:<nextOffset>`): set when it may have more, as far as dredgr can tell (it pages, and gave a full page: `limit` releases, or any when no `limit` was asked of a Torznab or Newznab site, which page by offset; a native site pages by `limit`); null when it has no more.
- `protocol` ([SearchProtocol](#searchprotocol), always present)
- `releases` (array of [SearchRelease](#searchrelease), always present): The releases, in the indexer's order.
- `retryAfterSeconds` (integer or null, always present): When the indexer is in back-off (after this search failed, or before it) or at its query limit: whole seconds until it is asked again.
- `status` ([SearchStatus](#searchstatus), always present)

### SearchMode

What a search looks for, as a feed's `t`. Each type takes only the parameters that its feed mode can list in the capabilities' `supportedParams`; the others are refused.

- `search`: The term and the categories only: what a search page does.
- `tvsearch`: TV, by ids, season and episode.
- `movie`: Movies, by ids.
- `music`: Music, by artist, album, label and track.
- `book`: Books, by title, author and publisher.

Type: string, one of `search`, `tvsearch`, `movie`, `music`, `book`

### SearchProtocol

What an indexer's releases are.

- `torrent`: Torrents.
- `usenet`: Usenet (nzb files).

Type: string, one of `torrent`, `usenet`

### SearchRelease

One release an indexer found.

- `album` (string or null, always present)
- `artist` (string or null, always present)
- `author` (string or null, always present)
- `bookTitle` (string or null, always present)
- `categories` (array of integer, always present): Category ids (standard Newznab ones, and the site's own above 100000), as the feed has them.
- `description` (string or null, always present)
- `doubanId` (integer or null, always present)
- `downloadUrl` (string or null, always present): Where to get the release through dredgr (as the apps grab it: the torrent or nzb file, or a redirect to the magnet link); null when it has neither a file nor a magnet link.
- `downloadVolumeFactor` (number or null, always present): The share of the download counted against the account's ratio (0 is freeleech).
- `files` (integer or null, always present)
- `genre` (string or null, always present)
- `grabs` (integer or null, always present)
- `guid` (string, always present): The release's identity, as the feed's `guid`: the site's own id when it gives one, else its download link, its magnet link or its details page; empty when it has none.
- `imdbId` (integer or null, always present)
- `indexerFlags` (array of string, always present): The indexer flags the feed writes as `tag` attributes (`freeleech`, `internal`, `scene`, ...), in its order; none for usenet.
- `infoHash` (string or null, always present): The torrent's info hash, when the site gives it.
- `infoUrl` (string or null, always present): The release's page on the site.
- `label` (string or null, always present)
- `languages` (array of string, always present): Languages the site names.
- `leechers` (integer or null, always present)
- `magnetUrl` (string or null, always present): The release's magnet link, when the site gives one.
- `minimumRatio` (number or null, always present)
- `minimumSeedTime` (integer or null, always present): Seconds the site asks the release to be seeded.
- `peers` (integer or null, always present): Seeders and leechers together, as the feed's Torznab `peers` (a site may give it without `leechers`, a Torznab feed often does).
- `posterUrl` (string or null, always present)
- `publishDate` (string (date-time), always present): When the release was published.
- `publisher` (string or null, always present)
- `seeders` (integer or null, always present)
- `size` (integer or null, always present): Size in bytes.
- `subtitles` (array of string, always present): Subtitle languages the site names.
- `title` (string, always present): The release's name, as the site gives it.
- `tmdbId` (integer or null, always present)
- `track` (string or null, always present)
- `traktId` (integer or null, always present)
- `tvMazeId` (integer or null, always present)
- `tvRageId` (integer or null, always present)
- `tvdbId` (integer or null, always present)
- `uploadVolumeFactor` (number or null, always present): The share of the upload counted.
- `year` (integer or null, always present)

### SearchStart

The first event of an aggregate search's stream (`start`): who is searched, before any part; each sends one `indexer` event.

- `indexers` (array of [SearchStartIndexer](#searchstartindexer), always present): Every indexer searched, in id order.

### SearchStartIndexer

An indexer an aggregate search asks (or skips, saying why in its part).

- `id` (integer, always present): The indexer's id.
- `name` (string, always present)

### SearchStatus

What became of the search on one indexer.

- `ok`: The indexer answered; its releases are listed (none when it found none).
- `failed`: The search failed (the site's error, an answer dredgr could not read, a login refused, a definition dredgr cannot run); `message` says why. A failure of the site puts the indexer into back-off, as an app's search would.
- `backoff`: Not asked: the indexer is in back-off after recent failures; `retryAfterSeconds` says when it is asked again.
- `limit`: Not asked: the indexer's query limit is reached; `retryAfterSeconds` says when a query is let through again.
- `disabled`: Not asked: the indexer is switched off (`enable` false). Only an indexer asked for by its id is listed so.
- `timedOut`: No answer within dredgr's deadline (`deadlineSeconds`); the search goes on in the background and its outcome is kept as an app's would be.

Type: string, one of `ok`, `failed`, `backoff`, `limit`, `disabled`, `timedOut`

### SettingDefaults

Each setting's default, as `Settings` shows the value.

- `allowedHosts` (array of string, always present)
- `authenticationMethod` ([Method](#method), always present)
- `authenticationRequired` ([Required](#required), always present)
- `backupFolder` (string, always present)
- `backupIntervalDays` (integer, always present)
- `backupRetentionDays` (integer, always present)
- `certificateValidation` ([Validation](#validation), always present)
- `deadlineSeconds` (integer, always present)
- `definitionsUrl` (string, always present)
- `globalProxy` ([GlobalProxy](#globalproxy) or null, always present)
- `historyDays` (integer, always present)
- `listen` (string, always present)
- `logLevel` ([Level](#level), always present)
- `offerBlocklistedDefinitions` (boolean, always present)
- `trustCgnatIpAddresses` (boolean, always present)
- `urlBase` (string, always present)

### SettingInput

One setting of an indexer to make or change.

- `name` (string, always present): The setting's name, as the definition declares it.
- `value` (string or null): Its value as text: `true` or `false` for a checkbox, one of the options for a select, options joined by commas for a multi-select. Null keeps the value the indexer has (to leave a secret as it is without sending it); for a new indexer, null leaves it unset.

### SettingOption

One value a select or multi-select setting takes.

- `label` (string, always present): What the site calls it.
- `value` (string, always present): The value, as an indexer's settings write it.

### SettingSources

Where each setting's value comes from. One the config file sets is changed there only.

- `allowedHosts` ([Source](#source), always present)
- `authenticationMethod` ([Source](#source), always present)
- `authenticationRequired` ([Source](#source), always present)
- `backupFolder` ([Source](#source), always present)
- `backupIntervalDays` ([Source](#source), always present)
- `backupRetentionDays` ([Source](#source), always present)
- `certificateValidation` ([Source](#source), always present)
- `deadlineSeconds` ([Source](#source), always present)
- `definitionsUrl` ([Source](#source), always present)
- `globalProxy` ([Source](#source), always present)
- `historyDays` ([Source](#source), always present)
- `listen` ([Source](#source), always present)
- `logLevel` ([Source](#source), always present)
- `offerBlocklistedDefinitions` ([Source](#source), always present)
- `trustCgnatIpAddresses` ([Source](#source), always present)
- `urlBase` ([Source](#source), always present)

### Settings

The service settings: each value as set, and where it comes from. The deadline and the certificate validation are in use as shown; the address and the URL base take effect at the next start (`listenInUse` and `urlBaseInUse` are the ones in use until then). The API key is never shown, and only the config file sets it.

- `allowedHosts` (array of string, always present): Host names (lower case) a local request may name in `Host` and skip the login with `disabledForLocalAddresses`, besides IP addresses and `localhost`.
- `authenticationMethod` ([Method](#method), always present): How the GUI signs in; the user is `GET /auth`'s and `PUT /auth`'s.
- `authenticationRequired` ([Required](#required), always present)
- `backupFolder` (string, always present): Where scheduled backups are written: empty is `backups` in the data directory; a relative path is relative to the data directory. Each is the archive `GET /backup` sends, under the name it offers (`dredgr_backup_v<version>_<UTC time>.zip`); restore one with `POST /restore` or `dredgr restore <file>`.
- `backupFolderInUse` (string, always present): The folder scheduled backups are written to, as dredgr resolves `backupFolder`.
- `backupIntervalDays` (integer, always present): Days between scheduled backups, 7 by default; 0 makes none. dredgr checks once an hour whether one is due: none in the folder made within the interval.
- `backupRetentionDays` (integer, always present): Days a scheduled backup is kept, 28 by default; older ones are removed within the hour, the newest always kept. With backups off, none is removed.
- `certificateValidation` ([Validation](#validation), always present)
- `deadlineSeconds` (integer, always present): How long a feed request, a grab or a test may take, in seconds, before dredgr answers with a failure. The apps stop waiting after 100 s, so a deadline under that lets them hear of the failure. A request keeps the deadline it started with.
- `defaults` ([SettingDefaults](#settingdefaults), always present): The value each setting has when nothing sets it: what `DELETE /settings/{name}` brings back.
- `definitionsUrl` (string, always present): Where definitions are downloaded from, every 24 h: the sources in order, apart by a space (the earlier one wins for an id that several hold). Each is a zip archive of `<id>.yml` files (as Prowlarr's `package.zip`) or GitHub's archive of Prowlarr/Indexers' or Jackett's repository; by default Prowlarr/Indexers', then Jackett's on GitHub. Empty: none are downloaded.
- `globalProxy` ([GlobalProxy](#globalproxy) or null, always present): The global proxy, in use as shown; null: none.
- `historyDays` (integer, always present): How many days of history are kept (`/history`), 30 by default; 0 keeps everything. Older entries go within the hour.
- `listen` (string, always present): The address and port dredgr listens on from its next start.
- `listenInUse` (string, always present): The address and port dredgr listens on now.
- `logLevel` ([Level](#level), always present): How much dredgr logs, to stdout and to `logs/dredgr.txt` in its data directory (1 MiB a file, the 4 before it kept as `dredgr.1.txt` to `dredgr.4.txt`).
- `offerBlocklistedDefinitions` (boolean, always present): Whether Jackett's definitions that Prowlarr/Indexers' `scripts/blocklist.txt` names (those it does not copy from Jackett) are offered too; false by default. Those blocked only for refusing Prowlarr's user agent (anirena, magnetz, rutracker-ru) are offered either way. A change has the next refresh download Jackett's archive again, at once.
- `sources` ([SettingSources](#settingsources), always present): Where each value comes from.
- `trustCgnatIpAddresses` (boolean, always present): Whether 100.64.0.0/10 (carrier-grade NAT, Tailscale) counts as local.
- `urlBase` (string, always present): The path prefix of every route from the next start (`/dredgr` behind a reverse proxy serving dredgr under that path); empty for none.
- `urlBaseInUse` (string, always present): The path prefix of every route now.

### SettingsInput

The settings to change; one left out (or `null`) stays as it is. Back to the default: `DELETE /settings/{name}`.

- `allowedHosts` (array of string or null): Host names: letters, digits, `-` and `.`, no port; at most 100. At once.
- `authenticationMethod` ([Method](#method) or null): At once. `forms` only once a login is set (`PUT /auth`, which also takes the method).
- `authenticationRequired` ([Required](#required) or null): At once.
- `backupFolder` (string or null): A folder (empty: `backups` in the data directory; relative: to the data directory), made when the first backup is written; used from the next hourly check.
- `backupIntervalDays` (integer or null): Days, 0 (none) to 365; from the next hourly check.
- `backupRetentionDays` (integer or null): Days, 1 to 3650; from the next hourly check.
- `certificateValidation` ([Validation](#validation) or null): At once: a connection made without the check the new value asks for is not used again.
- `deadlineSeconds` (integer or null): Seconds, 1 to 600; at once.
- `definitionsUrl` (string or null): `http` or `https` URLs in order, apart by spaces or line breaks, none twice; empty for no download. At once (a new source is asked right away).
- `globalProxy` ([GlobalProxyInput](#globalproxyinput) or null): The global proxy; at once (connections already made through another way are not used for a request that now goes this way).
- `historyDays` (integer or null): Days, 0 (keep everything) to 36500; at once (older entries go within the hour).
- `listen` (string or null): An IP address and a port other than 0 (`0.0.0.0:9696`, `[::]:9696`); at the next start.
- `logLevel` ([Level](#level) or null): At once.
- `offerBlocklistedDefinitions` (boolean or null): At once: Jackett's archive is downloaded again, its blocklisted definitions written (or, back to false, removed but for those an indexer uses).
- `trustCgnatIpAddresses` (boolean or null): At once.
- `urlBase` (string or null): Path segments of letters, digits and `-._~` (`/dredgr`; a missing first `/` is added, a last one dropped); empty for none. At the next start.

### Source

Where a setting's value comes from.

- `default`: Nothing sets it: dredgr's default.
- `file`: The config file; changed there only, then dredgr restarted.
- `environment`: A `DREDGR_*` environment variable, over the config file; changed there only, then dredgr restarted.
- `flag`: A command-line flag, over the config file and the environment; changed there only, then dredgr restarted.
- `api`: Set through this API, kept in dredgr's store.

Type: string, one of `default`, `file`, `environment`, `flag`, `api`

### SourceRefresh

One source of definitions: what its folder holds, and how the last ask went.

- `blocked` (integer, always present)
- `checked` (string (date-time) or null, always present): When the source the folder holds was last asked successfully (kept across starts); null when nothing was downloaded yet.
- `definitions` (integer, always present): How many definitions the last download held.
- `error` (string or null, always present)
- `etag` (string or null, always present): The source's `ETag` and `Last-Modified` for what the folder holds, sent back as `If-None-Match` and `If-Modified-Since`; null when it sent none.
- `failures` (integer, always present): Failed asks in a row, and the last one's reason; 0 and null after a success.
- `folder` (string, always present): The folder its definitions are downloaded into.
- `kept` (integer, always present)
- `lastModified` (string or null, always present)
- `lastTry` (string (date-time) or null, always present): When the source was last asked since dredgr started, and what that did; null when it was not asked since.
- `next` (string (date-time), always present): When the source is next asked.
- `note` (string or null, always present): What the source holds that dredgr does not read (a newer schema version of Prowlarr/Indexers); null for nothing.
- `outcome` ([RefreshOutcome](#refreshoutcome) or null, always present)
- `removed` (integer, always present)
- `source` (string, always present): The source's URL, as the setting lists it.
- `written` (integer, always present): For `installed`: definitions written (new or changed), removed (the source holds them no more), kept (the source holds them no more, but an indexer uses them: not offered, kept until no indexer does) and blocked (Jackett's that Prowlarr/Indexers' blocklist names: not taken); 0 otherwise.

### SourceStats

One app's entries, summed.

- `grabs` ([EventStats](#eventstats), always present)
- `queries` ([EventStats](#eventstats), always present)
- `rss` ([EventStats](#eventstats), always present)
- `source` (string, always present): The product name of the app's `User-Agent` (`Sonarr`); empty for requests that sent none.

### Stats

The history summed: by indexer, by indexer and app, and by app, over the time asked.

- `indexers` (array of [IndexerStats](#indexerstats), always present): Every indexer with an entry in that time, by id.
- `since` (string (date-time) or null, always present): The start of the time summed; null when every entry kept is summed.
- `sources` (array of [SourceStats](#sourcestats), always present): Every app (by its `User-Agent`'s product, as the history's `source`) with an entry in that time, over the indexers summed, by name.
- `until` (string (date-time), always present): The end of the time summed (not included); when not asked, just after now.

### SyncLevel

How far dredgr keeps the app's indexers in step with its own.

- `disabled`: dredgr writes nothing into the app.
- `addOnly`: dredgr adds the indexers the app should have and removes those it should not, but leaves the entries it holds as the app has them.
- `fullSync`: dredgr also writes its values into the entries it holds when they differ.

Type: string, one of `disabled`, `addOnly`, `fullSync`

### SyncNote

A warning or problem of a sync.

- `indexerId` (integer or null, always present): The indexer it concerns, by id; null when it concerns the app or the sync as a whole.
- `text` (string, always present): What happened, as a sentence that does not name the indexer.

### SyncProfile

A sync profile: which of the apps' searches the indexers holding it serve, written into their entries in the apps.

- `enableAutomaticSearch` (boolean, always present): Whether the apps search the indexers on their own (missing and upgrades).
- `enableInteractiveSearch` (boolean, always present): Whether the apps search the indexers when the user asks.
- `enableRss` (boolean, always present): Whether the apps use the indexers for their RSS sync.
- `id` (integer, always present): The profile's id; 1 is the default, which an indexer has unless it names another and which is never deleted.
- `indexerIds` (array of integer, always present): The indexers that hold it, by id.
- `minimumSeeders` (integer, always present): The fewest seeders a torrent release needs for the apps to take it, unless the indexer sets its own.
- `name` (string, always present)

### SyncProfileInput

A sync profile to add or change; what is left out takes its default.

- `enableAutomaticSearch` (boolean or null): Left out: true.
- `enableInteractiveSearch` (boolean or null): Left out: true.
- `enableRss` (boolean or null): Left out: true.
- `minimumSeeders` (integer or null): Left out: 1.
- `name` (string, always present): What to call it; no other profile may have the same name (letter case aside).

### SyncReport

What a sync wrote into the app.

- `addedIndexerIds` (array of integer, always present): The indexers whose entries were added to the app, by id.
- `deletedIndexerIds` (array of integer, always present): The indexers whose entries were deleted from the app, by id.
- `problems` (array of [SyncNote](#syncnote), always present): Writes that failed; the next sync tries them again.
- `updatedIndexerIds` (array of integer, always present): The indexers whose entries in the app were written again (their values, or dredgr's key alone at `addOnly`), by id.
- `version` (string, always present): The app's version, as it says it; empty when nothing was asked of it (sync level disabled) or the sync does not ask it (Mylar, LazyLibrarian).
- `warnings` (array of [SyncNote](#syncnote), always present): What did not stop the sync but should be known: indexers left out because their categories cannot be known now (their entries stay as they are), entries the app saved though its own test of them failed.

### SyncTargets

By indexer id (each name an indexer's id), the ids of the apps a sync gives an entry for it that searches, sorted; empty when it goes to none.

Type: object of array of integer

### SystemStatus

What runs, and since when.

- `appSyncsPending` (boolean, always present): Whether syncs of the apps a change asked for are queued or running (they run in the background after an app, indexer or sync profile changes).
- `arch` (string, always present): The processor architecture, as Rust names it (`x86_64`, `aarch64`, `arm`).
- `dataDirectory` (string, always present): Where dredgr keeps its state: the store, the download-link key.
- `indexers` (integer, always present): How many indexers are configured.
- `logFile` (string or null, always present): The file the log is written to (`GET /logs` reads it and the older ones beside it); null when the lines go to stdout only (the file could not be written).
- `os` (string, always present): The operating system, as Rust names it (`linux`, `macos`, `windows`, `freebsd`).
- `startTime` (string (date-time), always present): When the process started.
- `uptimeSeconds` (integer, always present): Whole seconds since the process started.
- `urlBase` (string, always present): The path prefix before every route, empty when there is none (`/dredgr` behind a reverse proxy that serves dredgr under that path).
- `version` (string, always present): dredgr's version.

### Tag

A tag: a label that binds what holds it (an indexer, an app, a proxy, a webhook). Its id is given by dredgr and never given again.

- `appIds` (array of integer, always present): The apps that hold it, by id (`/apps`): an app with tags gets only the indexers that share one of them.
- `id` (integer, always present)
- `indexerIds` (array of integer, always present): The indexers that hold it, by id.
- `label` (string, always present): Letters a to z, digits and `-`, in lower case; no two tags have the same.
- `proxyIds` (array of integer, always present): The proxies that hold it, by id (`/proxies`): an indexer sharing a tag with proxies reaches its site through the one of lowest id.
- `webhookIds` (array of integer, always present): The webhooks that hold it, by id (`/webhooks`): a webhook with tags is sent only the grabs of indexers that share one of them.

### TagInput

A tag to add or rename.

- `label` (string, always present): Letters, digits and `-`; kept in lower case.

### TorrentOptions

A torrent indexer's options, which the apps are given when it is synced to them.

- `minimumSeeders` (integer or null, always present): The fewest seeders a release must have for the apps to take it; null: the sync profile's.
- `packSeedTimeMinutes` (integer or null, always present): The same for season packs (Sonarr); null: the client's default.
- `preferMagnetUrl` (boolean, always present): Whether a release's link is its magnet link when it has one, instead of the torrent file's download link.
- `seedRatio` (number or null, always present): The ratio the download client should seed to; null: the client's default.
- `seedTimeMinutes` (integer or null, always present): How long the download client should seed, in minutes; null: the client's default.

### TorrentOptionsInput

A torrent indexer's options, to make or change it: what is left out is unset.

- `minimumSeeders` (integer or null): The fewest seeders a release must have for the apps to take it (0 to 2147483647); left out: the sync profile's.
- `packSeedTimeMinutes` (integer or null): The same for season packs (Sonarr); left out: the client's default.
- `preferMagnetUrl` (boolean or null): Whether a release's link is its magnet link when it has one; left out: false.
- `seedRatio` (number or null): The ratio the download client should seed to, above 0; left out: the client's default.
- `seedTimeMinutes` (integer or null): How long the download client should seed, in minutes (1 to 2147483647); left out: the client's default.

### Upstream

Whether the site was asked for this entry.

- `asked`: The site was asked.
- `shared`: An identical search under way or just finished answered it: the site was asked once for both.
- `none`: Answered without asking the site: a page past the first of an indexer that does not page; a grab handed out as the release's magnet link or as a redirect to the site's link.

Type: string, one of `asked`, `shared`, `none`

### Validation

Which sites' certificates are checked (Prowlarr's setting, Settings, General, and its values). Under every value, sites addressed as this machine (`localhost`, `127.0.0.1`, `[::1]`, and reached at a loopback address) are not checked.

- `enabled`: Every other certificate is checked.
- `disabledForLocalAddresses`: Not checked for sites the connection reached at a local address (the user's own servers on the LAN).
- `disabled`: Never checked.

Type: string, one of `enabled`, `disabledForLocalAddresses`, `disabled`

### Verification

How far a definition is verified, and against what.

- `comparedWith` (string or null, always present): The Prowlarr version this file (or native tracker) was compared with (the Jackett version for a `jackettOnly` tracker); null when this file's text never was (a custom definition, or one changed since dredgr's comparison run): its level is then what loading it shows.
- `declaredDifferences` (array of string, always present): Differences from Prowlarr found for this definition and kept deliberately (`custom category order`: the site's own categories are listed in the definition's order).
- `level` ([VerificationLevel](#verificationlevel), always present)
- `stoppedBy` (string or null, always present): Why the comparison stopped below the next level, as the run recorded it; null at L3, and when the file was never compared.

### VerificationLevel

How far a definition file is verified, on dredgr's coverage ladder; each level includes the ones below it. Every comparison runs against a model of the site, never the site itself.

- `L0`: It loads: dredgr's loader reads it whole, and every template, selector, regex and date format in it compiles.
- `L1`: Its capabilities (search modes, parameters, categories) equal Prowlarr's.
- `L2`: The requests it sends the site, logins included, equal Prowlarr's for every query of the test matrix.
- `L3`: The releases it reads from a page made from its own selectors equal Prowlarr's.
- `prowlarrOnly`: A native tracker: its requests, logins, answers, errors and grabs equal Prowlarr's in a model of the site made from Prowlarr's own code for it; never checked against the site itself (no account), so both may misread it alike.
- `jackettOnly`: A native tracker Prowlarr lacks: its requests, answers, errors and grabs give the user what Jackett's give in a model of the site made from Jackett's own code for it; never checked against the site itself (no account), so both may misread it alike.

Type: string, one of `L0`, `L1`, `L2`, `L3`, `prowlarrOnly`, `jackettOnly`

### Webhook

Where dredgr sends its health and grab events: a JSON body in the shape of Prowlarr's Webhook notification, so a receiver made for Prowlarr's keeps working. `eventType` `Health` when a health check (`/health/checks`) starts finding an issue, `HealthRestored` when it stops (with the last issue it found), `Grab` after each grab through an indexer's download link (a failed one too), `Test` from a test; nothing while an issue stands, even when its message or level changes; no health event in the first 15 minutes after a start, then every issue standing. Each event is sent once; a failure is in dredgr's log, and the webhook is named by the health check `webhooksFailing` until a sending or test to it works.

- `id` (integer, always present): The webhook's id, given by dredgr and never given again.
- `includeHealthWarnings` (boolean, always present): Warnings too, not only errors (notices are never sent).
- `method` ([WebhookMethod](#webhookmethod), always present)
- `name` (string, always present)
- `onGrab` (boolean, always present): Sent `Grab` events: the release's title as the app's link names it, the indexer's name, who grabbed it (`source`, from the request's `User-Agent`) and from where (`host`: the name the client's address resolves back to, else the address).
- `onHealthIssue` (boolean, always present): Sent `Health` events: errors, and warnings when `includeHealthWarnings`.
- `onHealthRestored` (boolean, always present): Sent `HealthRestored` events, under the same rule for their level.
- `passwordSet` (boolean, always present): Whether a password is set (it is never shown).
- `status` ([ReachStatus](#reachstatus), always present): What dredgr's sendings to it and its tests found since dredgr started (or since it was sent elsewhere untested); its passing test when it was saved counts.
- `tags` (array of integer, always present): Its tags, by id (`/tags`): with any, only the grabs of indexers sharing one of them are sent; health events always are.
- `url` (string, always present): Where it is sent, as it is (`http://` or `https://`).
- `username` (string, always present): The user name of its Basic authentication; empty for none. The password is never shown.

### WebhookInput

A webhook as it should be: a new one, or every value of one to change (what is left out takes its default), except the password, which is kept unless given.

- `includeHealthWarnings` (boolean or null): Left out: false.
- `method` ([WebhookMethod](#webhookmethod) or null): Left out: `POST`.
- `name` (string, always present): What to call it; no other webhook may have the same name (letter case aside).
- `onGrab` (boolean or null): Left out: false.
- `onHealthIssue` (boolean or null): Left out: true.
- `onHealthRestored` (boolean or null): Left out: true.
- `password` (string or null): Left out or null: the one the webhook has (none for a new one).
- `tags` (array of integer or null): Left out: none.
- `url` (string, always present): Where to send it: `http://` or `https://`, its path and query as the receiver wants them.
- `username` (string or null): Basic authentication, sent when the user name or the password is not blank. Left out: none.

### WebhookMethod

The HTTP method a webhook is sent with.

- `POST`
- `PUT`

Type: string, one of `POST`, `PUT`

### WebhookTest

What a test of a webhook found.

- `ok` (boolean, always present): Whether the receiver took the test's event (an answer of 2xx).
- `reason` (string or null, always present): Why not, when it did not; null when it did.

