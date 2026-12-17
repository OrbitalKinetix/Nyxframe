# Nyxframe (Rust): one static musl binary, built on Alpine 3.20 and run on
# the Alpine release in ALPINE (the runtime needs Node 22+, see below).
#
# ALPINE is kept on the newest stable release by nyx-baseup (rust/baseup,
# daily cron on the host): it rebuilds only the runtime stage on the new
# release with BINARY_FROM=web-stack-nyxframe:latest (the running image's
# binary, no Rust compile), tests it, swaps it in, and bumps this line.
# A plain build (BINARY_FROM=build) compiles the binary from source.
ARG ALPINE=3.25
ARG BINARY_FROM=build
FROM rust:1-alpine3.20 AS build
# openssl: passkeys (webauthn-rs), linked statically into the musl binary.
RUN apk add --no-cache musl-dev build-base openssl-dev openssl-libs-static pkgconf perl
ENV OPENSSL_STATIC=1
WORKDIR /src
# This machine has ~7 GB of RAM: keep the release build to a few jobs
# (compose can pass BUILD_JOBS when the build gets its own memory cap).
ARG BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=$BUILD_JOBS
COPY Cargo.toml Cargo.lock ./
COPY server server
COPY core core
COPY player player
COPY forms forms
COPY web web
COPY ml ml
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    cargo build --release -p nyxframe && cp target/release/nyxframe /usr/local/bin/nyxframe

FROM ${BINARY_FROM} AS bin

FROM alpine:${ALPINE}
# yt-dlp from pip (so plugins load), on the NIGHTLY channel (PyPI pre-release
# "<date>.<time>.dev0", pinned exactly so its dependencies stay on stable
# releases; the server's ytdlp_update job keeps it on the newest nightly), with
# the bgutil PO-token plugin, and
# a JavaScript runtime: YouTube's signed-in / age-restricted
# videos need both (n-challenge + GVS PO token). The challenges run on
# Alpine's nodejs. yt-dlp raises the Node it accepts over time (22+ since
# December 2026, when Alpine 3.20's Node 20 was "unsupported" and YouTube
# imports got storyboard images only: "Requested format is not
# available"). The last line below fails the build in that case; the
# server fetches its own Node meanwhile (server/src/jsruntime.rs) and
# nyx-baseup moves ALPINE to a release with a newer one. yt-dlp deprecated bun (yt-dlp issue 16766), and
# measured in this image Node costs the same (~460 MB peak, ~4.4 s per solve)
# with a smaller install. The token server is the
# bgutil provider already running on the host (:4416, host network).
RUN apk add --no-cache ffmpeg mesa-va-gallium libva-utils zip curl ca-certificates tzdata python3 nodejs libstdc++ libgcc \
 && python3 -m venv /opt/ytdlp \
 && V=$(/opt/ytdlp/bin/pip index versions --pre yt-dlp 2>/dev/null | sed -n 's/^yt-dlp (\(.*\))$/\1/p') \
 && echo "yt-dlp nightly: ${V:-unknown}" \
 && /opt/ytdlp/bin/pip install --no-cache-dir -q -U "yt-dlp[default]${V:+==$V}" bgutil-ytdlp-pot-provider \
 && ln -s /opt/ytdlp/bin/yt-dlp /usr/local/bin/yt-dlp \
 && printf '%s\n' '--js-runtimes node' '--extractor-args youtubepot-bgutilhttp:base_url=http://127.0.0.1:4416' > /etc/yt-dlp.conf \
 && yt-dlp --version && node --version \
 && { yt-dlp -v 2>&1 || true; } | grep 'JS runtimes: node-[0-9.]*$'
COPY --from=bin /usr/local/bin/nyxframe /usr/local/bin/nyxframe
EXPOSE 8788
CMD ["nyxframe"]
