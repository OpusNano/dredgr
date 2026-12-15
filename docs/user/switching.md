# Move from Prowlarr

dredgr is a separate program, not a new version of Prowlarr. It can import Prowlarr's backup, so
you do not set everything up again. The import keeps Prowlarr's address, API key and indexer ids:
Sonarr, Radarr, Lidarr, Whisparr, Readarr, Mylar and LazyLibrarian keep working and you change nothing in them.

It takes about 5 minutes.

## Before you start

- **Custom definitions?** Prowlarr's backup does not hold them. Copy the files from Prowlarr's
  `Definitions/Custom` folder to `definitions/custom/` in dredgr's data folder.
- **Prowlarr on PostgreSQL?** dredgr cannot import it. It reads SQLite backups only.

## Steps

1. **Back up Prowlarr.**
   Where: Prowlarr's web page, **System → Backup → Backup Now**. Download the zip.
2. **Stop Prowlarr.** Keep it from starting again: turn off its service or container.
3. **Import the backup.** Do this before dredgr's first start.
   Where: the "From Prowlarr" box of your system in [install.md](install.md#pick-your-system).
   On Linux it is:

   ```sh
   dredgr import prowlarr_backup_<date>.zip --data-dir /var/lib/dredgr
   ```

   The import prints what it took, and what it did not take and why.
4. **Start dredgr.** Do not give it an API key: it uses Prowlarr's.
5. **Check the apps.** In each app: **Settings → Indexers → Test All**.

Containers: use the port Prowlarr's container used. If the apps reach it by name (such as
`prowlarr`), give dredgr's container that name.

### Import from the web page instead

dredgr is already running and still empty? Go to **Indexers → Import from Prowlarr**. Drop the
zip. Then restart dredgr: Prowlarr's address and API key take effect at the next start.

An API key you give at start (`DREDGR_API_KEY`) wins over Prowlarr's. Remove it before the
restart, so the apps keep working unchanged.

## What comes over

- Indexers, with their ids, settings, passwords, tags and limits
- Apps, and which indexer entries in them belong to dredgr
- Sync profiles, tags, proxies, FlareSolverr and the global proxy
- Webhooks
- Settings: API key, port, address, URL base, log level, history and backup days
- The web page's username and password
- Logins to the sites that are still valid, so captcha sites need no new answer
- The last day of searches and grabs, so limits keep counting
- Grabs the apps still hold from Prowlarr: they go through dredgr

## What does not

The import's report names each one your Prowlarr had.

| Prowlarr's | Instead |
|---|---|
| Download clients | The apps send grabs to their own download clients. |
| Discord, Telegram, email and other notifications | A webhook to a bridge such as Apprise. See [configuration.md](configuration.md#notifications). |
| HTTPS | A reverse proxy. See [install.md](install.md#https-and-reverse-proxies). |
| Basic sign-in | The sign-in page, with the same username and password. |
| Trusted networks | **Not for local addresses** in the sign-in settings. |
| An old unsalted password | Set a new one in **Settings → Sign-in**. |
| Custom filters, instance name, update branch | Nothing. |
| Indexer failures, history older than a day | Nothing. dredgr starts fresh. |
| Logins to AvistaZ and its family | They log in again once. |

## dredgr on another address

dredgr cannot use Prowlarr's address, for example because it runs on another machine? Tell
each app where dredgr is:

1. Go to **Apps**. Click the app. Click **Edit**.
2. Fill in **dredgr address**, such as `http://192.168.1.10:9696`. Click **Save**.

With **Full sync**, dredgr moves the app's entries to the new address. With **Add and remove**,
change the URL of each entry in the app yourself.

## Dashboards and monitoring tools

dredgr answers part of Prowlarr's API, so tools made for Prowlarr that only read it, such as
Homepage, Homarr and Exportarr, can use dredgr. Give them dredgr's address and API key.

The routes it answers: `/ping`, `/api`, `/api/v1/system/status`,
`/api/v1/indexer` (the list), `/api/v1/indexerstatus`, `/api/v1/indexer/testall`,
`/api/v1/health`, `/api/v1/indexerstats`, `/api/v1/search` (`GET`) and
`/api/v1/system/backup` (list, delete, restore).

Not through Prowlarr's routes: sending a release to a download client, and adding or changing
indexers, apps or settings. Use dredgr's web page or [its own API](api.md) for those.

## Go back

The import does not change Prowlarr. Stop dredgr and start Prowlarr. Changes you made in dredgr
are not in Prowlarr.
