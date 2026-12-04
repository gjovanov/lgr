#!/bin/bash
# Installs or updates the runner-role reconciler on mars (README "Roles"), from a checkout:
#   bash infra/ci-runner/roles/install.sh --dry-run   one tick of the checkout's script that changes nothing
#   bash infra/ci-runner/roles/install.sh             copy the files, enable and start the units
# As the user the units name (User=), whose `gh` is signed in, with sudo.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

# ⚠ From the checkout, copying nothing: the timer runs whatever is in /opt at its next tick, so a
# dry run that copied first would put an update in service before anyone had read its plan.
if [ "${1:-}" = --dry-run ]; then
  exec "$HOME/.bun/bin/bun" "$here/runner-roles.ts" --dry-run
fi

sudo install -d -m 755 /opt/lgr-ci-roles
sudo install -m 644 "$here/runner-roles.ts" /opt/lgr-ci-roles/runner-roles.ts
sudo install -m 644 "$here/lgr-ci-roles.service" "$here/lgr-ci-roles.timer" "$here/lgr-ci-roles-handover.service" /etc/systemd/system/
sudo systemctl daemon-reload

# `start`, never `restart`: an update needs neither (each tick reads the script afresh), and the
# handover unit's stop is what hands the roles over at a shutdown.
sudo systemctl enable lgr-ci-roles-handover.service
sudo systemctl start lgr-ci-roles-handover.service
sudo systemctl enable --now lgr-ci-roles.timer
systemctl list-timers lgr-ci-roles.timer --no-pager
