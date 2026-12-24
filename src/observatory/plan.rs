//! Small, explicit requirement language. Unknown names and contradictory scopes
//! require a revision before any version can be published.
use super::Source;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    pub text: String,
    pub sources: Vec<Source>,
    pub window: u32,
    pub threshold: u32,
    pub fields: Vec<String>,
    pub dark: bool,
}

type Parsed<T> = Result<T, &'static str>;
const SCOPE: &str = "请使用已授权的项目名和平台，或在「数据源与指标」中选择仓库。";
const RANGE: &str = "请写明一个趋势周期和一个阈值，如「近 30 天，连续 7 天无提交标红」。";
// Grammar words carry no repository, metric, range, or authorization.
const WORDS:&str="给我做一个 帮我做一个 我想要 我需要 生成一个 新建一个 所有平台 开源项目 所有项目 折线图 贡献者 代码 没有 不活跃 不更新 显示 展示
查看 关注 切换 修改 需要 需要时 未更新 未提交 无提交 提交 停滞 预警 告警 报警 标红 红色 亮起 风险 请 给我 帮我 做 生成 新建
一个 一张 一块 重新 软件 平台 创建 项目 运营 近 最近 最 过去 连续 超过 阈值 窗口 周期 观察 达到 满 超 更新 增长 累计 变化
上 仅 只 以 为 看 按 在 时 用 跟 与 及 和 的 个 数 总 量 或 并 后 就 则 若 如 没 无 未 全部 数据 指标 详情
开放 日 每日 模式 主题 配色 改成 改为 包括 同时 默认 汇总 对 进行 开启 设置 提示 提醒 分开 分别";

const FIELDS: [(&str, &[&str]); 6] = [
    ("stars", &["stars", "star", "星标", "收藏数", "收藏"]),
    ("forks", &["forks", "fork", "派生", "分叉"]),
    ("issues", &["issues", "issue", "议题", "问题数", "问题"]),
    (
        "prs",
        &[
            "pullrequests",
            "pullrequest",
            "prs",
            "pr",
            "合并请求",
            "拉取请求",
        ],
    ),
    (
        "contributors",
        &[
            "contributors",
            "contributor",
            "贡献者",
            "贡献人数",
            "新增作者",
            "作者",
        ],
    ),
    (
        "commits",
        &[
            "commits",
            "commit",
            "提交量",
            "提交数",
            "代码增长",
            "提交趋势",
            "代码活动",
        ],
    ),
];

fn take(text: &mut String, terms: &[&str]) -> bool {
    let mut found = false;
    for term in terms {
        if text.contains(term) {
            *text = text.replace(term, " ");
            found = true;
        }
    }
    found
}

fn select(text: &mut String, scope: &[Source]) -> Parsed<Vec<Source>> {
    let mut names = BTreeSet::new();
    let mut hosts = BTreeSet::new();
    let mut exact = BTreeSet::new();
    // A name can contain an ID (Lab-Server), and an ID can contain a name (orbit-gh).
    // Match the longest label first in both directions. Exact IDs still win ties.
    let mut labels = scope
        .iter()
        .flat_map(|s| [(&s.id, true), (&s.name, false)])
        .collect::<Vec<_>>();
    labels.sort_by_key(|(label, is_id)| (std::cmp::Reverse(label.len()), !is_id));
    for (label, is_id) in labels {
        if take(text, &[&label.to_ascii_lowercase()]) {
            let selected = if is_id { &mut exact } else { &mut names };
            selected.insert(label);
        }
    }
    for (host, terms) in [
        ("github", ["github", "github"]),
        ("gitcode", ["atomgit", "gitcode"]),
        ("gitee", ["gitee", "码云"]),
    ] {
        if take(text, &terms) {
            hosts.insert(host);
        }
    }
    let all = take(text, &["三平台", "三个平台", "全平台", "所有平台"]);
    if all && !hosts.is_empty() || !exact.is_empty() && (!names.is_empty() || !hosts.is_empty()) {
        return Err(SCOPE);
    }
    let sources: Vec<_> = scope
        .iter()
        .filter(|s| {
            (exact.is_empty() || exact.contains(&s.id))
                && (names.is_empty() || names.contains(&s.name))
                && (hosts.is_empty() || hosts.contains(s.host.as_str()))
        })
        .cloned()
        .collect();
    if sources.is_empty()
        || hosts.iter().any(|x| !sources.iter().any(|s| s.host == *x))
        || names.iter().any(|x| !sources.iter().any(|s| s.name == **x))
        || (all
            && sources
                .iter()
                .map(|s| &s.host)
                .collect::<BTreeSet<_>>()
                .len()
                < 3)
    {
        return Err(SCOPE);
    }
    Ok(sources)
}

