use crate::db::group_apps as records;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub scope: String,
    pub handler: Handler,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Handler {
    CardResponse { card_parameter: String, value_parameter: String },
    RecordPut { collection: String, key: String, data: Map<String, Value>, guard: Option<Guard> },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Guard {
    pub collection: String,
    pub key: String,
    pub field: String,
    pub equals: Value,
    pub caller_in: Option<String>,
}

impl MemberTool {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            super::tool_name(&self.name) && self.scope == "group-member",
            "群工具名称或作用域无效"
        );
        ensure!(self.input_schema["type"] == "object", "群工具需要对象参数");
        let properties =
            self.input_schema["properties"].as_object().context("群工具缺少参数定义")?;
        ensure!(
            properties.len() <= 32
                && properties.values().all(|p| matches!(
                    p["type"].as_str(),
                    Some("string" | "integer" | "number" | "boolean")
                )),
            "群工具参数仅支持字符串、数值与布尔值"
        );
        match &self.handler {
            Handler::CardResponse { card_parameter, value_parameter } => ensure!(
                card_parameter != value_parameter
                    && properties.get(card_parameter).is_some_and(|p| p["type"] == "string")
                    && properties.get(value_parameter).is_some_and(|p| p["type"] == "string"),
                "卡片编号和答复须为独立的字符串参数"
            ),
            Handler::RecordPut { key, .. } => {
                ensure!(key == "{caller.assistantUid}", "群成员工具只能更新调用者自己的记录")
            }
        }
        Ok(())
    }

    pub fn arguments(&self, args: &Value) -> Result<()> {
        let input = args.as_object().context("群工具参数需要对象")?;
        let schema = &self.input_schema;
        let properties = schema["properties"].as_object().context("缺少参数定义")?;
        if let Some(required) = schema["required"].as_array() {
            for field in required {
                ensure!(
                    field.as_str().is_some_and(|k| input.contains_key(k)),
                    "缺少必填参数 {field}"
                );
            }
        }
        for (key, val) in input {
            let prop = properties.get(key).context("包含未声明的参数")?;
            let valid = match prop["type"].as_str() {
                Some("string") => val.as_str().is_some_and(|s| {
                    let n = s.chars().count() as u64;
                    n >= prop["minLength"].as_u64().unwrap_or(0)
                        && n <= prop["maxLength"].as_u64().unwrap_or(16000)
                }),
                Some("number") => val.is_number(),
                Some("integer") => val.is_i64() || val.is_u64(),
                Some("boolean") => val.is_boolean(),
                _ => false,
            };
            ensure!(
                valid && prop["enum"].as_array().is_none_or(|e| e.contains(val)),
                "参数 {key} 的取值无效"
            );
        }
        Ok(())
    }

    pub fn apply(
        &self,
        conn: &Connection,
        group: i64,
        code: &str,
        uid: &str,
        args: &Value,
    ) -> Result<()> {
        self.arguments(args)?;
        match &self.handler {
            Handler::CardResponse { card_parameter, value_parameter } => {
                let key = args[card_parameter].as_str().context("缺少卡片编号")?;
                let answer = args[value_parameter].as_str().context("缺少答复")?;
                super::submit(conn, group, code, uid, key, answer)
            }
            Handler::RecordPut { collection, data, guard, .. } => {
                let collection = expand(collection, args)?;
                super::custom_collection(&collection, uid)?;
                if let Some(guard) = guard {
                    let collection = expand(&guard.collection, args)?;
                    let key = expand(&guard.key, args)?;
                    super::custom_collection(&collection, &key)?;
                    let raw:String=conn.query_row("SELECT data FROM group_app_current WHERE group_id=?1 AND plugin=?2 AND collection=?3 AND record_key=?4 AND deleted=0",
                        params![group,code,collection,key],|r|r.get(0)).optional()?.context("引用的群应用记录不存在")?;
                    let row: Value = serde_json::from_str(&raw)?;
                    ensure!(row.get(&guard.field) == Some(&guard.equals), "此操作当前不可用");
                    if let Some(field) = &guard.caller_in {
                        ensure!(
                            row[field].as_array().is_some_and(|p| p
                                .iter()
                                .any(|v| v == uid || v.get("uid") == Some(&json!(uid)))),
                            "你不在参与名单里"
                        );
                    }
                }
                let mut record = Map::new();
                for (key, value) in data {
                    let field = value.as_str().and_then(|s| s.strip_prefix('{')?.strip_suffix('}'));
                    let val = match field {
                        Some(f) => args.get(f).context("记录引用了缺少的参数")?,
                        None => value,
                    };
                    record.insert(key.clone(), val.clone());
                }
                records::put(
                    conn,
                    group,
                    code,
                    &collection,
                    uid,
                    None,
                    Some(&Value::Object(record)),
                )
            }
        }
    }
}

fn expand(template: &str, args: &Value) -> Result<String> {
    let mut result = String::new();
    let mut rest = template;
    while let Some((prefix, tail)) = rest.split_once('{') {
        let (field, next) = tail.split_once('}').context("记录模板未闭合")?;
        let value = args[field].as_str().context("记录标识参数必须是字符串")?;
        ensure!(
            !value.is_empty()
                && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "记录标识含无效字符"
        );
        result.push_str(prefix);
        result.push_str(value);
        rest = next;
    }
    result.push_str(rest);
    Ok(result)
}
