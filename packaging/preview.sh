#!/usr/bin/env bash
# Local evaluation only. Never upload, install, sign or change user services.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
host=$(rustc -vV | sed -n 's/^host: //p')
[[ $host == *-linux-* ]] || { echo "Expected a Linux build host" >&2; exit 1; }
cargo build --locked --release --workspace --target-dir target
binary=target/release/lane
python3 -IS tests/cli.py "$binary"
version=$("$binary" --version)
name="lane-${version#Lane }-$host-preview"
mkdir -p target/preview
tmp=$(mktemp -d target/preview/work.XXXXXXXX)
trap 'rm -rf -- "$tmp"' EXIT
dest=$tmp/$name
mkdir -p "$dest/docs" "$dest/packaging/systemd/user"
install -m755 "$binary" "$dest/lane"
install -m644 docs/{architecture,host-recovery,security,release,roadmap,system-routing,vpn-accounting}.md "$dest/docs/"
install -m644 packaging/systemd/user/lane.service "$dest/packaging/systemd/user/"
install -m644 packaging/preview.md "$dest/README.md"
install -m755 packaging/manage.py "$dest/manage.py"
{
    echo "$version"
    rustc -V
    echo "$host"
    git rev-parse --verify HEAD
    if [[ -n $(git status --porcelain) ]]; then echo "Uncommitted workspace changes"; fi
    sha256sum Cargo.lock
} > "$dest/BUILD.txt"
epoch=$(git log -1 --format=%ct)
tar --format=gnu --sort=name --mtime="@$epoch" --owner=0 --group=0 --numeric-owner \
    -C "$tmp" -cf - "$name" | gzip -n > "$tmp/$name.tar.gz"
mkdir "$tmp/check"
tar -xzf "$tmp/$name.tar.gz" -C "$tmp/check"
cmp "$binary" "$tmp/check/$name/lane"
python3 -IS tests/cli.py "$tmp/check/$name/lane"
python3 -IS tests/install.py "$tmp/check/$name/lane" "$tmp/check/$name/manage.py"
mv "$tmp/$name.tar.gz" target/preview/
(
    cd target/preview
    sha256sum "$name.tar.gz" > "$name.tar.gz.sha256"
    sha256sum -c "$name.tar.gz.sha256"
)
printf 'Local evaluation build: target/preview/%s.tar.gz\n' "$name"
