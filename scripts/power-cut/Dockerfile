# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# QEMU, a kernel, and in /guest the file system of a virtual machine that runs
# a Slath image. Built and used by scripts/power_cut.py.

ARG SLATH=slath:test
FROM ${SLATH} AS guest
USER root
RUN apt-get update \
    && apt-get install -y --no-install-recommends iproute2 kmod strace \
    && rm -rf /var/lib/apt/lists/*

FROM docker.io/library/debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        btrfs-progs e2fsprogs initramfs-tools linux-image-cloud-amd64 \
        qemu-system-x86 xfsprogs \
    && rm -rf /var/lib/apt/lists/*
COPY --from=guest / /guest
RUN cp -a /usr/lib/modules /guest/usr/lib/
COPY --chmod=0755 guest-init /guest/power-cut-init
COPY --chmod=0755 machine /usr/local/bin/machine
WORKDIR /machine
ENTRYPOINT ["machine"]
