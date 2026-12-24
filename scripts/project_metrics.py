"""Public repository metrics. Never fetch code into a checkout, accept redirects or export author identifiers."""

import collections
import datetime as dt
import hashlib
import json
import os
import re
import subprocess
import urllib.error
import urllib.parse
import urllib.request

API = {
    "github": "https://api.github.com/repos/",
    "gitcode": "https://api.gitcode.com/api/v5/repos/",
    "gitee": "https://gitee.com/api/v5/repos/",
}
# Each API has its own credentials. Git fetches and published snapshots never use them.
API_AUTH = {
    "github": ("GITHUB_TOKEN", "Bearer"),
    "gitcode": ("ATOMGIT_TOKEN", "Bearer"),
    "gitee": ("GITEE_TOKEN", "token"),
}
DOMAINS = {"github": "github.com", "gitcode": "gitcode.com", "gitee": "gitee.com"}
WINDOW = 90
SHA = re.compile("[0-9a-f]{40}")
SEGMENT = re.compile("[a-zA-Z0-9][a-zA-Z0-9_.-]{0,89}")
REF = re.compile("[a-zA-Z0-9_][a-zA-Z0-9_./-]{0,126}")


class Invalid(ValueError):
    """The requested measurement is not sufficiently trustworthy."""


def check(condition):
    if not condition:
        raise Invalid("unconfirmed measurement")


def validate(sources):
    check(isinstance(sources, list) and 1 <= len(sources) <= 12)
    ids = set()
    repos = set()
    for s in sources:
        check(
            isinstance(s, dict)
            and set(s) == {"id", "host", "repo", "name"}
            and all(isinstance(v, str) for v in s.values())
        )
        parts = s["repo"].split("/")
        pair = (s["host"], s["repo"].lower())
        check(
            s["host"] in API
            and len(parts) == 2
            and all(SEGMENT.fullmatch(v) for v in parts)
            and re.fullmatch(r"[a-z][a-z0-9-]{1,47}", s["id"])
            and s["id"] not in ids
            and pair not in repos
            and re.fullmatch(r"[\w.-]{2,42}", s["name"])
        )
        repos.add(pair)
        ids.add(s["id"])
    return sources


def count(value):
    check(type(value) is int and 0 <= value < 2**53)
    return value


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


class Remote:
    def __init__(self, source):
        validate([source])
        self.source = source
        self.host = source["host"]
        self.root = API[self.host] + source["repo"]
        self.opener = urllib.request.build_opener(NoRedirect())

    def read(self, resource="", **args):
        url = self.root + resource
        if args:
            url += "?" + urllib.parse.urlencode(args)
        headers = {"Accept": "application/json", "User-Agent": "GitFab-Observatory/1.0"}
        request = urllib.request.Request(url, headers=headers)
        variable, scheme = API_AUTH[self.host]
        token = os.getenv(variable)
        if token:
            check(re.fullmatch(r"[A-Za-z0-9._~+/-]+=*", token) is not None)
            request.add_unredirected_header("Authorization", f"{scheme} {token}")
        # All paths and hosts are constructed above. Link headers supply counts, never another request URL.
        with self.opener.open(request, timeout=15) as response:
            raw = response.read(6_000_001)
            check(response.status == 200 and len(raw) <= 6_000_000)
            return json.loads(raw), response.headers.get("Link", "")

    def pull_requests(self):
        github = self.host == "github"
        if github:
            rows, link = self.read("/pulls", state="open", page=1, per_page=1)
            check(isinstance(rows, list) and len(rows) <= 1)
            if not rows:
                check(not link)
                return 0
            check(rows[0]["state"] == "open")
            if not link:
                return 1
            page = re.search(r'<([^<>]+)>;\s*rel="last"', link)
            check(page)
            href = urllib.parse.urlsplit(page[1])
            query = urllib.parse.parse_qs(href.query)
            check(
                href.scheme == "https"
                and href.netloc == "api.github.com"
                and query.get("state") == ["open"]
                and query.get("per_page") == ["1"]
                and len(query.get("page", [])) == 1
            )
            value = count(int(query["page"][0]))
            check(value > 1)
            return value
        seen = set()
        for page in range(1, 31):
            rows, _ = self.read("/pulls", state="open", page=page, per_page=100)
            check(isinstance(rows, list) and len(rows) <= 100)
            if not rows:
                return len(seen)
            before = len(seen)
            for r in rows:
                check(r["state"] == "open" and type(r["number"]) is int and r["number"] > 0)
                seen.add(r["number"])
            check(len(seen) > before)
        raise Invalid("paging limit reached")

    def measure(self):
        meta, _ = self.read()
        check(meta["private"] is False and meta["full_name"].lower() == self.source["repo"].lower())
        branch = meta["default_branch"]
        check(REF.fullmatch(branch) and ".." not in branch and "//" not in branch)
        commits, _ = self.read("/commits", sha=branch, page=1, per_page=1)
        check(isinstance(commits, list) and len(commits) <= 1)
        head = commits[0]["sha"] if commits else None
        check(head is None or SHA.fullmatch(head))
        raw = count(meta["open_issues_count"])
        pulls = self.pull_requests()
        issues = count(raw - pulls if self.host == "github" else raw)
        return {
            "branch": branch,
            "sha": head,
            "stars": count(meta["stargazers_count"]),
            "forks": count(meta["forks_count"]),
            "issues": issues,
            "prs": pulls,
            "issue_field": raw,
        }


