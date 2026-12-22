//! Only a reply by the authorized Matrix sender to a specific terminal card
//! can switch production traffic. Reading or exporting the card is inert.
use super::{Action, Human, Result, Run, Stage, Store, Value};

fn directive(card: &Run) -> Option<(String, u32, Human)> {
    if card.project.production.is_none() || !card.input.matrix || card.restored.is_some() {
        return None;
    }
    let (name, version, action) = match card.stage {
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
    let stage = match action {
        Human::Rollback => Stage::Complete,
        Human::Restore => Stage::RolledBack,
        _ => return None,
    };
    (linked
        && version == current.version
        && stage == current.stage
        && card.id == current.id
        && card.input.room == room
        && current.input.room == room
        && current.input.sender == card.input.sender
        && card.spec.digest == current.spec.digest
        && current.input.root == card.input.root
        && current.project == card.project
        && current.current_deployment()?.receipt_id == card.current_deployment()?.receipt_id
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
        || store.setting(&crate::handoff::key(&run))?.is_none()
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
