"""Docker classic and containerd digest identities. Uses synthetic manifests, without a daemon."""

import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import accept
from setup import sha


class RegistryTest(unittest.TestCase):
    def setUp(self):
        self.data = {}
        self.config = sha(b"tested config")
        self.entry = self.manifest("amd64", self.config)
        self.foreign = self.manifest("arm64", sha(b"other config"))
        self.proof = self.manifest("unknown", sha(b"proof"))
        self.proof["platform"]["os"] = "unknown"
        self.proof["annotations"] = {"vnd.docker.reference.type": "attestation-manifest"}

    def store(self, item):
        data = json.dumps(item, separators=(",", ":")).encode()
        key = sha(data)
        self.data[key] = data
        return key

    def manifest(self, arch, digest, family=0):
        kind = accept.IMAGE_TYPES[family]
        key = self.store(
            {
                "schemaVersion": 2,
                "mediaType": kind,
                "config": {"mediaType": accept.CONFIG_TYPES[family], "digest": digest, "size": 13},
                "layers": [],
            }
        )
        return {
            "mediaType": kind,
            "digest": key,
            "size": len(self.data[key]),
            "platform": {"os": "linux", "architecture": arch},
        }

    def index(self, *entries, family=0):
        return self.store(
            {"schemaVersion": 2, "mediaType": accept.INDEX_TYPES[family], "manifests": list(entries)}
        )

    def resolve(self, digest, local, target="linux/amd64"):
        return accept.resolve_image(self.data.__getitem__, digest, local, target)

    def test_single_manifest_config_and_manifest_ids(self):
        for family in (0, 1):
            key = self.manifest("amd64", self.config, family)["digest"]
            self.assertEqual(self.resolve(key, self.config)["matched"], "config")
            self.assertEqual(self.resolve(key, key)["matched"], "manifest")
            with self.assertRaises(accept.Failure):
                self.resolve(key, sha(b"another image"))

    def test_index_selects_only_runtime_platform_and_verifies_ids(self):
        key = self.index(self.proof, self.foreign, self.entry)
        for kind, ident in [("manifest", self.entry["digest"]), ("config", self.config), ("index", key)]:
            self.assertEqual(
                self.resolve(key, ident),
                dict(
                    index=key,
                    config=self.config,
                    manifest=self.entry["digest"],
                    matched=kind,
                    platform="linux/amd64",
                ),
            )
        arm = self.resolve(key, key, "linux/arm64")
        self.assertEqual(arm["manifest"], self.foreign["digest"])
        for invalid in (self.foreign["digest"], self.proof["digest"], sha(b"other config")):
            with self.assertRaises(accept.Failure):
                self.resolve(key, invalid)

    def test_missing_platform_ambiguous_or_attestation_is_rejected(self):
        misleading = dict(self.proof, platform=self.entry["platform"])
        for entries in (
            (),
            (self.foreign,),
            (self.entry, self.entry),
            (misleading,),
            (None,),
            (dict(self.entry, artifactType="application/vnd.in-toto+json"),),
        ):
            key = self.index(*entries)
            with self.assertRaises(accept.Failure):
                self.resolve(key, key)

    def test_size_type_and_nested_digest_are_checked_before_accepting_index_id(self):
        for entry in (
            dict(self.entry, size=42),
            dict(self.entry, mediaType=accept.IMAGE_TYPES[1]),
            dict(self.entry, digest="../other"),
            dict(self.entry, digest=None),
        ):
            key = self.index(entry)
            with self.assertRaises(accept.Failure):
                self.resolve(key, key)
        key = self.index(self.entry)
        self.data[self.entry["digest"]] += b" "
        with self.assertRaisesRegex(accept.Failure, "digest"):
            self.resolve(key, key)
        self.data[key] += b" "
        with self.assertRaisesRegex(accept.Failure, "digest"):
            self.resolve(key, key)

    def test_empty_attestation_config_cannot_be_a_runtime(self):
        fake = json.loads(self.data[self.entry["digest"]])
        fake["config"]["mediaType"] = "application/vnd.oci.empty.v1+json"
        digest = self.store(fake)
        with self.assertRaises(accept.Failure):
            self.resolve(digest, digest)

    def test_loopback_negotiates_an_index_but_follows_only_pinned_same_repo_digests(self):
        key = self.index(
            self.foreign, dict(self.entry, urls=["https://example.invalid/other"]), self.proof
        )
        seen = []

        def fetch(req, timeout):
            self.assertEqual(timeout, 8)
            self.assertIn(accept.INDEX_TYPES[0], req.get_header("Accept"))
            self.assertIn(accept.IMAGE_TYPES[0], req.get_header("Accept"))
            self.assertTrue(req.full_url.startswith("http://127.0.0.1:51999/v2/gf/probe/manifests/"))
            ident = req.full_url.rsplit("/", 1)[-1]
            seen.append(ident)
            return io.BytesIO(self.data[ident])

        ref = "127.0.0.1:51999/gf/probe@" + key
        proof = {}
        with (
            patch.object(accept, "invoke", return_value=f"{key} linux/amd64\n".encode()),
            patch.object(accept.HTTP, "open", side_effect=fetch),
        ):
            self.assertEqual(accept.registry_read(ref, key, "linux/amd64", proof), key)
            self.assertEqual(proof["config"], self.config)
            with self.assertRaises(accept.Failure):
                accept.registry_read(ref, key, "linux/arm64")
            with self.assertRaises(accept.Failure):
                accept.registry_read("127.0.0.1:51999/gf/probe:latest", key)
        self.assertEqual(seen, [key, self.entry["digest"]])

    def test_remote_docker_list_stays_pinned(self):
        child = self.manifest("amd64", self.config, 1)
        key = self.index(child, family=1)
        repo = "registry.example.invalid/team/demo"
        requested = []

        def invoke(*args, **kw):
            if args[1] == "image":
                return f"{self.config} linux/amd64\n".encode()
            self.assertEqual(args[:5], ("docker", "buildx", "imagetools", "inspect", "--raw"))
            self.assertEqual(kw["timeout"], 45)
            requested.append(args[-1])
            return self.data[args[-1].split("@")[1]]

        with patch.object(accept, "invoke", side_effect=invoke):
            self.assertEqual(accept.registry_read(repo + "@" + key, self.config, "linux/amd64"), key)
        self.assertEqual(requested, [repo + "@" + ident for ident in [key, child["digest"]]])


if __name__ == "__main__":
    unittest.main()