def repository(root, *args, ok=(0,), timeout=90):
    # No credentials, custom helpers, hooks, checkout, submodules, or programs from the project.
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(root.parent),
        "LANG": "C",
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_NO_REPLACE_OBJECTS": "1",
        "GIT_NO_LAZY_FETCH": "1",
    }
    result = subprocess.run(
        [
            "git",
            "-C",
            root,
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "credential.helper=",
            "-c",
            "http.followRedirects=false",
            "-c",
            "protocol.version=2",
            "-c",
            "gc.auto=0",
            *args,
        ],
        timeout=timeout,
        check=False,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        env=env,
    )
    check(result.returncode in ok)
    return result


def date(ts):
    return dt.datetime.fromtimestamp(ts, dt.timezone.utc).date()


def window(history, now):
    daily = history["days"]
    started = collections.Counter(history["authors"].values())
    first = date(now) - dt.timedelta(days=WINDOW - 1)
    total = sum(n for when, n in started.items() if when < first.isoformat())
    trend = []
    for offset in range(WINDOW):
        day = (first + dt.timedelta(days=offset)).isoformat()
        total += started[day]
        trend.append({"day": day, "commits": daily.get(day, 0), "authors": total, "new": started[day]})
    return trend


def accumulate(previous, lines, now):
    """Git's reachability range excludes all previously counted commits, including merged histories."""
    days = collections.Counter(previous.get("days", {}))
    authors = dict(previous.get("authors", {}))
    latest = previous.get("latest")
    seen = set()
    for row in lines.split(b"\0"):
        if not row:
            continue
        sha, value, author = row.split(b" ", 2)
        check(SHA.fullmatch(sha.decode("ascii")) and author.strip())
        if sha in seen:
            continue
        seen.add(sha)
        timestamp = count(int(value))
        check(timestamp <= now + 300 and date(timestamp) <= date(now))
        day = date(timestamp).isoformat()
        key = hashlib.sha256(author.strip().lower()).hexdigest()
        authors[key] = min(day, authors.get(key, day))
        days[day] += 1
        latest = max(latest or 0, timestamp)
    return {"days": dict(days), "authors": authors, "latest": latest, "new_commits": len(seen)}


def history(root, source, meta, prior, now):
    name = source["id"]
    folder = root / (name + ".git")
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    check(not folder.is_symlink() and folder.resolve().parent == root.resolve())
    if not (folder / "HEAD").is_file():
        repository(folder, "init", "--bare", "-q")
    branch = meta["branch"]
    head = meta["sha"]
    cursor = prior.get("cursor")
    if head is None:
        check(not cursor)
        return {**accumulate({}, b"", now), "branch": branch, "cursor": None, "mode": "empty"}
    if cursor and prior.get("branch") == branch and head == cursor:
        return {**prior, "new_commits": 0, "mode": "unchanged"}
    origin = f"https://{DOMAINS[source['host']]}/{source['repo']}.git"
    repository(
        folder,
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-auto-maintenance",
        "--quiet",
        "--filter=tree:0",
        origin,
        f"+refs/heads/{branch}:refs/gitfab/active",
    )
    actual = repository(folder, "rev-parse", "refs/gitfab/active").stdout.strip().decode("ascii")
    check(actual == head)
    forward = bool(
        cursor
        and prior["branch"] == branch
        and SHA.fullmatch(cursor)
        and repository(folder, "merge-base", "--is-ancestor", cursor, head, ok=(0, 1, 128)).returncode
        == 0
    )
    span = f"{cursor}..{head}" if forward else head
    rows = repository(
        folder,
        "log",
        "--no-merges",
        "--no-show-signature",
        "--pretty=format:%H %ct %ae",
        "-z",
        span,
        "--",
    ).stdout
    info = accumulate(prior if forward else {}, rows, now)
    return {**info, "branch": branch, "cursor": head, "mode": "incremental" if forward else "rebuilt"}


def limited(error):
    if error.code != 403:
        return error.code == 429
    headers = error.headers or {}
    if headers.get("Retry-After") or headers.get("X-RateLimit-Remaining") == "0":
        return True
    try:
        # A few providers return plain text instead of a Retry-After header.
        # Never save provider error bodies or send them to the browser.
        message = error.read(2048).lower()
    except OSError:
        return False
    return b"rate limit exceeded" in message


def sample(source, cache, root, now, *, client=Remote, load=history):
    try:
        meta = client(source).measure()
        prior = cache if cache.get("source") == source else {}
        result = load(root, source, meta, prior.get("history", {}), now)
        trend = window(result, now)
        today = trend[-1]["day"]
        observed = {
            item["day"]: item
            for item in prior.get("samples", [])
            if trend[0]["day"] <= item["day"] <= today
        }
        observed[today] = {
            "day": today,
            **{key: meta[key] for key in ("stars", "forks", "issues", "prs")},
        }
        samples = [observed[d] for d in sorted(observed)]
        metrics = {
            **meta,
            "history": trend,
            "snapshots": samples,
            "latest": result["latest"],
            "commits": sum(result["days"].values()),
            "contributors": len(result["authors"]),
            "increment": result["new_commits"],
            "cursor": result["mode"],
            "success": now,
        }
        local = {"source": source, "history": result, "samples": samples, "metrics": metrics}
        issue = None
    except urllib.error.HTTPError as e:
        issue = (
            "rate"
            if limited(e)
            else "access"
            if e.code in (401, 403)
            else "missing"
            if e.code == 404
            else "server"
        )
    except (OSError, subprocess.SubprocessError, urllib.error.URLError):
        issue = "transport"
    except (AttributeError, IndexError, ValueError, KeyError, TypeError, OverflowError):
        issue = "unconfirmed"
    if issue:
        local = cache if cache.get("source") == source else {}
        metrics = local.get("metrics")
    return local, {"source": source, "metrics": metrics, "reason": issue, "attempt": now}
