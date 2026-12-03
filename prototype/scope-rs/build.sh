#!/bin/sh -e
# Build the scope for the Pi (aarch64, Debian trixie) in a container matching the image.
# Output: out/xanadu-scope. Needs Docker on an arm64 host (or binfmt/qemu emulation).
cd "$(dirname "$0")"
docker build -q --platform linux/arm64 -t xanadu-scope-build -f Dockerfile.build . >/dev/null
docker run --rm --platform linux/arm64 -v "$PWD":/src -w /src \
	-v xanadu-scope-cargo:/usr/local/cargo/registry -v xanadu-scope-target:/src/target \
	xanadu-scope-build sh -ec 'cargo build --release; mkdir -p out; cp target/release/xanadu-scope out/'
