#!/bin/sh
set -e
mkdir -p /var/lib/6529-ai/host/sessions/work-1
truncate -s 2147483648 /var/lib/6529-ai/host/sessions/work-1/workspace.ext4
mkfs.ext4 -q -F -m 0 -L workspace -E root_owner=1000:1000 /var/lib/6529-ai/host/sessions/work-1/workspace.ext4
ip tuntap add dev fc6529t3 mode tap
sysctl -q -w net.ipv6.conf.fc6529t3.disable_ipv6=1 || true
ip addr add 10.65.0.13/30 dev fc6529t3
ip link set fc6529t3 up
nft add element inet ai6529 sessions '{ "fc6529t3" . 10.65.0.14 }'
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh '+cpu +memory +pids' /sys/fs/cgroup/cgroup.subtree_control
mkdir -p /sys/fs/cgroup/ai6529
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh '+cpu +memory +pids' /sys/fs/cgroup/ai6529/cgroup.subtree_control
mkdir -p /sys/fs/cgroup/ai6529/work-1
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh '150000 100000' /sys/fs/cgroup/ai6529/work-1/cpu.max
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh 4362076160 /sys/fs/cgroup/ai6529/work-1/memory.max
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh 0 /sys/fs/cgroup/ai6529/work-1/memory.swap.max
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh 18 /sys/fs/cgroup/ai6529/work-1/pids.max
nft delete element inet ai6529 sessions '{ "fc6529t3" . 10.65.0.14 }' || true
ip link del fc6529t3 || true
rmdir /sys/fs/cgroup/ai6529/work-1 || true
rm -rf /var/lib/6529-ai/host/sessions/work-1
