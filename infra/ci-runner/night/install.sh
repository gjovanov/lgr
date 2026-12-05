#!/bin/bash
# Installs or updates the night's clock on mars (README "The night's clock"), from a checkout:
#   bash infra/ci-runner/night/install.sh --dry-run   runs e2e-night.yml as a dry run: proves this
#                                                    host's `gh` may start it, starts nothing
#   bash infra/ci-runner/night/install.sh             copy the two units, enable the timer
# As the user the service names (User=), whose `gh` is signed in, with sudo.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

if [ "${1:-}" = --dry-run ]; then
  exec gh workflow run e2e-night.yml -R gjovanov/lgr --ref master -f dry_run=true
fi

sudo install -m 644 "$here/lgr-e2e-night.service" "$here/lgr-e2e-night.timer" /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now lgr-e2e-night.timer
systemctl list-timers lgr-e2e-night.timer --no-pager
