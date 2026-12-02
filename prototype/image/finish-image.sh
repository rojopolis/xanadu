#!/usr/bin/env bash
# Turn a pi-gen image into the A/B appliance SD image and a signed RAUC update bundle.
# Run as root:  finish-image.sh <pi-gen.img> <out-dir> <version> <signing-key> <signing-cert>
#
# SD layout (GPT, 16 GB card or larger):
#   1 autoboot  64 MiB  FAT   autoboot.txt: which boot slot the firmware starts (tryboot A/B)
#   2 bootA    512 MiB  FAT   kernel, firmware, cmdline (root=PARTLABEL=rootA)
#   3 bootB    512 MiB  FAT   empty until the first update
#   4 rootA      3 GiB  ext4  read-only root (RAM overlay)
#   5 rootB      3 GiB  ext4  empty until the first update
#   6 data     256 MiB  ext4  XANADUDATA: pairings, audio state, RAUC status
set -euo pipefail

src=$1 out=$2 version=$3 key=$4 cert=$5
BOOT_MB=512 ROOT_MB=3072 DATA_MB=256 AUTOBOOT_MB=64

mkdir -p "$out"
work=$(mktemp -d -p "$out" .finish.XXXXXX)        # on disk: /tmp may be a small tmpfs
loops=()
cleanup() {
  umount "$work/mnt" 2>/dev/null || true
  for l in "${loops[@]}"; do losetup -d "$l" 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
mkdir -p "$work/mnt" "$work/bundle"

# Slot images from the pi-gen partitions.
dev=$(losetup -rfP --show "$src"); loops+=("$dev")
dd if="${dev}p1" of="$work/bundle/boot.vfat" bs=4M status=none
dd if="${dev}p2" of="$work/bundle/rootfs.ext4" bs=4M status=none
losetup -d "$dev"

# A valid machine-id: pi-gen leaves it "uninitialized", which on a read-only root
# would make every boot a systemd "first boot".
mount "$work/bundle/rootfs.ext4" "$work/mnt"
od -An -N16 -tx1 /dev/urandom | tr -d ' \n' > "$work/mnt/etc/machine-id"
echo >> "$work/mnt/etc/machine-id"
umount "$work/mnt"

# Shrink the root image to its contents plus headroom, so it fits a slot and the bundle stays small.
e2fsck -fy "$work/bundle/rootfs.ext4" >/dev/null || [ $? -le 1 ]
resize2fs -M "$work/bundle/rootfs.ext4" >/dev/null 2>&1
blocks=$(dumpe2fs -h "$work/bundle/rootfs.ext4" 2>/dev/null | awk '/^Block count:/ {print $3}')
resize2fs "$work/bundle/rootfs.ext4" $((blocks + 75000)) >/dev/null 2>&1    # +~300 MiB at 4 KiB blocks
for f in boot.vfat:$BOOT_MB rootfs.ext4:$ROOT_MB; do
  size=$(stat -c %s "$work/bundle/${f%%:*}")
  [ "$size" -le $(( ${f##*:} * 1024 * 1024 )) ] || { echo "${f%%:*} is larger than its slot" >&2; exit 1; }
done

# Update bundle.
cat > "$work/bundle/manifest.raucm" <<EOF
[update]
compatible=xanadu-pi5
version=$version

[bundle]
format=verity

[image.boot]
filename=boot.vfat

[image.rootfs]
filename=rootfs.ext4
EOF
rm -f "$out/xanadu-$version.raucb"
rauc bundle --cert "$cert" --key "$key" "$work/bundle" "$out/xanadu-$version.raucb"

# SD card image.
img="$out/xanadu-$version.img"
rm -f "$img"
truncate -s $(( (2 + AUTOBOOT_MB + 2 * BOOT_MB + 2 * ROOT_MB + DATA_MB) * 1024 * 1024 )) "$img"
sgdisk -o -a 2048 \
  -n 1:0:+${AUTOBOOT_MB}M -t 1:0700 -c 1:autoboot \
  -n 2:0:+${BOOT_MB}M     -t 2:0700 -c 2:bootA \
  -n 3:0:+${BOOT_MB}M     -t 3:0700 -c 3:bootB \
  -n 4:0:+${ROOT_MB}M     -t 4:8300 -c 4:rootA \
  -n 5:0:+${ROOT_MB}M     -t 5:8300 -c 5:rootB \
  -n 6:0:+${DATA_MB}M     -t 6:8300 -c 6:data \
  "$img" >/dev/null

dev=$(losetup -fP --show "$img"); loops+=("$dev")
mkfs.vfat -n AUTOBOOT "${dev}p1" >/dev/null
mount "${dev}p1" "$work/mnt"
printf '[all]\ntryboot_a_b=1\nboot_partition=2\n[tryboot]\nboot_partition=3\n' > "$work/mnt/autoboot.txt"
umount "$work/mnt"

dd if="$work/bundle/boot.vfat" of="${dev}p2" bs=4M conv=fsync status=none
mount "${dev}p2" "$work/mnt"
sed -i -E 's/ ?rauc\.slot=[AB]//; s#root=[^ ]+#root=PARTLABEL=rootA#; s/$/ rauc.slot=A/' "$work/mnt/cmdline.txt"
umount "$work/mnt"

dd if="$work/bundle/rootfs.ext4" of="${dev}p4" bs=4M conv=fsync status=none
mkfs.ext4 -q -L XANADUDATA "${dev}p6"
sync
echo "$img"
echo "$out/xanadu-$version.raucb"
