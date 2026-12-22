//! Extract targets only from the native protocol, never from a permission title or a shell command.
use crate::artifacts::files::ArtifactFiles;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(crate) struct Writes(Vec<PathBuf>);

impl Writes {
    pub(super) fn allowed(&self, files: &ArtifactFiles) -> bool {
        !self.0.is_empty() && self.0.iter().all(|path| files.check(path).is_ok())
    }

    pub(crate) fn claude(request: &Value) -> Option<Self> {
        if request["subtype"] != "can_use_tool" || request["permission_mode"] == "plan" {
            return None;
        }
        let path = claude_path(request["tool_name"].as_str()?, &request["input"])?;
        if !request["blocked_path"].is_null()
            && Path::new(request["blocked_path"].as_str()?) != path
        {
            return None;
        }
        Some(Self(vec![path.to_owned()]))
    }

    pub(crate) fn bridge(driver: &str, frame: &Value) -> Option<Self> {
        if frame.get("confirmation").is_some() || frame["toolMeta"].get("mcp").is_some() {
            return None;
        }
        if matches!(driver, "kiro" | "antigravity") {
            return Self::acp(driver, &frame["fileCall"]);
        }
        let tool = frame["fileTool"].as_str()?;
        let input = &frame["input"];
        let path = match driver {
            "pi" => {
                let args: Value = serde_json::from_str(input.as_str()?).ok()?;
                let valid = match tool {
                    "write" => only(&args, &["path", "content"]) && args["content"].is_string(),
                    "edit" => {
                        (only(&args, &["path", "oldText", "newText"])
                            && pair(&args, "oldText", "newText"))
                            || (only(&args, &["path", "edits"])
                                && replacements(&args["edits"], "oldText", "newText"))
                    }
                    _ => false,
                };
                if !valid {
                    return None;
                }
                let path = PathBuf::from(args["path"].as_str()?);
                // Pi may try alternate Unicode spellings if the original edit target is missing.
                if tool == "edit" && !path.is_file() {
                    return None;
                }
                path
            }
            "opencode" => {
                let args = &frame["fileInput"];
                match tool {
                    "write"
                        if only(args, &["filePath", "content"]) && args["content"].is_string() => {}
                    "edit"
                        if only(args, &["filePath", "oldString", "newString", "replaceAll"])
                            && pair(args, "oldString", "newString") => {}
                    _ => return None,
                }
                PathBuf::from(args["filePath"].as_str()?)
            }
            _ => return None,
        };
        Some(Self(vec![path]))
    }

