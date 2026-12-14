#!/bin/bash
# Creates a libvirt-style 'virbr0' NAT bridge with dnsmasq DHCP (192.168.122.0/24)
# without systemd/libvirtd, for mkqnximage's '-netdev bridge,br=virbr0'. Idempotent. Run with sudo.
# Needs: iproute2, iptables, dnsmasq (dnsmasq-base), bridge-utils (brctl is used by mkqnximage --run),
# and QEMU's bridge helper allowed to use virbr0 (this script adds 'allow virbr0' to /etc/qemu/bridge.conf).
# Skip it if virbr0 already exists, e.g. from libvirt's default network.
set -e
export PATH=$PATH:/usr/sbin:/sbin
for c in ip iptables dnsmasq sysctl; do command -v $c >/dev/null || { echo "setup-virbr0: missing $c" >&2; exit 1; }; done
mkdir -p /var/lib/misc /etc/qemu
grep -qsx "allow virbr0" /etc/qemu/bridge.conf || echo "allow virbr0" >> /etc/qemu/bridge.conf
ip link show virbr0 >/dev/null 2>&1 || { ip link add virbr0 type bridge; }
ip addr show virbr0 | grep -q 192.168.122.1 || ip addr add 192.168.122.1/24 dev virbr0
ip link set virbr0 up
sysctl -qw net.ipv4.ip_forward=1
iptables -t nat -C POSTROUTING -s 192.168.122.0/24 ! -d 192.168.122.0/24 -j MASQUERADE 2>/dev/null || \
  iptables -t nat -A POSTROUTING -s 192.168.122.0/24 ! -d 192.168.122.0/24 -j MASQUERADE
iptables -C FORWARD -i virbr0 -j ACCEPT 2>/dev/null || iptables -I FORWARD -i virbr0 -j ACCEPT
iptables -C FORWARD -o virbr0 -j ACCEPT 2>/dev/null || iptables -I FORWARD -o virbr0 -j ACCEPT
pgrep -f 'dnsmasq.*virbr0' >/dev/null || dnsmasq --strict-order --bind-interfaces --except-interface=lo \
  --interface=virbr0 --listen-address=192.168.122.1 --dhcp-range=192.168.122.2,192.168.122.254 \
  --dhcp-leasefile=/var/lib/misc/virbr0.leases --pid-file=/run/virbr0-dnsmasq.pid --dhcp-no-override --conf-file=
echo "virbr0 ready"; ip -br addr show virbr0
