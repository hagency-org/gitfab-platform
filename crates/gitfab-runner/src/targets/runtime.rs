use super::{APP_LIMIT, PROGRAM, Profile, bytes, sha256};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Seek},
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

// Commands are fixed by the operator adapter. Never pass a task string to a shell.
pub(super) fn exec(mut cmd: Command, limit: Duration) -> Result<String> {
    let mut file = tempfile::tempfile()?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(file.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(exit) = child.try_wait()? {
            ensure!(exit.success(), "target provider returned an error");
            file.rewind()?;
            let mut s = String::new();
            file.take(1_048_577).read_to_string(&mut s)?;
            ensure!(s.len() <= 1_048_576, "oversize provider response");
            return Ok(s.trim().to_owned());
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            bail!("target provider timeout");
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn docker(p: &Profile, args: &[&str]) -> Result<String> {
    let socket = p.docker_socket.as_deref().unwrap_or("/var/run/docker.sock");
    #[cfg(unix)]
    if p.docker_socket.is_some() {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = fs::symlink_metadata(socket)?;
        ensure!(
            meta.file_type().is_socket()
                && socket.starts_with(&format!("/run/user/{}/", meta.uid()))
                && fs::canonicalize(socket)? == Path::new(socket),
            "untrusted rootless socket"
        );
    }
    let mut cmd = Command::new("docker");
    cmd.env_remove("DOCKER_HOST")
        .env_remove("DOCKER_CONTEXT")
        .args(["--host", &format!("unix://{socket}")])
        .args(args);
    exec(cmd, Duration::from_secs(25))
}
fn docker_switch(
    rt: &mut Runtime<'_>,
    old: Option<&str>,
    image: &str,
    restore: bool,
) -> Result<()> {
    let p = rt.profile;
    let scope = rt.scope;
    let name = format!("gitfab-target-{}", &scope[7..23]);
    let platform = if p.arch == "aarch64" {
        "linux/arm64"
    } else {
        "linux/amd64"
    };
    let found = docker(
        p,
        &["image", "inspect", "-f", "{{.Os}}/{{.Architecture}}", image],
    )?;
    ensure!(found == platform, "wrong image architecture");
    let existing = docker(
        p,
        &[
            "ps",
            "--all",
            "--no-trunc",
            "--filter",
            &format!("name=^/{name}$"),
            "--format",
            "{{.ID}}",
        ],
    )?;
    if !existing.is_empty() {
        ensure!(super::hex_string(&existing, 64), "ambiguous container");
        let item: Value = serde_json::from_str(&docker(p, &["inspect", &existing])?)?;
        let config = &item[0]["Config"];
        ensure!(
            config["Labels"]["io.gitfab.target"] == scope
                && old.is_some_and(|s| config["Image"] == s),
            "existing container is not the signed predecessor"
        );
        if restore {
            ensure!(
                rt.new_container.as_deref() == Some(existing.as_str()),
                "container changed during recovery"
            );
        }
        docker(p, &["rm", "-f", &existing])?;
        rt.changed = true;
        rt.new_container = None;
    } else {
        ensure!(restore || old.is_none(), "missing signed predecessor");
    }
    let bind = format!("127.0.0.1:{}:8080", p.port);
    let label = format!("io.gitfab.target={scope}");
    let mut args = vec![
        "create",
        "--pull=never",
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--pids-limit=128",
        "--name",
        &name,
        "--label",
        &label,
        "-p",
        &bind,
    ];
    match p.device.as_str() {
        "nvidia" => args.extend(["--gpus", "1"]),
        "amd" => args.extend(["--device=/dev/kfd", "--device=/dev/dri"]),
        "cpu" => {}
        _ => bail!("unsupported container device"),
    }
    args.push(image);
    let id = docker(p, &args)?;
    ensure!(super::hex_string(&id, 64), "unidentified container");
    rt.new_container = Some(id.clone());
    rt.changed = true;
    docker(p, &["start", &id])?;
    Ok(())
}

pub(super) struct Runtime<'a> {
    pub profile: &'a Profile,
    pub scope: &'a str,
    pub home: &'a Path,
    pub child: Option<(Child, TempDir)>,
    pub changed: bool,
    pub new_container: Option<String>,
}

impl Drop for Runtime<'_> {
    fn drop(&mut self) {
        self.stop_native();
    }
}

impl Runtime<'_> {
    pub fn cleanup_failed(&mut self) -> Result<()> {
        self.stop_native();
        if let Some(id) = self.new_container.take() {
            docker(self.profile, &["rm", "-f", &id])?;
        }
        Ok(())
    }
    fn stop_native(&mut self) {
        if let Some((mut child, _dir)) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    fn spawn(&mut self, path: &Path, pkg: &Value) -> Result<()> {
        let data = bytes(&path.join(PROGRAM), APP_LIMIT)?;
        ensure!(pkg["artifact"] == sha256(&data), "program changed");
        let dir = tempfile::tempdir()?;
        let app = dir.path().join(PROGRAM);
        fs::write(&app, data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&app, fs::Permissions::from_mode(0o500))?;
        }
        let mut cmd = Command::new(&app);
        if self.profile.project != "DEMO-01" {
            cmd.arg("serve");
        }
        cmd.env_clear()
            .current_dir(dir.path())
            .env("PORT", self.profile.port.to_string())
            .env(
                "DEMO_RELEASE_VERSION",
                pkg["release"]["tag"].as_str().context("no tag")?,
            )
            .env(
                "DEMO_GIT_SHA",
                pkg["release"]["sha"].as_str().context("no sha")?,
            )
            .env("GITFAB_DEVICE", &self.profile.device)
            .env("HOME", dir.path())
            .env("TMPDIR", dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        self.changed = true;
        self.stop_native();
        drop(
            TcpListener::bind(("127.0.0.1", self.profile.port))
                .context("target port is already used")?,
        );
        self.child = Some((cmd.spawn()?, dir));
        Ok(())
    }

    fn endpoint(&self, path: &str) -> Result<Value> {
        if let Some(cluster) = &self.profile.cluster {
            return cluster.probe(self.home, self.profile.port, path);
        }
        let (status, data) = crate::http_get(self.profile.port, path, Duration::from_secs(2))
            .map_err(|_| anyhow::anyhow!("probe connection failed"))?;
        ensure!(status == 200, "probe status mismatch");
        Ok(serde_json::from_str(&data)?)
    }

    pub fn check(&mut self, pkg: &Value) -> Result<()> {
        let since = Instant::now();
        loop {
            if let Some((child, _)) = &mut self.child {
                ensure!(child.try_wait()?.is_none(), "process_exited");
            }
            if self.endpoint("/health").is_ok_and(|v| v["status"] == "ok") {
                break;
            }
            ensure!(
                since.elapsed() < Duration::from_secs(self.profile.wait_seconds),
                "health_timeout"
            );
            thread::sleep(Duration::from_millis(125));
        }
        let version = self.endpoint("/version").context("version_unavailable")?;
        ensure!(
            version["version"] == pkg["release"]["tag"]
                && version["git_sha"] == pkg["release"]["sha"],
            "version_mismatch"
        );
        if self.profile.device != "cpu" {
            let device = self.endpoint("/device").context("device_unavailable")?;
            ensure!(
                device["device"] == self.profile.device
                    && device["verified"] == true
                    && device["git_sha"] == pkg["release"]["sha"]
                    && device["version"] == pkg["release"]["tag"],
                "device_mismatch"
            );
        }
        if let Some((child, _)) = &mut self.child {
            ensure!(child.try_wait()?.is_none(), "process_exited");
        }
        Ok(())
    }

    pub fn switch(
        &mut self,
        path: &Path,
        previous: Option<&Value>,
        item: &Value,
        restore: bool,
    ) -> Result<()> {
        self.changed = false;
        if !restore {
            self.new_container = None;
        }
        let old = previous.and_then(|v| v["artifact"].as_str());
        let new = item["artifact"].as_str().context("missing artifact")?;
        match self.profile.runtime.as_str() {
            "native" => self.spawn(path, item).context("launch_failed")?,
            "docker" => {
                docker_switch(self, old, new, restore).context("container_update_failed")?
            }
            "kubernetes" => self
                .profile
                .cluster
                .as_ref()
                .context("missing cluster")?
                .switch(self.home, self.profile, old, new, &mut self.changed)
                .context("cluster_update_failed")?,
            _ => bail!("unsupported adapter"),
        }
        self.check(item)
    }
}
