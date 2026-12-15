# The image release binaries are built in (ADR-020): the oldest release
# on the host spec's runtime list, so the binary needs its glibc (2.35)
# at most and loads on every newer one. cross 0.2.5 builds it from
# Cross.toml's `dockerfile` and runs cargo in it with the host's
# toolchain mounted:
# https://github.com/cross-rs/cross/blob/v0.2.5/docs/cross_toml.md#targettargetdockerfile
# Pinned by digest (sb-L8): a tag can be moved to another image, a digest
# can't. It is the multi-architecture index's digest of ubuntu:22.04,
# which Renovate moves with build/qemu.Dockerfile's beside it, the tag
# never (ADR-026).
# https://docs.docker.com/reference/dockerfile/#from
#
# The packages come from Ubuntu's snapshot of its archive
# (https://snapshot.ubuntu.com/) at the end of the day the image was
# made, the date of its serial (/etc/cloud/build.info), so a build of one
# digest installs the same versions whenever it runs, and a new digest
# brings its own date: the snapshot has the image's libc6, and the
# libc6-dev of it. The snapshot covers the archive's pockets, -security
# included.
#
# The snapshot is served over HTTPS only, and the image has no CA
# certificates: a first stage installs Ubuntu's ca-certificates from the
# archive, and only its bundle is copied into the image; apt still checks
# every index against the archive's signed InRelease (ubuntu-keyring).
# https://docs.docker.com/build/building/multi-stage/
FROM ubuntu:22.04@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb AS ca
ARG DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*

FROM ubuntu:22.04@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb
ARG DEBIAN_FRONTEND=noninteractive
COPY --from=ca /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
# gcc and libc6-dev: the C compiler and glibc headers aws-lc-sys builds
# with, and the linker cargo calls (`cc`).
# gcc-aarch64-linux-gnu and libc6-dev-arm64-cross: the same for arm64,
# with Ubuntu's arm64 glibc (the same 2.35).
RUN day=$(sed -n -E 's/^serial: ([0-9]{8})(\.[0-9]+)?$/\1/p' /etc/cloud/build.info) \
 && [ -n "$day" ] \
 && sed -i -E "s#^deb http://(archive|security)\.ubuntu\.com/ubuntu/? #deb https://snapshot.ubuntu.com/ubuntu/${day}T235959Z/ #" \
      /etc/apt/sources.list \
 && ! grep -Eq '^deb http://' /etc/apt/sources.list \
 && apt-get update \
 && apt-get install -y --no-install-recommends \
      gcc libc6-dev gcc-aarch64-linux-gnu libc6-dev-arm64-cross \
 && rm -rf /var/lib/apt/lists/*
# cargo's linker and the cc crate's compiler and archiver for arm64, as
# cross's own aarch64 image sets them (cc would also derive them from the
# `aarch64-linux-gnu` prefix; set here so the build doesn't depend on it):
# https://doc.rust-lang.org/cargo/reference/config.html#targettriplelinker
# https://docs.rs/cc/1.10.0/cc/#external-configuration-via-environment-variables
ENV CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \
    AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar
