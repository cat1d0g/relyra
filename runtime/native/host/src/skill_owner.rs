// Typed, owner-only skill management. Same private registry, same flock,
// same atomically renamed file/package transaction. No guest catalog/tool
// routing, execution or new capability. Only native package receipt
// publication is permitted, never a caller-provided row and stage.
use serde_json::{json, Value};

const BAD_DEFINITION: Error = Error::Project("Некорректное описание навыка.");
const SKILL_NOT_FOUND: Error = Error::Project("Навык не найден.");
const SKILL_UNAVAILABLE: Error = Error::Project("Навык недоступен для этой сессии.");
const SKILL_LIMIT_ROWS: Error = Error::Project("Слишком много навыков.");
const SKILL_DUPLICATE: Error = Error::Project(
    "Навык с таким ID уже существует. Удалите прежний навык перед повторным импортом.",
);
pub(crate) const SKILL_CLEANUP_FAILED: Error =
    Error::Project("Навык удалён и скрыт, но не удалось очистить приватную копию.");

fn owner_skill_data(raw: Option<&[u8]>) -> Result<Value> {
    let data = skill_decode(raw)?;
    lyra_runtime_core::skill_registry_schema::validate(&data, skill_error, |main| {
        lyra_runtime_core::owner_main_path(main).map_err(Error::Project)
    })?;
    Ok(data)
}
fn owner_skill_row(row: &Value, id: &str) -> Result<()> {
    let v = json!({"version":1,"revision":0,"skills":{(id):row}});
    lyra_runtime_core::skill_registry_schema::validate(
        &v,
        || BAD_DEFINITION,
        |main| lyra_runtime_core::owner_main_path(main).map_err(|_| BAD_DEFINITION),
    )
}
fn owner_skill_view(data: &Value) -> Result<Value> {
    let mut rows: Vec<_> = data["skills"]
        .as_object()
        .ok_or_else(skill_error)?
        .iter()
        .collect();
    rows.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let builtin = json!({"id":"dispatch","name":"Dispatch","description":"Встроенный навык делегирования и инструментов Lyra.",
                       "enabled":true,"builtin":true,"providers":[]});
    let mut view = Vec::with_capacity(rows.len() + 1);
    view.push(builtin);
    for (_, row) in rows {
        let mut row = row.clone();
        row["builtin"] = json!(false);
        view.push(row);
    }
    Ok(json!({"revision":data["revision"],"skills":view}))
}
fn owner_skill_update_bytes(data: &mut Value) -> Result<Vec<u8>> {
    let revision = data["revision"].as_u64().ok_or_else(skill_error)?;
    if revision >= SKILL_REVISION {
        return Err(skill_error());
    }
    data["revision"] = json!(revision + 1);
    data.sort_all_objects();
    let raw = serde_json::to_vec(data).map_err(|_| skill_error())?;
    if raw.len() > SKILL_LIMIT {
        return Err(Error::Project("Реестр навыков слишком большой."));
    }
    owner_skill_data(Some(&raw))?;
    Ok(raw)
}
fn import_owner_skill(data: &mut Value, row: Value) -> Result<String> {
    let id = row["id"].as_str().ok_or(BAD_DEFINITION)?.to_owned();
    if !skill_id(&id)
        || row["enabled"] != false
        || row["providers"] != json!([])
        || row.get("bundle").is_none()
    {
        return Err(Error::Project(
            "Некорректное описание импортированного навыка.",
        ));
    }
    owner_skill_row(&row, &id)
        .map_err(|_| Error::Project("Некорректное описание импортированного навыка."))?;
    let rows = data["skills"].as_object_mut().ok_or_else(skill_error)?;
    if rows.contains_key(&id) {
        return Err(SKILL_DUPLICATE);
    }
    if rows.len() >= 64 {
        return Err(SKILL_LIMIT_ROWS);
    }
    rows.insert(id.clone(), row);
    Ok(id)
}
fn syntax_id(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn save_owner_skill(data: &mut Value, definition: Value) -> Result<(String, bool)> {
    let fields = definition.as_object().ok_or(BAD_DEFINITION)?;
    if !(fields.len() == 4 || fields.len() == 5)
        || !["id", "name", "description", "body"]
            .iter()
            .all(|k| fields.contains_key(*k))
        || fields.len() == 5 && !fields.contains_key("providers")
    {
        return Err(BAD_DEFINITION);
    }
    let id = definition["id"]
        .as_str()
        .filter(|s| skill_id(s))
        .ok_or(Error::Project("Встроенный навык нельзя изменять."))?
        .to_owned();
    let rows = data["skills"].as_object_mut().ok_or_else(skill_error)?;
    let previous = rows.get(&id);
    if previous.is_some_and(|p| p.get("bundle").is_some()) {
        return Err(Error::Project(
            "Пакет навыка нельзя перезаписать текстом. Сначала удалите старый пакет.",
        ));
    }
    let mut row = definition;
    if row.get("providers").is_none() {
        row["providers"] = previous
            .map(|p| p["providers"].clone())
            .unwrap_or_else(|| json!([]));
    }
    row["enabled"] = json!(false);
    owner_skill_row(&row, &id)?;
    let providers = row["providers"].as_array_mut().ok_or(BAD_DEFINITION)?;
    providers.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
    if let Some(previous) = previous {
        let mut old = previous.clone();
        old["enabled"] = json!(false);
        if old == row {
            return Ok((id, false));
        }
    } else if rows.len() >= 64 {
        return Err(SKILL_LIMIT_ROWS);
    }
    rows.insert(id.clone(), row);
    Ok((id, true))
}
fn enable_owner_skill(
    root: &File,
    folder: &File,
    data: &mut Value,
    id: &Value,
    enabled: &Value,
) -> Result<(String, bool)> {
    let id = id
        .as_str()
        .filter(|s| syntax_id(s))
        .ok_or(Error::Project("Некорректный навык."))?;
    let enabled = enabled
        .as_bool()
        .ok_or(Error::Project("Некорректный навык."))?;
    if !skill_id(id) {
        return Err(Error::Project("Встроенный навык нельзя отключать."));
    }
    let row = data["skills"]
        .as_object_mut()
        .ok_or_else(skill_error)?
        .get_mut(id)
        .ok_or(SKILL_NOT_FOUND)?;
    if enabled && row.get("bundle").is_some() {
        // Validate even an already-enabled no-op; the old owner did not
        // accept a missing/replaced main file just because the bit was true.
        let bundle = skill_dir(folder, c".lyra-skills", true).map_err(|_| SKILL_UNAVAILABLE)?;
        let name = cstring(id.as_bytes())?;
        let package = skill_dir(&bundle, &name, false).map_err(|_| SKILL_UNAVAILABLE)?;
        skill_main(
            &package,
            row["bundle"]["main"].as_str().ok_or(SKILL_UNAVAILABLE)?,
            row["bundle"]["bytes"].as_u64().ok_or(SKILL_UNAVAILABLE)?,
        )
        .map_err(|_| SKILL_UNAVAILABLE)?;
        skill_dir_live(root, c"skills", folder).map_err(|_| SKILL_UNAVAILABLE)?;
        skill_dir_live(folder, c".lyra-skills", &bundle).map_err(|_| SKILL_UNAVAILABLE)?;
        skill_dir_live(&bundle, &name, &package).map_err(|_| SKILL_UNAVAILABLE)?;
    }
    if row["enabled"] == enabled {
        return Ok((id.to_owned(), false));
    }
    row["enabled"] = json!(enabled);
    Ok((id.to_owned(), true))
}
fn remove_owner_skill(data: &mut Value, id: &Value) -> Result<String> {
    let id = id
        .as_str()
        .filter(|s| skill_id(s))
        .ok_or(Error::Project("Встроенный навык нельзя удалить."))?;
    data["skills"]
        .as_object_mut()
        .ok_or_else(skill_error)?
        .shift_remove(id)
        .ok_or(SKILL_NOT_FOUND)?;
    Ok(id.to_owned())
}
pub(crate) struct SkillOwnerResult {
    pub(crate) view: Value,
    pub(crate) cleanup: Option<SkillImportStage>,
}
impl StateRoot {
    /// This body is admitted only by the owner-side private pipe (the
    /// existing authenticated HTTP extension route remains unchanged).
    /// The caller can never propose whole registry bytes or a revision.
    pub(crate) fn skill_owner(&self, request: Value) -> Result<SkillOwnerResult> {
        let kind = request["operation"].as_str().ok_or(Error::Invalid)?;
        let scope = self.skill_lock()?;
        let (root, folder) = (&scope.0, &scope.1);
        let identity = checked_dir(folder, true)?;
        let raw = skill_raw(folder)?;
        let mut data = owner_skill_data(raw.as_deref())?;
        let (op, id, changed) = match kind {
            "list" if skill_keys(&request, &["operation"]) => {
                self.verify()?;
                skill_dir_live(root, c"skills", folder)?;
                if skill_raw(folder)?.as_deref() != raw.as_deref() {
                    return Err(skill_error());
                }
                return Ok(SkillOwnerResult {
                    view: owner_skill_view(&data)?,
                    cleanup: None,
                });
            }
            "save" if skill_keys(&request, &["operation", "definition"]) => {
                let (id, changed) = save_owner_skill(&mut data, request["definition"].clone())?;
                ("save", id, changed)
            }
            "enable" if skill_keys(&request, &["operation", "id", "enabled"]) => {
                let (id, changed) = enable_owner_skill(
                    root,
                    folder,
                    &mut data,
                    &request["id"],
                    &request["enabled"],
                )?;
                ("enable", id, changed)
            }
            "remove" if skill_keys(&request, &["operation", "id"]) => {
                let id = remove_owner_skill(&mut data, &request["id"])?;
                ("remove", id, true)
            }
            _ => return Err(Error::Invalid),
        };
        if !changed {
            self.verify()?;
            skill_dir_live(root, c"skills", folder)?;
            if skill_raw(folder)?.as_deref() != raw.as_deref() {
                return Err(skill_error());
            }
            return Ok(SkillOwnerResult {
                view: owner_skill_view(&data)?,
                cleanup: None,
            });
        }
        let bytes = owner_skill_update_bytes(&mut data)?;
        let header =
            json!({"folderDevice":identity.0,"folderInode":identity.1,"kind":op,"skill":id});
        let (result, _) =
            self.skill_update_locked(scope, &header, raw.as_deref(), &bytes, None, || Ok(()))?;
        let view = owner_skill_view(&data)?;
        let cleanup = if op == "remove" && result.get("trash").is_some() {
            // The row is already committed and hidden. Capture the exact
            // private tombstone only; a stale identity must not permit purge.
            Some(
                self.pin_skill_tombstone(identity, &result)
                    .map_err(|_| SKILL_CLEANUP_FAILED)?,
            )
        } else {
            None
        };
        Ok(SkillOwnerResult { view, cleanup })
    }
    fn pin_skill_tombstone(
        &self,
        identity: (u64, u64),
        result: &Value,
    ) -> Result<SkillImportStage> {
        if !skill_keys(result, &["trash", "identity"]) {
            return Err(SKILL_CLEANUP_FAILED);
        }
        let trash = result["trash"]
            .as_str()
            .filter(|s| {
                s.starts_with(".removed-")
                    && s.len() == 41
                    && s[9..]
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
            .ok_or(SKILL_CLEANUP_FAILED)?;
        let ids = result["identity"]
            .as_array()
            .filter(|a| a.len() == 2)
            .ok_or(SKILL_CLEANUP_FAILED)?;
        let wanted = (
            ids[0].as_u64().ok_or(SKILL_CLEANUP_FAILED)?,
            ids[1].as_u64().ok_or(SKILL_CLEANUP_FAILED)?,
        );
        let root = self.root()?;
        let folder = skill_dir(&root, c"skills", false)?;
        if checked_dir(&folder, true)? != identity {
            return Err(SKILL_CLEANUP_FAILED);
        }
        let name = cstring(trash.as_bytes())?;
        let file = skill_dir(&folder, &name, false)?;
        if checked_dir(&file, true)? != wanted {
            return Err(SKILL_CLEANUP_FAILED);
        }
        let stage = SkillImportStage {
            folder: identity,
            name,
            file,
            identity: wanted,
        };
        stage.verify(&folder)?;
        Ok(stage)
    }
}

// Same private pipe as the owner writer. Provider comes from the authenticated
// session. Never send the full owner view to the session projection.
fn read_skill_bundle(folder: &File, row: &Value, out: &mut Value) -> Result<()> {
    let id = row["id"].as_str().ok_or(SKILL_UNAVAILABLE)?;
    let main = row["bundle"]["main"].as_str().ok_or(SKILL_UNAVAILABLE)?;
    let mut parts = vec![cstring(b".lyra-skills")?, cstring(id.as_bytes())?];
    parts.extend(skill_path(main)?);
    let (leaf, parents) = parts.split_last().ok_or(SKILL_UNAVAILABLE)?;
    let mut dirs = vec![folder.try_clone()?];
    for part in parents {
        dirs.push(skill_dir(
            dirs.last().ok_or(SKILL_UNAVAILABLE)?,
            part,
            false,
        )?);
    }
    let dir = dirs.last().ok_or(SKILL_UNAVAILABLE)?;
    let st = stat_at(dir, leaf)?;
    let identity = check_file(&st, true)?;
    let size = u64::try_from(st.st_size).map_err(|_| SKILL_UNAVAILABLE)?;
    if size == 0 || size > row["bundle"]["bytes"].as_u64().ok_or(SKILL_UNAVAILABLE)? {
        return Err(SKILL_UNAVAILABLE);
    }
    out["bundle"] = row["bundle"].clone();
    out["path"] = json!(format!("/home/ubuntu/projects/.lyra-skills/{id}/{main}"));
    if size > 16384 {
        out["note"] = json!(
            "Read the full Markdown at path; package assets are relative to the skill directory."
        );
    } else {
        let fd = file(unsafe { libc::openat(dir.as_raw_fd(), leaf.as_ptr(), RD) })?;
        check_open(&fd, identity, true)?;
        let mut text = String::new();
        if (&fd).take(size + 1).read_to_string(&mut text)? as u64 != size
            || fd.metadata()?.len() != size
        {
            return Err(SKILL_UNAVAILABLE);
        }
        out["body"] = json!(text);
    }
    let after = stat_at(dir, leaf)?;
    if check_file(&after, true)? != identity || after.st_size != st.st_size {
        return Err(SKILL_UNAVAILABLE);
    }
    for (pair, name) in dirs.windows(2).zip(parents) {
        skill_dir_live(&pair[0], name, &pair[1])?;
    }
    Ok(())
}

impl StateRoot {
    pub(crate) fn skill_read(&self, req: &Value) -> Result<Value> {
        let op = req["operation"].as_str().ok_or(Error::Invalid)?;
        if op == "bundle-root" && skill_keys(req, &["operation"]) {
            let (root, folder) = self.skill_lock()?;
            let dir = skill_dir(&folder, c".lyra-skills", true)?;
            skill_dir_live(&folder, c".lyra-skills", &dir)?;
            skill_dir_live(&root, c"skills", &folder)?;
            self.verify()?;
            return Ok(Value::Null);
        }
        let wanted = match op {
            "catalog" | "snapshot" if skill_keys(req, &["operation", "provider"]) => None,
            "get" if skill_keys(req, &["operation", "provider", "id"]) => Some(
                req["id"]
                    .as_str()
                    .filter(|s| skill_id(s))
                    .ok_or(SKILL_UNAVAILABLE)?,
            ),
            _ => return Err(Error::Invalid),
        };
        let provider = req["provider"]
            .as_str()
            .filter(|s| {
                (1..=48).contains(&s.len())
                    && s.as_bytes()[0].is_ascii_lowercase()
                    && s.bytes().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c)
                    })
            })
            .ok_or(SKILL_UNAVAILABLE)?;
        let (root, folder) = self.skill_lock()?;
        let raw = skill_raw(&folder)?;
        let data = owner_skill_data(raw.as_deref())?;
        let mut rows = Vec::new();
        for (id, row) in data["skills"].as_object().ok_or_else(skill_error)? {
            if wanted.is_some_and(|s| s != id) || row["enabled"] != true {
                continue;
            }
            let providers = row["providers"].as_array().ok_or_else(skill_error)?;
            if !providers.is_empty() && !providers.iter().any(|p| p == provider) {
                continue;
            }
            let mut item = json!({"id":id,"name":row["name"],"description":row["description"]});
            if op != "catalog" {
                if row.get("bundle").is_some() {
                    read_skill_bundle(&folder, row, &mut item).map_err(|_| SKILL_UNAVAILABLE)?;
                } else {
                    item["body"] = row["body"].clone();
                }
            }
            rows.push(item);
        }
        self.verify()?;
        skill_dir_live(&root, c"skills", &folder)?;
        if skill_raw(&folder)? != raw {
            return Err(skill_error());
        }
        if wanted.is_some() {
            return rows.pop().ok_or(SKILL_UNAVAILABLE);
        }
        rows.sort_unstable_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        Ok(json!({"revision":data["revision"],"skills":rows}))
    }
}

#[cfg(test)]
mod typed_skill_owner_tests {
    use super::*;
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn private_dir(p: &Path) {
        fs::create_dir(p).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn zip_stage_seal_refuses_mutated_asset_before_publish() {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let base =
            std::env::temp_dir().join(format!("lyra-typed-skill-zip-{}", crate::hex(&nonce)));
        private_dir(&base);
        let temp = Temp(base.canonicalize().unwrap());
        let source = temp.0.join("source");
        private_dir(&source);
        let state = temp.0.join("state");
        private_dir(&state);
        let owner = StateRoot::open(&state, &source, &temp.0).unwrap();
        let archive = temp.0.join("example.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("SKILL.md", opts).unwrap();
        zip.write_all(b"# Inert").unwrap();
        zip.start_file("assets/data", opts).unwrap();
        zip.write_all(b"old").unwrap();
        zip.finish().unwrap();
        let (stage, input) = owner.create_skill_import(&archive, &source, None).unwrap();
        let result = input.copy().unwrap();
        let data = state
            .join("skills")
            .join(stage.name.to_str().unwrap())
            .join("assets/data");
        fs::write(&data, b"new").unwrap();
        assert!(owner.publish_skill_import(&stage, result).is_err());
        owner.discard_skill_import(&stage).unwrap();
        assert_eq!(
            owner.skill_owner(json!({"operation":"list"})).unwrap().view["revision"],
            0
        );
        assert!(state
            .join("skills/.lyra-skills")
            .read_dir()
            .unwrap()
            .next()
            .is_none());
        assert!(archive.is_file());
    }
    #[test]
    fn exact_tombstone_replacement_never_deleted() {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let base = std::env::temp_dir().join(format!("lyra-typed-skill-{}", crate::hex(&nonce)));
        private_dir(&base);
        let temp = Temp(base.canonicalize().unwrap());
        let source = temp.0.join("source");
        private_dir(&source);
        let state = temp.0.join("state");
        private_dir(&state);
        let owner = StateRoot::open(&state, &source, &temp.0).unwrap();
        owner.skill_owner(json!({"operation":"list"})).unwrap();
        let package = temp.0.join("example");
        private_dir(&package);
        fs::write(package.join("SKILL.md"), b"# Skill").unwrap();
        let (stage, input) = owner.create_skill_import(&package, &temp.0, None).unwrap();
        owner
            .publish_skill_import(&stage, input.copy().unwrap())
            .unwrap();
        let result = owner
            .skill_owner(json!({"operation":"remove","id":"example"}))
            .unwrap();
        assert_eq!(result.view["revision"], 2);
        let cleanup = result.cleanup.unwrap();
        let tomb = state.join("skills").join(cleanup.name.to_str().unwrap());
        let retained = tomb.with_file_name(".retained-test");
        fs::rename(&tomb, &retained).unwrap();
        private_dir(&tomb);
        let sentinel = tomb.join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        assert!(owner.purge_skill_tombstone(&cleanup).is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        assert!(retained.is_dir());
        let list = owner.skill_owner(json!({"operation":"list"})).unwrap();
        assert_eq!(list.view["skills"].as_array().unwrap().len(), 1);
    }
}
