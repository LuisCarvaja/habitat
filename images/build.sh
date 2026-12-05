#!/bin/sh
# Builds the Linux image Habitat boots for VM bodies: a kernel and an
# initramfs with busybox and habitat-guest. Runs on Linux (or WSL).
#
# Usage: images/build.sh OUT_DIR [KERNEL]
#   OUT_DIR  where vmlinuz and initramfs.cpio.gz are written,
#            usually ~/.habitat/images/x86_64
#   KERNEL   a bzImage to use; by default Ubuntu's generic kernel is
#            downloaded with apt
#
# Needs: cargo, a static busybox (busybox-static), gzip.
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

root="$work/root"
mkdir -p "$root/bin" "$root/proc" "$root/sys" "$root/dev" "$root/tmp" "$root/workspace"
busybox=$(command -v busybox)
cp "$busybox" "$root/bin/busybox"
for app in $("$busybox" --list); do
    [ -e "$root/bin/$app" ] || ln -s busybox "$root/bin/$app"
done
cp "$guest" "$root/bin/habitat-guest"
# A dynamic build needs its libraries in the image.
for lib in $(ldd "$guest" 2>/dev/null | grep -o '/[^ ]*' || true); do
    mkdir -p "$root$(dirname "$lib")"
    cp -L "$lib" "$root$lib"
done

cat > "$root/init" <<'INIT'
#!/bin/sh
export PATH=/bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
mount -t tmpfs tmp /tmp
ip link set lo up 2>/dev/null
stty -F /dev/ttyS1 raw -echo
cd /workspace
/bin/habitat-guest /dev/ttyS1 /workspace
poweroff -f
INIT
chmod +x "$root/init"
(cd "$root" && find . | "$busybox" cpio -o -H newc 2>/dev/null | gzip -9) > "$out/initramfs.cpio.gz"

if [ -n "$kernel" ]; then
    cp "$kernel" "$out/vmlinuz"
else
    pkg=$(apt-cache depends linux-image-virtual | grep -o 'linux-image-[0-9][^ ]*' | head -1)
    (cd "$work" && apt-get download "$pkg" >/dev/null && dpkg-deb -x ./*.deb k)
    cp "$work"/k/boot/vmlinuz-* "$out/vmlinuz"
fi
echo "VM image written to $out"
