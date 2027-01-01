#!/bin/sh
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Runs sshd for Git over SSH in the Slath image. Host keys persist in
# /etc/ssh/keys (mount a volume there); they're generated on first start.
set -eu

keys=/etc/ssh/keys
mkdir -p "$keys"
for type in ed25519 ecdsa rsa; do
    if [ ! -f "$keys/ssh_host_${type}_key" ]; then
        ssh-keygen -q -t "$type" -N "" -f "$keys/ssh_host_${type}_key"
    fi
    chmod 0600 "$keys/ssh_host_${type}_key"
done
cat >/etc/ssh/sshd_config.d/00-host-keys.conf <<CONF
HostKey $keys/ssh_host_ed25519_key
HostKey $keys/ssh_host_ecdsa_key
HostKey $keys/ssh_host_rsa_key
CONF

# sshd refuses an address for minutes after a few failed attempts. Through a
# published port, many clients can arrive with the same one: with Docker, those
# on the same machine have the address of the container's gateway, and with
# rootless Podman, all of them have the container's own. One client whose key
# Slath doesn't know yet would then lock out everybody. So these addresses get
# no penalty; clients with an address of their own still do. Keys can't be
# guessed, and MaxStartups still limits how many clients sign in at once.
shared=$(hostname -I)
# The kernel's table has IPv4 addresses as hexadecimal numbers, last byte first.
while read -r _ destination gateway _; do
    [ "$destination" = 00000000 ] && [ "$gateway" != 00000000 ] || continue
    rest=${gateway#??} d=${gateway%??????}
    c=${rest%????} rest=${rest#??}
    b=${rest%??} a=${rest#??}
    shared="$shared $((0x$a)).$((0x$b)).$((0x$c)).$((0x$d))"
done </proc/net/route
# In the one for IPv6, they have 32 digits. The prefix length comes second.
none=00000000000000000000000000000000
if [ -r /proc/net/ipv6_route ]; then
    while read -r destination length _ _ gateway _; do
        [ "$destination$length" = "${none}00" ] && [ "$gateway" != "$none" ] || continue
        shared="$shared $(echo "$gateway" | sed 's/..../&:/g; s/:$//')"
    done </proc/net/ipv6_route
fi
# Without a network, there is none.
# shellcheck disable=SC2086 # one word for each address
echo "PerSourcePenaltyExemptList $(echo ${shared:-none} | tr ' ' ',')" \
    >/etc/ssh/sshd_config.d/10-shared-addresses.conf
exec /usr/sbin/sshd -D -e "$@"
