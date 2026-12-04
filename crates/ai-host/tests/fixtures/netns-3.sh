#!/bin/sh
set -e
ip netns add ai6529-3
ip link add v6529h3 type veth peer name v6529g3
ip link set v6529g3 netns ai6529-3
sysctl -q -w net.ipv6.conf.v6529h3.disable_ipv6=1 || true
ip addr add 10.65.0.13/30 dev v6529h3
ip link set v6529h3 up
ip -n ai6529-3 addr add 10.65.0.14/30 dev v6529g3
ip -n ai6529-3 link set v6529g3 up
ip -n ai6529-3 link set lo up
ip -n ai6529-3 route add default via 10.65.0.13
nft add element inet ai6529 sessions '{ "v6529h3" . 10.65.0.14 }'
nft delete element inet ai6529 sessions '{ "v6529h3" . 10.65.0.14 }' || true
ip netns del ai6529-3 || true
ip link del v6529h3 || true
