"""Read a candidate Git tree without running its code or checking out remote files."""

import hashlib
import subprocess
from pathlib import Path, PurePosixPath

REPO = Path(__file__).resolve().parents[1]


def files_for(project):
    base = REPO / "demos" / project
    names = ["Cargo.toml", "Cargo.lock", "Dockerfile", ".dockerignore", "README.md"]
    if project != "DEMO-01":
        names.append("src/runtime.rs")
    return {name: (base / name).read_bytes() for name in names if (base / name).is_file()}


def pending_prd(path, project, head, status):
    """Resume a first attempt interrupted between copying the frozen PRD and committing."""
    if head != project["baseline"] or status != b"?? PRD.md\0":
        return False
    file = path / "PRD.md"
    return (
        not file.is_symlink()
        and file.is_file()
        and file.stat().st_size < 10_000_000
        and "sha256:" + hashlib.sha256(file.read_bytes()).hexdigest() == project["prd_digest"]
    )


def inspect_tree(path, project):
    """Check PRD/scaffold conflicts, entrypoints and tracked modes without exporting source."""

    def local(*args):
        result = subprocess.run(["git", "-C", path, *args], capture_output=True, timeout=45)
        if result.returncode:
            raise RuntimeError("cannot inspect baseline tree")
        return result.stdout

    commit = project["baseline"]
    if local("rev-parse", "HEAD").decode().strip() != commit:
        raise RuntimeError("baseline changed during clone")
    if project.get("production") is not None:
        from production import snapshot, verify

        try:
            approved = snapshot(path, commit)
            verify(approved, project)
        except ValueError as error:
            raise RuntimeError("production baseline does not match its approved inputs") from error
    scaffold = files_for(project["id"])
    tracked = set()
    entries = local("ls-tree", "-r", "-z", "-l", commit).split(b"\0")
    for record in entries:
        if not record:
            continue
        meta, raw = record.split(b"\t", 1)
        mode, kind, obj, size = meta.split()
        name = raw.decode("utf-8")
        file = PurePosixPath(name)
        if kind != b"blob" or mode not in (b"100644", b"100755") or int(size) >= 10_000_000:
            raise RuntimeError("unsupported file type or size")
        if (
            file.is_absolute()
            or ".." in file.parts
            or ".cargo" in file.parts
            or file.name in {".env", ".gitmodules", ".gitattributes", "build.rs"}
            or file.suffix in {".key", ".pem", ".p12"}
        ):
            raise RuntimeError("baseline contains a private file or an unexpected build input")
        if name == "PRD.md":
            if (
                "sha256:" + hashlib.sha256(local("cat-file", "blob", obj)).hexdigest()
                != project["prd_digest"]
            ):
                raise RuntimeError("tracked PRD differs from approved file")
        if name in scaffold and name != "README.md" and local("cat-file", "blob", obj) != scaffold[name]:
            raise RuntimeError("tracked build files conflict with the frozen scaffold")
        tracked.add(name)
    return {
        "id": project["id"],
        "baseline": commit,
        "tree": local("rev-parse", commit + "^{tree}").decode().strip(),
        "files": len(tracked),
        "readme_only": tracked == {"README.md"},
        "prd": "matches" if "PRD.md" in tracked else "will_add_from_fixture",
        "scaffold": "compatible",
        "checkout": False,
    }


def test_fixture_layer(tree, frozen, project):
    """Supply only committed, independently frozen test data to the disposable test stage."""
    folder = tree / "tests/fixtures"
    if not folder.exists():
        return ""
    allowed = {
        "keys/demo05-fixture.pub",
        "valid.jsonl",
        "duplicate.jsonl",
        "conflict.jsonl",
        "float.jsonl",
        "tampered.jsonl",
    }
    paths = list(folder.rglob("*"))
    if (
        project != "DEMO-05"
        or folder.is_symlink()
        or any(path.is_symlink() for path in paths)
        or {path.relative_to(folder).as_posix() for path in paths if path.is_file()} != allowed
    ):
        raise RuntimeError("unexpected test fixture files")
    for name in allowed:
        if (folder / name).read_bytes() != (frozen / name).read_bytes():
            raise RuntimeError("test fixture differs from frozen input")
    return "COPY tests/fixtures/ ./tests/fixtures/"
