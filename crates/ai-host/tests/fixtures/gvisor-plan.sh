#!/bin/sh
set -e
mkdir -p /var/lib/6529-ai/host/sessions/work-1
mkdir -p /var/lib/6529-ai/host/sessions/work-1/bundle
mkdir -p /var/lib/6529-ai/host/sessions/work-1/workspace
truncate -s 2147483648 /var/lib/6529-ai/host/sessions/work-1/workspace.ext4
rm -rf /var/lib/6529-ai/host/sessions/work-1/staging
mkdir -p /var/lib/6529-ai/host/sessions/work-1/staging
tar -xf /var/lib/6529-ai/host/checkpoints/abc.tar -C /var/lib/6529-ai/host/sessions/work-1/staging
mkfs.ext4 -q -F -m 0 -L workspace -E root_owner=1000:1000 -d /var/lib/6529-ai/host/sessions/work-1/staging /var/lib/6529-ai/host/sessions/work-1/workspace.ext4
rm -rf /var/lib/6529-ai/host/sessions/work-1/staging
mount -o loop,nosuid,nodev /var/lib/6529-ai/host/sessions/work-1/workspace.ext4 /var/lib/6529-ai/host/sessions/work-1/workspace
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
/usr/local/bin/runsc --root=/run/ai6529/runsc --platform=systrap --network=sandbox --overlay2=root:memory delete --force work-1 || true
/usr/local/bin/runsc --root=/run/ai6529/runsc --platform=systrap --network=sandbox --overlay2=root:memory create --bundle=/var/lib/6529-ai/host/sessions/work-1/bundle --pid-file=/var/lib/6529-ai/host/sessions/work-1/runsc.pid work-1
/usr/local/bin/runsc --root=/run/ai6529/runsc --platform=systrap --network=sandbox --overlay2=root:memory start work-1
/usr/local/bin/runsc --root=/run/ai6529/runsc --platform=systrap --network=sandbox --overlay2=root:memory delete --force work-1 || true
nft delete element inet ai6529 sessions '{ "v6529h3" . 10.65.0.14 }' || true
ip netns del ai6529-3 || true
ip link del v6529h3 || true
umount /var/lib/6529-ai/host/sessions/work-1/workspace || true
rm -rf /var/lib/6529-ai/host/sessions/work-1
