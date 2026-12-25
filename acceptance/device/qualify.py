"""Exercise one physical GPU. Local temporary keys are never used for production."""

import argparse
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import socket
import subprocess
import tempfile
import uuid

ROOT = Path(__file__).resolve().parent


def output(*args, cwd=ROOT, timeout=90):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=timeout).strip()


def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def bill(app, sha, device):
    digest = hashlib.sha256(app.read_bytes()).hexdigest()
    return dict(
        spdxVersion="SPDX-2.3",
        dataLicense="CC0-1.0",
        SPDXID="SPDXRef-DOCUMENT",
        name="gitfab-device-" + device,
        documentNamespace="urn:uuid:" + str(uuid.uuid4()),
        creationInfo=dict(
            created=dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            creators=["Tool: GitFab"],
        ),
        documentDescribes=["SPDXRef-Probe"],
        packages=[
            dict(
                SPDXID="SPDXRef-Probe",
                name="gitfab-device-" + device,
                versionInfo=sha,
                filesAnalyzed=False,
                downloadLocation="NOASSERTION",
                licenseDeclared="Apache-2.0",
                licenseConcluded="NOASSERTION",
                copyrightText="NOASSERTION",
                checksums=[dict(algorithm="SHA256", checksumValue=digest)],
                comment="Probe artifact only. Host SDK, driver and OS are not bundled.",
            )
        ],
    )


def qualify(args, stage):
    if output("agent-spec", "--version") != "agent-spec 2.0.0":
        raise SystemExit("expected agent-spec 2.0.0")
    sha = output("git", "rev-parse", "HEAD")
    # Build the committed sources in isolation. No stale target/ or locally edited fixtures.
    files = output("git", "ls-tree", "-r", "--name-only", sha, "--", ".").splitlines()
    for name in files:
        dest = stage / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(subprocess.check_output(["git", "show", f"{sha}:./{name}"], cwd=ROOT))
    subprocess.run(["bash", "build.sh", args.device], cwd=stage, check=True, timeout=180)
    delivery = output("agent-spec", "verify", "delivery", "--format", "json", cwd=stage)
    if {x["key"] for x in json.loads(delivery)["items"]} != {"calculate", "different"}:
        raise SystemExit("unexpected device checks")
    home = args.out.resolve()
    home.mkdir(mode=0o700)
    keys = stage / "ephemeral"
    identities = {}
    for name in ("approver", "runner"):
        output(args.bin_dir / "gitfab", "keygen", "--key-id", name, "--dir", keys)
        identities[name] = (keys / (name + ".pub")).read_text().strip()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    profile = dict(
        schema_version="gitfab.target.v1",
        node=args.node,
        lane="qualification",
        project="DEVICE",
        os="macos" if platform.system() == "Darwin" else "linux",
        arch={"arm64": "aarch64"}.get(platform.machine(), platform.machine()),
        device=args.device,
        runtime="native",
        port=port,
        wait_seconds=20,
        **identities,
    )
    write(home / "target.json", profile)
    folder = home / "1"
    folder.mkdir()
    app = folder / "program"
    shutil.copyfile(stage / "target/program", app)
    (folder / "delivery.json").write_text(delivery + "\n")
    write(folder / "sbom.json", bill(app, sha, args.device))
    write(
        folder / "candidate.json",
        dict(schema_version="gitfab.qualification.v1", project="DEVICE", sha=sha, tag="v0.1.0-device"),
    )
    cli = [args.bin_dir / "gitfab-target", "--home", home]
    order = output(*cli, "authorize", "--key", keys / "approver.key", "--sequence", "1", "--previous", "0")
    (folder / "order.json").write_text(order + "\n")
    summary = json.loads(output(*cli, "run", "--key", keys / "runner.key"))
    checked = json.loads(output(*cli, "verify", "--tip", summary["tip"]))
    if summary != checked or checked["active"] != 1 or checked["count"] != 1:
        raise SystemExit("invalid qualification result")
    write(home / "summary.json", checked)
    print(f"{args.device} qualification complete, checkpoint {checked['tip']}")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", choices=("apple", "nvidia", "amd"))
    parser.add_argument("--node", required=True)
    parser.add_argument("--bin-dir", type=lambda x: Path(x).resolve(), required=True)
    parser.add_argument("--out", type=Path, required=True)
    with tempfile.TemporaryDirectory() as temp:
        qualify(parser.parse_args(), Path(temp))