    pub(crate) fn acp(driver: &str, call: &Value) -> Option<Self> {
        let meta = &call["_meta"];
        if call["kind"] != "edit"
            || meta.get("mcp").is_some()
            || meta.get("tool").is_some()
            || call["toolCallId"].as_str()?.is_empty()
            || matches!(call["status"].as_str(), Some("completed" | "failed"))
        {
            return None;
        }
        let args = &call["rawInput"];
        if !args.is_object() || call.get("args").is_some_and(|value| value != args) {
            return None;
        }
        let name = match call.get("name") {
            Some(value) => Some(value.as_str()?),
            None => None,
        };
        let has_diff = call["content"].as_array().is_some_and(|items| !items.is_empty());
        if driver != "acp" && meta.get("claudeCode").is_some() {
            return None;
        }
        let path = match driver {
            // Some ACP servers have no dispatch name. Only accept the standard
            // edit + diff combination when the single raw target also agrees.
            "acp" if name.is_none() && has_diff && (meta.is_null() || only(meta, &[])) => {
                if only(args, &["path", "content"]) && args["content"].is_string() {
                    Path::new(args["path"].as_str()?)
                } else if only(args, &["path", "oldText", "newText"])
                    && pair(args, "oldText", "newText")
                {
                    Path::new(args["path"].as_str()?)
                } else {
                    claude_path("Write", args).or_else(|| claude_path("Edit", args))?
                }
            }
            "acp" => {
                let tool = call["_meta"]["claudeCode"]["toolName"].as_str()?;
                if name.is_some_and(|value| value != tool) {
                    return None;
                }
                claude_path(tool, args)?
            }
            "kiro" => {
                let tool = meta["kiro"]["toolName"].as_str();
                if name.is_none() && tool.is_none() && !has_diff {
                    return None;
                }
                if [name, tool].into_iter().flatten().any(|v| !matches!(v, "fs_write" | "fsWrite"))
                {
                    return None;
                }
                match args["command"].as_str()? {
                    "create" | "append"
                        if only(args, &["path", "command", "file_text"])
                            && args["file_text"].is_string() => {}
                    "append"
                        if only(args, &["path", "command", "new_str"])
                            && args["new_str"].is_string() => {}
                    "str_replace"
                        if only(args, &["path", "command", "old_str", "new_str"])
                            && pair(args, "old_str", "new_str") => {}
                    _ => return None,
                }
                Path::new(args["path"].as_str()?)
            }
            "antigravity" if matches!(name, Some("edit_file" | "write_file")) => {
                if call.get("args") != Some(args) {
                    return None;
                }
                match name? {
                    "edit_file"
                        if only(args, &["Path", "Target", "Replacement"])
                            && pair(args, "Target", "Replacement") => {}
                    "write_file"
                        if only(args, &["Path", "Content"]) && args["Content"].is_string() => {}
                    _ => return None,
                }
                Path::new(args["Path"].as_str()?)
            }
            "antigravity" => {
                if call.get("args") != Some(args) {
                    return None;
                }
                let valid = match name? {
                    "write_to_file" => {
                        only(
                            args,
                            &[
                                "TargetFile",
                                "CodeContent",
                                "Overwrite",
                                "EmptyFile",
                                "Description",
                                "IsArtifact",
                                "Complexity",
                            ],
                        ) && args["CodeContent"].is_string()
                    }
                    "replace_file_content" => {
                        only(
                            args,
                            &[
                                "TargetFile",
                                "TargetContent",
                                "ReplacementContent",
                                "StartLine",
                                "EndLine",
                                "AllowMultiple",
                                "Description",
                                "Instruction",
                                "Complexity",
                            ],
                        ) && pair(args, "TargetContent", "ReplacementContent")
                    }
                    "multi_replace_file_content" => {
                        only(
                            args,
                            &[
                                "TargetFile",
                                "ReplacementChunks",
                                "Description",
                                "Instruction",
                                "Complexity",
                            ],
                        ) && args["ReplacementChunks"].as_array().is_some_and(|chunks| {
                            !chunks.is_empty()
                                && chunks.iter().all(|c| {
                                    only(
                                        c,
                                        &[
                                            "TargetContent",
                                            "ReplacementContent",
                                            "StartLine",
                                            "EndLine",
                                            "AllowMultiple",
                                        ],
                                    ) && pair(c, "TargetContent", "ReplacementContent")
                                })
                        })
                    }
                    _ => false,
                };
                if !valid {
                    return None;
                }
                Path::new(args["TargetFile"].as_str()?)
            }
            _ => return None,
        };
        if let Some(locations) = call.get("locations") {
            for location in locations.as_array()? {
                if Path::new(location["path"].as_str()?) != path {
                    return None;
                }
            }
        }
        if let Some(content) = call.get("content") {
            for item in content.as_array()? {
                if item["type"] != "diff"
                    || !item["newText"].is_string()
                    || Path::new(item["path"].as_str()?) != path
                {
                    return None;
                }
            }
        }
        Some(Self(vec![path.to_owned()]))
    }
}

fn only(args: &Value, keys: &[&str]) -> bool {
    args.as_object().is_some_and(|map| map.keys().all(|key| keys.contains(&key.as_str())))
}

fn pair(args: &Value, old: &str, new: &str) -> bool {
    args[old].is_string() && args[new].is_string()
}

