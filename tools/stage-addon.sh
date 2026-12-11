#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Stage a self-building local add-on: copies the add-on files and the source
# tree into <dir> and writes a Dockerfile that builds everything from source.
# Usage: tools/stage-addon.sh <dir>   (then copy <dir> to /addons/sdr_hopper)
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:?target directory}
rm -rf "$out"
mkdir -p "$out/src"
cp -r "$root/ha-addon/sdr_hopper/." "$out/"
# Without ha-addon/: the Supervisor scans add-on folders recursively for
# config.yaml, and a second copy would shadow this one.
git -C "$root" archive HEAD -- . ":(exclude)ha-addon" | tar -x -C "$out/src"
{
    # Drop the e2e test stage and the trailing default target.
    sed '/^# Test image for tests\/e2e_sim.sh/,$d' "$root/docker/Dockerfile"
    cat <<'DOCKER'

# Home Assistant add-on stage (local build from source).
# The Supervisor maps the dongle and /data with root ownership, so the add-on
# stays root; the decoders get a scrubbed environment from the daemon.
FROM runtime AS addon
USER root
COPY run.sh /run.sh
ENTRYPOINT ["/bin/sh", "/run.sh"]
CMD []
DOCKER
} | sed 's/^ARG SRC=\.$/ARG SRC=src/' > "$out/Dockerfile"
echo "staged add-on in $out"
