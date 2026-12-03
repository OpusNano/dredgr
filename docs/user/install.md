# Install dredgr

dredgr is one program. It needs no database, no runtime and no web server.
It keeps everything in one folder: the **data folder**.

## Pick your system

| You use | Go to |
|---|---|
| Docker or Docker Compose | [Docker](#docker) |
| Unraid | [Unraid](#unraid) |
| TrueNAS SCALE | [TrueNAS SCALE](#truenas-scale) |
| Linux, without Docker | [Linux](#linux) |
| Windows 10, 11 or Server 2016 and newer | [Windows](#windows) |
| macOS 11 and newer (Apple silicon), 10.12 and newer (Intel) | [macOS](#macos) |

When you are done, go to [After the install](#after-the-install).

**Coming from Prowlarr?** Each system has a "From Prowlarr" box. Do it before the first start.
dredgr then takes Prowlarr's API key, indexers and apps, and the apps keep working.
All the details: [switching.md](switching.md).

### The API key

Sonarr, Radarr and the web page use the API key to talk to dredgr. Make one:

```sh
openssl rand -hex 16
```

Copy the result. You need it below, where you see `<your key>`.
From Prowlarr: do not make a key. The import brings Prowlarr's key.

## Docker

**Where:** a terminal on the machine that runs Docker.

1. Make the data folder. dredgr runs as user 9696, so that user must own it:

   ```sh
   sudo install -d -o 9696 -g 9696 /srv/dredgr
   ```

2. Make a file `compose.yaml` in a new folder. Put in your key and your time zone:

   ```yaml
   services:
     dredgr:
       image: ghcr.io/opusnano/dredgr:1
       restart: unless-stopped
       volumes:
         - /srv/dredgr:/data
       ports:
         - "9696:9696"
       environment:
         - DREDGR_API_KEY=<your key>
         - TZ=Europe/Amsterdam
   ```

3. Start it, in the same folder:

   ```sh
   docker compose up -d
   ```

4. Open `http://<server>:9696` in a browser.

Good to know:

- Sonarr and Radarr in the same Compose file reach dredgr at `http://dredgr:9696`.
- Without Compose, one command does the same:

  ```sh
  docker run -d --name dredgr --restart unless-stopped -v /srv/dredgr:/data -p 9696:9696 \
    -e DREDGR_API_KEY=<your key> -e TZ=Europe/Amsterdam ghcr.io/opusnano/dredgr:1
  ```

- To run as your own user, add `user: "1000:1000"` (`--user 1000:1000`) and give the folder to
  that user.
- Tags: `1` (newest 1.x), `1.3` (newest 1.3.x), `latest`. Images for x86-64, arm64 and 32-bit
  ARM.

> **From Prowlarr** (before step 3)
>
> 1. In Prowlarr: **System → Backup → Backup Now**. Download the zip. Stop Prowlarr.
> 2. Copy the zip into `/srv/dredgr`, then import it:
>
>    ```sh
>    docker run --rm -v /srv/dredgr:/data ghcr.io/opusnano/dredgr:1 import /data/<backup>.zip
>    ```
>
> 3. Delete the `DREDGR_API_KEY` line from `compose.yaml`. Then do step 3.

## Unraid

1. **Get the template.** Open Unraid's terminal (the `>_` icon, top right). Type:

   ```sh
   curl -fsSL -o /boot/config/plugins/dockerMan/templates-user/my-dredgr.xml \
     https://raw.githubusercontent.com/OpusNano/dredgr/main/packaging/unraid/dredgr.xml
   ```

2. **Add the container.** Go to **Docker → Add Container**. In **Template**, pick **dredgr**
   under the user templates.
3. **Give the key.** Paste your key into **API key**. Click **Apply**.
4. **Open it.** Click the dredgr icon on the Docker tab, then **WebUI**.

The data is in `/mnt/user/appdata/dredgr`. The container runs as `nobody:users` (99:100), not
as root. If you made the folder yourself, run `chown -R 99:100 /mnt/user/appdata/dredgr`.

> **From Prowlarr** (before step 2)
>
> 1. In Prowlarr: **System → Backup → Backup Now**. Stop Prowlarr's container.
> 2. In Unraid's terminal (put in your backup's path and name):
>
>    ```sh
>    mkdir -p /mnt/user/appdata/dredgr
>    cp /mnt/user/<path>/prowlarr_backup_<date>.zip /mnt/user/appdata/dredgr/
>    chown -R 99:100 /mnt/user/appdata/dredgr
>    docker run --rm --user 99:100 -v /mnt/user/appdata/dredgr:/data \
>      ghcr.io/opusnano/dredgr:latest import /data/prowlarr_backup_<date>.zip
>    ```
>
> 3. In step 3, leave **API key** empty.
>
> Did Prowlarr use a URL base, such as `/prowlarr`? Add it to the template's **WebUI** field:
> `http://[IP]:[PORT:9696]/prowlarr/`.

## TrueNAS SCALE

For TrueNAS SCALE 24.10 and newer. TrueNAS CORE is not supported.

1. **Make a dataset.** Go to **Datasets → Add Dataset**. Name: `dredgr`, under `apps` on your pool
   (here `tank`). **Dataset Preset**: **Apps**.
2. **Add the app.** Go to **Apps → Discover Apps**. Open the menu next to **Custom App**. Click
   **Install via YAML**. Paste this, with your key, time zone and pool:

```yaml
services:
  dredgr:
    image: ghcr.io/opusnano/dredgr:1
    user: "568:568"
    restart: unless-stopped
    volumes:
      - /mnt/tank/apps/dredgr:/data
    ports:
      - "9696:9696"
    environment:
      - DREDGR_API_KEY=<your key>
      - TZ=Europe/Amsterdam
```

3. **Open it:** `http://<truenas>:9696`.

`568:568` is the `apps` user, which owns the dataset. Another owner? Find its numbers in
**System → Shell** with `ls -ldn /mnt/tank/apps/dredgr` and put them in `user:`.

> **From Prowlarr** (before step 2)
>
> 1. Copy Prowlarr's backup into the dataset.
> 2. In **System → Shell**:
>
>    ```sh
>    sudo docker run --rm --user 568:568 -v /mnt/tank/apps/dredgr:/data \
>      ghcr.io/opusnano/dredgr:1 import /data/prowlarr_backup_<date>.zip
>    ```
>
> 3. In step 2, delete the `DREDGR_API_KEY` line.

## Linux

**Pick your file.** Type `uname -m` to see your machine. Then take the file from this table:

| `uname -m` says | Debian 12, Ubuntu 22.04, RHEL 9 or newer | Any other Linux (Alpine, older) |
|---|---|---|
| `x86_64` | `x86_64-linux-gnu` | `x86_64-linux-musl` |
| `aarch64` (Raspberry Pi 3 and newer, 64-bit) | `aarch64-linux-gnu` | `aarch64-linux-musl` |
| `armv7l` (Raspberry Pi 2 and newer, 32-bit) | `armv7-linux-gnueabihf` | `armv7-linux-musleabihf` (stops working on 19 January 2038) |

The Raspberry Pi 1 and Zero are not supported. The ARM files are tested in an emulator only.

**Where:** a terminal on the server.

1. **Download** two files from the
   [releases page](https://github.com/OpusNano/dredgr/releases/latest): `SHA256SUMS`, and the
   file that ends in `-<system>.tar.gz` (not `.debug.tar.gz`).
2. **Check and install** (`<system>` is the name from the table):

   ```sh
   sha256sum --check --ignore-missing SHA256SUMS
   tar -xzf dredgr-*-<system>.tar.gz
   sudo install -m 755 dredgr-*/dredgr /usr/local/bin/dredgr
   dredgr --version
   ```

3. **Make a user and the data folder:**

   ```sh
   sudo useradd --system --home /var/lib/dredgr --shell /usr/sbin/nologin dredgr
   sudo install -d -o dredgr -g dredgr /var/lib/dredgr
   ```

4. **Store the key** in a file only root can read:

   ```sh
   sudo install -d /etc/dredgr
   echo 'DREDGR_API_KEY=<your key>' | sudo tee /etc/dredgr/env >/dev/null
   sudo chmod 600 /etc/dredgr/env
   ```

5. **Make the service.** Create `/etc/systemd/system/dredgr.service` with:

   ```ini
   [Unit]
   Description=dredgr indexer manager
   After=network-online.target
   Wants=network-online.target

   [Service]
   User=dredgr
   Group=dredgr
   Environment=DREDGR_DATA_DIR=/var/lib/dredgr
   Environment=DREDGR_LISTEN=0.0.0.0:9696
   EnvironmentFile=-/etc/dredgr/env
   ExecStart=/usr/local/bin/dredgr
   Restart=on-failure
   NoNewPrivileges=true
   ProtectSystem=strict
   ReadWritePaths=/var/lib/dredgr

   [Install]
   WantedBy=multi-user.target
   ```

6. **Start it:**

   ```sh
   sudo systemctl daemon-reload
   sudo systemctl enable --now dredgr
   ```

7. **Open** `http://<server>:9696`.

To try it without a service: `DREDGR_DATA_DIR=~/dredgr DREDGR_API_KEY=<your key> dredgr`.
Ctrl-C stops it. Without `DREDGR_LISTEN` it answers this machine only (`127.0.0.1:9696`).

> **From Prowlarr** (before step 6)
>
> Skip step 4. Stop Prowlarr. Then import Prowlarr's backup:
>
> ```sh
> sudo dredgr import prowlarr_backup_<date>.zip --data-dir /var/lib/dredgr
> sudo chown -R dredgr:dredgr /var/lib/dredgr
> ```

## Windows

1. **Download** the file that ends in `-x86_64-windows.zip` (not `.debug.zip`) from the
   [releases page](https://github.com/OpusNano/dredgr/releases/latest).
2. **Unpack it.** In Downloads, right-click the zip → **Extract All** → **Extract**.
3. **Open PowerShell as administrator.** Start menu → type `PowerShell` → **Run as
   administrator**. Go to the folder that holds `dredgr.exe`:

   ```powershell
   cd $HOME\Downloads\dredgr-*-x86_64-windows\dredgr-*
   ```

   Unpacked somewhere else? Change the path.

4. **Install the service:**

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\service.ps1 install
   ```

   It installs dredgr in `C:\Program Files\dredgr`, makes a new API key, prints it and starts
   the service. **Copy the key.** Windows starts dredgr with every boot.
5. **Let the apps in** (only when they run on other machines):

   ```powershell
   New-NetFirewallRule -DisplayName dredgr -Direction Inbound -Protocol TCP -LocalPort 9696 -Action Allow
   ```

6. **Open** `http://localhost:9696`.

| To | Type (as administrator) |
|---|---|
| Stop, start | `Stop-Service dredgr`, `Start-Service dredgr` |
| Restart it after a crash | `sc.exe failure dredgr reset= 86400 actions= restart/60000` |
| Remove the service (keeps the data) | `powershell -ExecutionPolicy Bypass -File .\service.ps1 remove` |

The data and settings are in `C:\ProgramData\dredgr`. Only the service and administrators can
read that folder. The settings file is `dredgr.json` there.

> **From Prowlarr** (before step 4)
>
> A Windows Prowlarr keeps its backups in `C:\ProgramData\Prowlarr\Backups`. Stop Prowlarr. In
> the same PowerShell window:
>
> ```powershell
> .\dredgr.exe import <backup>.zip --data-dir C:\ProgramData\dredgr
> '{ "data_dir": "C:\\ProgramData\\dredgr" }' | Set-Content -Encoding ascii C:\ProgramData\dredgr\dredgr.json
> ```
>
> Then do step 4. It keeps this `dredgr.json`, so dredgr uses Prowlarr's key and address.

## macOS

Take `arm64-macos` for Apple silicon (M1 and newer), `x86_64-macos` for Intel.

**Where:** Terminal.

1. **Download** with `curl` (copy the link from the
   [releases page](https://github.com/OpusNano/dredgr/releases/latest)):

   ```sh
   curl -LO <link to dredgr-...-macos.tar.gz>
   curl -LO <link to SHA256SUMS>
   ```

   A file from a web browser is blocked by macOS, because dredgr is not notarised by Apple. Did
   you use a browser? Unblock it first:
   `xattr -d com.apple.quarantine dredgr-*-macos.tar.gz`
2. **Check and install:**

   ```sh
   grep " dredgr-.*-$(uname -m)-macos.tar.gz$" SHA256SUMS | shasum -a 256 --check
   tar -xzf dredgr-*-$(uname -m)-macos.tar.gz
   sudo mkdir -p /usr/local/bin
   sudo install -m 755 dredgr-*/dredgr /usr/local/bin/dredgr
   dredgr --version
   ```

3. **Start it at login.** This makes a data folder only you can read, a new key and a launchd
   job. It prints the key: **copy it**.

   ```sh
   data="$HOME/Library/Application Support/dredgr"
   mkdir -p "$data" ~/Library/LaunchAgents && chmod 700 "$data"
   key=$(openssl rand -hex 16); echo "API key: $key"
   printf '{\n  "data_dir": "%s",\n  "api_key": "%s",\n  "listen": "127.0.0.1:9696"\n}\n' "$data" "$key" >"$data/dredgr.json"
   sed "s|/Users/YOU|$HOME|g" dredgr-*/dredgr.plist >~/Library/LaunchAgents/io.github.opusnano.dredgr.plist
   launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/io.github.opusnano.dredgr.plist
   ```

4. **Open** `http://localhost:9696`.

Apps on other machines? Change `"listen"` in `dredgr.json` to `"0.0.0.0:9696"` and restart.
dredgr runs only while you are logged in.

First type `job=gui/$(id -u)/io.github.opusnano.dredgr`, then:

| To | Type |
|---|---|
| Stop | `launchctl kill SIGTERM $job` |
| Start again | `launchctl kickstart $job` |
| See its state | `launchctl print $job` |
| Remove the job | `launchctl bootout $job`, then delete the plist in `~/Library/LaunchAgents` |

> **From Prowlarr** (step 3 changes)
>
> A Prowlarr on a Mac keeps its backups in `~/.config/Prowlarr/Backups`. Stop Prowlarr. In
> step 3, replace the `key=` and `printf` lines with these two lines:
>
> ```sh
> printf '{\n  "data_dir": "%s",\n  "listen": "127.0.0.1:9696"\n}\n' "$data" >"$data/dredgr.json"
> dredgr import <backup>.zip --config "$data/dredgr.json"
> ```

## After the install

1. **Open** `http://<server>:9696` in a browser.
2. **Sign in.** Paste the API key in **Enter the API key**. Click **Continue**.
3. **Add indexers.** Go to **Indexers → Add indexer**.
4. **Connect your apps.** Go to **Apps → Add app**. Pick Sonarr, Radarr, Lidarr or Whisparr.
   dredgr adds its indexers to the app for you.

From Prowlarr, skip steps 3 and 4: it is all there. In each app, click **Settings → Indexers →
Test All** to check.

Want a username and password for the web page? Set them in **Settings → General → Sign-in**.
More settings: [configuration.md](configuration.md).

## Upgrade

| You use | Do |
|---|---|
| Docker, TrueNAS SCALE | `docker compose pull && docker compose up -d`, or update the app |
| Unraid | Docker tab → **apply update** |
| Linux | Install the new file (Linux step 2), then `sudo systemctl restart dredgr` |
| Windows | `Stop-Service dredgr`, copy the new `dredgr.exe` to `C:\Program Files\dredgr`, `Start-Service dredgr` |
| macOS | Install the new file (macOS step 2), then `launchctl kickstart -k $job` |

The new version updates the data at its first start. It keeps a copy first:
`dredgr.db.v<N>.bak`. To go back, start the old version on that copy.

## Back up

Go to **Settings → Backups**. **Download backup** saves a zip. **Restore a backup…** brings one
back. dredgr also makes a backup every week by itself, in `backups/` in the data folder.
Without the web page: `dredgr restore <backup>.zip`, with dredgr stopped.

## Problems

**Where is the log?**

- Docker, Unraid, TrueNAS: `docker logs dredgr` (the image has no shell, so `docker exec` does
  not work).
- Everywhere: `logs/dredgr.txt` in the data folder.
- More detail: set `DREDGR_LOG_LEVEL=debug`. Keys, passwords and cookies never go in the log.

| You see | Do this |
|---|---|
| It does not start: no API key | Give `DREDGR_API_KEY`, or import a Prowlarr backup first. |
| It does not start: port taken | Another program uses port 9696. Is Prowlarr still running? |
| "Permission denied" in a container | The data folder has the wrong owner. Docker: `sudo chown -R 9696:9696 /srv/dredgr`. Unraid: `99:100`. |
| Apps on other machines cannot connect | Listen on all addresses (`DREDGR_LISTEN=0.0.0.0:9696`). Open port 9696 in the firewall. |
| A name like `nas.local` is not found | The image and the `-musl` files do not know these names. Use the IP address, or add the name to `/etc/hosts` (Docker: `--add-host`, Compose: `extra_hosts`). |
| Release times are off | Set `TZ` to your time zone. Without it, dredgr uses UTC. |
| macOS: "cannot be opened" | Unblock the download (macOS step 1). |

## HTTPS and reverse proxies

dredgr speaks plain HTTP only. Keep it on your home network. For HTTPS or access from the
internet, put a reverse proxy with a sign-in in front of it.

- **Own address**, like `dredgr.example.org`: send everything to `127.0.0.1:9696`.
- **Path**, like `example.org/dredgr`: set `DREDGR_URL_BASE=/dredgr`. Pass the path on as it
  is; do not strip it.
- Do not buffer `/dredgr/v1/events` (the web page's live updates).
- The apps on your network can keep using `http://<server>:9696`.

**Caddy:**

```caddyfile
dredgr.example.org {
	reverse_proxy 127.0.0.1:9696
}
```

**nginx:**

```nginx
location /dredgr/ {                      # "location /" without a URL base
    proxy_pass http://127.0.0.1:9696;    # nothing after the port
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_http_version 1.1;
    proxy_buffering off;
}
```

**Traefik** (labels on the Compose service; `websecure` and `le` come from your Traefik setup):

```yaml
    labels:
      - traefik.enable=true
      - traefik.http.routers.dredgr.rule=Host(`dredgr.example.org`)
      - traefik.http.routers.dredgr.entrypoints=websecure
      - traefik.http.routers.dredgr.tls.certresolver=le
      - traefik.http.services.dredgr.loadbalancer.server.port=9696
```

Sign-in behind a proxy:

- With a dredgr login (method `forms`), the proxy must send `X-Forwarded-Proto: https` and the
  browser's host (`Host` or `X-Forwarded-Host`). dredgr refuses a sign-in from another host.
- The proxy signs users in itself (Authelia, SSO, basic auth)? Choose the method `external`.
- A request through a proxy never counts as local: it must sign in.

## Reference

**System needs.** About 11 MB of memory when idle, about 20 MB with a few dozen indexers. A
few MB of disk, plus at most 5 MB of log.

**Download files.** Each release has, per system, the program
(`dredgr-<version>-<commit>-<system>.tar.gz`, `.zip` for Windows) and a `.debug` file. You need
the `.debug` file only to read a crash report. `SHA256SUMS` lists the checksums. To check that
GitHub built a file from this project:
`gh attestation verify <file> --owner OpusNano` (or `oci://ghcr.io/opusnano/dredgr:1`).

**`-gnu` or `-musl`?** Both work on a normal Linux. `-musl` carries its own C library, so it also
runs on Alpine and old systems. It uses about 2 MB less memory and about 5% more time of its
own per search. It finds names only through `/etc/hosts` and DNS.

**The data folder.**

| What | It is |
|---|---|
| `dredgr.db` | Indexers, apps, settings, history. It holds your trackers' passwords: keep it private, on a local disk. |
| `link.key` | Seals the download links the apps hold. Lose it and those links stop working. |
| `definitions/custom/` | Your own indexer definitions. |
| `definitions/upstream/` | Definitions dredgr downloads every day. |
| `logs/` | The log, at most 5 files of 1 MB. |
| `backups/` | The weekly backups, kept 4 weeks. |

**Stopping.** Ctrl-C, SIGTERM, `docker stop`, `Stop-Service` and a Windows shutdown all stop
dredgr cleanly. It saves first.

**Build the image yourself.** Put the repository's `Dockerfile` (at the release's tag),
`SHA256SUMS` and the `-musl` files in one folder. Then:

```sh
docker build -t dredgr .
```

Another base image also works. It needs the CA certificates, `tzdata` for `TZ`, and
`ENTRYPOINT ["/dredgr"]` in list form (else `docker stop` cannot stop dredgr cleanly). The
`-gnu` file also needs glibc 2.34 or newer.

**macOS and many connections.** macOS queues 128 waiting connections; Linux 4096. With more
apps at the same instant, raise it: `sudo sysctl kern.ipc.somaxconn=1024`.