fn replacements(edits: &Value, old: &str, new: &str) -> bool {
    edits.as_array().is_some_and(|entries| {
        !entries.is_empty()
            && entries
                .iter()
                .all(|entry| only(entry, &[old, new, "replace_all"]) && pair(entry, old, new))
    })
}

fn claude_path<'a>(tool: &str, args: &'a Value) -> Option<&'a Path> {
    match tool {
        "Write" if only(args, &["file_path", "content"]) && args["content"].is_string() => {}
        "Edit"
            if only(args, &["file_path", "old_string", "new_string", "replace_all"])
                && pair(args, "old_string", "new_string") => {}
        "MultiEdit"
            if only(args, &["file_path", "edits"])
                && replacements(&args["edits"], "old_string", "new_string") => {}
        _ => return None,
    }
    Some(Path::new(args["file_path"].as_str()?))
}

/// A fileChange approval contains only an item ID. Retain paths for this turn
/// until that exact request arrives. Never reuse the UI's merged activity data.
#[derive(Default)]
pub(crate) struct CodexChanges(HashMap<(String, String, String), Option<Writes>>);

impl CodexChanges {
    pub(crate) fn observe(
        &mut self,
        method: &str,
        params: &Value,
        thread: &str,
        turn: Option<&str>,
    ) {
        let item = &params["item"];
        let id = match method {
            "item/started" | "item/completed" => item["id"].as_str(),
            "item/fileChange/patchUpdated" => params["itemId"].as_str(),
            _ => return,
        };
        let Some(key) = change_key(params, thread, turn, id) else { return };
        if method == "item/completed" {
            self.0.remove(&key);
            return;
        }
        if method == "item/started" {
            if item["type"] != "fileChange" || item["status"] != "inProgress" {
                self.0.remove(&key);
                return;
            }
            self.0
                .entry(key)
                .and_modify(|entry| *entry = None)
                .or_insert_with(|| patch_paths(&item["changes"]));
        } else if let Some(previous) = self.0.get_mut(&key) {
            // An update may change the diff. Never drop previously reported targets.
            *previous =
                previous.take().zip(patch_paths(&params["changes"])).map(|(mut before, after)| {
                    before.0.extend(after.0);
                    before
                });
        }
    }

    pub(crate) fn take(
        &mut self,
        frame: &Value,
        thread: &str,
        turn: Option<&str>,
    ) -> Option<Writes> {
        if frame["method"] != "item/fileChange/requestApproval" {
            return None;
        }
        let params = &frame["params"];
        let key = change_key(params, thread, turn, params["itemId"].as_str())?;
        let writes = self.0.remove(&key)??;
        if !params["grantRoot"].is_null() || !params["changes"].is_null() {
            return None;
        }
        Some(writes)
    }
}

fn change_key(
    params: &Value,
    thread: &str,
    turn: Option<&str>,
    item: Option<&str>,
) -> Option<(String, String, String)> {
    let turn = turn.filter(|id| !id.is_empty())?;
    let item = item.filter(|id| !id.is_empty())?;
    if thread.is_empty() || params["threadId"] != thread || params["turnId"] != turn {
        return None;
    }
    Some((thread.to_owned(), turn.to_owned(), item.to_owned()))
}

fn patch_paths(changes: &Value) -> Option<Writes> {
    let changes = changes.as_array()?;
    if changes.is_empty() {
        return None;
    }
    let mut paths = Vec::new();
    for change in changes {
        let kind = &change["kind"];
        if !matches!(kind["type"].as_str(), Some("add" | "update"))
            || !only(kind, &["type", "move_path", "movePath"])
            || !kind["move_path"].is_null()
            || !kind["movePath"].is_null()
            || !only(change, &["path", "kind", "diff"])
            || !change["diff"].is_string()
        {
            return None;
        }
        paths.push(PathBuf::from(change["path"].as_str()?));
    }
    Some(Writes(paths))
}

#[cfg(test)]
#[path = "artifact_writes_tests.rs"]
mod tests;
