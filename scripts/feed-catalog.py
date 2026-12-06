#!/usr/bin/env python3
"""Rebuilds the feed catalog the apps bundle: crates/oba-pocket-ffi/data/feed-catalog.json.

From the Mobility Database catalog (CC0), keeps each schedule feed that
its agency publishes itself and anyone can download (no key), with its Trip Updates and Service Alerts feeds
when those need no key either. Riders pick from it on "Find Your Agency".

    scripts/feed-catalog.py            # download the catalog and rebuild
    scripts/feed-catalog.py sources.csv  # rebuild from a downloaded copy

The apps only fetch over TLS, and a fifth of the catalog's links are plain
http: each such host is asked for a TLS handshake (nothing is downloaded),
and its feeds are kept, as https, only if it answers with a certificate
that checks out.

Standard library only. Review the diff before committing: it is a list of
other people's links.
"""

import csv
import io
import json
import socket
import ssl
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import urllib.parse
import urllib.request
from pathlib import Path

CATALOG = "https://storage.googleapis.com/storage/v1/b/mdb-csv/o/sources.csv?alt=media"
OUT = Path(__file__).resolve().parent.parent / "crates/oba-pocket-ffi/data/feed-catalog.json"
RETIRED = {"deprecated", "inactive", "development"}
NAME_LIMIT = 80


def rows(argv):
    if len(argv) > 1:
        text = Path(argv[1]).read_text(encoding="utf-8")
    else:
        with urllib.request.urlopen(CATALOG, timeout=120) as response:
            text = response.read().decode("utf-8")
    return list(csv.DictReader(io.StringIO(text)))


def serves_tls(host):
    """Whether `host` answers on 443 with a certificate for its name."""
    try:
        with socket.create_connection((host, 443), timeout=10) as plain:
            with ssl.create_default_context().wrap_socket(plain, server_hostname=host):
                return True
    except (OSError, ValueError):
        return False


def host(url):
    """The link's host, or "" if it names a port: the TLS check asks 443,
    which says nothing about https on another port."""
    try:
        parts = urllib.parse.urlsplit(url)
        return "" if parts.port not in (None, 80) else parts.hostname or ""
    except ValueError:
        return ""


def usable(row):
    return (
        row["urls.authentication_type"] in ("", "0")
        and row["status"] not in RETIRED
        # Someone else's copy of an agency's schedule isn't the source.
        and row["is_official"] != "False"
    )


def is_flex(row):
    """A dial-a-ride (GTFS-Flex) feed: no stops and times to show."""
    described = " ".join((row["features"], row["name"], row["urls.direct_download"])).casefold()
    return "flex" in described


def link(row, secure_hosts):
    """The feed's link if anyone may fetch it, as https."""
    url = row["urls.direct_download"].strip()
    if not usable(row):
        return None
    if url.startswith("http://") and host(url) in secure_hosts:
        parts = urllib.parse.urlsplit(url)
        # Without a ":80", which https wouldn't answer on.
        url = urllib.parse.urlunsplit(("https", parts.hostname, parts.path, parts.query, parts.fragment))
    return url if url.startswith("https://") else None


def place(row):
    parts = [row["location.municipality"], row["location.subdivision_name"]]
    return ", ".join(dict.fromkeys(p.strip() for p in parts if p.strip()))


def main(argv):
    catalog = rows(argv)
    plain = sorted({host(r["urls.direct_download"]) for r in catalog
                    if usable(r) and r["urls.direct_download"].strip().startswith("http://")} - {""})
    with ThreadPoolExecutor(max_workers=24) as pool:
        secure_hosts = {h for h, ok in zip(plain, pool.map(serves_tls, plain)) if ok}
    print(f"{len(secure_hosts)} of {len(plain)} plain-http hosts also serve https")

    realtime = {}
    for row in catalog:
        if row["data_type"] != "gtfs-rt" or not usable(row):
            continue
        url = link(row, secure_hosts)
        kinds = row["entity_type"].split("|")
        for schedule in row["static_reference"].split("|"):
            feeds = realtime.setdefault(schedule.strip(), {})
            for kind in ("tu", "sa"):
                if kind in kinds:
                    # The app reads one feed of each kind. An agency that
                    # splits its predictions over several would show them
                    # for only some of its routes: None, so it's listed
                    # with its schedule alone.
                    feeds[kind] = None if kind in feeds else url

    by_link = {}
    for row in catalog:
        url = link(row, secure_hosts) if row["data_type"] == "gtfs" else None
        name = row["provider"].strip()
        if len(name) > NAME_LIMIT:
            # Some listings name every operator in a region.
            name = name[:NAME_LIMIT].rsplit(",", 1)[0].rstrip() + "…"
        if url is None or not name or not row["location.country_code"].strip() or is_flex(row):
            continue
        feeds = realtime.get(row["mdb_source_id"], {})
        entry = {
            "id": "mdb-" + row["mdb_source_id"],
            "name": name,
            "place": place(row),
            "country": row["location.country_code"].strip().upper(),
            "static": url,
            "feed": row["name"].strip(),
        }
        if feeds.get("tu"):
            entry["trip_updates"] = feeds["tu"]
        if feeds.get("sa"):
            entry["alerts"] = feeds["sa"]
        # The same schedule listed twice: keep the one with real-time, then
        # the newer listing.
        rank = ("trip_updates" in entry, int(row["mdb_source_id"]))
        if url not in by_link or rank > by_link[url][0]:
            by_link[url] = (rank, entry)

    entries = [e for _, e in by_link.values()]
    # An agency with a feed per mode ("Subway", "Bus"): say which each is,
    # or its rows would read the same.
    listed = Counter((e["name"], e["place"]) for e in entries)
    for e in entries:
        feed = e.pop("feed")
        if listed[(e["name"], e["place"])] > 1 and feed and feed.casefold() not in e["name"].casefold():
            e["name"] = f'{e["name"]} – {feed[:NAME_LIMIT]}'
    # Rows that still read the same: the newer listing.
    newest = {}
    for e in entries:
        key = (e["name"], e["place"])
        if key not in newest or int(e["id"][4:]) > int(newest[key]["id"][4:]):
            newest[key] = e
    entries = sorted(newest.values(), key=lambda e: (e["name"].casefold(), e["id"]))
    lines = ",\n".join(json.dumps(e, ensure_ascii=False, separators=(",", ":")) for e in entries)
    OUT.write_text("[\n" + lines + "\n]\n", encoding="utf-8")
    with_realtime = sum("trip_updates" in e for e in entries)
    print(f"{OUT}: {len(entries)} agencies, {with_realtime} with real-time")


if __name__ == "__main__":
    main(sys.argv)
