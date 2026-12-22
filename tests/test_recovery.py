"""Only the last signed transition may be acknowledged or recovered."""

import copy
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import courier
import recovery
import runner_link as link


def receipt(tag, key, target, source=None):
    hop = {"result": "available", "target_release_id": target}
    if source:
        hop.update(result="passed", from_release_id=source, exit_code=0)
    return {
        "release_id": key,
        "tag": tag,
        "commit_sha": tag * 40,
        "image_digest": "image-" + tag,
        "image_ref": "ref-" + tag,
        "sbom_digest": "sbom-" + tag,
        "project_id": "DEMO-01",
        "repo_ref": "a/b",
        "git_backend": "github",
        "task_id": "task-" + tag,
        "sbom_ref": "sbom/" + tag + ".spdx.json",
        "artifact_digest": "image-" + tag,
        "rollback": hop,
        "healthcheck": {"exit_code": 0, "result": "passed", "git_sha": tag * 40, "version": tag},
    }


def binding(receipt, previous):
    return dict({k: receipt[v] for k, v in recovery.IDENTITY.items()}, previous=previous, healthy=True)


class Recovery(unittest.TestCase):
    def setUp(self):
        self.old = receipt("a", "seed", None)
        self.new = receipt("b", "init", "seed")
        self.back = receipt("a", "revert", "seed", "init")
        self.again = receipt("b", "return", "init", "revert")
        self.primary = binding(self.new, "a")
        self.prior = binding(self.back, "b")
        self.history = [self.old, self.new, self.back, self.again]

    def test_acknowledge_only_the_matching_operation(self):
        for count, rolled, applied in [
            (2, None, False),
            (3, None, True),
            (3, self.prior, False),
            (4, self.prior, True),
        ]:
            first, second, done = recovery.plan(self.history[:count], self.primary, rolled)
            self.assertEqual(
                (first["release_id"], second["release_id"], done),
                ("revert", "init", applied) if rolled else ("init", "seed", applied),
            )
        for history, prior in [
            (self.history, None),
            (self.history[:2], self.prior),
            ([*self.history, self.old], self.prior),
            ([self.new, self.back], self.prior),
        ]:
            with self.assertRaises(ValueError):
                recovery.plan(history, self.primary, prior)

    def test_comparison_covers_full_identity_and_chain(self):
        for num in range(4):
            for key in (
                "commit_sha",
                "image_ref",
                "image_digest",
                "sbom_digest",
                "release_id",
                "project_id",
                "task_id",
                "tag",
                "sbom_ref",
                "repo_ref",
                "artifact_digest",
            ):
                items = copy.deepcopy(self.history)
                items[num][key] = "init" if num == 3 and key == "release_id" else items[num][key] + "x"
                with self.subTest(item=num, field=key), self.assertRaises(ValueError):
                    recovery.plan(items, self.primary, self.prior)
        for num, key in (
            (1, "target_release_id"),
            (2, "from_release_id"),
            (2, "target_release_id"),
            (3, "from_release_id"),
            (3, "target_release_id"),
            (3, "exit_code"),
        ):
            items = copy.deepcopy(self.history)
            items[num]["rollback"][key] = "x"
            with self.assertRaises(ValueError):
                recovery.plan(items, self.primary, self.prior)

    def test_independent_receipt_paths(self):
        first, second, third = [
            courier.names({"round": 0, "stage": s, "project": {"id": "DEMO-01"}}, {"tag": "v1.2.3"})
            for s in ("deploying", "rolling_back", "restoring")
        ]
        self.assertEqual(len(first | second | third), 12)
        self.assertIn("restore-receipt.json", third)

    def test_bad_transport_link_is_blocked_before_export(self):
        import hashlib
        import tempfile

        sbom = "restore-b.spdx.json"
        doc = b"body"
        r = self.again.copy()
        r["sbom_digest"] = "sha256:" + hashlib.sha256(doc).hexdigest()
        packet = {
            "op": "restore",
            "id": r["task_id"],
            "project": r["project_id"],
            "repo": r["repo_ref"],
            "backend": "github",
            "receipt_id": "revert",
            "previous": "b",
            "sha": r["commit_sha"],
            "target": "init",
            "tested_image": r["image_digest"],
        }
        files = {
            "restore-receipt.json": link.b64(link.encode(r)),
            sbom: link.b64(doc),
            sbom + ".sig": link.b64(b"sig"),
            sbom + ".sha256": link.b64(b"sha"),
        }
        result = {"deployment": binding(r, "a"), "artifacts": files}
        with tempfile.TemporaryDirectory() as td:
            for key in ("receipt_id", "target", "sha", "tested_image", "previous", "project", "id"):
                with self.assertRaises(ValueError):
                    link.restore_evidence(Path(td), {**packet, key: "other"}, result)
            self.assertFalse(list(Path(td).iterdir()))
            link.restore_evidence(Path(td), packet, result)
            self.assertEqual({p.name for p in Path(td).iterdir()}, set(files))


if __name__ == "__main__":
    unittest.main()
