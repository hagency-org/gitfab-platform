"""Keep forge text separate from the private report sent with GitFab's signed artifacts."""

import re
from dataclasses import dataclass

from production import DIGEST, SHA, require


def validate_order(project, run_id, round_no, tag):
    require(
        isinstance(project, str) and re.fullmatch(r"DEMO-0[1-5]", project),
        "invalid release project",
    )
    require(type(round_no) is int and 0 <= round_no <= 2, "invalid release round")
    require(
        isinstance(run_id, str) and re.fullmatch(r"gf-[0-9a-f]{20}", run_id),
        "invalid run ID",
    )
    require(tag == f"v1.{int(run_id[3:11], 16)}.{round_no}", "release tag mismatch")


@dataclass(frozen=True)
class Publication:
    """A closed set of fields, all validated before interpolation into Markdown and shell examples."""

    project: str
    run_id: str
    round_no: int
    tag: str
    commit: str
    spec: str
    report: str

    def __post_init__(self):
        validate_order(self.project, self.run_id, self.round_no, self.tag)
        require(
            isinstance(self.commit, str) and SHA.fullmatch(self.commit),
            "invalid publication commit",
        )
        for digest in [self.spec, self.report]:
            require(
                isinstance(digest, str) and DIGEST.fullmatch(digest),
                "invalid publication digest",
            )

    def pull(self):
        return (
            f"## {self.project} · 第 {self.round_no + 1} 轮\n\n"
            f"- 提交 `{self.commit}`\n"
            f"- Spec 摘要 `{self.spec}`\n"
            f"- 测试报告摘要 `{self.report}`\n\n"
            "请核对该提交的检查状态。项目成员可在授权工坊按摘要核对原始记录。\n"
        )

    def release(self):
        image = f"gf-local/{self.project.lower()}:{self.tag}"
        return (
            f"# {self.project} · {self.tag}\n\n"
            + self.pull()
            + "\n## 从对应提交运行\n\n"
            "在 Linux x86_64 上准备好 Git、Docker 和所需的基础镜像。"
            "首次构建可能需要按 `Cargo.lock` 下载依赖，应用源码编译阶段离线运行。"
            "在包含该提交的仓库副本中运行以下命令。临时目录只包含该版本的源码，"
            "不会切换本地分支，服务会保持前台运行。\n\n"
            "```sh\n"
            "(\n"
            "set -eu\n"
            "dir=$(mktemp -d)\n"
            "trap 'rm -rf \"$dir\"' EXIT\n"
            f'git archive --format=tar --prefix=source/ {self.commit} > "$dir/source.tar"\n'
            'tar xf "$dir/source.tar" -C "$dir"\n'
            f"docker build --build-arg GITFAB_RELEASE={self.tag} "
            f'--build-arg GITFAB_COMMIT={self.commit} -t {image} "$dir/source"\n'
            f"docker run --rm --pull=never -p 127.0.0.1:8080:8080 {image}\n"
            ")\n"
            "```\n\n"
            "在另一个终端检查健康状态及版本。确认返回的版本和提交与上文一致。"
            "在第一个终端按 Ctrl+C 停止。\n\n"
            "```sh\n"
            "curl -fsS http://127.0.0.1:8080/health\n"
            "curl -fsS http://127.0.0.1:8080/version\n"
            "```\n\n"
            "这里验证的是本地源码构建。部署环境的实际运行状态请以独立回执为准。\n"
        )


def literal(text):
    # Keep arbitrary backticks, HTML and image links inside an indented Markdown code block.
    return "\n".join("    " + line for line in text.splitlines())


def private_report(item, request, reason, archive, *, live):
    """Authorized handoff only. Do not send this report to a forge."""
    require(
        isinstance(archive, str) and DIGEST.fullmatch(archive), "invalid archive digest"
    )
    mode = "项目内部" if live else "隔离演练 · 不计入线上验收"
    n = item.round_no
    return (
        f"# {item.project} · {item.tag} · {mode}\n\n"
        "## 我做了什么\n\n"
        f"第 {n + 1} 轮已完成实现、测试和审查。交付源码对应提交 `{item.commit}`。"
        f"可在 `changes-{n}.diff` 逐项核对相对项目基线的改动，"
        f"并用 `comparison-{n}.json` 查看对应的仓库记录。\n\n"
        f"### 本次需求\n\n{literal(request)}\n\n"
        f"### 测试与审查\n\n"
        f"- Spec 摘要 `{item.spec}`\n"
        f"- 测试通过，报告 `tests-{n}.json` 的摘要为 `{item.report}`\n"
        f"- 审查通过，详见 `review-{n}.json`。原文如下。\n\n"
        f"{literal(reason)}\n\n"
        "## 安装与核对\n\n"
        f"源码包 `release.tar.gz` 的摘要为 `{archive}`。先独立核验交付签名与文件摘要。"
        "在 Linux x86_64 上准备好 Docker 和所需的基础镜像。"
        "首次构建可能需要按 `Cargo.lock` 下载依赖。"
        "将同一份交付包中的安装脚本和源码包放在一起，执行 `sh install.sh`。"
        "默认仅在本机 8080 端口接收连接，指定其他端口可用 `PORT=18080 sh install.sh`。\n\n"
        "在另一终端请求 `/health` 与 `/version`，比对上述版本和提交。"
        "按 Ctrl+C 停止本地运行。实际部署结果、镜像和 SBOM 以签名部署回执为准。\n"
    )


def installer(item, digest):
    require(
        isinstance(digest, str) and DIGEST.fullmatch(digest), "invalid archive digest"
    )
    image = f"gf-local/{item.project.lower()}:{item.tag}"
    return f"""#!/bin/sh
set -eu
cd "$(dirname "$0")"
port="${{PORT:-8080}}"
case "$port" in
    *[!0-9]*|0*|??????*) echo 'Invalid port' >&2; exit 2 ;;
esac
if [ "$port" -gt 65535 ]; then echo 'Invalid port' >&2; exit 2; fi
verify() {{
    if command -v sha256sum >/dev/null 2>&1; then sha256sum -c -
    else shasum -a 256 -c -
    fi
}}
echo '{digest[7:]}  release.tar.gz' | verify
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
tar xzf release.tar.gz -C "$dir"
docker build -t {image} --build-arg GITFAB_RELEASE={item.tag} --build-arg GITFAB_COMMIT={item.commit} "$dir/source"
docker run --rm --pull=never -p "127.0.0.1:$port:8080" {image}
"""
