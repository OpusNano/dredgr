# Installing dredgr

dredgr is one program, `dredgr`, with nothing else to install or run beside it: no database
server, no runtime, no web server. It keeps its state in one folder, the data directory.

## What it runs on

- Linux with glibc 2.34 or newer: Debian 12, Ubuntu 22.04, RHEL 9 and their relatives, and
  newer. Every release is checked to need nothing newer. On:
  - x86-64 (most PCs and servers): `x86_64-linux-gnu`. Built, tested (the replays against
    Prowlarr included) and measured on such a machine;
  - 64-bit ARM (arm64: a Raspberry Pi 3 or newer running a 64-bit system such as Raspberry Pi
    OS 64-bit, ARM NAS boxes, ARM cloud servers): `aarch64-linux-gnu`. Built and tested in an
    emulator; its speed and memory are measured on x86-64 only;
  - 32-bit ARM (armv7 with hardware floating point, "armhf": a Raspberry Pi 2 or newer running
    a 32-bit system such as Raspberry Pi OS 32-bit, older ARM NAS boxes): `armv7-linux-gnueabihf`.
    Built and tested in an emulator only, never yet on such a machine; its speed and memory are
    not measured. The Raspberry Pi 1 and Zero (ARMv6) are not supported.
- Any 64-bit Linux, Alpine and other musl systems included, with the static build, which
  carries its own C library and needs nothing from the system: `x86_64-linux-musl` and
  `aarch64-linux-musl` (the latter, again, tested in an emulator only), and for 32-bit ARM
  `armv7-linux-musleabihf` (emulator only too; see the note below). It is also the one for
  an image built `FROM scratch` and for systems whose glibc is older than 2.34. On a glibc
  system either works. Measured on x86-64, the static build uses about 2 MB less memory and
  spends about 5% more time of its own on a search (the sites' time is the same); take the
  `-gnu` build when an indexer or app is reached by a
  name only the system's name services know, such as a multicast DNS name (`nas.local`): the
  static build reads `/etc/hosts` and asks the DNS servers in `/etc/resolv.conf`, nothing else.
- About 11 MB of memory when idle (9 MB for the static build), around 20 MB with a few dozen
  indexers in use; a few MB of disk for the program and the data directory (plus the log, at
  most 5 MB).
- The 32-bit ARM static build stops working on 19 January 2038: from then on the way it reads
  the clock fails, and the program stops instead of running with a wrong time. The
  `armv7-linux-gnueabihf` build does not have this limit; on 32-bit ARM take that one (it needs
  glibc 2.34, as above) unless the system has no glibc.
- Windows 10 and 11, Windows Server 2016 and newer (64-bit, x86-64; the floor of the Rust
  compiler that builds it): `x86_64-windows`, a zip ("On Windows" below). Built on Linux and
  checked there under Wine, which runs Windows programs on Linux. The release workflow also
  tests it on Windows Server 2025 itself (the tests and the service as below), but runs only
  once the project's repository is public: until then it has not run on Windows itself. Its
  speed and memory are measured on Linux only.
- macOS 11 (Big Sur) or newer on Apple silicon (M1 and later): `arm64-macos`; macOS 10.12
  (Sierra) or newer on Intel Macs: `x86_64-macos` (the floors of the Rust compiler that builds
  them), as `.tar.gz` ("On macOS" below). Built and tested on GitHub's macOS 15 runners by the
  release workflow, which runs only once the project's repository is public: until then
  neither has run on a Mac. Their speed and memory are measured on Linux only.
- Other systems are not built.

## Getting it

A release is two files per system (`<system>` is `x86_64-linux-gnu`, `aarch64-linux-gnu` or
`armv7-linux-gnueabihf`, or `x86_64-linux-musl`, `aarch64-linux-musl` or
`armv7-linux-musleabihf` for the static build; `uname -m` prints `x86_64`, `aarch64` or, on
32-bit ARM, `armv7l`) and a list of checksums:

- `dredgr-<version>-<commit>-<system>.tar.gz`: the program, these guides and the licence;
- `dredgr-<version>-<commit>-<system>.debug.tar.gz`: the program's line tables, only needed to
  read a crash report; leave it out otherwise;
- `SHA256SUMS`.

For Windows the two archives are zips, `dredgr-<version>-<commit>-x86_64-windows.zip` and
`.debug.zip` ("On Windows" below); for macOS see "On macOS".

Check and unpack:

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf dredgr-*-$(uname -m)-linux-gnu.tar.gz   # on 32-bit ARM: dredgr-*-armv7-linux-gnueabihf.tar.gz
sudo install -m 755 dredgr-*/dredgr /usr/local/bin/dredgr
dredgr --version
```

(`-linux-musl` instead of `-linux-gnu` for the static build.) `dredgr --version` names the
version and the commit it was built from.

## Starting it

dredgr needs two things to start: a data directory and an API key. The API key is what Sonarr,
Radarr and the other apps send with every request (the same as Prowlarr's API key); pick a long
random one, for example with `openssl rand -hex 16`.

```sh
mkdir -p /var/lib/dredgr
DREDGR_DATA_DIR=/var/lib/dredgr DREDGR_API_KEY=<your key> dredgr
```

If you are moving from Prowlarr, do not pick a key: import Prowlarr's backup first, which brings
Prowlarr's key, indexers and apps with it ([switching.md](switching.md)).

dredgr then answers on `http://127.0.0.1:9696` (Prowlarr's port). `GET /ping` answers
`{"status":"OK"}` without a key. Only this machine can reach that address; when the apps run
elsewhere (another machine, another container), listen on every address:

```sh
DREDGR_LISTEN=0.0.0.0:9696 DREDGR_DATA_DIR=/var/lib/dredgr DREDGR_API_KEY=<your key> dredgr
```

Every setting, and the config file that can hold them instead: [configuration.md](configuration.md).

dredgr stops cleanly on SIGTERM or SIGINT (Ctrl-C): login sessions and indexer status not
saved yet are saved first, and the store is closed.

## As a systemd service

`/etc/systemd/system/dredgr.service`:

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
EnvironmentFile=/etc/dredgr/env
ExecStart=/usr/local/bin/dredgr
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/dredgr

[Install]
WantedBy=multi-user.target
```

`/etc/dredgr/env` (readable by root only: `chmod 600`) holds the key, so it is not in the
unit file every user can read:

```sh
DREDGR_API_KEY=<your key>
```

Then:

```sh
sudo useradd --system --home /var/lib/dredgr --shell /usr/sbin/nologin dredgr
sudo install -d -o dredgr -g dredgr /var/lib/dredgr
sudo systemctl daemon-reload
sudo systemctl enable --now dredgr
```

After an import of a Prowlarr backup the key is in the store and `/etc/dredgr/env` can be left
out (drop the `EnvironmentFile=` line).

## On Windows

The Windows build is `dredgr.exe` (64-bit), in `dredgr-<version>-<commit>-x86_64-windows.zip`
with `service.ps1`, this guide and the licence. Check the download against `SHA256SUMS` (the
two hashes must be the same, in any case) and unpack it, in PowerShell:

```powershell
(Get-FileHash .\dredgr-*-x86_64-windows.zip).Hash; Select-String x86_64-windows.zip .\SHA256SUMS
Expand-Archive .\dredgr-*-x86_64-windows.zip -DestinationPath .
```

The quickest way to a service is `service.ps1` (next); the rest of this section is what it does,
step by step. Put `dredgr.exe` in `C:\Program Files\dredgr\`, where only administrators can
change it. Its data directory must be given, and should be a folder only
dredgr's account and the administrators can read: the store holds the indexers' passwords,
cookies and API keys. A new folder under `C:\ProgramData` lets every user of the machine read
it until its inherited permissions are removed, as below.

In a console (PowerShell), as yourself:

```powershell
$env:DREDGR_DATA_DIR = "$env:LOCALAPPDATA\dredgr"; $env:DREDGR_API_KEY = '<your key>'
& 'C:\Program Files\dredgr\dredgr.exe'
```

Ctrl-C, Ctrl-Break, closing the window and shutting Windows down stop it cleanly, as SIGTERM
does on Linux.

As a service, started with Windows and running under its own account (`NT SERVICE\dredgr`,
which Windows makes for the service): in PowerShell as administrator, in the unpacked folder,

```powershell
powershell -ExecutionPolicy Bypass -File .\service.ps1 install
```

copies `dredgr.exe` to `C:\Program Files\dredgr\`, creates and starts the service, makes
`C:\ProgramData\dredgr` readable by nobody but the service, SYSTEM and the administrators, and
writes `dredgr.json` there (next) with a new API key, which it prints (`-ApiKey <key>` to give
one, `-Listen 127.0.0.1:9696` to take only this machine's connections). An existing
`dredgr.json` is kept. `.\service.ps1 remove` stops and deletes the service and leaves the
program and its data. By hand, the same is:

```powershell
New-Service -Name dredgr -DisplayName dredgr -Description 'dredgr indexer manager' -StartupType Automatic `
  -BinaryPathName '"C:\Program Files\dredgr\dredgr.exe" service --config C:\ProgramData\dredgr\dredgr.json'
sc.exe config dredgr obj= 'NT SERVICE\dredgr'
New-Item -ItemType Directory C:\ProgramData\dredgr
icacls C:\ProgramData\dredgr /inheritance:r /grant:r 'SYSTEM:(OI)(CI)F' 'Administrators:(OI)(CI)F' 'NT SERVICE\dredgr:(OI)(CI)M'
```

The same from `cmd.exe` with `sc.exe` alone (in PowerShell write `sc.exe`, never `sc`, which
is another command there):

```bat
sc.exe create dredgr binPath= "\"C:\Program Files\dredgr\dredgr.exe\" service --config C:\ProgramData\dredgr\dredgr.json" start= auto obj= "NT SERVICE\dredgr" DisplayName= dredgr
```

`C:\ProgramData\dredgr\dredgr.json` (a service has no environment of its own to give the key
in; the folder keeps the file private):

```json
{
  "data_dir": "C:\\ProgramData\\dredgr",
  "api_key": "<your key>",
  "listen": "0.0.0.0:9696"
}
```

When moving from Prowlarr, import its backup before the first start instead of picking a key
([switching.md](switching.md)): `& 'C:\Program Files\dredgr\dredgr.exe' import <backup.zip>
--config C:\ProgramData\dredgr\dredgr.json`, with `api_key` left out of the file. A Windows
Prowlarr's backups are in `C:\ProgramData\Prowlarr\Backups`; the paths in it are Prowlarr's
and stay so (its backup folder is reported, not taken).

Then `Start-Service dredgr` (or `sc.exe start dredgr`), `Stop-Service dredgr` to stop it; a
stop and Windows shutting down end it as Ctrl-C does. `service` in the command line is what
makes `dredgr.exe` talk to the service manager; without it, it runs in the console. A start that
fails (the port taken, a store that does not open) stops the service with service-specific
error 1 (`sc.exe query dredgr`); why is in `C:\ProgramData\dredgr\logs\dredgr.txt`. A restore
(`POST /restore`) starts dredgr again inside the same process, so the service keeps running.
To have Windows start it again after a crash: `sc.exe failure dredgr reset= 86400 actions=
restart/60000`.

For the *arr apps on other machines to reach it, Windows' firewall must let the port in, as
administrator: `New-NetFirewallRule -DisplayName dredgr -Direction Inbound -Protocol TCP
-LocalPort 9696 -Action Allow`.

Checked under Wine on Linux for every release: the console run with Ctrl-C, the service's
create, start, stop, restore and failed start through Wine's service manager. On Windows
itself (Windows Server 2025, in the release workflow, once the repository is public): the
tests, and `service.ps1` with the service's account, the folder's permissions, stops and a
failed start. Windows shutting down with the service running is handled as a stop, but only
its handler is tested, as is closing the console window.

## On macOS

`dredgr-<version>-<commit>-arm64-macos.tar.gz` is for Apple silicon, `-x86_64-macos.tar.gz`
for Intel Macs (`uname -m` prints which); each holds `dredgr`, `dredgr.plist`, these guides and
the licence, and the `.debug.tar.gz` beside it the line tables (`dredgr.dSYM`). dredgr is
signed only ad hoc, not notarised by Apple (that takes a paid Apple developer account): macOS
refuses to start it when it was downloaded with a web browser, which marks the file. Download
with `curl -LO <link>` in Terminal, which does not, or remove the mark before unpacking. In
Terminal:

```sh
xattr -d com.apple.quarantine dredgr-*-macos.tar.gz 2>/dev/null   # only if a browser downloaded it
grep " dredgr-.*-$(uname -m)-macos.tar.gz$" SHA256SUMS | shasum -a 256 --check
tar -xzf dredgr-*-$(uname -m)-macos.tar.gz
sudo mkdir -p /usr/local/bin
sudo install -m 755 dredgr-*/dredgr /usr/local/bin/dredgr
dredgr --version
```

Started by hand it is as on Linux ("Starting it"; Ctrl-C stops it cleanly). To have it start
when you log in, and again if it fails, it runs as a launchd job of your user, with its data
in `~/Library/Application Support/dredgr`, a folder only you can read (the store holds the
indexers' passwords, cookies and API keys):

```sh
data="$HOME/Library/Application Support/dredgr"
mkdir -p "$data" ~/Library/LaunchAgents && chmod 700 "$data"
key=$(openssl rand -hex 16); echo "API key: $key"
printf '{\n  "data_dir": "%s",\n  "api_key": "%s",\n  "listen": "127.0.0.1:9696"\n}\n' "$data" "$key" >"$data/dredgr.json"
sed "s|/Users/YOU|$HOME|g" dredgr-*/dredgr.plist >~/Library/LaunchAgents/io.github.opusnano.dredgr.plist
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/io.github.opusnano.dredgr.plist
```

`dredgr.json` holds the key, so it is in no file other users can read. `"listen":
"0.0.0.0:9696"` lets the apps on other machines in (if the macOS firewall is on, it asks once
whether dredgr may accept incoming connections). When moving from Prowlarr, import its backup
before the `launchctl bootstrap` instead of picking a key ([switching.md](switching.md)):
`dredgr import <backup.zip> --config "$data/dredgr.json"`, with `api_key` left out of the
file. A Prowlarr on a Mac keeps its backups in `~/.config/Prowlarr/Backups`.

Then, with `job=gui/$(id -u)/io.github.opusnano.dredgr`: `launchctl kill SIGTERM $job` stops it
cleanly (as SIGTERM on Linux; a clean stop is not followed by a start, a failure is, ten
seconds later), `launchctl kickstart $job` starts it again, `launchctl print $job` shows its
state and last exit code, and `launchctl bootout $job` stops it and removes the job until the
next `bootstrap` (delete the plist to keep it from starting at the next login). A start that
fails (the port taken, a store that does not open) exits with status 1; why is in
`logs/dredgr.txt` in the data directory, or for what comes before the log opens, `launchd.err`
there. A launchd job of your user runs only while you are logged in.

macOS lets 128 connections wait to be accepted, where Linux lets 4096: with more than 128
apps connecting in the same instant, the rest wait a second. `sudo sysctl
kern.ipc.somaxconn=1024` raises it until the Mac restarts.

Checked on GitHub's macOS 15 runners (Apple silicon and Intel) for every release, once the
repository is public: the tests, the package (signature, line tables, the libraries it needs:
macOS's own only, the oldest macOS it starts on), and these commands, with a stop, a second
start on the same store and a failed start. Not yet run on a Mac.

## In a container

The image `ghcr.io/opusnano/dredgr` is the static build alone, `FROM scratch`, with the CA
certificates and the zone files beside it: for x86-64, arm64 and 32-bit ARM (`linux/arm/v7`;
Docker takes the machine's). The 32-bit ARM image carries the static build, so it stops
working in January 2038 (above).
It runs as user 9696, not as root, keeps everything in `/data`, listens on port 9696 and needs
no config file: the variables give everything ([configuration.md](configuration.md)). Its tags:
`1.2` (the newest 1.2.x), `1` (the newest 1.x) and `latest`.

```sh
sudo install -d -o 9696 -g 9696 /srv/dredgr
docker run -d --name dredgr --restart unless-stopped \
  -v /srv/dredgr:/data -p 9696:9696 \
  -e DREDGR_API_KEY=<your key> -e TZ=Europe/Amsterdam \
  ghcr.io/opusnano/dredgr:1
```

Or with Compose, next to Sonarr and Radarr (they reach it at `http://dredgr:9696`):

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

The data directory on the host must belong to the user the container runs as, since dredgr
writes its store, key and log there. That is 9696, or the user given with `--user 1000:1000`
(Compose: `user: "1000:1000"`): the image runs as any user it is given, so the folder can keep
the owner the machine's other apps use. Set `TZ` to the zone the machine is in when sites show
dates in local time; without it dredgr uses UTC and says so at start.

Moving from Prowlarr ([switching.md](switching.md)): before dredgr's first start, copy the
backup into that directory and import it with

```sh
docker run --rm -v /srv/dredgr:/data ghcr.io/opusnano/dredgr:1 import /data/<backup>.zip
```

then leave `DREDGR_API_KEY` out of `docker run` and the Compose file: the key comes from the
backup, and the apps already hold it (a key given at start wins over the imported one).

`docker stop` stops it cleanly: dredgr is the container's first process and saves what it
holds on SIGTERM, as outside a container. There is no shell in the image (`docker exec ... sh`
does not work); `docker logs dredgr` shows the log, and the file is in the data directory.

The image looks names up the way Alpine's programs do: in `/etc/hosts`, then through the DNS
servers in `/etc/resolv.conf` (both provided by Docker). It does not read `nsswitch.conf`, so a
host name that only multicast DNS knows (`nas.local`) is not found: give such an indexer or app
by address, or add the name to `/etc/hosts` (`--add-host` in `docker run`, `extra_hosts` in
Compose). Names of other containers on the same Docker network work, as they come from
Docker's DNS.

Each image and release archive carries a signed record of the workflow run that built it from
which commit (GitHub's build provenance); with GitHub's command-line tool:
`gh attestation verify oci://ghcr.io/opusnano/dredgr:1 --owner OpusNano`, or `gh attestation
verify <archive> --owner OpusNano`.

### Building the image yourself

The repository's `Dockerfile`, at the release's tag, builds the same image from the release's
own files. Put it in a folder with `SHA256SUMS` and the static archives
(`dredgr-*-x86_64-linux-musl.tar.gz`, `dredgr-*-aarch64-linux-musl.tar.gz`,
`dredgr-*-armv7-linux-musleabihf.tar.gz`, or only the one for the machine); it checks the
archive against `SHA256SUMS` before using it:

```sh
docker build -t dredgr .                                                 # the machine's
docker buildx build --platform linux/amd64,linux/arm64,linux/arm/v7 -t <registry>/dredgr --push .  # all
```

Then `dredgr` in place of `ghcr.io/opusnano/dredgr:1` above. Any other image works if it has:

- for the `-gnu` build, glibc 2.34 or newer with `libgcc_s.so.1` (the program needs `libc`,
  `libm` and `libgcc_s`): Debian 12, Ubuntu 22.04 and newer, or a "distroless" image with the
  C libraries; the static (`-musl`) build needs no C library from the image, Alpine's included;
- the CA certificates, at one of the usual places (`/etc/ssl/certs/ca-certificates.crt` on
  Debian and Alpine, `/etc/pki/tls/certs/ca-bundle.crt` on RHEL) or wherever `SSL_CERT_FILE`
  points; without them no indexer is reached over HTTPS, and adding one says so;
- the zone files (`/usr/share/zoneinfo`, `tzdata`) for `TZ`;
- `/etc/hosts` and `/etc/resolv.conf`, which Docker provides;
- `ENTRYPOINT` in the list form (`ENTRYPOINT ["/dredgr"]`): in the shell form a shell is the
  first process, does not pass SIGTERM on, and Docker kills dredgr after 10 s.

dredgr needs nothing else from the image: no shell, no `/dev` or `/proc` files, no other
program.

## Unraid

The template is `packaging/unraid/dredgr.xml` in the repository. Until Community Applications
lists it, add it by hand: in Unraid's terminal (the `>_` icon at the top),

```sh
curl -fsSL -o /boot/config/plugins/dockerMan/templates-user/my-dredgr.xml \
  https://raw.githubusercontent.com/OpusNano/dredgr/main/packaging/unraid/dredgr.xml
```

then Docker, Add Container, and `dredgr` under the user templates. It runs the image as
`nobody:users` (99:100, `--user 99:100` in its extra parameters), not as root, on port 9696, with
its data in `/mnt/user/appdata/dredgr`. Unraid makes that folder on the first start and gives it
to `nobody:users`; Tools, New Permissions (or Docker Safe New Permissions) keeps it so. A folder
made another way must belong to them too: `chown -R 99:100 /mnt/user/appdata/dredgr`. Give an
API key in the template (Unraid sets `TZ` itself), or import a Prowlarr backup first.

Moving from Prowlarr: make a backup in Prowlarr (System, Backup), stop Prowlarr's container, and
before dredgr's first start, in Unraid's terminal:

```sh
mkdir -p /mnt/user/appdata/dredgr
cp /mnt/user/<where it is>/prowlarr_backup_<date>.zip /mnt/user/appdata/dredgr/
chown -R 99:100 /mnt/user/appdata/dredgr
docker run --rm --user 99:100 -v /mnt/user/appdata/dredgr:/data \
  ghcr.io/opusnano/dredgr:latest import /data/prowlarr_backup_<date>.zip
```

Then add the container with the API key left empty: the backup's key is used, and the apps,
which hold it already, keep working on port 9696 ([switching.md](switching.md)). A URL base
Prowlarr had comes along: add it to the template's WebUI field
(`http://[IP]:[PORT:9696]/prowlarr/`). The template has no other variable on purpose: one given
there wins over what the import brought and over the GUI's settings, which is where the rest
are changed. The image has no shell, so the container's Console does not open; its Logs do.

## TrueNAS SCALE

TrueNAS SCALE 24.10 and later runs it as a custom app. First a dataset for its data: Datasets,
Add Dataset (for example `apps/dredgr` on the pool `tank`), Dataset Preset `Apps`, which gives it
to the `apps` user (568:568). Then Apps, Discover Apps, the menu beside Custom App, Install via
YAML, with:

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

The `user:` line runs it as `apps`, the owner of the dataset; if the dataset belongs to another
user, give that one's numbers there instead (System, Shell: `ls -ldn /mnt/tank/apps/dredgr`).

Moving from Prowlarr: copy Prowlarr's backup into the dataset (a share, or System, Shell), and
before installing the app, in System, Shell:

```sh
sudo docker run --rm --user 568:568 -v /mnt/tank/apps/dredgr:/data \
  ghcr.io/opusnano/dredgr:1 import /data/prowlarr_backup_<date>.zip
```

then install it without the `DREDGR_API_KEY` line: the backup's key is used.

TrueNAS CORE (FreeBSD) is not supported: dredgr is built for Linux only.

## What is in the data directory

- `dredgr.db` (and, while dredgr runs, its journal `dredgr.db-wal`): the store: indexers, apps,
  tags, proxies, settings set through the API, login sessions, history. Only its owner can read
  it: it holds the indexers' credentials. It must be on a local disk, not a network share;
- `link.key`: the key that seals the download links dredgr gives the apps; without it, the
  links the apps hold stop working;
- `definitions/custom/`: your own definition files (they come before the downloaded ones);
- `definitions/upstream/`: the definitions dredgr downloads every 24 h;
- `logs/`: `dredgr.txt` and up to four older files of 1 MB each (`dredgr.1.txt` the newest);
- `backups/`: the scheduled backups, one a week kept four weeks by default
  ([configuration.md](configuration.md#backups)).

Back it all up with `GET /dredgr/v1/backup` (a zip; [api.md](api.md)), restore with
`POST /dredgr/v1/restore` or, with dredgr stopped, `dredgr restore <backup.zip>`. Copying the
folder while dredgr is stopped works too.

## Upgrading

Stop dredgr, replace the program, start it. A newer version brings the store up to date at its
first start, after copying it to `dredgr.db.v<N>.bak`. An older version refuses a store a newer
one has changed (it says so and changes nothing): to go back, start the older version on that
copy or restore a backup made before.

## HTTPS and reverse proxies

dredgr serves plain HTTP only, by design: a reverse proxy does certificates, their renewal and
HTTP/2 better, and dredgr holds your trackers' passwords and cookies, so it should not face the
internet by itself. Keep it on your LAN (the default listens on this machine only), or put a
reverse proxy with a sign-in in front. Under a path such as `/dredgr`, set the URL base to it
(`DREDGR_URL_BASE=/dredgr`) and have the proxy pass the path unchanged (no prefix stripping).
The proxy must not buffer `/dredgr/v1/events` (the GUI's live updates, server-sent events);
dredgr sends `X-Accel-Buffering: no`, Caddy and Traefik stream it without being told. dredgr
reaches the sites themselves over HTTPS, checking their certificates against the system's CA
certificates. The apps on the same machine or network can keep using `http://<host>:9696`.

Caddy (gets and renews the certificate itself):

```caddyfile
dredgr.example.org {
	reverse_proxy 127.0.0.1:9696
}
# or under a path, with DREDGR_URL_BASE=/dredgr:
example.org {
	handle /dredgr* {
		reverse_proxy 127.0.0.1:9696
	}
}
```

Traefik (labels on the Compose service above; a `websecure` entry point and a `le` certificate
resolver in Traefik's own configuration):

```yaml
    labels:
      - traefik.enable=true
      - traefik.http.routers.dredgr.rule=Host(`dredgr.example.org`)
      # or under a path, with DREDGR_URL_BASE=/dredgr:
      # - traefik.http.routers.dredgr.rule=Host(`example.org`) && PathPrefix(`/dredgr`)
      - traefik.http.routers.dredgr.entrypoints=websecure
      - traefik.http.routers.dredgr.tls.certresolver=le
      - traefik.http.services.dredgr.loadbalancer.server.port=9696
```

nginx (the certificate from certbot or similar):

```nginx
location /dredgr/ {                      # or "location /" without a URL base
    proxy_pass http://127.0.0.1:9696;    # no path after the port: the path passes unchanged
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_http_version 1.1;
    proxy_buffering off;                 # /dredgr/v1/events streams
}
```

Signing in behind a proxy: with the method `forms`, the proxy passes `X-Forwarded-Proto: https`
(or `Forwarded: proto=https`) so that the login's cookie is marked `Secure`, and the host the
browser named (`Host`, or `X-Forwarded-Host`): a sign-in or a change whose `Origin` is not that
host is refused. A request that came through a proxy (it carries `X-Forwarded-For` or `Forwarded`)
is never let in as local under "not for local addresses": it signs in. Failed sign-ins are
counted per browser by the last `X-Forwarded-For` entry when the proxy runs on dredgr's machine.
For a proxy that signs users in itself (Authelia, an SSO, basic auth at the proxy), choose the
method `external`: the GUI then asks for the API key once, as it does with `none`.

## The log

Lines go to standard output and to `logs/dredgr.txt` in the data directory. `info` is the
default level; `DREDGR_LOG_LEVEL=debug` adds a line for every request the apps make and every
query and grab an indexer is asked. API keys, passwords, cookies and passkeys are not written to
the log.
