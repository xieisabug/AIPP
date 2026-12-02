use super::*;
use std::io::Write;

/// The registry transaction decides whether an interrupted change should be kept or reversed.
#[derive(Serialize, Deserialize)]
struct FileIntent {
    relative: PathBuf,
    existed: bool,
}

pub(super) struct PluginFileChanges {
    temp: tempfile::TempDir,
    entries: Vec<FileIntent>,
    committed: bool,
}

fn managed_path(parent: &Path, relative: &Path) -> Result<PathBuf,String> {
    let parts: Vec<_> = relative.components().collect();
    let normal = |part: &Component<'_>| matches!(part,Component::Normal(_));
    if !parts.iter().all(normal) { return Err("插件文件恢复路径无效".into()); }
    match parts.as_slice() {
        [Component::Normal(root),Component::Normal(_)] if *root == "plugin" || *root == "plugin_data" => {},
        [Component::Normal(root),Component::Normal(dir),Component::Normal(_)] if *root == "plugin_data" && *dir == "instances" => {},
        _ => return Err("插件文件恢复路径超出管理范围".into()),
    }
    Ok(parent.join(relative))
}

fn undo(parent: &Path, change: &Path, index: usize, entry: &FileIntent) -> Result<(),String> {
    let target = managed_path(parent,&entry.relative)?;
    let backup = change.join(format!("{index}.original"));
    if entry.existed && !backup.try_exists().map_err(|e|e.to_string())? { return Ok(()); }
    if target.try_exists().map_err(|e|e.to_string())? {
        if target.is_dir() { fs::remove_dir_all(&target) } else { fs::remove_file(&target) }
            .map_err(|e|plugin_file_error(&target,e))?;
    }
    if entry.existed { fs::rename(backup,&target).map_err(|e|plugin_file_error(&target,e))?; }
    Ok(())
}

impl PluginFileChanges {
    pub(super) fn new(parent: &Path) -> Result<Self,String> {
        let root = parent.join("plugin_changes");
        fs::create_dir_all(&root).map_err(|e|plugin_file_error(&root,e))?;
        let temp = tempfile::Builder::new().prefix("change-").tempdir_in(root).map_err(|e|e.to_string())?;
        Ok(Self { temp, entries: Vec::new(), committed:false })
    }

    pub(super) fn stage(&mut self, path: &Path) -> Result<(),String> {
        let parent = self.temp.path().parent().and_then(Path::parent).ok_or("插件目录无效")?;
        let relative = path.strip_prefix(parent).map_err(|e|e.to_string())?.to_owned();
        managed_path(parent,&relative)?;
        let index = self.entries.len();
        let existed = path.try_exists().map_err(|e|plugin_file_error(path,e))?;
        let entry = FileIntent { relative, existed };
        let mut intent = tempfile::NamedTempFile::new_in(self.temp.path()).map_err(|e|e.to_string())?;
        intent.write_all(&serde_json::to_vec(&entry).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
        intent.as_file().sync_all().map_err(|e|e.to_string())?;
        intent.persist(self.temp.path().join(format!("{index}.json"))).map_err(|e|e.to_string())?;
        self.entries.push(entry);
        if existed {
            fs::rename(path,self.temp.path().join(format!("{index}.original"))).map_err(|e|plugin_file_error(path,e))?;
        }
        Ok(())
    }

    pub(super) fn commit(mut self, tx: Transaction<'_>) -> Result<(),String> {
        let key = self.temp.path().file_name().ok_or("插件事务目录无效")?.to_string_lossy();
        tx.execute("INSERT INTO PluginFileCommit VALUES (?)",[key.as_ref()]).map_err(|e|e.to_string())?;
        tx.commit().map_err(|e|e.to_string())?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for PluginFileChanges {
    fn drop(&mut self) {
        if self.committed { return; }
        if let Some(parent) = self.temp.path().parent().and_then(Path::parent) {
            for (index, entry) in self.entries.iter().enumerate().rev() {
                if let Err(error) = undo(parent,self.temp.path(),index,entry) {
                    warn!(%error,"Could not restore plugin files");
                    self.temp.disable_cleanup(true);
                    break;
                }
            }
        }
    }
}

pub(crate) fn recover(db: &PluginDatabase, parent: &Path) -> Result<(),String> {
    let root = parent.join("plugin_changes");
    let tx = Transaction::new_unchecked(&db.conn,TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
    if root.try_exists().map_err(|e|e.to_string())? {
        for entry in fs::read_dir(&root).map_err(|e|plugin_file_error(&root,e))? {
            let entry = entry.map_err(|e|e.to_string())?;
            let path = entry.path();
            let key = entry.file_name();
            if !entry.file_type().map_err(|e|e.to_string())?.is_dir() || !key.to_string_lossy().starts_with("change-") { continue; }
            let committed:bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM PluginFileCommit WHERE name=?)",
                [key.to_string_lossy().as_ref()],|r|r.get(0)).map_err(|e|e.to_string())?;
            if !committed {
                let mut entries = Vec::new();
                for index in 0.. {
                    let file = path.join(format!("{index}.json"));
                    if !file.try_exists().map_err(|e|e.to_string())? { break; }
                    let contents = fs::read(&file).map_err(|e|plugin_file_error(&file,e))?;
                    entries.push(serde_json::from_slice::<FileIntent>(&contents).map_err(|e|e.to_string())?);
                }
                for (index, entry) in entries.iter().enumerate().rev() { undo(parent,&path,index,entry)?; }
            }
            fs::remove_dir_all(&path).map_err(|e|plugin_file_error(&path,e))?;
        }
    }
    tx.execute("DELETE FROM PluginFileCommit",[]).map_err(|e|e.to_string())?;
    tx.commit().map_err(|e|e.to_string())
}
