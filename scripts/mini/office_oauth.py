"""Office Pasion public client using explicit Device Authorization, never a Desktop session."""

import fcntl
import json
import os
import re
import secrets
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

BASE = "https://client.hagency.org"
OAUTH = BASE + "/auth/oauth2/"
MATRIX = BASE + "/_matrix/client/v3"
API = BASE + "/hagency/api/v1"
DEVICE = "urn:ietf:params:oauth:grant-type:device_code"
N = Path(__file__).resolve().parents[1]
P = N.parents[1]
S = P / "var/space-connect"


def init():
    os.umask(0o077)
    if N.name == "scripts" or not (P / "var").is_dir():
        raise Problem("请先把配置控制器安装到 mini 的原生服务目录。")
    for path in (S, S / "grants", S / "profiles"):
        path.mkdir(exist_ok=True, mode=0o700)
        require(
            path.is_dir()
            and not path.is_symlink()
            and path.stat().st_uid == os.getuid()
            and path.stat().st_mode & 0o077 == 0,
            "请核对授权目录权限。",
        )


class Problem(Exception):
    pass


class RefuseRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


class Upstream(Problem):
    def __init__(self, status, code):
        self.status = status
        self.code = code if re.fullmatch(r"[A-Za-z0-9_.-]{1,96}", str(code)) else "upstream"
        super().__init__("办公室接口返回 HTTP " + str(status) + "（" + self.code + "）。")


def require(value, detail):
    if not value:
        raise Problem(detail)


def save(file, d):
    path = file.with_name(file.name + "." + secrets.token_hex(6))
    with path.open("x", encoding="utf-8") as f:
        os.chmod(path, 0o600)
        # The Rust bridge applies its single-line credential check before parsing JSON.
        json.dump(d, f, ensure_ascii=False, separators=(",", ":"))
        f.flush()
        os.fsync(f.fileno())
    os.replace(path, file)


def read(p):
    require(
        not p.is_symlink() and p.stat().st_uid == os.getuid() and not p.stat().st_mode & 0o077,
        "请核对本机授权文件权限。",
    )
    return json.loads(p.read_bytes())


def http(url, body=None, form=False, token=None):
    require(
        url.startswith(BASE + "/") and "\n" not in url and "\r" not in url, "接口域名不符合办公室配置。"
    )
    hdr = {"User-Agent": "GitFab-Platform/1.0 (office mini)", "Accept": "application/json"}
    if token:
        hdr["Authorization"] = "Bearer " + token
    content = None
    if body is not None:
        hdr["Content-Type"] = "application/x-www-form-urlencoded" if form else "application/json"
        content = (urllib.parse.urlencode(body) if form else json.dumps(body)).encode()
    req = urllib.request.Request(url, headers=hdr, data=content)
    op = urllib.request.build_opener(RefuseRedirect(), urllib.request.ProxyHandler({}))
    try:
        with op.open(req, timeout=18) as r:
            payload = r.read(2 * 1024 * 1024 + 1)
            require(len(payload) <= 2 * 1024 * 1024, "服务器返回过大，未读取。")
            return json.loads(payload)
    except urllib.error.HTTPError as e:
        try:
            d = json.loads(e.read(10000))
        except (ValueError, OSError):
            d = {}
        raise Upstream(e.code, d.get("code") or d.get("errcode") or d.get("error", "upstream")) from None
    except (OSError, ValueError):
        raise Problem("暂时无法访问 client.hagency.org，请检查办公室网络及证书。") from None


def discovery():
    d = http(API + "/discovery")
    require(
        d.get("serverName") == "hagency.org" and "project-board-v5" in d["capabilities"],
        "服务器未提供当前项目看板。",
    )
    oauth = http(BASE + "/auth/.well-known/openid-configuration")
    require(
        oauth.get("issuer") == BASE + "/auth/"
        and oauth.get("device_authorization_endpoint") == OAUTH + "device"
        and oauth.get("token_endpoint") == OAUTH + "token"
        and oauth.get("registration_endpoint") == OAUTH + "registration",
        "办公室登录服务与预期不符。",
    )
    return True


