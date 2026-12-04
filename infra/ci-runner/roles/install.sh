#!/bin/bash
# Installs or updates the runner-role reconciler on mars (README "Roles"), from a checkout:
#   bash infra/ci-runner/roles/install.sh --dry-run   copy the files, then one tick that changes nothing
#   bash infra/ci-runner/roles/install.sh             copy the files, enable and start the units
# As the user the units name (User=), whose `gh` is signed in, with sudo.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

sudo install -d -m 755 /opt/lgr-ci-roles
sudo install -m 644 "$here/runner-roles.ts" /opt/lgr-ci-roles/runner-roles.ts
sudo install -m 644 "$here/lgr-ci-roles.service" "$here/lgr-ci-roles.timer" "$here/lgr-ci-roles-handover.service" /etc/systemd/system/
sudo systemctl daemon-reload

if [ "${1:-}" = --dry-run ]; then
  "$HOME/.bun/bin/bun" /opt/lgr-ci-roles/runner-roles.ts --dry-run
  exit 0
fi

# `start`, never `restart`: an update needs neither (each tick reads the script afresh), and the
# handover unit's stop is what hands the roles over at a shutdown.
sudo systemctl enable lgr-ci-roles-handover.service
sudo systemctl start lgr-ci-roles-handover.service
sudo systemctl enable --now lgr-ci-roles.timer
systemctl list-timers lgr-ci-roles.timer --no-pager
