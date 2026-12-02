# syntax=docker/dockerfile:1
# dredgr's image (V12-v, D-C2): the static musl build alone, FROM scratch, for linux/amd64,
# linux/arm64 and linux/arm/v7 (D-440). Built by .github/workflows/release.yml from the
# release's own archives, so the image runs exactly the program the release ships; by hand from
# a folder holding them:
#
#   cp target/package/dredgr-*-linux-musl*.tar.gz target/package/SHA256SUMS <dir>/
#   docker buildx build -f Dockerfile --platform linux/amd64,linux/arm64,linux/arm/v7 -t dredgr <dir>
#
# (`cargo xtask package musl`, `cargo xt package aarch64-unknown-linux-musl` and `cargo xt
# package armv7-unknown-linux-musleabihf` make them; each platform needs only its own.) The build stage runs on the building machine's platform
# and runs nothing of the target's, so no emulator is needed for either.

FROM --platform=$BUILDPLATFORM alpine:3 AS files
ARG TARGETARCH
ARG TARGETVARIANT
RUN apk add --no-cache ca-certificates tzdata
COPY SHA256SUMS dredgr-*-linux-musl*.tar.gz /in/
# The archive for the platform, checked against SHA256SUMS, and unpacked.
RUN set -eu; \
    case "$TARGETARCH/$TARGETVARIANT" in \
        amd64/*) system=x86_64-linux-musl ;; \
        arm64/*) system=aarch64-linux-musl ;; \
        arm/v7) system=armv7-linux-musleabihf ;; \
        *) echo "dredgr is not built for $TARGETARCH $TARGETVARIANT" >&2; exit 1 ;; \
    esac; \
    cd /in; \
    set -- dredgr-*-"$system".tar.gz; \
    if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then echo "need exactly one $system archive, found: $*" >&2; exit 1; fi; \
    sum=$(awk -v f="$1" '$2 == f' SHA256SUMS); \
    if [ -z "$sum" ]; then echo "$1 is not in SHA256SUMS" >&2; exit 1; fi; \
    echo "$sum" | sha256sum -c -; \
    mkdir -p /out/data; \
    tar -xzf "$1" -C /out --strip-components=1; \
    test -x /out/dredgr

FROM scratch
ARG VERSION=unknown
ARG REVISION=unknown
ARG CREATED=1970-01-01T00:00:00Z
COPY --from=files /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=files /usr/share/zoneinfo /usr/share/zoneinfo
COPY --from=files /out/LICENSE /LICENSE
COPY --from=files /out/NOTICE /NOTICE
COPY --from=files /out/dredgr /dredgr
COPY --from=files --chown=9696:9696 /out/data /data
USER 9696:9696
ENV DREDGR_DATA_DIR=/data DREDGR_LISTEN=0.0.0.0:9696
VOLUME /data
EXPOSE 9696
LABEL org.opencontainers.image.title="dredgr" \
      org.opencontainers.image.description="An indexer manager for Sonarr, Radarr and the other *arr apps, in place of Prowlarr" \
      org.opencontainers.image.source="https://github.com/OpusNano/dredgr" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.revision="$REVISION" \
      org.opencontainers.image.created="$CREATED"
ENTRYPOINT ["/dredgr"]
