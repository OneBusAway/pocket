#!/usr/bin/env python3
"""Rebuilds the feed catalog the apps bundle: crates/oba-pocket-ffi/data/feed-catalog.json.

From the Mobility Database catalog (CC0), keeps each schedule feed that
its agency publishes itself and anyone can download (no key), with its Trip Updates and Service Alerts feeds
when those need no key either. An agency whose Trip Updates need a key is
listed with them under "keyed", with where the key goes and where to ask
for one, so the app only has to ask for the key. Riders pick from it on
"Find Your Agency".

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


def current(row):
    return (
        row["status"] not in RETIRED
        # Someone else's copy of an agency's schedule isn't the source.
        and row["is_official"] != "False"
    )


def usable(row):
    return row["urls.authentication_type"] in ("", "0") and current(row)


# The catalog's authentication types that are one key: in the link, or a header.
KEY_PLACES = {"1": "query", "2": "header"}


def needs_key(row):
    return (
        row["urls.authentication_type"] in KEY_PLACES
        and row["urls.api_key_parameter_name"].strip() != ""
        and current(row)
    )


def is_flex(row):
    """A dial-a-ride (GTFS-Flex) feed: no stops and times to show."""
    described = " ".join((row["features"], row["name"], row["urls.direct_download"])).casefold()
    return "flex" in described


def link(row, secure_hosts, keyed=False):
    """The feed's link if anyone may fetch it (or, `keyed`, anyone with a key), as https."""
    url = row["urls.direct_download"].strip()
    if not (needs_key(row) if keyed else usable(row)):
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
                    if (usable(r) or needs_key(r)) and r["urls.direct_download"].strip().startswith("http://")} - {""})
    with ThreadPoolExecutor(max_workers=24) as pool:
        secure_hosts = {h for h, ok in zip(plain, pool.map(serves_tls, plain)) if ok}
    print(f"{len(secure_hosts)} of {len(plain)} plain-http hosts also serve https")

    # A real-time feed names its schedule's listing, which may since have
    # been retired for a newer one: follow it there.
    by_id = {row["mdb_source_id"]: row for row in catalog}

    def schedules(row):
        found = []
        for listed in row["static_reference"].split("|"):
            listed, hops = listed.strip(), 0
            while (
                listed in by_id
                and by_id[listed]["status"] == "deprecated"
                and by_id[listed]["redirect.id"].strip()
                and hops < 10
            ):
                listed, hops = by_id[listed]["redirect.id"].split("|")[0].strip(), hops + 1
            found.append(listed)
        return list(dict.fromkeys(found))

    realtime = {}
    for row in catalog:
        if row["data_type"] != "gtfs-rt" or not usable(row):
            continue
        url = link(row, secure_hosts)
        kinds = row["entity_type"].split("|")
        for schedule in schedules(row):
            feeds = realtime.setdefault(schedule, {})
            for kind in ("tu", "sa"):
                if kind in kinds:
                    # The app reads one feed of each kind. An agency that
                    # splits its predictions over several would show them
                    # for only some of its routes: None, so it's listed
                    # with its schedule alone.
                    feeds[kind] = None if kind in feeds else url

    # Real-time that needs a key, by schedule: each kind's link, with how
    # its key is sent.
    keyed = {}
    for row in catalog:
        if row["data_type"] != "gtfs-rt" or not needs_key(row):
            continue
        url = link(row, secure_hosts, keyed=True)
        sent = (KEY_PLACES[row["urls.authentication_type"]], row["urls.api_key_parameter_name"].strip())
        info = row["urls.authentication_info"].strip()
        kinds = row["entity_type"].split("|")
        for schedule in schedules(row):
            feeds = keyed.setdefault(schedule, {})
            for kind in ("tu", "sa"):
                if kind in kinds:
                    # One feed of each kind, as above.
                    feeds[kind] = None if kind in feeds or url is None else (url, sent, info)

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
        with_key = keyed.get(row["mdb_source_id"], {})
        if "trip_updates" not in entry and with_key.get("tu"):
            url, sent, info = with_key["tu"]
            entry["keyed"] = {"trip_updates": url, "in": sent[0], "name": sent[1]}
            # The key goes with both feeds: alerts only from the same
            # server, asking for the same key.
            alerts = with_key.get("sa")
            if alerts and alerts[1] == sent and host(alerts[0]) == host(url):
                entry["keyed"]["alerts"] = alerts[0]
            if info.startswith("https://"):
                entry["keyed"]["info"] = info
        # The same schedule listed twice: keep the one with real-time, then
        # the newer listing.
        rank = ("trip_updates" in entry, "keyed" in entry, int(row["mdb_source_id"]))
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
    with_key = sum("keyed" in e for e in entries)
    print(f"{OUT}: {len(entries)} agencies, {with_realtime} with real-time, {with_key} more with a key")


if __name__ == "__main__":
    main(sys.argv)
