#!/bin/sh
# Builds the Linux image Habitat boots for VM bodies: a kernel and an
# initramfs holding a minimal Ubuntu (Python, curl, git, CA certificates),
# habitat-guest and, when given, the Lightpanda browser. Runs on Linux as
# root (or with sudo), for example in CI or WSL.
#
# Usage: images/build.sh OUT_DIR [KERNEL]
#   OUT_DIR  where vmlinuz and initramfs.cpio.gz are written,
#            usually ~/.habitat/images/x86_64
#   KERNEL   a bzImage to use; by default Ubuntu's generic kernel is
#            downloaded with apt
#
# Environment:
#   LIGHTPANDA  path to a Lightpanda binary to include as the VM's browser
#
# Needs: cargo, debootstrap, a static busybox (busybox-static), gzip.
set -eu

out=${1:?usage: images/build.sh OUT_DIR [KERNEL]}
kernel=${2:-}
here=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The guest agent. A static (musl) build when that target is installed.
if rustup target list --installed 2>/dev/null | grep -q x86_64-unknown-linux-musl; then
    (cd "$here" && cargo build --release -p habitat-guest --target x86_64-unknown-linux-musl)
    guest="$here/target/x86_64-unknown-linux-musl/release/habitat-guest"
else
    (cd "$here" && cargo build --release -p habitat-guest)
    guest="$here/target/release/habitat-guest"
fi

# A minimal Ubuntu: glibc (Lightpanda needs 2.35 or newer), a shell and
# the tools agents use most. No network card, no init system: our /init
# starts habitat-guest and nothing else.
root="$work/root"
debootstrap --variant=minbase \
    --include=python3-minimal,curl,git,ca-certificates,busybox-static \
    noble "$root" http://archive.ubuntu.com/ubuntu >/dev/null
for dir in var/cache/apt/archives var/lib/apt/lists usr/share/doc usr/share/man \
    usr/share/info usr/share/locale usr/share/i18n; do
    rm -rf "${root:?}/$dir"
done
mkdir -p "$root/workspace"

cp "$guest" "$root/usr/local/bin/habitat-guest"
# A dynamic build needs libraries the image may lack.
for lib in $(ldd "$guest" 2>/dev/null | grep -o '/[^ ]*' || true); do
    [ -e "$root$lib" ] && continue
    mkdir -p "$root$(dirname "$lib")"
    cp -L "$lib" "$root$lib"
done
if [ -n "${LIGHTPANDA:-}" ]; then
    cp "$LIGHTPANDA" "$root/usr/local/bin/lightpanda"
    chmod a+x "$root/usr/local/bin/lightpanda"
    echo "Including Lightpanda: $("$root/usr/local/bin/lightpanda" version 2>/dev/null || echo unknown version)"
fi

cat > "$root/init" <<'INIT'
#!/bin/sh
export PATH=/usr/local/bin:/usr/bin:/usr/sbin:/bin:/sbin
export HOME=/root LANG=C.UTF-8 LIGHTPANDA_DISABLE_TELEMETRY=true
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
mount -t tmpfs tmp /tmp
busybox ip link set lo up 2>/dev/null
stty -F /dev/ttyS1 raw -echo
cd /workspace
habitat-guest /dev/ttyS1 /workspace
busybox poweroff -f
INIT
chmod +x "$root/init"
(cd "$root" && find . | busybox cpio -o -H newc 2>/dev/null | gzip -6) > "$out/initramfs.cpio.gz"

if [ -n "$kernel" ]; then
    cp "$kernel" "$out/vmlinuz"
else
    pkg=$(apt-cache depends linux-image-virtual | grep -o 'linux-image-[0-9][^ ]*' | head -1)
    (cd "$work" && apt-get download "$pkg" >/dev/null && dpkg-deb -x ./*.deb k)
    cp "$work"/k/boot/vmlinuz-* "$out/vmlinuz"
fi
echo "VM image written to $out ($(du -h "$out/initramfs.cpio.gz" | cut -f1) initramfs)"
