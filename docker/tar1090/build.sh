#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Assembles tar1090's html directory the way its install.sh does: version,
# our config.js, cache-busted file names and, optionally, the aircraft
# database (tar1090-db carries no licence, so it is not bundled by default;
# without it the map works, minus registrations and aircraft types, and
# tar1090's database requests get empty stand-in files instead of 404s and
# one console error per aircraft).
# Usage: build.sh <tar1090 checkout> <config.js> <out dir> [tar1090-db checkout]
set -eu
abs() { (cd "$1" && pwd); }
SRC=$(abs "$1")
CFG=$(abs "$(dirname "$2")")/$(basename "$2")
mkdir -p "$(dirname "$3")"
OUT=$(abs "$(dirname "$3")")/$(basename "$3")
DB=${4:+$(abs "$4")}
TV=$(cat "$SRC/version")
rm -rf "$OUT"
cp -r "$SRC/html" "$OUT"
if [ -n "$DB" ]; then
    DBV=$(cat "$DB/version")
    case "$DBV" in *[!A-Za-z0-9._-]*|'') echo "odd database version: $DBV" >&2; exit 1 ;; esac
    cp -r "$DB/db" "$OUT/db-$DBV"
    sed -i -e "s/let databaseFolder = .*;/let databaseFolder = \"db-$DBV\";/" "$OUT/index.html"
    grep -q "databaseFolder = \"db-$DBV\"" "$OUT/index.html"
else
    DBV=none
    # Plain JSON (not under db-*, which the daemon serves gzip-encoded).
    # dbloader asks for <first hex digit>.js and finds nothing in {};
    # ranges.js must keep its shape.
    mkdir "$OUT/nodb"
    for f in 0 1 2 3 4 5 6 7 8 9 A B C D E F icao_aircraft_types2 icao_aircraft_types \
             operators airport-coords regIcao; do
        printf '{}\n' > "$OUT/nodb/$f.js"
    done
    printf '{"military":[]}\n' > "$OUT/nodb/ranges.js"
    sed -i -e 's/let databaseFolder = .*;/let databaseFolder = "nodb";/' "$OUT/index.html"
    grep -q 'databaseFolder = "nodb"' "$OUT/index.html"
fi
printf '{ "tar1090Version": "%s", "databaseVersion": "%s" }\n' "$TV" "$DBV" > "$OUT/version.json"
cp "$CFG" "$OUT/config.js"
sed -i -e 's/id="webinterface_version">/&('"$TV"')/' "$OUT/index.html"
cd "$OUT"
bash "$SRC/cachebust.sh" "$SRC/cachebust.list" "$OUT"
# Every cache-busted reference must exist.
grep -o '[a-zA-Z/]*_[0-9a-f]\{32\}\.[a-z]*' index.html | while read -r f; do
    [ -f "$f" ] || { echo "missing $f" >&2; exit 1; }
done
