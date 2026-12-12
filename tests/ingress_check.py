#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Loads the bundled map through an emulated Home Assistant ingress.

The Supervisor serves an add-on panel under /api/hassio_ingress/<token>/
and forwards the rest of the path to the add-on's ingress port. This proxy
does the same and refuses anything outside the prefix, so a page that used
an absolute URL (/data/aircraft.json, /script.js ...) fails here.

Usage: ingress_check.py <daemon http port>
"""
import http.server
import json
import re
import sys
import threading
import urllib.error
import urllib.parse
import urllib.request

UPSTREAM = int(sys.argv[1])
PREFIX = "/api/hassio_ingress/0123456789abcdef/"
fails = 0


def check(ok, msg):
    global fails
    print(("ok   " if ok else "FAIL ") + msg, flush=True)
    fails += not ok


class Ingress(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if not self.path.startswith(PREFIX):
            self.send_error(404, "outside the ingress prefix")
            return
        url = f"http://127.0.0.1:{UPSTREAM}/" + self.path[len(PREFIX):]
        try:
            with urllib.request.urlopen(url, timeout=5) as r:
                code, headers, body = r.status, r.headers, r.read()
        except urllib.error.HTTPError as e:
            code, headers, body = e.code, e.headers, e.read()
        self.send_response(code)
        for h in ("Content-Type", "Content-Encoding", "Cache-Control"):
            if headers.get(h):
                self.send_header(h, headers[h])
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def get(url):
    try:
        with urllib.request.urlopen(url, timeout=10) as r:
            return r.status, r.headers, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read()


srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Ingress)
threading.Thread(target=srv.serve_forever, daemon=True).start()
base = f"http://127.0.0.1:{srv.server_address[1]}{PREFIX}"

code, h, body = get(base)
page = body.decode("utf-8", "replace")
check(code == 200 and "<html" in page.lower(), f"map page via ingress: HTTP {code}")
refs = sorted(set(re.findall(r'(?:src|href)="([^"#]+)"', page)))
# href="/" is the link of a hidden "ADSB Feeder Image Config" row, not a
# resource the page loads.
local = [r for r in refs
         if r != "/" and not re.match(r"^(https?:)?//|^(data|mailto|javascript):", r)]
absolute = [r for r in local if r.startswith("/")]
check(not absolute, f"no absolute URLs in the page ({absolute[:3]})")
missing = []
for r in local:
    c, _, _ = get(urllib.parse.urljoin(base, r))
    if c != 200:
        missing.append(f"{r} {c}")
check(len(local) >= 10 and not missing, f"{len(local)} page assets via ingress, missing {missing[:3]}")

c, _, cfg = get(urllib.parse.urljoin(base, "config.js"))
cfg = cfg.decode()
check(c == 200 and 'MapType_tar1090 = "carto_dark_all"' in cfg, "default map layer is CARTO dark")
check("carto_api_key" in cfg, "CARTO layers enabled")

for f in ("data/aircraft.json", "data/receiver.json"):
    c, hh, b = get(urllib.parse.urljoin(base, f))
    try:
        doc = json.loads(b)
    except ValueError:
        doc = None
    check(c == 200 and isinstance(doc, dict), f"{f} via ingress: HTTP {c}")
    if f == "data/aircraft.json" and isinstance(doc, dict):
        check("now" in doc and "aircraft" in doc, "aircraft.json has now and aircraft")

m = re.search(r'let databaseFolder = "([^"]+)"', page)
folder = m.group(1) if m else ""
c, hh, b = get(urllib.parse.urljoin(base, folder + "/ranges.js"))
if folder == "nodb":
    # Database not bundled: empty stand-ins, so lookups find nothing
    # without 404s or console errors.
    ok = c == 200 and json.loads(b) == {"military": []}
    c2, _, b2 = get(urllib.parse.urljoin(base, folder + "/3.js"))
    check(ok and c2 == 200 and json.loads(b2) == {},
          "no aircraft database: empty stand-in files answer its requests")
else:
    check(c == 200 and hh.get("Content-Encoding") == "gzip" and b[:2] == b"\x1f\x8b",
          f"aircraft database {folder} served gzip-encoded")

srv.shutdown()
sys.exit(1 if fails else 0)
