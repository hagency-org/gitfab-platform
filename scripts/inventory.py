#!/usr/bin/env python3
"""Build a Cargo dependency graph from locked metadata. No local paths or provider credentials are exported."""

import argparse
import datetime
import json
from pathlib import Path
import re
import subprocess
from urllib.parse import quote
import uuid

from setup import REPO, sha


def check(test, why):
    if not test:
        raise ValueError(why)


def graph(metadata, lock, roots=None):
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    if roots is None:
        roots = [metadata["resolve"]["root"]]
    check(roots and all(r in nodes for r in roots), "missing root manifest")
    locked = {}
    for paragraph in lock.decode().split("[[package]]")[1:]:
        props = dict(re.findall(r'(?m)^(name|version|source|checksum) = "([^"]+)"$', paragraph))
        locked[(props["name"], props["version"], props.get("source"))] = props.get("checksum")
    stack = list(roots)
    included = set()
    edges = set()
    while stack:
        parent = stack.pop()
        if parent in included:
            continue
        included.add(parent)
        for dep in nodes[parent]["deps"]:
            kinds = {v["kind"] for v in dep["dep_kinds"]}
            if kinds == {"dev"}:
                continue
            child = dep["pkg"]
            edges.add((parent, child, "BUILD_DEPENDENCY_OF" if kinds == {"build"} else "DEPENDS_ON"))
            stack.append(child)
    names = {}
    rows = []
    for ident in sorted(included):
        p = packages[ident]
        name, version, source = p["name"], p["version"], p["source"]
        check(
            re.fullmatch(r"[a-zA-Z0-9_.-]+", name) and re.fullmatch(r"[a-zA-Z0-9_.+-]+", version),
            "invalid crate name or version",
        )
        key = (name, version, source)
        check(key in locked, "unlocked package")
        check(
            source == "registry+https://github.com/rust-lang/crates.io-index"
            or source is None
            and ident in roots,
            "unsupported package source",
        )
        ref = "SPDXRef-Cargo-" + sha(f"{name}@{version}".encode())[7:27]
        names[ident] = ref
        license_id = p["license"] or "NOASSERTION"
        if license_id in ("Apache-2.0/MIT", "MIT/Apache-2.0"):
            license_id = license_id.replace("/", " OR ")
        check(len(license_id) < 300 and "\n" not in license_id, "invalid license data")
        item = dict(
            SPDXID=ref,
            name=name,
            versionInfo=version,
            filesAnalyzed=False,
            licenseDeclared=license_id,
            licenseConcluded="NOASSERTION",
            copyrightText="NOASSERTION",
            downloadLocation=f"https://crates.io/api/v1/crates/{name}/{version}/download"
            if source
            else "NOASSERTION",
            primaryPackagePurpose="LIBRARY" if source else "APPLICATION",
        )
        if source:
            digest = locked[key]
            check(digest and re.fullmatch("[a-f0-9]{64}", digest), "missing checksum")
            item.update(
                checksums=[dict(algorithm="SHA256", checksumValue=digest)],
                externalRefs=[
                    dict(
                        referenceCategory="PACKAGE-MANAGER",
                        referenceType="purl",
                        referenceLocator=f"pkg:cargo/{name}@{quote(version, safe='')}",
                    )
                ],
            )
        rows.append(item)
    check(len(set(names.values())) == len(names), "duplicate package ID")
    relationships = []
    for parent, child, kind in sorted(edges):
        a, b = (child, parent) if kind == "BUILD_DEPENDENCY_OF" else (parent, child)
        relationships.append(
            dict(spdxElementId=names[a], relatedSpdxElement=names[b], relationshipType=kind)
        )
    return {
        "schema": "gitfab.cargo.v1",
        "lock_digest": sha(lock),
        "roots": [names[r] for r in roots],
        "packages": sorted(rows, key=lambda r: (r["name"], r["versionInfo"])),
        "relationships": sorted(
            relationships,
            key=lambda r: (r["spdxElementId"], r["relatedSpdxElement"], r["relationshipType"]),
        ),
        "noassertion": sorted(
            p["name"] + "@" + p["versionInfo"] for p in rows if p["licenseDeclared"] == "NOASSERTION"
        ),
    }


def workspace(out, target):
    args = [
        "cargo",
        "metadata",
        "--locked",
        "--offline",
        "--format-version",
        "1",
        "--filter-platform",
        target,
    ]
    data = json.loads(subprocess.check_output(args, cwd=REPO))
    source = graph(data, (REPO / "Cargo.lock").read_bytes(), data["workspace_members"])
    rows = source["packages"]
    dependencies = {
        r["relatedSpdxElement"] for r in source["relationships"] if r["spdxElementId"] in source["roots"]
    }
    title = "gitfab-platform-" + target
    doc = dict(
        spdxVersion="SPDX-2.3",
        dataLicense="CC0-1.0",
        SPDXID="SPDXRef-DOCUMENT",
        name=title,
        documentNamespace=f"https://gitfab.invalid/spdx/{title}/{uuid.uuid4()}",
        creationInfo={
            "created": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "creators": ["Tool: gitfab-inventory-0.1.0"],
        },
        packages=rows,
        relationships=source["relationships"]
        + [
            {
                "spdxElementId": "SPDXRef-DOCUMENT",
                "relationshipType": "DESCRIBES",
                "relatedSpdxElement": item,
            }
            for item in source["roots"]
        ],
    )
    out.mkdir(parents=True, exist_ok=True)
    (out / (title + ".spdx.json")).write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
    lines = [
        "# GitFab 工坊依赖清单",
        "",
        f"目标平台为 {target}。包含 {len(rows)} 个工作区及依赖包。依赖锁文件摘要为 {source['lock_digest']}。",
        "",
        "清单取自 Cargo.lock 与指定目标平台的 Cargo 解析图。仅用于构建或运行的依赖已纳入，开发测试依赖另计。许可证取自包作者的声明。NOASSERTION 表示未提供可识别的声明。",
        "",
        "| 组件 | 版本 | 关系 | 声明的许可证 | 来源 |",
        "|---|---|---|---|---|",
    ]
    for row in rows:
        scope = (
            "工作区"
            if row["SPDXID"] in source["roots"]
            else "直接"
            if row["SPDXID"] in dependencies
            else "间接"
        )
        location = (
            "随附源码"
            if scope == "工作区"
            else f"[crates.io](https://crates.io/crates/{row['name']}/{row['versionInfo']})"
        )
        lines.append(
            f"| {row['name']} | {row['versionInfo']} | {scope} | {row['licenseDeclared']} | {location} |"
        )
    (out / (title + ".md")).write_text("\n".join(lines) + "\n")
    print(title, len(rows), "packages", len(source["noassertion"]), "NOASSERTION")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--target", default="x86_64-unknown-linux-gnu")
    opts = parser.parse_args()
    workspace(opts.output, opts.target)
