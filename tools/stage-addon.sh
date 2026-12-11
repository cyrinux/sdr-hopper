#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Stage a self-building local add-on (development, or hosts without access to
# ghcr.io): copies the add-on files and the source tree into <dir>, drops the
# prebuilt `image:` so the Supervisor builds locally, and writes a Dockerfile
# whose final stage is the add-on image.
# Usage: tools/stage-addon.sh <dir>   (then copy <dir> to /addons/sdr_hopper)
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:?target directory}
rm -rf "$out"
mkdir -p "$out/src"
cp -r "$root/sdr_hopper/." "$out/"
sed -i '/^image:/d' "$out/config.yaml"
# Without sdr_hopper/: the Supervisor scans add-on folders recursively for
# config.yaml, and a second copy would shadow this one.
git -C "$root" archive HEAD -- . ":(exclude)sdr_hopper" ":(exclude)repository.yaml" \
    | tar -x -C "$out/src"
{
    sed -e 's/^ARG SRC=\.$/ARG SRC=src/' -e 's/^ARG ADDON_DIR=sdr_hopper$/ARG ADDON_DIR=./' \
        "$root/docker/Dockerfile"
    printf '\n# Local add-on build: the add-on stage is the final one.\nFROM addon\n'
} > "$out/Dockerfile"
echo "staged add-on in $out"
