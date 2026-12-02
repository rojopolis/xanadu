#!/usr/bin/env bash
# Publish an update bundle as a GitHub release; appliances pick up the latest release.
# Usage: prototype/image/publish.sh <xanadu-VERSION.raucb> [owner/repo]
# Needs the gh CLI, logged in with permission to create releases. The repo must be
# public, or the appliance can't read its releases.
set -euo pipefail

bundle=$1
repo="${2:-rojopolis/xanadu}"
version=$(basename "$bundle" .raucb)
version=${version#xanadu-}

gh release create "v$version" "$bundle" --repo "$repo" --title "Xanadu $version" \
  --notes "Over-the-air update bundle. Flash images are built separately."
