#!/usr/bin/env bash
# Offline Linux QA on a host with unprivileged user namespaces and Bubblewrap.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
test "$(id -u)" != 0
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir -p "$root"/{bin,usr/local/bin,proc,dev,tmp,workspace}
# Only the system shell, sleep and their runtime libraries enter this test image.
for bin in /bin/sh /bin/sleep; do
  cp -L "$bin" "$root/$bin"
  while read -r lib; do
    mkdir -p "$root$(dirname "$lib")"
    cp -L "$lib" "$root/$lib"
  done < <(ldd "$bin" | awk '{for(i=1;i<=NF;i++) if($i ~ /^\//) print $i}')
done
# Resolve the absolute shell link inside the image, including on hosts
# that have no matching executable under their own filesystem root.
mv "$root/bin/sh" "$root/bin/ade-test-sh"
ln -s /bin/ade-test-sh "$root/bin/sh"
cat > "$root/usr/local/bin/ade-test-unit" <<'EOF'
#!/bin/sh
set -eu
test -z "${HOST_CANARY-}${CLAUDE_CODE_OAUTH_TOKEN-}${ANTHROPIC_API_KEY-}"
test ! -e /workspace/launches
test ! -e /workspace/unlisted.txt
test ! -e /workspace/../lease.json
test ! -e /workspace/../data
test ! -e /workspace/../homes
if (echo x > /workspace/writable) 2>/dev/null; then exit 120; fi
read -r line < demo.txt
echo "isolated check"
test "$line" = after
EOF
printf '#!/bin/sh\nexec /bin/sleep 30\n' > "$root/usr/local/bin/ade-test-wait"
printf '#!/bin/sh\necho "Authorization: Bearer LOG_CANARY"\n' > "$root/usr/local/bin/ade-test-log"
chmod 700 "$root"/usr/local/bin/*
export ADE_TEST_CHECK_ROOT="$root"
if [[ $# == 1 ]]; then
  "$1" isolated_ --ignored --nocapture
else
  cargo test --locked --test mcp isolated_ -- --ignored
fi
