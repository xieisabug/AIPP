use super::*;
use crate::mcp::builtin_mcp::templates::{
    builtin_templates, get_builtin_tools_for_command, BuiltinTemplateInfo,
};

const SERVER: &str = "mcp.server";
const TOOL: &str = "mcp.server_tool";
const PREFIX: &str = "official:mcp.server:aipp:";
const AMBIGUOUS: &str = "内置 MCP 同步身份无法核实，已保留本地配置";
const CONFLICT: &str = "内置 MCP 上传已确认冲突";

pub(super) fn is_identity_error(reason: &str) -> bool {
    reason == AMBIGUOUS
        || reason.starts_with("内置 MCP 与自定义连接")
        || reason.starts_with("MCP 同步标识和名称")
}

pub(super) fn park_conflict(
    sync: &Connection,
    change: &PullChange,
    reason: &str,
) -> Result<bool, String> {
    if !is_identity_error(reason) && !reason.ends_with(AMBIGUOUS) {
        return Ok(false);
    }
    record_dead_letter(sync, change, reason)?;
    sync.execute(
        "UPDATE sync_outbox SET status='failed',outcome_known=1,
        last_error=CASE WHEN last_error=?2 THEN last_error ELSE ?3 END WHERE event_id=?1",
        params![change.event_id, CONFLICT, reason],
    )
    .map_err(|err| err.to_string())?;
    Ok(true)
}

fn templates() -> &'static [BuiltinTemplateInfo] {
    static TEMPLATES: std::sync::OnceLock<Vec<BuiltinTemplateInfo>> = std::sync::OnceLock::new();
    TEMPLATES.get_or_init(builtin_templates)
}

fn local_template(
    data: &Connection,
    id: i64,
) -> Result<Option<&'static BuiltinTemplateInfo>, String> {
    if existing_columns(data, "mcp_server", &["command", "transport_type", "is_deletable"])?.len()
        != 3
    {
        return Ok(None);
    }
    let pair: Option<(String, String)> = data
        .query_row(
            "SELECT name,command FROM mcp_server WHERE id=?1 AND is_builtin=1 AND is_deletable=0
         AND transport_type='stdio' AND command IS NOT NULL",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|err| err.to_string())?;
    Ok(pair.and_then(|(name, command)| {
        templates().iter().find(|item| item.name == name && item.command == command)
    }))
}

fn stable(template: &BuiltinTemplateInfo) -> String {
    format!("{PREFIX}{}", template.id)
}

fn matches_template(fields: &Map<String, JsonValue>, template: &BuiltinTemplateInfo) -> bool {
    fields.get("name").and_then(JsonValue::as_str) == Some(template.name.as_str())
        && fields.get("transport_type").and_then(JsonValue::as_str)
            == Some(template.transport_type.as_str())
        && field_as_i64(fields, "is_builtin") == Some(1)
        && field_as_i64(fields, "is_deletable") == Some(0)
}

pub(super) fn is_builtin_event(event: &PushEvent) -> bool {
    event.object_type == SERVER
        && event.payload.as_ref().and_then(|payload| payload["fields"].as_object()).is_some_and(
            |fields| templates().iter().any(|template| matches_template(fields, template)),
        )
}

fn owns_tool(template: &BuiltinTemplateInfo, name: &str) -> bool {
    static TOOLS: std::sync::OnceLock<HashMap<String, HashSet<String>>> =
        std::sync::OnceLock::new();
    let names = TOOLS.get_or_init(|| {
        templates()
            .iter()
            .map(|item| {
                let tools = get_builtin_tools_for_command(&item.command)
                    .into_iter()
                    .map(|tool| tool.name)
                    .collect();
                (item.id.clone(), tools)
            })
            .collect()
    });
    names.get(&template.id).is_some_and(|tools| tools.contains(name))
}

fn has_receipt(sync: &Connection, kind: &str, object: &str) -> Result<bool, String> {
    sync.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_shadow WHERE object_type=?1 AND object_id=?2)",
        params![kind, object],
        |row| row.get(0),
    )
    .map_err(|err| err.to_string())
}

