"""Exercise the offline reports command against explicitly supplied signed cases on an idle host."""
import argparse
import hashlib
import json
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def read(path):
    return json.loads(path.read_bytes())


def fetch(url, method="GET", headers=None):
    request = urllib.request.Request(url, method=method, headers=headers or {})
    try:
        with HTTP.open(request, timeout=5) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as exc:
        return exc.code, b""


def run(args, scratch):
    unused = scratch / "no-workshop"
    cmd = [args.bin, "--home", unused, "reports", "--keys", args.keys]
    case = args.cases[0]
    indexes = [read(d / "handoff.json") for d in args.cases]
    first = indexes[0]
    url = urllib.parse.urlsplit(first["tests"])
    require(url.scheme == "http" and url.hostname == "127.0.0.1" and url.port, "loopback only")
    base = f"http://127.0.0.1:{url.port}"
    require(all(i[k].startswith(base + "/") for i in indexes for k in ("tests", "download", "audit")),
            "use one original loopback port")
    try:
        fetch(base)
    except urllib.error.URLError:
        pass
    else:
        raise RuntimeError("original port already in use")
    invalid = []

    def must_reject(label, *items):
        # A reader accepting a changed input would block instead of returning an error.
        r = subprocess.run([*cmd, *items], capture_output=True, timeout=25)
        require(r.returncode > 0 and b"Address already in use" not in r.stderr, label)
        invalid.append(label)

    fixture = scratch / "case"
    fixture.mkdir()
    names = ["test-report.json", "matrix-anchors.json", "handoff.json", "delivery.tar.gz"]
    for name in names:
        shutil.copyfile(case / name, fixture / name)
    for name in names:
        file = fixture / name
        saved = file.read_bytes()
        if name.endswith(".json") and name != "test-report.json":
            data = read(file)
            data["revision"] += 1
            file.write_text(json.dumps(data))
        else:
            file.write_bytes(saved + b"\n")
        must_reject(name, fixture)
        file.write_bytes(saved)
    must_reject("duplicate task", case, case)
    fixture.joinpath("test-report.json").unlink()
    fixture.joinpath("test-report.json").symlink_to(case / "test-report.json")
    must_reject("symlink", fixture)
    fixture.joinpath("test-report.json").unlink()
    shutil.copyfile(case / "test-report.json", fixture / "test-report.json")
    tested = []
    for bundles in (False, True):
        reader = subprocess.Popen(
            [*cmd, *(["--with-bundles"] if bundles else []), fixture, *args.cases[1:]],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
        )
        try:
            deadline = time.monotonic() + 90
            while True:
                require(reader.poll() is None and time.monotonic() < deadline, "reader did not start")
                try:
                    require(fetch(base)[0] == 200, "no report index")
                    break
                except urllib.error.URLError:
                    time.sleep(0.15)
            # A later change to a loose file must never be served to a visitor.
            fixture.joinpath("test-report.json").write_bytes(b"unverified")
            for ix, folder in zip(indexes, args.cases):
                status, doc = fetch(ix["audit"])
                require(status == 200 and ix["report"]["run"].encode() in doc, "wrong task")
                status, tests = fetch(ix["tests"])
                require(status == 200 and tests == (folder / "test-report.json").read_bytes(), "test report mismatch")
                status, archive = fetch(ix["download"])
                if bundles:
                    require(status == 200 and "sha256:" + hashlib.sha256(archive).hexdigest() == ix["bundle_digest"],
                            "wrong bundle")
                else:
                    require(status == 404, "bundle must be opt-in")
            test = first["tests"]
            probes = [
                (base + "/api/decision", "POST", {}),
                (base + "/api/state", "GET", {}),
                (base + "/changes", "GET", {}),
                (test + "&run=another", "GET", {}),
                (test.partition("&name=")[0] + "&name=operator.token", "GET", {}),
                (test, "GET", {"Host": "other.invalid"}),
                (test, "GET", {"Origin": "https://other.invalid"}),
                (first["download"].partition("&revision=")[0] + "&revision=0", "GET", {}),
            ]
            codes = [fetch(*probe)[0] for probe in probes]
            require(all(s in (400, 403, 404, 405) for s in codes), "unexpected route available")
            tested.append({"bundles": bundles, "reports": len(indexes), "refused": codes})
        finally:
            reader.terminate()
            reader.wait(timeout=10)
            shutil.copyfile(case / "test-report.json", fixture / "test-report.json")
    require(not unused.exists(), "created workshop state")
    return {"ok": True, "no_workshop": True, "invalid_inputs_refused": invalid, "checks": tested}


if __name__ == "__main__":
    os.umask(0o077)
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--bin", type=Path, required=True)
    cli.add_argument("--keys", type=Path, required=True)
    cli.add_argument("cases", nargs="+", type=Path)
    with tempfile.TemporaryDirectory() as directory:
        print(json.dumps(run(cli.parse_args(), Path(directory)), indent=2))
