#!/bin/sh
# Re-encodes the GTFS-RT fixtures. Requires protoc; CI uses the committed .pb.
set -eu
cd "$(dirname "$0")"
protoc --encode=transit_realtime.FeedMessage gtfs-realtime.proto < tripupdates.textproto > tripupdates.pb
protoc --encode=transit_realtime.FeedMessage gtfs-realtime.proto < alerts.textproto > alerts.pb
