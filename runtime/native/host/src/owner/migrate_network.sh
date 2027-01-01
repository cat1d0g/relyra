sudo -n rm -f /etc/profile.d/lyra-proxy-lab.sh &&
if ! ip -4 route show default | grep -q 'via 192.0.2.1'; then
  sudo -n install -m 600 /dev/null /etc/netplan/90-lyra.yaml &&
  printf '%s\n' 'network:' '  version: 2' '  ethernets:' '    offline:' '      routes: [{to: default, via: 192.0.2.1}]' '      nameservers: {addresses: [192.0.2.1]}' | sudo -n tee /etc/netplan/90-lyra.yaml >/dev/null &&
  sudo -n netplan generate && sudo -n networkctl reload
fi
