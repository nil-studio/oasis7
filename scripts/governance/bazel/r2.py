"""Probe a fresh, job-private bazel-remote service without cloud credentials."""
import hashlib
import http.client
import os
import re
import socket
import sys

HOST = "bazelcache"
# Nonempty: the empty digest is synthesized by bazel-remote even on a cold cache.
WITNESS = b"oasis7 ECS Bazel cache v1\n"
PATH = "/cas/" + hashlib.sha256(WITNESS).hexdigest()


def request(method):
    connection = http.client.HTTPConnection(HOST, 8080, timeout=5)
    try:
        connection.request(method, PATH, body=WITNESS if method == "PUT" else None)
        response = connection.getresponse()
        return response.status, response.read(len(WITNESS) + 1)
    finally:
        connection.close()


def probe(mode):
    # Missing secrets disable the gRPC listener. Never infer remote availability
    # from a successful write to the sidecar's own disk.
    with socket.create_connection((HOST, 9092), timeout=3):
        pass
    status, data = request("GET")
    if status == 200:
        if data != WITNESS:
            return "invalid"
        return "warm"
    if status == 404:
        if mode == "write" and request("PUT")[0] not in (200, 201, 204):
            return "rejected"
        return "cold"
    return "unavailable"


def counters():
    # Backend GETs (including the witness) are distinct from Bazel action hits.
    connection = http.client.HTTPConnection(HOST, 8080, timeout=5)
    try:
        connection.request("GET", "/metrics")
        response = connection.getresponse()
        if response.status != 200:
            raise OSError
        values = re.findall(rb"^bazel_remote_s3_cache_(hits|misses) ([0-9]{1,18})$",
                            response.read(1024 * 1024), re.M)
        data = dict(values)
        if set(data) != {b"hits", b"misses"}:
            raise OSError
        return int(data[b"hits"]), int(data[b"misses"])
    finally:
        connection.close()


def main(mode):
    if mode == "counters":
        try:
            hits, misses = counters()
            print(f"ECS S3 GETs including witness: hits={hits}, misses or errors={misses}")
        except (OSError, http.client.HTTPException):
            print("::warning::Private cache counters unavailable")
        return
    if mode not in ("read", "write"):
        return
    try:
        status = probe(mode)
    except (OSError, http.client.HTTPException):
        status = "unavailable"
    print(f"ECS private cache: {mode}, cross-run witness={status}")
    if status not in ("cold", "warm"):
        print("::warning::Private cache probe failed; building locally")
        return
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as dest:
        print(f"OASIS7_ECS_BAZEL_CACHE={mode}", file=dest)


if __name__ == "__main__":
    main(sys.argv[1])
