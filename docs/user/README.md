# dredgr

dredgr is an indexer manager: it searches your torrent trackers and Usenet indexers for
Sonarr, Radarr, Lidarr and Whisparr, and keeps those apps' indexer lists in step, as Prowlarr
does. The apps use it exactly where they use Prowlarr today.

- [install.md](install.md): getting it running, as a service or in a container.
- [switching.md](switching.md): moving from Prowlarr, with nothing to change in the apps.
- [configuration.md](configuration.md): settings, indexers, apps, proxies and definitions.
- [api.md](api.md): the full API reference (also served as OpenAPI at
  `/dredgr/v1/openapi.json`).
