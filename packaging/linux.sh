#!/bin/bash
set -euo pipefail
payload=target/minnow.tar.gz
setup="target/installers/Minnow-$1-Linux-x86_64.run"
tar --owner=0 --group=0 --numeric-owner -C target/bundle -czf "$payload" .
digest=$(sha256sum "$payload")
sed "s/@PAYLOAD_SHA256@/${digest%% *}/" packaging/linux-install.sh > "$setup"
cat "$payload" >> "$setup"
chmod +x "$setup"
