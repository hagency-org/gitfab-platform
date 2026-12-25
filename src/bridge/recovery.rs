//! Only a reply by the authorized Matrix sender to a specific card can
//! resume an interrupted job or switch production traffic.
use super::{Action, Human, Result, Run, Stage, Store, Value};
use crate::domain::Job;

fn directive(card: &Run) -> Option<(String, u32, Human)> {
    if card.project.production.is_none() || !card.input.matrix || card.restored.is_some() {
        return None;
    }
    let (name, version, action) = match card.stage {
        Stage::Manual if card.release.is_none() && card.deployment.is_none() => {
            let job = card.retry?;
            let build = card.build.as_ref()?;
            if card.spec.approved_by.as_deref()? != card.input.sender
                || !card.spec.approval_event.as_deref()?.starts_with('$')
                || !build.tests_passed
            {
                return None;
            }
            let name = match job {
                Job::Review => "恢复审查",
                Job::Release if card.confirm_build().is_ok() => "恢复发布",
                _ => return None,
            };
            (
                name,
                card.version,
                Human::Recover {
                    note: format!("原需求人请求{name}，重新核对提交 {}", build.sha),
                },
            )
        }
        // Acknowledging the last reporting card creates a local Complete transition.
        Stage::Reporting
            if card.rollback.is_none() && card.deployment.as_ref()?.previous.is_some() =>
        {
            ("确认回退", card.version.checked_add(1)?, Human::Rollback)
        }
        Stage::RolledBack if card.rollback.is_some() => {
            ("确认重新上线", card.version, Human::Restore)
        }
        _ => return None,
    };
    Some((format!("{name} {} v{version}", card.id), version, action))
}

pub(super) fn help(card: &Run) -> Option<String> {
    let (text, _, action) = directive(card)?;
    let target = match action {
        Human::Rollback => card.deployment.as_ref()?.previous.as_deref()?,
        Human::Restore => &card.deployment.as_ref()?.tag,
        Human::Recover { .. } => {
            let condition = if card.retry == Some(Job::Release) {
                "核对 PR 已按审查版本合入后"
            } else {
                "核对当前提交的检查已通过后"
            };
            return Some(format!(
                "{condition}，请由原需求人回复本卡片，完整输入「{text}」。"
            ));
        }
        _ => return None,
    };
    Some(format!(
        "如需切换到 {target}，请等待验签附件写入看板，再由原需求人回复本消息，完整输入「{text}」。"
    ))
}

// Remove only a standard Matrix reply fallback. Do not accept embedded commands.
fn unquote(text: &str) -> &str {
    if let Some((quote, answer)) = text.split_once("\n\n")
        && !quote.is_empty()
        && quote.lines().all(|line| line.starts_with("> "))
    {
        return answer.trim();
    }
    text
}

pub(crate) fn intent(card: &Run, current: &Run, room: &str, content: &Value) -> Option<Human> {
    let (command, version, action) = directive(card)?;
    let relation = &content["m.relates_to"];
    let linked = match relation["rel_type"].as_str() {
        Some("m.thread") => relation["event_id"] == card.input.root,
        None => relation.get("rel_type").is_none() && relation.get("event_id").is_none(),
        _ => false,
    };
    let target = match action {
        Human::Rollback | Human::Restore => {
            let expected = if matches!(action, Human::Rollback) {
                Stage::Complete
            } else {
                Stage::RolledBack
            };
            current.stage == expected
                && current.current_deployment()?.receipt_id == card.current_deployment()?.receipt_id
        }
        Human::Recover { .. } => {
            current.stage == Stage::Manual
                && crate::digest(current).ok()? == crate::digest(card).ok()?
                && relation["m.in_reply_to"]["event_id"]
                    .as_str()?
                    .starts_with('$')
        }
        _ => return None,
    };
    (linked
        && target
        && version == current.version
        && card.id == current.id
        && card.input.room == room
        && current.input.room == room
        && current.input.sender == card.input.sender
        && card.spec.digest == current.spec.digest
        && current.input.root == card.input.root
        && current.project == card.project
        && content["m.mentions"]["room"] != true
        && unquote(content["body"].as_str()?.trim()) == command)
        .then_some(action)
}

pub(super) fn process(store: &Store, room: &str, event_id: &str, content: &Value) -> Result<bool> {
    let Some(reply) = content["m.relates_to"]["m.in_reply_to"]["event_id"]
        .as_str()
        .filter(|v| v.starts_with('$') && v.len() < 255 && *v != event_id)
    else {
        return Ok(false);
    };
    let Some(card) = store.request_for(reply)? else {
        return Ok(false);
    };
    let run = store.run(&card.id)?;
    let Some(action) = intent(&card, &run, room, content) else {
        return Ok(false);
    };
    if run.input.sender != store.config.owner
        || store.pending(&run.id)?
        || (!matches!(action, Human::Recover { .. })
            && store.setting(&crate::handoff::key(&run))?.is_none())
    {
        return Ok(false);
    }
    store.apply(
        &run.id,
        run.version,
        &run.input.sender,
        event_id,
        Action::Human(action),
    )?;
    Ok(true)
}