fn intervals(text: &mut String) -> Parsed<(u32, u32)> {
    let mut window = None;
    let mut idle = None;
    while let Some(first) = text.find(|c: char| c.is_ascii_digit()) {
        let rest = &text[first..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let n = rest[..digits].parse::<u32>().map_err(|_| RANGE)?;
        let before = text[..first].trim_end();
        let Some(after) = rest[digits..].strip_prefix('天') else {
            return Err(RANGE);
        };
        let trend = [
            "近", "过去", "最近", "观察", "周期", "展示", "看", "窗口", "显示", "查看",
        ]
        .iter()
        .any(|word| before.ends_with(word));
        let alert = [
            "连续", "超过", "停滞", "阈值", "告警", "预警", "满", "达到", "超",
        ]
        .iter()
        .any(|word| before.ends_with(word))
            || [
                "无",
                "没有",
                "未",
                "没",
                "不活跃",
                "停滞",
                "不更新",
                "标红",
                "预警",
                "告警",
            ]
            .iter()
            .any(|word| after.starts_with(word));
        match (trend, alert) {
            (false, true) if (1..=365).contains(&n) && idle.is_none() => idle = Some(n),
            (_, false) if matches!(n, 7 | 14 | 30 | 90) && window.is_none() => window = Some(n),
            _ => return Err(RANGE),
        }
        text.replace_range(first..first + digits + '天'.len_utf8(), " ");
    }
    Ok((window.unwrap_or(30), idle.unwrap_or(7)))
}

pub(super) fn parse(text: &str, scope: &[Source]) -> Parsed<Plan> {
    let input = text.trim();
    if input.is_empty()
        || input.chars().count() > 300
        || input.contains("://")
        || input.contains("取消")
        || input.contains("不要")
        || input.contains("关闭")
        || input.contains(['<', '>', '&', '\\', '`', '{', '}', '[', ']', '"', '/'])
    {
        return Err("请输入不超过 300 字的项目运营需求。只支持授权清单，不接受链接和脚本。");
    }
    let mut words = input
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| {
            if "、。，,！!：:；;・".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect::<String>();
    words = words
        .replace("近一个月", "近30天")
        .replace("最近一周", "最近7天")
        .replace("近一周", "近7天");
    let sources = select(&mut words, scope)?;
    let (window, threshold) = intervals(&mut words)?;
    let dark = take(&mut words, &["深色", "暗色", "夜间", "黑色"]);
    let light = take(&mut words, &["浅色", "亮色", "白色"]);
    if dark && light {
        return Err("请只选一种配色。");
    }
    let all = take(&mut words, &["全部指标", "所有指标", "核心指标", "全指标"]);
    let mut fields = Vec::new();
    for (key, terms) in FIELDS {
        if take(&mut words, terms) {
            fields.push(key.to_owned());
        }
    }
    if all || fields.is_empty() {
        fields = FIELDS.iter().map(|v| v.0.into()).collect();
    }
    let intent = take(
        &mut words,
        &[
            "运营大屏",
            "监控大屏",
            "看板",
            "大屏",
            "dashboard",
            "趋势",
            "曲线",
            "图表",
            "走势",
            "统计",
            "概览",
            "监控",
            "对比",
            "比较",
        ],
    );
    if !intent {
        return Err("请说明要生成的大屏、看板或趋势。");
    }
    for term in WORDS.split_whitespace() {
        words = words.replace(term, "");
    }
    if !words.trim().is_empty() {
        return Err("有未识别的词。请核对项目、指标和周期，或用下面的选项调整后再生成。");
    }
    Ok(Plan {
        text: input.to_owned(),
        sources,
        window,
        threshold,
        fields,
        dark: !light,
    })
}
