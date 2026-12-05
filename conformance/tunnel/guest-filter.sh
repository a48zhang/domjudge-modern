#!/bin/sh
# Test-only. Invoke from a no-NIC disposable guest with nftables loaded.
set -eu
case "$1" in
    on)
        nft -f - <<'RULES'
add table ip6 dj_tunnel_probe
add chain ip6 dj_tunnel_probe output { type filter hook output priority 0; policy accept; }
add rule ip6 dj_tunnel_probe output ip6 saddr ::1 ip6 daddr ::1 udp sport 41321 udp dport 41322 counter drop
add rule ip6 dj_tunnel_probe output ip6 saddr ::1 ip6 daddr ::1 udp sport 41322 udp dport 41321 counter drop
RULES
        ;;
    off)
        if nft list table ip6 dj_tunnel_probe >/dev/null 2>&1; then
            nft delete table ip6 dj_tunnel_probe
        fi
        ;;
    count)
        nft list table ip6 dj_tunnel_probe | awk '{for(i=1;i<NF;i++) if($i=="packets") print $(i+1)}'
        ;;
    *) exit 2 ;;
esac