fn check_destination(
    sync: &Connection,
    kind: &str,
    local: i64,
    object: &str,
) -> Result<(), String> {
    let unavailable:bool=sync.query_row("SELECT EXISTS(SELECT 1 FROM sync_object_map WHERE sync_id=?1 AND (object_type!=?2 OR local_id!=?3)
        UNION ALL SELECT 1 FROM sync_object_alias WHERE sync_id=?1 AND (object_type!=?2 OR local_id!=?3)
        UNION ALL SELECT 1 FROM sync_shadow WHERE object_id=?1 AND object_type=?2 AND deleted_at IS NOT NULL
        UNION ALL SELECT 1 FROM sync_outbox WHERE object_id=?1 AND operation='delete')",
        params![object,kind,local],|row|row.get(0)).map_err(|err|err.to_string())?;
    if unavailable || !valid_sync_id(object) {
        return Err(AMBIGUOUS.into());
    }
    Ok(())
}

fn replacement(
    sync: &Connection,
    local: i64,
    template: &BuiltinTemplateInfo,
) -> Result<String, String> {
    let mut query=sync.prepare("SELECT alias.sync_id FROM sync_object_alias alias JOIN sync_shadow receipt
        ON receipt.object_type=alias.object_type AND receipt.object_id=alias.sync_id
        WHERE alias.object_type='mcp.server' AND alias.local_id=?1 AND receipt.deleted_at IS NULL LIMIT 2").map_err(|err|err.to_string())?;
    let aliases = query
        .query_map([local], |row| row.get::<_, String>(0))
        .map_err(|err| err.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|err| err.to_string())?;
    match aliases.as_slice() {
        [] => Ok(stable(template)),
        [only] if parse_official_object_id(only, SERVER).is_some() || only == &stable(template) => {
            Ok(only.clone())
        }
        _ => Err(AMBIGUOUS.into()),
    }
}

fn replace_unpublished(
    sync: &Connection,
    kind: &str,
    table: &str,
    local: i64,
    old: &str,
    new: &str,
) -> Result<(), String> {
    if has_receipt(sync, kind, old)? {
        return Err(AMBIGUOUS.into());
    }
    check_destination(sync, kind, local, new)?;
    let mut query=sync.prepare("SELECT id,object_type,object_id,sent_once,operation FROM sync_outbox WHERE
        (object_type=?1 AND object_id=?2) OR (object_type IN ('mcp.server_tool','assistant.mcp_config','assistant.mcp_tool_config')
        AND json_valid(payload_json) AND CASE object_type
            WHEN 'mcp.server_tool' THEN json_extract(payload_json,'$.refs.server_id')
            WHEN 'assistant.mcp_config' THEN json_extract(payload_json,'$.refs.mcp_server_id')
            WHEN 'assistant.mcp_tool_config' THEN json_extract(payload_json,'$.refs.mcp_tool_id') END=?2)").map_err(|err|err.to_string())?;
    let events = query
        .query_map(params![kind, old], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|err| err.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|err| err.to_string())?;
    for (id, child, object, sent, operation) in events {
        if sent || operation != "upsert" {
            return Err(AMBIGUOUS.into());
        }
        let row = find_local_id_by_object_id(sync, &child, &object)?.ok_or(AMBIGUOUS)?;
        sync.execute(
            "INSERT OR REPLACE INTO sync_scan_retry VALUES (?1,?2,random())",
            params![child, row],
        )
        .map_err(|err| err.to_string())?;
        sync.execute("DELETE FROM sync_outbox WHERE id=?1 AND sent_once=0", [id])
            .map_err(|err| err.to_string())?;
    }
    remap_sync_object_map(sync, kind, table, local, new)?;
    sync.execute(
        "DELETE FROM sync_object_alias WHERE object_type=?1 AND sync_id=?2 AND local_id=?3",
        params![kind, old, local],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

fn move_server(
    sync: &Connection,
    data: &Connection,
    local: i64,
    template: &BuiltinTemplateInfo,
    old: &str,
    new: &str,
) -> Result<(), String> {
    replace_unpublished(sync, SERVER, "mcp_server", local, old, new)?;
    if existing_columns(data, "mcp_server_tool", &["id"])?.is_empty() {
        return Ok(());
    }
    let mut query = data
        .prepare("SELECT id,tool_name FROM mcp_server_tool WHERE server_id=?1")
        .map_err(|err| err.to_string())?;
    let tools = query
        .query_map([local], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
        .map_err(|err| err.to_string())?;
    for tool in tools {
        let (id, name) = tool.map_err(|err| err.to_string())?;
        let Some(current) = find_object_id(sync, TOOL, id)? else { continue };
        if current != format!("official:{TOOL}:{old}:{name}") {
            continue;
        }
        if !owns_tool(template, &name) {
            return Err(AMBIGUOUS.into());
        }
        let target = format!("official:{TOOL}:{new}:{name}");
        replace_unpublished(sync, TOOL, "mcp_server_tool", id, &current, &target)?;
    }
    Ok(())
}

pub(super) fn server_id(
    sync: &Connection,
    data: &Connection,
    local: i64,
) -> Result<String, String> {
    let Some(template) = local_template(data, local)? else {
        return ensure_object_id(sync, SERVER, "mcp_server", local);
    };
    let Some(old) = find_object_id(sync, SERVER, local)? else {
        let new = stable(template);
        check_destination(sync, SERVER, local, &new)?;
        remap_sync_object_map(sync, SERVER, "mcp_server", local, &new)?;
        return Ok(new);
    };
    if old.starts_with(PREFIX) && old != stable(template) {
        return Err(AMBIGUOUS.into());
    }
    check_destination(sync, SERVER, local, &old)?;
    if parse_official_object_id(&old, SERVER).is_none() || has_receipt(sync, SERVER, &old)? {
        return Ok(old);
    }
    sync.execute_batch("SAVEPOINT builtin_id").map_err(|err| err.to_string())?;
    let result = (|| {
        let new = replacement(sync, local, template)?;
        move_server(sync, data, local, template, &old, &new)?;
        Ok(new)
    })();
    persistence::finish_savepoint(sync, "builtin_id", result)
}

pub(super) fn check_reference(sync: &Connection, kind: &str, object: &str) -> Result<(), String> {
    if !matches!(kind, SERVER | TOOL) || !object.starts_with("official:mcp.server") {
        return Ok(());
    }
    let blocked: bool = sync
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_dead_letter WHERE object_type=?1 AND object_id=?2)",
            params![kind, object],
            |row| row.get(0),
        )
        .map_err(|err| err.to_string())?;
    if blocked {
        return Err(format!("缺少同步依赖: {AMBIGUOUS}"));
    }
    Ok(())
}

pub(super) fn check_delete(
    sync: &Connection,
    data: &Connection,
    change: &PullChange,
) -> Result<(), String> {
    if change.object_type == TOOL
        && change.object_id.starts_with("official:mcp.server_tool:official:mcp.server:")
        && !has_receipt(sync, TOOL, &change.object_id)?
    {
        if let Some(id) = find_local_id_by_object_id(sync, TOOL, &change.object_id)? {
            if find_object_id(sync, TOOL, id)?.as_ref() == Some(&change.object_id) {
                return Err(AMBIGUOUS.into());
            }
        }
    }
    if change.object_type != SERVER || parse_official_object_id(&change.object_id, SERVER).is_none()
    {
        return Ok(());
    }
    if let Some(id) = find_local_id_by_object_id(sync, SERVER, &change.object_id)? {
        if local_template(data, id)?.is_some()
            && find_object_id(sync, SERVER, id)?.as_ref() == Some(&change.object_id)
            && !has_receipt(sync, SERVER, &change.object_id)?
        {
            return Err(AMBIGUOUS.into());
        }
    }
    Ok(())
}

pub(super) fn mark_conflict(sync: &Connection, change: &PullChange) -> Result<(), String> {
    sync.execute("UPDATE sync_outbox SET outcome_known=1,last_error=?1 WHERE event_id=?2 AND object_type='mcp.server'
        AND object_id=?3 AND sent_once=1 AND operation='upsert'",params![CONFLICT,change.event_id,change.object_id]).map_err(|err|err.to_string())?;
    Ok(())
}

pub(super) fn reconcile(
    sync: &Connection,
    data: &Connection,
    change: &PullChange,
    mapped: Option<i64>,
    named: Option<i64>,
    fields: &Map<String, JsonValue>,
) -> Result<bool, String> {
    if matches!(change.object_type.as_str(), "assistant.mcp_config" | "assistant.mcp_tool_config")
        && mapped.is_some()
        && mapped != named
    {
        let refs = change.payload.as_ref().and_then(|payload| payload["refs"].as_object());
        if refs.is_some_and(|refs| {
            ["mcp_server_id", "mcp_tool_id"].iter().any(|key| {
                refs.get(*key).and_then(JsonValue::as_str).is_some_and(|id| {
                    id.starts_with("official:mcp.server:")
                        || id.starts_with("official:mcp.server_tool:official:mcp.server:")
                })
            })
        }) {
            return Err(AMBIGUOUS.into());
        }
    }
    if change.object_type == TOOL {
        if let Some(server) = field_as_i64(fields, "server_id") {
            if let Some(template) = local_template(data, server)? {
                let name = fields.get("tool_name").and_then(JsonValue::as_str).ok_or(AMBIGUOUS)?;
                if mapped.is_some() && mapped != named
                    || named.is_none() && !owns_tool(template, name)
                {
                    return Err(AMBIGUOUS.into());
                }
            }
        }
    }
    if change.object_type != SERVER {
        return Ok(false);
    }
    let object = &change.object_id;
    if object.starts_with(PREFIX) {
        let template = local_template(data, named.ok_or(AMBIGUOUS)?)?.ok_or(AMBIGUOUS)?;
        if stable(template) != *object || !matches_template(fields, template) {
            return Err(AMBIGUOUS.into());
        }
    } else if let Some(target) = named {
        if templates().iter().any(|template| matches_template(fields, template))
            && local_template(data, target)?.is_none()
        {
            return Err(AMBIGUOUS.into());
        }
    }
    if let Some(id) = mapped {
        if let Some(template) = local_template(data, id)? {
            if named == Some(id) {
                if !matches_template(fields, template) {
                    return Err(AMBIGUOUS.into());
                }
                return Ok(false);
            }
            let target = named.ok_or(AMBIGUOUS)?;
            let remote = local_template(data, target)?.ok_or(AMBIGUOUS)?;
            if !matches_template(fields, remote)
                || parse_official_object_id(object, SERVER).is_none()
                || has_receipt(sync, SERVER, object)?
            {
                return Err(AMBIGUOUS.into());
            }
            let primary = find_object_id(sync, SERVER, id)?.ok_or(AMBIGUOUS)?;
            sync.execute("DELETE FROM sync_outbox WHERE event_id=?1 AND object_id=?2 AND object_type='mcp.server'
                AND sent_once=1 AND outcome_known=1 AND last_error=?3 AND json_extract(payload_json,'$.fields.name')=?4",
                params![change.event_id,object,CONFLICT,template.name]).map_err(|err|err.to_string())?;
            let destination =
                if primary == *object { replacement(sync, id, template)? } else { primary };
            if destination.starts_with(PREFIX) && destination != stable(template) {
                return Err(AMBIGUOUS.into());
            }
            move_server(sync, data, id, template, object, &destination)?;
            check_destination(sync, SERVER, target, object)?;
            if find_object_id(sync, SERVER, target)?.is_some() {
                sync.execute(
                    "INSERT INTO sync_object_alias VALUES('mcp.server',?1,?2)",
                    params![object, target],
                )
                .map_err(|err| err.to_string())?;
            } else {
                save_object_map(sync, SERVER, "mcp_server", target, object)?;
            }
            upsert_shadow_from_remote(sync, change)?;
            return Ok(true);
        }
    }
    if let Some(id) = named {
        if let Some(template) = local_template(data, id)? {
            if !matches_template(fields, template) {
                return Err(AMBIGUOUS.into());
            }
            check_destination(sync, SERVER, id, object)?;
            if let Some(old) = find_object_id(sync, SERVER, id)? {
                if old != *object && !has_receipt(sync, SERVER, &old)? {
                    move_server(sync, data, id, template, &old, object)?;
                }
            }
        }
    }
    Ok(false)
}
