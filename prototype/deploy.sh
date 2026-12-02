#!/usr/bin/env bash
# Deploy the prototype AirPlay receiver + scope visualizer to the Pi.
# Usage: prototype/deploy.sh [ssh-target]
set -euo pipefail

TARGET="${1:-claude@juice.local}"
SSH=(ssh -i "$HOME/.ssh/claude_juice" -o IdentitiesOnly=yes "$TARGET")
HERE="$(cd "$(dirname "$0")" && pwd)"

COPYFILE_DISABLE=1 tar --no-xattrs -C "$HERE" -czf - airplay scope ai deck systemd | "${SSH[@]}" '
  set -e
  dpkg -s python3-moderngl python3-opencv >/dev/null 2>&1 || sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends python3-moderngl python3-opencv  # GPU scope, art tracing
  sudo install -d -o robert -g robert /home/robert/xanadu /home/robert/.config/systemd/user
  sudo tar -C /home/robert/xanadu --no-same-owner -xzf -
  sudo chown -R robert:robert /home/robert/xanadu
  sudo sh -c "install -o robert -g robert -m 644 /home/robert/xanadu/systemd/*.service /home/robert/.config/systemd/user/"
  sudo -u robert XDG_RUNTIME_DIR=/run/user/1000 systemctl --user daemon-reload
  sudo -u robert XDG_RUNTIME_DIR=/run/user/1000 systemctl --user enable xanadu-airplay.service xanadu-scope.service xanadu-deck.service
  sudo -u robert XDG_RUNTIME_DIR=/run/user/1000 systemctl --user restart xanadu-airplay.service xanadu-scope.service xanadu-deck.service
  sleep 3
  sudo -u robert XDG_RUNTIME_DIR=/run/user/1000 systemctl --user --no-pager status xanadu-airplay.service xanadu-scope.service xanadu-deck.service | grep -E "●|Active:"
'
