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
cat > /run/helper-response.py <<'PY'
import json
import os
from pathlib import Path
import subprocess
import sys
import time

command = os.environ["SSH_ORIGINAL_COMMAND"]
if not command.endswith(" --stdio"):
    os.execl("/bin/sh", "sh", "-c", command)

fault = Path("/tmp/fixture/response-fault")
with subprocess.Popen(["/bin/sh", "-c", command], stdout=subprocess.PIPE) as helper:
    try:
        while header := helper.stdout.read(4):
            size = int.from_bytes(header, "big")
            if len(header) != 4 or not 0 < size <= 8 * 1024 * 1024:
                raise ValueError("Invalid fixture frame")
            body = helper.stdout.read(size)
            if len(body) != size:
                raise ValueError("Incomplete fixture frame")
            if body[0] == 2 and fault.exists():
                envelope = json.loads(body[1:])
                reply = envelope["result"]["result"]
                if isinstance(reply, dict) and "files" in reply:
                    mode = fault.read_text()
                    fault.unlink()
                    if mode == "drop":
                        break
                    if mode == "delay":
                        # A stale reply must never satisfy the next request.
                        for item in reply["files"]:
                            if item["fact"]["kind"] == "file":
                                item["fact"]["text"] = "Delayed fixture"
                        body = body[:1] + json.dumps(envelope).encode()
                        header = len(body).to_bytes(4, "big")
                        time.sleep(62)
            sys.stdout.buffer.write(header + body)
            sys.stdout.buffer.flush()
    finally:
        if helper.poll() is None:
            helper.kill()
PY
cat > /run/server.conf <<'EOF'
ListenAddress 127.0.0.1
HostKey /run/host
AllowUsers memoryfixture
AuthenticationMethods publickey
AuthorizedKeysFile /tmp/fixture/client.pub
DisableForwarding yes
PermitTTY no
ForceCommand /usr/bin/python3 -I /run/helper-response.py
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