def client():
    file = S / "oauth-client.json"
    if file.is_file():
        return read(file)["id"]
    discovery()
    d = http(
        OAUTH + "registration",
        {
            "client_name": "GitFab 软件工坊 · 办公室 mini",
            "client_uri": "https://github.com/hagency-org/gitfab-platform",
            "application_type": "native",
            "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code", "refresh_token", DEVICE],
            "response_types": ["code"],
            "redirect_uris": ["http://127.0.0.1/gitfab/office/callback"],
        },
    )
    require(d.get("client_id") and DEVICE in d.get("grant_types", []), "登录服务尚未允许设备授权。")
    save(file, {"id": d["client_id"]})
    return d["client_id"]


def begin():
    ident = client()
    d = http(
        OAUTH + "device",
        {
            "client_id": ident,
            "scope": "urn:matrix:client:api:* urn:matrix:client:device:GF" + secrets.token_hex(7).upper(),
        },
        True,
    )
    link = d.get("verification_uri_complete") or d["verification_uri"]
    plain = d["verification_uri"]
    require(
        all(u.startswith(BASE + "/auth/") for u in [plain, link]) and 20 <= d["expires_in"] <= 3600,
        "请核对授权网址。",
    )
    return {
        "client": ident,
        "secret": d["device_code"],
        "code": d["user_code"],
        "href": link,
        "verification": plain,
        "expires": int(time.time()) + int(d["expires_in"]),
        "next": 0,
        "interval": max(d.get("interval", 5), 5),
    }


def grant(role):
    require(role in ("owner", "coordinator"), "请选择有效身份。")
    return S / "grants" / (role + ".json")


def lookup(key):
    d = http(MATRIX + "/account/whoami", token=key)
    require(re.fullmatch(r"@[^:\s]+:hagency\.org", d.get("user_id", "")), "请使用办公室账号。")
    return d["user_id"]


def answer(role, d):
    now = int(time.time())
    require(now < d["expires"], "本次授权已过期，请重试。")
    if now < d["next"]:
        return False
    d["next"] = now + d["interval"]
    try:
        token = http(
            OAUTH + "token",
            {"client_id": d["client"], "grant_type": DEVICE, "device_code": d["secret"]},
            True,
        )
    except Upstream as e:
        if e.code == "authorization_pending":
            return False
        if e.code == "slow_down":
            d["interval"] += 5
            d["next"] = now + d["interval"]
            return False
        if e.code in ("access_denied", "expired_token"):
            raise Problem("授权已取消或过期。请按需重新授权。") from None
        raise
    who = lookup(token["access_token"])
    other = grant("owner" if role == "coordinator" else "coordinator")
    require(
        not other.exists() or read(other).get("mxid") != who,
        "这个账号已用于另一个身份。已有授权已保留。请让管理员用工坊专用账号授权，个人账号只需授权一次。",
    )
    require(bool(token.get("refresh_token")), "此授权未提供续期信息，请重新授权。")
    save(
        grant(role),
        {
            "base": BASE,
            "mxid": who,
            "client_id": d["client"],
            "access_token": token["access_token"],
            "refresh_token": token["refresh_token"],
            "expires_at": now + int(token.get("expires_in", 300)),
        },
    )
    return True


def access(role):
    p = grant(role)
    require(p.is_file(), "请先完成两个独立身份的授权。")
    with p.with_suffix(".lock").open("a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        d = read(p)
        require(d.get("base") == BASE, "授权域名发生变化。")
        if d["expires_at"] <= time.time() + 60:
            response = http(
                OAUTH + "token",
                {
                    "client_id": d["client_id"],
                    "refresh_token": d["refresh_token"],
                    "grant_type": "refresh_token",
                },
                True,
            )
            d.update(
                access_token=response["access_token"],
                refresh_token=response.get("refresh_token", d["refresh_token"]),
                expires_at=int(time.time()) + int(response.get("expires_in", 300)),
            )
            save(p, d)
        return d["access_token"], d["mxid"]


def session(role):
    key, who = access(role)
    d = http(API + "/sessions/pasion", {"accessToken": key})
    require(d.get("mxid") == who, "授权的身份发生变更，请重新核对。")
    return d["token"], who


if __name__ == "__main__":
    init()
    try:
        print("discovery ready", discovery())
        print("private device app available", bool(client()))
    except Problem as e:
        print(str(e))
        raise SystemExit(1)
