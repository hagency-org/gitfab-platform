"""Private test identities on a loopback-only fixture. Uses the lab Pasion PKCE flow.
The local account bootstrap is deliberately separate from live mode.
"""

import base64, hashlib, http.cookiejar, json, os, secrets, time
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlencode, urlparse
from urllib.request import HTTPCookieProcessor, HTTPRedirectHandler, ProxyHandler, Request, build_opener

PORT = int(os.environ.get("GITFAB_LAB_PORT", "8099"))
if not 1024 <= PORT <= 65535:
    raise RuntimeError("invalid test server port")
BASE = f"http://127.0.0.1:{PORT}"
if PORT == 8098:
    raise RuntimeError("this port is reserved for the separate desktop lab")
ROOT = Path(os.environ["GITFAB_LAB_ROOT"]).resolve()
DIR = ROOT
ADMIN = "gitfabadmin"
ACCOUNTS = DIR / "accounts.json"


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def private_write(path, text):
    path = Path(path)
    tmp = path.with_suffix(path.suffix + ".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(text)
    os.replace(tmp, path)


class Session:
    """A cookie session signed in to Pasion, like a browser."""

    def __init__(self, username, password, base=BASE, login=True):
        self.base = base
        self.credentials = {"username": username, "password": password}
        self.http = build_opener(
            ProxyHandler({}), NoRedirect(), HTTPCookieProcessor(http.cookiejar.CookieJar())
        )
        if login:
            self.call("/auth/api/v1/auth/login", self.credentials)

    def call(self, path, body=None, form=False, extra=None, method=None):
        url = path if path.startswith("http") else self.base + path
        if not url.startswith(self.base + "/"):
            raise RuntimeError("non-local URL refused")
        data = (
            None if body is None else (urlencode(body).encode() if form else json.dumps(body).encode())
        )
        headers = {"Content-Type": "application/x-www-form-urlencoded" if form else "application/json"}
        headers.update(extra or {})
        try:
            with self.http.open(
                Request(url, data=data, headers=headers, method=method), timeout=30
            ) as reply:
                raw = reply.read()
                return json.loads(raw) if raw else {}
        except HTTPError as error:
            if error.code in (302, 303, 307):
                return {"redirect_url": error.headers["Location"]}
            detail = "request refused"
            raise RuntimeError(f"{path.split('?')[0]} -> HTTP {error.code}: {detail}") from None

    def follow_authorization(self, authorization_url):
        """Open an authorization URL as the signed-in user; consent if asked. Returns the callback URL."""
        destination = self.call(authorization_url)["redirect_url"]
        for _ in range(5):
            path = urlparse(destination).path
            query = parse_qs(urlparse(destination).query)
            if path.endswith("/login") and query.get("kind") == ["continue_authorization_grant"]:
                # prompt=login: sign in again (as the login page would), then continue that grant.
                self.call("/auth/api/v1/auth/login", self.credentials)
                destination = self.call(
                    "/auth/api/v1/oauth2/consent/" + query["id"][0],
                    {"action": "consent"},
                    extra={"Origin": self.base},
                )["redirect_url"]
                continue
            if "/consent/" in path or path.rstrip("/").split("/")[-2:-1] == ["consent"]:
                consent = destination.rstrip("/").rsplit("/", 1)[-1]
                destination = self.call(
                    "/auth/api/v1/oauth2/consent/" + consent,
                    {"action": "consent"},
                    extra={"Origin": self.base},
                )["redirect_url"]
                continue
            if destination.startswith("/auth/") or destination.startswith(self.base + "/auth/"):
                destination = self.call(destination)["redirect_url"]
                continue
            return destination
        raise RuntimeError("authorization did not reach a callback")

    def token(self, scope, device=None):
        """A PKCE access token for this user with `scope` (fixture client, callback never served)."""
        redirect = "http://127.0.0.1:13377/console/server-login/callback"
        client = self.call(
            "/auth/oauth2/registration",
            {
                "client_name": "GitFab loopback fixture",
                "client_uri": "https://github.com/chrislearn/hagency-client",
                "application_type": "native",
                "token_endpoint_auth_method": "none",
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "redirect_uris": ["http://127.0.0.1/console/server-login/callback"],
            },
        )["client_id"]
        verifier, state = secrets.token_urlsafe(48), secrets.token_urlsafe(32)
        challenge = (
            base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
        )
        if device:
            scope += " urn:matrix:client:device:" + device
        callback = self.follow_authorization(
            "/auth/authorize?"
            + urlencode(
                {
                    "client_id": client,
                    "response_type": "code",
                    "redirect_uri": redirect,
                    "state": state,
                    "code_challenge": challenge,
                    "code_challenge_method": "S256",
                    "scope": scope,
                }
            )
        )
        query = parse_qs(urlparse(callback).query)
        if not callback.startswith(redirect + "?") or query.get("state") != [state]:
            raise RuntimeError("wrong OAuth callback or state")
        return self.call(
            "/auth/oauth2/token",
            {
                "grant_type": "authorization_code",
                "client_id": client,
                "redirect_uri": redirect,
                "code": query["code"][0],
                "code_verifier": verifier,
            },
            form=True,
        )["access_token"]


def accounts():
    return json.loads(ACCOUNTS.read_text()) if ACCOUNTS.exists() else {}


def admin():
    return Session(ADMIN, (DIR / "admin-password").read_text().strip())


def create_users(names):
    """Create Pasion users (provisioned into Matrix by Pasion's own job) and remember their passwords."""
    known = accounts()
    known.setdefault(ADMIN, {"password_file": str(DIR / "admin-password")})
    session = admin()
    token = session.token("urn:pasion:admin")
    auth = {"Authorization": "Bearer " + token}
    for name in names:
        if name in known:
            continue
        user = session.call("/auth/api/admin/v1/users", {"username": name}, extra=auth)["data"]
        password = secrets.token_urlsafe(18)
        for delay in [0, 3, 15, 60]:
            time.sleep(delay)
            try:
                session.call(
                    f"/auth/api/admin/v1/users/{user['id']}/set-password",
                    {"password": password},
                    extra=auth,
                )
                break
            except RuntimeError as exc:
                if "HTTP 429" not in str(exc) or delay == 60:
                    raise
        known[name] = {"password": password, "user_id": f"@{name}:localhost:{PORT}"}
        private_write(ACCOUNTS, json.dumps(known, indent=2))
        print("created", name)
    return known


def password(name):
    entry = accounts()[name]
    return Path(entry["password_file"]).read_text() if "password_file" in entry else entry["password"]


OPENER = build_opener(ProxyHandler({}), NoRedirect())


def call(token, method, path, body=None, base="/_matrix/client/v3"):
    data = None if body is None else json.dumps(body).encode()
    request = Request(
        BASE + base + path,
        data=data,
        method=method,
        headers={"Authorization": "Bearer " + token, "Content-Type": "application/json"},
    )
    try:
        with OPENER.open(request, timeout=30) as reply:
            content = reply.read()
            return json.loads(content) if content else {}
    except HTTPError as e:
        try:
            error = json.load(e)
            message = error.get("code", error.get("errcode", "unknown"))
        except (ValueError, TypeError, AttributeError):
            message = "unknown"
        raise RuntimeError(f"{method} {path} -> {e.code} {message}") from None
