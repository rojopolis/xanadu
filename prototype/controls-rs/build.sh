#!/bin/sh -e
# Build the controls and system helpers for the Pi (aarch64, Debian trixie) in a container
# matching the image. Output: out/xanadu-{deck,knob,update,splash,wifi}. Needs Docker on an
# arm64 host (or binfmt/qemu emulation).
cd "$(dirname "$0")"
docker build -q --platform linux/arm64 -t xanadu-controls-build -f Dockerfile.build . >/dev/null
docker run --rm --platform linux/arm64 -v "$PWD":/src -w /src \
	-v xanadu-controls-cargo:/usr/local/cargo/registry -v xanadu-controls-target:/src/target \
	xanadu-controls-build sh -ec '
		cargo test --release --quiet
		cargo build --release
		mkdir -p out
		for b in deck knob update splash wifi; do cp target/release/xanadu-$b out/; done'
