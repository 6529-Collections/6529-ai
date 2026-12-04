#!/bin/sh
set -e
ip tuntap add dev fc6529t3 mode tap
sysctl -q -w net.ipv6.conf.fc6529t3.disable_ipv6=1 || true
ip addr add 10.65.0.13/30 dev fc6529t3
ip link set fc6529t3 up
nft add element inet ai6529 sessions '{ "fc6529t3" . 10.65.0.14 }'
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh '+cpu +memory +pids' /sys/fs/cgroup/cgroup.subtree_control
mkdir -p /sys/fs/cgroup/ai6529
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh '+cpu +memory +pids' /sys/fs/cgroup/ai6529/cgroup.subtree_control
mkdir -p /sys/fs/cgroup/ai6529/s1
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh '150000 100000' /sys/fs/cgroup/ai6529/s1/cpu.max
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh 1140850688 /sys/fs/cgroup/ai6529/s1/memory.max
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh 0 /sys/fs/cgroup/ai6529/s1/memory.swap.max
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh 18 /sys/fs/cgroup/ai6529/s1/pids.max
sh -c 'printf '\''%s'\'' "$1" > "$2"' sh 4242 /sys/fs/cgroup/ai6529/s1/cgroup.procs
rmdir /sys/fs/cgroup/ai6529/s1 || true
nft delete element inet ai6529 sessions '{ "fc6529t3" . 10.65.0.14 }' || true
ip link del fc6529t3 || true
