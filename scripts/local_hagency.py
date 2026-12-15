"""Bootstrap a private non-federated Space on a loopback acceptance server."""

import fcntl
import os
import json
import time
from urllib.parse import quote
import lab_client as mx
from lab_client import ROOT, PORT

os.umask(0o077)
ROOT.mkdir(exist_ok=True, mode=0o700)
NAMES = ["gitfab_lab_owner", "gitfab_coordinator", "gitfab_lab_outsider"]
SCOPE = "/hagency/api/v1"
PATH = ROOT / "lab.json"


def save(obj):
    mx.private_write(PATH, json.dumps(obj, ensure_ascii=False, indent=2))


class LabSession(mx.Session):
    """Keep a private refresh grant for the service, not the shared test token cache."""

    def call(self, path, body=None, **kwargs):
        reply = super().call(path, body, **kwargs)
        if path == "/auth/oauth2/token":
            self.grant = {
                "base": self.base,
                "client_id": body["client_id"],
                "access_token": reply["access_token"],
                "refresh_token": reply["refresh_token"],
                "expires_at": int(time.time()) + int(reply["expires_in"]),
            }
        return reply


def lab_token(name):
    if name not in NAMES:
        raise RuntimeError("unrecognised fixture identity")
    file = ROOT / (name + ".token")
    with (ROOT / (name + ".lock")).open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if file.exists() and file.read_text().startswith("{"):
            old = json.loads(file.read_text())
            if old["base"] != mx.BASE:
                raise RuntimeError("wrong lab issuer")
            if old["expires_at"] > time.time() + 30:
                return old["access_token"]
            session = mx.Session("", "", login=False)
            result = session.call(
                "/auth/oauth2/token",
                {
                    "grant_type": "refresh_token",
                    "client_id": old["client_id"],
                    "refresh_token": old["refresh_token"],
                },
                form=True,
            )
            old.update(
                expires_at=int(time.time()) + result["expires_in"],
                access_token=result["access_token"],
                refresh_token=result.get("refresh_token", old["refresh_token"]),
            )
            mx.private_write(file, json.dumps(old, separators=(",", ":")))
            return old["access_token"]
        session = LabSession(name, mx.password(name))
        token = session.token("urn:matrix:client:api:*", device=name.upper() + "LAB")
        mx.private_write(file, json.dumps(session.grant, separators=(",", ":")))
        return token


def build():
    config = json.loads(PATH.read_text()) if PATH.exists() else {"base": mx.BASE}
    if config["base"] != mx.BASE:
        raise RuntimeError("another lab already owns this directory")
    if any(name not in mx.accounts() for name in NAMES):
        for delay in [0, 5, 20, 60]:
            time.sleep(delay)
            try:
                mx.create_users(NAMES)
                break
            except RuntimeError as exc:
                if "HTTP 429" not in str(exc) or delay == 60:
                    raise
        time.sleep(2)
    ids, tokens, grants = [], [], []
    for name in NAMES:
        try:
            tok = lab_token(name)
        except RuntimeError as exc:
            if "HTTP 429" not in str(exc):
                raise
            # A fresh admin bootstrap and three test sessions share the login rate limit.
            time.sleep(65)
            tok = lab_token(name)
        who = mx.call(tok, "GET", "/account/whoami")["user_id"]
        if who != f"@{name}:localhost:{PORT}":
            raise RuntimeError("lab identity mismatch")
        ids.append(who)
        tokens.append(tok)
    config.update(owner=ids[0], coordinator=ids[1], outsider=ids[2])
    for kind in ["space", "room"]:
        if kind not in config:
            spec = {
                "name": "GitFab Lab " + kind,
                "preset": "private_chat",
                "invite": [ids[1]],
                "creation_content": {"m.federate": False},
            }
            if kind == "space":
                spec["creation_content"]["type"] = "m.space"
            config[kind] = mx.call(tokens[0], "POST", "/createRoom", spec)["room_id"]
            save(config)
        target = quote(config[kind], safe="")
        if config[kind] not in mx.call(tokens[1], "GET", "/joined_rooms")["joined_rooms"]:
            mx.call(tokens[1], "POST", "/rooms/" + target + "/join", {})
    if not config.get("linked"):
        for parent, rel, child in [("space", "child", "room"), ("room", "parent", "space")]:
            mx.call(
                tokens[0],
                "PUT",
                "/rooms/"
                + quote(config[parent], safe="")
                + "/state/m.space."
                + rel
                + "/"
                + quote(config[child], safe=""),
                {"via": [f"localhost:{PORT}"], **({"canonical": True} if rel == "parent" else {})},
            )
        config["linked"] = True
        save(config)
    # Obtain the short-lived board sessions only after all logins and room operations complete.
    for name, who in zip(NAMES, ids):
        tok = lab_token(name)
        grant = mx.call(tok, "POST", "/sessions/pasion", {"accessToken": tok}, base=SCOPE)
        if grant["mxid"] != who:
            raise RuntimeError("board reader mismatch")
        grants.append(grant["token"])
    if "project" not in config:
        project = mx.call(
            grants[0], "POST", "/projects/adopt", {"spaceId": config["space"]}, base=SCOPE
        )["project"]
        config["project"] = project["id"]
        save(config)
    endpoint = "/projects/" + config["project"] + "/board"
    for i in [0, 1]:
        board = mx.call(grants[i], "GET", endpoint, base=SCOPE)
        print("Joined member", ids[i], "board response", list(board.keys()))
    try:
        mx.call(grants[2], "GET", endpoint, base=SCOPE)
    except RuntimeError as e:
        if "project_membership_required" not in str(e) and not any(x in str(e) for x in ["403", "404"]):
            raise
        print("Outsider denied")
    else:
        raise RuntimeError("outsider read succeeded")
    print("Isolated Space ready", config["project"])


if __name__ == "__main__":
    build()
