//! A project CI receipt is bound to a pull without claiming a hosted workflow ran.
use super::{Build, is_digest, is_sha, receipt_digest};
use anyhow::{Result, ensure};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{IntoDeserializer, MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Open,
    Merged,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Review {
    None,
    Approved,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Linux {
    schema: String,
    repo: String,
    number: u64,
    base: String,
    head: String,
    head_sha: String,
    receipt_digest: String,
    #[serde(deserialize_with = "status")]
    phase: Phase,
    #[serde(deserialize_with = "status")]
    review: Review,
    tree: String,
}

// Struct deserialization also permits positional sequences. Require a JSON object
// and pass its map directly to Serde to preserve duplicate-field detection.
pub(super) fn named_record<'de, D: Deserializer<'de>>(input: D) -> Result<Linux, D::Error> {
    struct Record;
    impl<'de> Visitor<'de> for Record {
        type Value = Linux;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a GitCode Linux record")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Linux, M::Error> {
            Linux::deserialize(MapAccessDeserializer::new(map))
        }
    }
    input.deserialize_map(Record)
}

// Unit variants also accept externally tagged objects. This protocol uses text only.
fn status<'de, D: Deserializer<'de>, T: Deserialize<'de>>(input: D) -> Result<T, D::Error> {
    T::deserialize(String::deserialize(input)?.into_deserializer())
}

impl Linux {
    fn identity(&self) -> Result<()> {
        ensure!(
            self.schema == "gitfab.gitcode-linux.v1"
                && self.repo.split('/').count() == 2
                && self
                    .repo
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | "..")
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
                && self.number > 0
                && !self.head.is_empty()
                && !self.base.is_empty()
                && self.head != self.base
                && is_sha(&self.head_sha)
                && is_sha(&self.tree)
                && is_digest(&self.receipt_digest),
            "invalid GitCode Linux check identity"
        );
        Ok(())
    }

    fn link(&self) -> String {
        format!(
            "https://gitcode.com/{}/merge_requests/{}",
            self.repo, self.number
        )
    }

    pub(super) fn review_matches(&self, platform: &str) -> bool {
        matches!(
            (self.review, platform),
            (Review::None, "none") | (Review::Approved, "approved")
        )
    }

    pub(super) fn reviewed(&self, repo: &str, base: &str, build: &Build) -> Result<()> {
        self.identity()?;
        ensure!(
            self.phase == Phase::Open
                && build.tests_passed
                && self.repo == repo
                && self.base == base
                && self.head == build.branch
                && self.head_sha == build.sha
                && self.link() == build.pr
                && self.review_matches(&build.platform_review),
            "GitCode Linux check does not match the open review"
        );
        Ok(())
    }

    pub(super) fn bind_receipt(&self, receipt: &Value) -> Result<()> {
        self.identity()?;
        ensure!(
            receipt["schema"] == "gitfab.project-ci.v1"
                && receipt["verified"] == true
                && receipt["exit_code"] == 0
                && receipt["repo"] == self.repo
                && receipt["sha"] == self.head_sha
                && receipt["tree"] == self.tree
                && receipt["platform"] == "linux/amd64"
                && receipt["agent_spec"] == "2.0.0"
                && self.receipt_digest == receipt_digest(receipt)?,
            "GitCode Linux check requires the successful project receipt for this tree"
        );
        Ok(())
    }

    pub(super) fn released(&self, release: &Self, number: u64) -> Result<()> {
        // Compare the full record so new fields cannot silently drift between phases.
        let mut expected = self.clone();
        expected.phase = Phase::Merged;
        if self.review == Review::None {
            expected.review = release.review;
        }
        ensure!(
            self.phase == Phase::Open && self.number == number && release == &expected,
            "GitCode Linux evidence changed or approval regressed at merge"
        );
        Ok(())
    }

    pub(super) fn observed(&self, obs: &Value, receipt: &Value) -> Result<()> {
        self.bind_receipt(receipt)?;
        let state = match self.phase {
            Phase::Open => "open",
            Phase::Merged => "merged",
        };
        ensure!(
            obs["platform"] == "gitcode"
                && obs["slug"] == self.repo
                && obs["id"].as_str().is_some_and(|id| !id.is_empty())
                && obs["id"] == receipt["project"]
                && obs["pr"] == self.number
                && obs["url"] == self.link()
                && obs["target"] == "main"
                && self.base == "main"
                && obs["head"] == self.head
                && obs["head_confirmed"] == true
                && obs["sha"] == self.head_sha
                && obs["same_sha"] == true
                && obs["state"] == state
                && obs["merged"] == (self.phase == Phase::Merged)
                && obs["platform_review"]
                    .as_str()
                    .is_some_and(|v| self.review_matches(v))
                && obs["ci"].as_array().is_some_and(Vec::is_empty)
                && obs.get("pipeline_status") == Some(&Value::Null)
                && obs.get("github_check").is_none()
                && obs
                    .get("external")
                    .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
                && obs["gitcode_check"] == serde_json::to_value(self)?,
            "GitCode observation does not match the independent Linux check"
        );
        Ok(())
    }
}
