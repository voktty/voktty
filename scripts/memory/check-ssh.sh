#!/bin/bash
# Run from the repository root with sudo bash scripts/memory/check-ssh.sh
set -euo pipefail
exec unshare --net --mount --pid --fork bash <<'ISOLATED'
set -euo pipefail
[[ $EUID == 0 && $$ == 1 && $(ip -o link show | wc -l) == 1 ]]
mount --make-rprivate /
mount -t tmpfs -o mode=1777 tmpfs /tmp
mount -t tmpfs -o mode=1777 tmpfs /dev/shm
mount -t tmpfs tmpfs /run
mkdir -m 755 /run/sshd
mknod -m 666 /run/null c 1 3
mount --bind /run/null /dev/null
ip link set lo up

mkdir -m 700 /tmp/fixture
chown 65534:65534 /tmp/fixture
printf 'memoryfixture:*:65534:65534::/tmp/fixture:/bin/sh\n' > /run/passwd
awk -F: '$3 != 65534' /etc/passwd >> /run/passwd
mount --bind /run/passwd /etc/passwd
ssh-keygen -q -t ed25519 -N '' -f /run/host
runuser -u memoryfixture -- ssh-keygen -q -t ed25519 -N '' -f /tmp/fixture/client
printf '127.0.0.1 %s\n' "$(cat /run/host.pub)" > /run/known_hosts
cat > /run/client.conf <<'EOF'
User memoryfixture
IdentityFile /tmp/fixture/client
IdentitiesOnly yes
StrictHostKeyChecking yes
UserKnownHostsFile /run/known_hosts
GlobalKnownHostsFile /dev/null
BatchMode yes
ConnectTimeout 3
EOF
cat > /run/server.conf <<'EOF'
ListenAddress 127.0.0.1
HostKey /run/host
AllowUsers memoryfixture
AuthenticationMethods publickey
AuthorizedKeysFile /tmp/fixture/client.pub
DisableForwarding yes
PermitTTY no
EOF
/usr/sbin/sshd -f /run/server.conf -e
runuser -u memoryfixture -- env -i PATH=/usr/bin:/bin HOME=/tmp/fixture \
  VOKTTY_MEMORY_SSH_FIXTURE=/run/client.conf node --test scripts/release/remote-memory.node-test.mjs
mkdir -m 700 /tmp/fixture/.ssh
cp /run/client.conf /tmp/fixture/.ssh/config
chown -R 65534:65534 /tmp/fixture/.ssh
if [[ ${VOKTTY_MEMORY_MUSL:-0} == 1 ]]; then
  test -s src-tauri/target/x86_64-unknown-linux-musl/release/voktty-remote
fi
runuser -u memoryfixture -- env -i PATH=/usr/bin:/bin HOME=/tmp/fixture \
  VOKTTY_MEMORY_DESKTOP_SSH=1 VOKTTY_MEMORY_MUSL="${VOKTTY_MEMORY_MUSL:-0}" \
  xvfb-run -a dbus-run-session -- \
  node scripts/memory/check-desktop-observation.mjs
ISOLATED
