//! Owner-managed named projects. Folder identities and VM-specific disk
//! registrations remain in the existing pinned registry; only this catalog
//! determines normal VM mount grants once activated.
use super::*;
use crate::owner::workspace::Request;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, os::unix::fs::MetadataExt, path::PathBuf};
const CAPABILITIES: &str = "project-capabilities.json";
const FILE: &str = "project-groups.json";
const STOP: Error = Error::Project("Перед изменением доступа остановите все VM");
const REPAIR: Error = Error::Project(
    "Настройки общих папок не синхронизированы; остановите VM и повторите сохранение проектов",
);
#[path="project_groups_live.rs"]
mod live_common;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    key: String,
    mode: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    id: String,
    name: String,
    enabled: bool,
    folders: Vec<Folder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    working: Option<WorkingDir>,
}
impl Group {
    fn empty(&self) -> bool {
        self.folders.is_empty() && self.working.is_none()
    }
    fn add_folder(&mut self, folder: Folder) {
        let first = self.empty();
        self.folders.push(folder);
        if first {
            self.enabled = true;
        }
    }
    fn set_working(&mut self, working: WorkingDir) {
        let first = self.empty();
        self.working = Some(working);
        if first {
            self.enabled = true;
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkingDir {
    key: String,
    relative: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Groups {
    version: u8,
    groups: Vec<Group>,
    #[serde(default)]
    common: Vec<Folder>,
}
fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= 160 && !s.chars().any(|c| c.is_control())
}
fn mode(s: &str) -> bool {
    matches!(s, "read-only" | "read-write")
}
fn valid_id(s: &str) -> bool {
    crate::projects::hex_lower(s, 32, 32)
}
fn valid_relative(s: &str) -> bool {
    s.len() <= 4096
        && !s.starts_with('/')
        && !s.contains('\\')
        && (s.is_empty()
            || s.split('/').all(|c| {
                !c.is_empty() && !c.starts_with('.') && !c.chars().any(|v| v.is_control())
            }))
}
fn identity(path: &Path) -> Result<[u64; 2]> {
    let m = std::fs::symlink_metadata(path)?;
    if !m.is_dir() || path.canonicalize()? != path {
        return Err(Error::Invalid);
    }
    Ok([m.dev(), m.ino()])
}
fn git_root(path: &Path) -> Result<Option<PathBuf>> {
    lyra_runtime_core::discover_owner_git_root(path, identity(path)?)
        .map_err(|_| Error::Project("Не удалось безопасно определить корень Git"))
}
#[derive(Clone)]
struct Working {
    path: PathBuf,
    target: String,
    mount_root: PathBuf,
    mode: String,
    common: bool,
    active: bool,
}
impl Working {
    fn git_view(&self) -> Value {
        let root = match git_root(&self.path) {
            Ok(v) => v,
            Err(_) => {
                return json!({"git":false,"reason":"unavailable","can_init":false,"root":null,"worktree":false})
            }
        };
        let inside = root
            .as_ref()
            .is_some_and(|p| p.starts_with(&self.mount_root));
        let ready = self.active && inside;
        let readonly = self.mode != "read-write";
        let reason = if !self.active {
            "unavailable"
        } else if root.is_none() {
            "no-git"
        } else if !inside {
            "root-outside"
        } else if readonly {
            "read-only"
        } else if self.common || root.as_ref() != Some(&self.mount_root) {
            "alias-unsupported"
        } else {
            "runtime-unavailable"
        };
        // Paseo cannot yet use the stopped-only native worktree operation.
        json!({"git":ready,"root":root,"reason":reason,"worktree":false,"owner_worktree":ready&&!readonly&&!self.common&&root.as_ref()==Some(&self.mount_root)&&lyra_runtime_core::owner_worktree_base_supported(&self.mount_root),"can_init":self.active&&!readonly&&reason=="no-git","repository_writable":ready&&!readonly})
    }
}
impl Groups {
    fn validate(&self) -> Result<()> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut folders = HashSet::new();
        if self.version != 1 || self.groups.len() > 128 {
            return Err(Error::Invalid);
        }
        for g in &self.groups {
            if !valid_id(&g.id)
                || !ids.insert(&g.id)
                || !valid_name(&g.name)
                || !names.insert(g.name.to_lowercase())
                || g.enabled && g.folders.is_empty() && g.working.is_none()
            {
                return Err(Error::Invalid);
            }
            for f in &g.folders {
                if !crate::projects::hex_lower(&f.key, 16, 16)
                    || !folders.insert(&f.key)
                    || !mode(&f.mode)
                {
                    return Err(Error::Invalid);
                }
            }
        }
        for f in &self.common {
            if !crate::projects::hex_lower(&f.key, 16, 16)
                || !folders.insert(&f.key)
                || !mode(&f.mode)
            {
                return Err(Error::Invalid);
            }
        }
        if self.groups.iter().any(|g| {
            g.working
                .as_ref()
                .is_some_and(|w| !folders.contains(&w.key) || !valid_relative(&w.relative))
        }) {
            return Err(Error::Invalid);
        }
        if folders.len() > 128 {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn load(root: &StateRoot) -> Result<Option<Self>> {
        let Some(raw) = root.read(FILE)? else {
            return Ok(None);
        };
        let g: Self =
            serde_json::from_value(crate::strict_json::parse(&raw).map_err(|_| Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
        g.validate()?;
        Ok(Some(g))
    }
    fn save(&self, root: &StateRoot) -> Result<()> {
        self.validate()?;
        root.write(
            FILE,
            &serde_json::to_vec_pretty(self).map_err(|_| Error::Invalid)?,
        )
    }
    fn group(&mut self, id: &str) -> Result<&mut Group> {
        self.groups
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or(Error::Invalid)
    }
    fn mounts(&self) -> Value {
        let row = |f: &Folder, common: bool| {
            let mut v = json!({"key":f.key,"mode":f.mode,"filters":{"gitignore":true,"lyraignore":true,"private":true}});
            if common {
                v["common"] = json!(true);
            }
            v
        };
        json!(self
            .common
            .iter()
            .map(|f| row(f, true))
            .chain(
                self.groups
                    .iter()
                    .filter(|g| g.enabled)
                    .flat_map(|g| g.folders.iter())
                    .map(|f| row(f, false))
            )
            .collect::<Vec<_>>())
    }
    fn all_folders(&self) -> impl Iterator<Item = &Folder> {
        self.common
            .iter()
            .chain(self.groups.iter().flat_map(|p| p.folders.iter()))
    }
    fn promote_common(&mut self, mut folder: Folder) {
        // Joining a folder never lowers a previously approved mode.
        if self
            .all_folders()
            .any(|f| f.key == folder.key && f.mode == "read-write")
        {
            folder.mode = "read-write".into();
        }
        // Every physical folder has one mount and one access mode. Moving it
        // to the common list removes all project associations atomically.
        for g in &mut self.groups {
            g.folders.retain(|f| f.key != folder.key);
            if g.folders.is_empty() && g.working.is_none() {
                g.enabled = false;
            }
        }
        if let Some(f) = self.common.iter_mut().find(|f| f.key == folder.key) {
            *f = folder;
        } else {
            self.common.push(folder);
        }
    }
    fn common_view(&self, index: &crate::projects::Index) -> Value {
        json!(self.common.iter().map(|f|{let p=index.projects.iter().find(|p|p.key==f.key);let parent=p.and_then(|p|self.parent(index,Path::new(&p.root),true));json!({"key":f.key,"mode":f.mode,"root":p.map(|p|p.root.as_str()),"target":p.map(|p|format!("/home/ubuntu/common/{}",p.name)),"available":p.is_some(),"overlapping_parent":parent.map(|(_,root)|root.root.as_str()),"overlapping_parent_mode":parent.map(|(folder,_)|folder.mode.as_str())})}).collect::<Vec<_>>())
    }
    fn mount_for<'a>(&'a self, key: &str) -> Option<(&'a Folder, bool, bool)> {
        if let Some(f) = self.common.iter().find(|f| f.key == key) {
            return Some((f, true, true));
        }
        self.groups.iter().find_map(|g| {
            g.folders
                .iter()
                .find(|f| f.key == key)
                .map(|f| (f, false, g.enabled))
        })
    }
    fn parent<'a>(
        &'a self,
        index: &'a crate::projects::Index,
        path: &Path,
        strict: bool,
    ) -> Option<(&'a Folder, &'a crate::projects::Project)> {
        self.all_folders()
            .filter_map(|f| {
                index
                    .projects
                    .iter()
                    .find(|p| p.key == f.key)
                    .map(|p| (f, p))
            })
            .filter(|(_, p)| path.starts_with(&p.root) && (!strict || path != Path::new(&p.root)))
            .max_by_key(|(_, p)| p.root.len())
    }
    fn child<'a>(
        &'a self,
        index: &'a crate::projects::Index,
        path: &Path,
    ) -> Option<&'a crate::projects::Project> {
        self.all_folders()
            .filter_map(|f| index.projects.iter().find(|p| p.key == f.key))
            .find(|p| Path::new(&p.root) != path && Path::new(&p.root).starts_with(path))
    }
    fn working(&self, index: &crate::projects::Index, g: &Group) -> Option<Working> {
        let (key, relative) = if let Some(w) = &g.working {
            (w.key.as_str(), w.relative.as_str())
        } else {
            (g.folders.first()?.key.as_str(), "")
        };
        if !valid_relative(relative) {
            return None;
        }
        let (f, common, mounted) = self.mount_for(key)?;
        let p = index.projects.iter().find(|p| p.key == key)?;
        let mount_root = PathBuf::from(&p.root);
        let path = if relative.is_empty() {
            mount_root.clone()
        } else {
            mount_root.join(relative)
        };
        if identity(&path).is_err() {
            return None;
        }
        let base = if common {
            format!("/home/ubuntu/common/{}", p.name)
        } else {
            p.target.clone()
        };
        let target = if relative.is_empty() {
            base
        } else {
            format!("{base}/{relative}")
        };
        Some(Working {
            path,
            target,
            mount_root,
            mode: f.mode.clone(),
            common,
            active: g.enabled && mounted,
        })
    }
    fn alias(
        &self,
        index: &crate::projects::Index,
        path: &Path,
        strict: bool,
    ) -> Result<WorkingDir> {
        let (folder, parent) = self
            .parent(index, path, strict)
            .ok_or(Error::Project("Сначала подключите родительскую папку"))?;
        let relative = path
            .strip_prefix(&parent.root)
            .map_err(|_| Error::Invalid)?
            .to_str()
            .ok_or(Error::Invalid)?;
        if !valid_relative(relative) || identity(path).is_err() {
            return Err(Error::Invalid);
        }
        Ok(WorkingDir {
            key: folder.key.clone(),
            relative: relative.into(),
        })
    }
    fn clear_stale_aliases(&mut self) {
        let keys: HashSet<_> = self.all_folders().map(|f| f.key.clone()).collect();
        for g in &mut self.groups {
            if g.working.as_ref().is_some_and(|w| !keys.contains(&w.key)) {
                g.working = None;
            }
            if g.working.is_none() && g.folders.is_empty() {
                g.enabled = false;
            }
        }
    }
    fn view(&self, index: &crate::projects::Index) -> Value {
        json!(self.groups.iter().map(|g|{
            let working=self.working(index,g);let git=working.as_ref().map(Working::git_view).unwrap_or_else(||json!({"git":false,"reason":"unavailable","can_init":false,"root":null,"worktree":false}));
            json!({"id":g.id,"name":g.name,"enabled":g.enabled,"working_dir":working.as_ref().map(|w|json!({"root":w.path,"target":w.target,"mode":w.mode,"available":w.active,"alias":g.working.is_some()})),"git_state":git,
              "folders":g.folders.iter().enumerate().map(|(i,f)|{let p=index.projects.iter().find(|p|p.key==f.key);let parent=p.and_then(|p|self.parent(index,Path::new(&p.root),true));json!({"key":f.key,"mode":f.mode,"main":g.working.is_none()&&i==0,"root":p.map(|p|p.root.as_str()),"target":p.map(|p|p.target.as_str()),"available":p.is_some(),"overlapping_parent":parent.map(|(_,root)|root.root.as_str()),"overlapping_parent_mode":parent.map(|(folder,_)|folder.mode.as_str())})}).collect::<Vec<_>>()})
        }).collect::<Vec<_>>())
    }
}
impl LocalOwner {
    // Legacy native folder records are migrated conservatively: retain a
    // grant only when present in every VM; never upgrade the weakest mode.
    fn derive_groups(&self) -> Result<Groups> {
        let pool = self.runtime.pool.pool();
        let cat = pool.catalog();
        let rows = cat["vms"].as_array().ok_or(Error::Invalid)?;
        let mut groups = Vec::new();
        let mut names = HashSet::new();
        for p in &self.runtime.index.projects {
            let mut enabled = p.shared
                && !rows.is_empty()
                && cat["errors"].as_array().is_some_and(|e| e.is_empty());
            let mut writable = true;
            for row in rows {
                let r = pool.record(row["name"].as_str().ok_or(Error::Invalid)?)?;
                match r.shares.iter().find(|s| s.key == p.key) {
                    Some(s) => {
                        writable &= s.mode == "read-write";
                        enabled &= s.public()["filters"]["private"] == true
                    }
                    None => {
                        enabled = false;
                        writable = false;
                    }
                }
            }
            let mut name = p.name.clone();
            if !valid_name(&name) {
                name = format!("Проект {}", p.key)
            };
            if !names.insert(name.to_lowercase()) {
                name = format!("Проект {}", p.key);
                names.insert(name.to_lowercase());
            }
            groups.push(Group {
                id: format!("{}{}", p.key, p.key),
                name,
                enabled,
                working: None,
                folders: vec![Folder {
                    key: p.key.clone(),
                    mode: if writable && enabled {
                        "read-write"
                    } else {
                        "read-only"
                    }
                    .into(),
                }],
            });
        }
        let g = Groups {
            version: 1,
            groups,
            common: vec![],
        };
        g.validate()?;
        Ok(g)
    }
    pub(super) fn project_group_view(&mut self, value: &mut Value) -> Result<()> {
        let saved = Groups::load(&self.runtime.root)?;
        value["project_groups_active"] = json!(saved.is_some());
        let g = match saved {
            Some(g) => g,
            None => self.derive_groups()?,
        };
        let pool = self.runtime.pool.pool();
        let cat = pool.catalog();
        let desired = g.mounts();
        let keys: HashSet<_> = desired
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["key"].as_str().unwrap())
            .collect();
        let correct = cat["errors"].as_array().is_some_and(|e| e.is_empty())
            && cat["vms"].as_array().is_some_and(|rows| {
                rows.iter().all(|v| {
                    v["name"]
                        .as_str()
                        .and_then(|n| pool.record(n).ok())
                        .is_some_and(|r| {
                            json!(r.shares.iter().map(|s| s.public()).collect::<Vec<_>>())
                                == desired
                        })
                })
            })
            && self
                .runtime
                .index
                .projects
                .iter()
                .all(|p| p.shared == keys.contains(p.key.as_str()))
            && keys
                .iter()
                .all(|k| self.runtime.index.projects.iter().any(|p| p.key == *k));
        value["project_groups_synced"] = json!(correct);
        let active: Vec<_> = self
            .runtime
            .index
            .projects
            .iter()
            .filter(|p| keys.contains(p.key.as_str()))
            .collect();
        value["project_groups_overlap"] = json!(active.iter().any(|a| active
            .iter()
            .any(|b| a.key != b.key && Path::new(&b.root).starts_with(&a.root))));
        value["project_groups"] = g.view(&self.runtime.index);
        value["common_folders"] = g.common_view(&self.runtime.index);
        // Presentation readiness is a fresh owner observation, not an authorization.
        // The transaction still repeats every check on the actual requested path.
        let rows=value["qemu"]["vms"].as_array().ok_or(Error::Invalid)?;
        let live_names=rows.iter().filter(|v|v["state"]!="Stopped").filter_map(|v|v["name"].as_str().map(str::to_owned)).collect::<Vec<_>>();
        let has_live=rows.iter().any(|v|v["state"]!="Stopped");
        let reason=if !has_live {"stopped"}
            else if value["project_groups_active"]!=true||!correct||value["project_groups_overlap"]==true||!value["qemu"]["errors"].as_array().is_some_and(|e|e.is_empty()) {"policy"}
            else if live_names.is_empty()||rows.iter().any(|v|v["name"].as_str().is_none()) {"unavailable"}
            else {
                let mut reason="ready";
                for name in &live_names {
                    match self.runtime.root.marker_read(name,"mount-service") {
                        Ok(marker) if self.runtime.relay.supports_live_files && marker.as_deref()==Some(self.runtime.relay.version.as_bytes())=>{},
                        Ok(_)=>{reason="guest-update";break;},
                        Err(_)=>{reason="unavailable";break;},
                    }
                    if let Err(e)=self.runtime.pool.live_common_available(name) {
                        reason=if e.message()=="Горячие папки требуют актуального гостевого сервиса и перезапуска VM" {"guest-update"} else {"unavailable"};break;
                    }
                }
                if reason=="ready" && rows.iter().any(|v|v["name"].as_str().is_none_or(|name|self.check_vm(name).is_err()||self.group_check_start(name).is_err())){reason="unavailable";}
                reason
            };
        value["live_common_folders"]=json!({"ready":reason=="ready","reason":reason});
        for row in value["common_folders"].as_array_mut().ok_or(Error::Invalid)? {
            let key=row["key"].as_str().ok_or(Error::Invalid)?;
            row["live_removable"]=json!(reason=="ready"&&row["available"]==true&&!g.groups.iter().any(|p|p.working.as_ref().is_some_and(|w|w.key==key)));
        }
        if value["project_groups_active"] == true {
            let rows=value["project_groups"].as_array().unwrap().iter().filter_map(|p|{let cwd=p["working_dir"]["target"].as_str()?;Some(json!({"id":p["id"],"name":p["name"],"cwd":cwd,"active":p["working_dir"]["available"],"git":p["git_state"]["git"],"worktree":p["git_state"]["worktree"],"reason":p["git_state"]["reason"]}))}).collect::<Vec<_>>();
            let raw = serde_json::to_vec(&json!({"version":1,"projects":rows}))
                .map_err(|_| Error::Invalid)?;
            if self.runtime.root.read(CAPABILITIES)?.as_deref() != Some(&raw) {
                self.runtime.root.write(CAPABILITIES, &raw)?;
            }
        }
        Ok(())
    }
    fn all_stopped(&mut self) -> Result<Vec<String>> {
        let snap = self.runtime.catalog_snapshot()?.qemu;
        if !snap["errors"].as_array().is_some_and(|e| e.is_empty()) {
            return Err(REPAIR);
        }
        let mut names = vec![];
        for v in snap["vms"].as_array().ok_or(Error::Invalid)? {
            if v["state"] != "Stopped" {
                return Err(STOP);
            }
            let n = v["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(n)?;
            names.push(n.to_owned());
        }
        Ok(names)
    }
    fn group_sync(&mut self, g: &Groups, names: &[String], permit: &OwnerPermit) -> Result<()> {
        let mounts = g.mounts();
        let desired: HashSet<_> = mounts
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["key"].as_str().unwrap())
            .collect();
        let index = self.runtime.index.projects.clone();
        if desired.iter().any(|k| !index.iter().any(|p| p.key == *k)) {
            return Err(REPAIR);
        }
        // Preflight revocations before any state writes. Worktrees are never deleted here.
        for p in &index {
            if p.shared && !desired.contains(p.key.as_str()) {
                crate::owner::clean_trees::check_project_release(&self.runtime.root, &p.key)?;
            }
        }
        // Save desired policy before applying any VM changes. If interrupted,
        // startup checks fail closed rather than using a partially applied grant.
        g.save(&self.runtime.root)?;
        self.proxy_request = None;
        for p in &index {
            if !p.shared && desired.contains(p.key.as_str()) {
                self.runtime.group_request(
                    Request::Share {
                        key: p.key.clone(),
                        shared: true,
                    },
                    permit,
                )?;
            }
        }
        for name in names {
            let current = self
                .runtime
                .pool
                .pool()
                .record(name)?
                .shares
                .iter()
                .map(|s| s.public())
                .collect::<Vec<_>>();
            if json!(current) != mounts {
                self.runtime.group_request(
                    Request::Shares {
                        name: name.clone(),
                        projects: mounts.clone(),
                    },
                    permit,
                )?;
            }
        }
        for p in &index {
            if p.shared && !desired.contains(p.key.as_str()) {
                self.runtime.group_request(
                    Request::Share {
                        key: p.key.clone(),
                        shared: false,
                    },
                    permit,
                )?;
            }
        }
        Ok(())
    }
    pub(super) fn group_active(&self) -> Result<bool> {
        Ok(Groups::load(&self.runtime.root)?.is_some())
    }
    pub(super) fn group_create_vm(&self, data: &mut Value) -> Result<()> {
        if let Some(g) = Groups::load(&self.runtime.root)? {
            let mounts = g.mounts();
            if data.get("projects").is_some_and(|v| v != &mounts) {
                return Err(Error::Project("Доступ к папкам задаётся только в Проектах"));
            }
            data["projects"] = mounts;
        }
        Ok(())
    }
    pub(super) fn group_check_start(&self, name: &str) -> Result<()> {
        if let Some(g) = Groups::load(&self.runtime.root)? {
            let wanted = g.mounts();
            let active: Vec<_> = self
                .runtime
                .index
                .projects
                .iter()
                .filter(|p| wanted.as_array().unwrap().iter().any(|m| m["key"] == p.key))
                .collect();
            if active.iter().any(|a| {
                active
                    .iter()
                    .any(|b| a.key != b.key && Path::new(&b.root).starts_with(&a.root))
            }) {
                return Err(Error::Project(
                    "Устраните пересекающиеся маунты в разделе Проекты",
                ));
            }
            let r = self.runtime.pool.pool().record(name)?;
            let actual = json!(r.shares.iter().map(|s| s.public()).collect::<Vec<_>>());
            if wanted
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["common"] == true)
                && self
                    .runtime
                    .root
                    .marker_read(name, "mount-service")?
                    .as_deref()
                    != Some(self.runtime.relay.version.as_bytes())
            {
                return Err(Error::Project(
                    "Обновите гостевую службу для монтирования общих папок",
                ));
            }
            if actual != wanted
                || self.runtime.index.projects.iter().any(|p|p.shared&&!wanted.as_array().unwrap().iter().any(|m|m["key"]==p.key))
                || wanted.as_array().unwrap().iter().any(|m| {
                    !self
                        .runtime
                        .index
                        .projects
                        .iter()
                        .any(|p| m["key"] == p.key && p.shared)
                })
            {
                return Err(REPAIR);
            }
        }
        Ok(())
    }
    fn selected_folder(&self, raw: &str) -> Result<PathBuf> {
        let raw = raw.trim_end_matches('/');
        if raw.is_empty() {
            return Err(Error::Invalid);
        }
        let path = crate::projects::expand_home(raw, &self.runtime.home)?;
        crate::owner::clean_catalog::selected(
            &path,
            &self.runtime.home,
            &self.runtime.protected,
            &self.runtime.root,
        )?;
        for trust in [
            &self.skills_trust,
            &self.mcp_trust,
            &self.dispatch_trust,
            &self.shell_proposal_trust,
            &self.mcp_endpoints,
        ]
        .into_iter()
        .flatten()
        {
            if crate::state::overlap(&path, trust)? {
                return Err(Error::Invalid);
            }
        }
        Ok(path)
    }
    pub(super) fn group_operation(&mut self, data: Value, permit: OwnerPermit) -> Result<Value> {
        self.runtime.verify_pinned_projects()?;
        let op = data["operation"].as_str().ok_or(Error::Invalid)?;
        let shape = |keys: &[&str]| {
            data.as_object()
                .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
                && data["name"] == ""
        };
        let get = |key: &str| data[key].as_str().ok_or(Error::Invalid);
        let saved = Groups::load(&self.runtime.root)?;
        let metadata_only =
            saved.is_some() && matches!(op, "project-group-create" | "project-group-rename");
        let live_candidate=saved.is_some()&&matches!(op,"project-common-add"|"project-common-remove");
        let mut g = match saved {
            Some(g) => g,
            None => self.derive_groups()?,
        };
        // A user click may open only an already registered, pinned host
        // directory. No caller-supplied path, executable, arguments or shell.
        if op == "project-folder-open" {
            if !cfg!(target_os = "macos") || !shape(&["operation", "name", "key"]) {
                return Err(Error::Invalid);
            }
            let key = get("key")?;
            if !g.all_folders().any(|folder| folder.key == key) {
                return Err(Error::Invalid);
            }
            let registered = self.runtime.index.projects.iter()
                .find(|project| project.key == key).ok_or(Error::Invalid)?;
            let path = self.selected_folder(&registered.root)?;
            if path != Path::new(&registered.root) || !path.is_dir() {
                return Err(Error::Invalid);
            }
            self.runtime.verify_pinned_projects()?;
            let status = std::process::Command::new("/usr/bin/open")
                .arg("-a").arg("Finder").arg(&path)
                .env_clear().env("PATH", "/usr/bin:/bin")
                .env("HOME", &self.runtime.home)
                .status()?;
            if !status.success() {
                return Err(Error::Project("Не удалось открыть папку на компьютере"));
            }
            return Ok(json!({"state":"opened"}));
        }
        if op == "project-folder-inspect" && shape(&["operation", "name", "path"]) {
            let path = self.selected_folder(get("path")?)?;
            let root = git_root(&path)?;
            let overlap = g
                .parent(&self.runtime.index, &path, true)
                .map(|(f, p)| json!({"kind":"parent","root":p.root,"key":p.key,"mode":f.mode}))
                .or_else(|| {
                    g.child(&self.runtime.index, &path)
                        .map(|p| json!({"kind":"child","root":p.root,"key":p.key}))
                });
            let registered=self.runtime.index.projects.iter().any(|p|Path::new(&p.root)==path);
            let git_root_registered=root.as_ref().is_some_and(|r|self.runtime.index.projects.iter().any(|p|Path::new(&p.root)==r));
            let git_root_overlap=root.as_ref().is_some_and(|r|g.parent(&self.runtime.index,r,true).is_some()||g.child(&self.runtime.index,r).is_some());
            return Ok(json!({"path":path,"git_root":root,"overlap":overlap,"registered":registered,"git_root_registered":git_root_registered,"git_root_overlap":git_root_overlap}));
        }
        if op == "project-git-init" && shape(&["operation", "name", "id"]) {
            let group = g
                .groups
                .iter()
                .find(|p| p.id == get("id").unwrap_or(""))
                .ok_or(Error::Invalid)?;
            let w = g
                .working(&self.runtime.index, group)
                .ok_or(Error::Invalid)?;
            if w.git_view()["can_init"] != true {
                return Err(Error::Project(
                    "Git уже существует или рабочая папка не разрешена для записи",
                ));
            }
            lyra_runtime_core::initialize_owner_git(&w.path, identity(&w.path)?).map_err(|_| {
                Error::Project(
                    "Git не инициализирован: конфликт вложенного репозитория или недоступная папка",
                )
            })?;
            return self.catalog(true);
        }
        if live_candidate {
            let snap=self.runtime.catalog_snapshot()?.qemu;
            if snap["vms"].as_array().is_some_and(|rows|rows.iter().any(|row|row["state"]!="Stopped")){
                return self.live_common_operation(g,data,permit,snap);
            }
        }
        let before: HashSet<String> = g.all_folders().map(|f| f.key.clone()).collect();
        let names = if metadata_only {
            vec![]
        } else {
            self.all_stopped()?
        };
        match op {
            "project-groups-init" | "project-groups-sync" if shape(&["operation", "name"]) => {}
            "project-group-create" if shape(&["operation", "name", "title"]) => {
                let title = get("title")?.trim();
                if !valid_name(title) {
                    return Err(Error::Invalid);
                }
                g.groups.push(Group {
                    id: crate::toolchain_registry::nonce()?,
                    name: title.into(),
                    enabled: false,
                    working: None,
                    folders: vec![],
                });
            }
            "project-group-rename" if shape(&["operation", "name", "id", "title"]) => {
                let title = get("title")?.trim();
                if !valid_name(title) {
                    return Err(Error::Invalid);
                }
                g.group(get("id")?)?.name = title.into();
            }
            "project-group-toggle" if shape(&["operation", "name", "id", "enabled"]) => {
                let p = g.group(get("id")?)?;
                let enabled = data["enabled"].as_bool().ok_or(Error::Invalid)?;
                if enabled && p.folders.is_empty() && p.working.is_none() {
                    return Err(Error::Project("Сначала добавьте основную папку"));
                }
                p.enabled = enabled;
            }
            "project-working-dir" if shape(&["operation", "name", "id", "path"]) => {
                let path = self.selected_folder(get("path")?)?;
                let alias = g.alias(&self.runtime.index, &path, false)?;
                g.group(get("id")?)?.set_working(alias);
            }
            "project-folder-as-working" if shape(&["operation", "name", "id", "key"]) => {
                let key = get("key")?;
                let p = self
                    .runtime
                    .index
                    .projects
                    .iter()
                    .find(|p| p.key == key)
                    .ok_or(Error::Invalid)?;
                let alias = g.alias(&self.runtime.index, Path::new(&p.root), true)?;
                let group = g.group(get("id")?)?;
                if !group.folders.iter().any(|f| f.key == key) {
                    return Err(Error::Invalid);
                }
                group.folders.retain(|f| f.key != key);
                group.working = Some(alias);
            }
            "project-working-clear" if shape(&["operation", "name", "id"]) => {
                let group = g.group(get("id")?)?;
                group.working = None;
                if group.folders.is_empty() {
                    group.enabled = false;
                }
            }
            "project-group-remove" if shape(&["operation", "name", "id"]) => {
                let id = get("id")?;
                g.group(id)?;
                g.groups.retain(|p| p.id != id);
            }
            "project-folder-add" | "project-common-add" => {
                let direct = op == "project-common-add";
                let required = if direct {
                    vec!["operation", "name", "path", "mode"]
                } else {
                    vec!["operation", "name", "id", "path", "mode"]
                };
                if data["name"] != ""
                    || !data.as_object().is_some_and(|o| {
                        required.iter().all(|k| o.contains_key(*k))
                            && o.keys().all(|k| {
                                required.contains(&k.as_str())
                                    || matches!(k.as_str(), "allow_partial_git" | "working_path")
                            })
                    })
                {
                    return Err(Error::Invalid);
                }
                if data
                    .get("allow_partial_git")
                    .is_some_and(|v| !v.is_boolean())
                    || direct && data.get("working_path").is_some()
                {
                    return Err(Error::Invalid);
                }
                let id = if direct {
                    None
                } else {
                    let id = get("id")?;
                    g.group(id)?;
                    Some(id)
                };
                let mode_value = get("mode")?;
                if !mode(mode_value) {
                    return Err(Error::Invalid);
                }

                let path = self.selected_folder(get("path")?)?;
                if g.parent(&self.runtime.index, &path, true).is_some() {
                    return Err(Error::Project("Эта подпапка уже доступна через родительскую папку. Выберите её рабочим каталогом проекта"));
                }
                if g.child(&self.runtime.index, &path).is_some() {
                    return Err(Error::Project(
                        "Внутри этой папки уже подключён каталог; сначала уберите пересечение",
                    ));
                }
                let root = git_root(&path)?;
                if root.as_ref().is_some_and(|r| r != &path) && data["allow_partial_git"] != true {
                    return Err(Error::Project("Выберите весь Git-репозиторий или явно подтвердите добавление только этой папки без Git"));
                }
                let work = if let Some(raw) = data.get("working_path") {
                    let p = self.selected_folder(raw.as_str().ok_or(Error::Invalid)?)?;
                    if !p.starts_with(&path) {
                        return Err(Error::Invalid);
                    }
                    Some(p)
                } else {
                    None
                };
                let key = if let Some(p) = self
                    .runtime
                    .index
                    .projects
                    .iter()
                    .find(|p| Path::new(&p.root) == path)
                {
                    p.key.clone()
                } else {
                    let Reply::Json(v) = self.runtime.group_request(
                        Request::Add(path.to_str().ok_or(Error::Invalid)?.into()),
                        &permit,
                    )?
                    else {
                        return Err(Error::Invalid);
                    };
                    v["key"].as_str().ok_or(Error::Invalid)?.to_owned()
                };
                let duplicate = g.all_folders().any(|f| f.key == key);
                if !duplicate && g.all_folders().count() >= 128 {
                    return Err(Error::Invalid);
                }
                let folder = Folder {
                    key,
                    mode: mode_value.into(),
                };
                if direct || duplicate {
                    g.promote_common(folder);
                } else {
                    let id = id.ok_or(Error::Invalid)?;
                    g.group(id)?.add_folder(folder);
                    if let Some(path) = work {
                        let alias = g.alias(&self.runtime.index, &path, false)?;
                        g.group(id)?.working = Some(alias);
                    }
                }
            }
            "project-common-mode" | "project-common-remove" => {
                let is_mode = op == "project-common-mode";
                if !(if is_mode {
                    shape(&["operation", "name", "key", "mode"])
                } else {
                    shape(&["operation", "name", "key"])
                }) {
                    return Err(Error::Invalid);
                }
                let key = get("key")?;
                if is_mode
                    && self
                        .runtime
                        .index
                        .projects
                        .iter()
                        .find(|p| p.key == key)
                        .is_some_and(|p| {
                            g.parent(&self.runtime.index, Path::new(&p.root), true)
                                .is_some()
                        })
                {
                    return Err(Error::Project(
                        "Доступ подпапки наследуется от родительской папки",
                    ));
                }
                let i = g
                    .common
                    .iter()
                    .position(|f| f.key == key)
                    .ok_or(Error::Invalid)?;
                if is_mode {
                    let m = get("mode")?;
                    if !mode(m) {
                        return Err(Error::Invalid);
                    }
                    g.common[i].mode = m.into();
                } else {
                    g.common.remove(i);
                }
            }

            "project-folder-mode" | "project-folder-main" | "project-folder-remove" => {
                let is_mode = op == "project-folder-mode";
                if !(if is_mode {
                    shape(&["operation", "name", "id", "key", "mode"])
                } else {
                    shape(&["operation", "name", "id", "key"])
                }) {
                    return Err(Error::Invalid);
                }
                let key = get("key")?;
                if op != "project-folder-remove"
                    && self
                        .runtime
                        .index
                        .projects
                        .iter()
                        .find(|p| p.key == key)
                        .is_some_and(|p| {
                            g.parent(&self.runtime.index, Path::new(&p.root), true)
                                .is_some()
                        })
                {
                    return Err(Error::Project("Подпапка наследует права родителя; её можно сделать основной без отдельного маунта"));
                }
                let p = g.group(get("id")?)?;
                let i = p
                    .folders
                    .iter()
                    .position(|f| f.key == key)
                    .ok_or(Error::Invalid)?;
                match op {
                    "project-folder-mode" => {
                        let m = get("mode")?;
                        if !mode(m) {
                            return Err(Error::Invalid);
                        }
                        p.folders[i].mode = m.into();
                    }
                    "project-folder-main" => {
                        let f = p.folders.remove(i);
                        p.folders.insert(0, f);
                        p.working = None;
                    }
                    _ => {
                        p.folders.remove(i);
                        if p.folders.is_empty() && p.working.is_none() {
                            p.enabled = false;
                        }
                    }
                }
            }
            _ => return Err(Error::Invalid),
        }
        g.clear_stale_aliases();
        g.validate()?;
        if metadata_only {
            g.save(&self.runtime.root)?;
            return self.catalog(true);
        }
        let after: HashSet<String> = g.all_folders().map(|f| f.key.clone()).collect();
        let removed: Vec<_> = self
            .runtime
            .index
            .projects
            .iter()
            .filter(|p| before.contains(&p.key) && !after.contains(&p.key))
            .cloned()
            .collect();
        for p in &removed {
            self.access.before_remove(&self.runtime.root, p)?;
            crate::owner::clean_trees::check_project_release(&self.runtime.root, &p.key)?;
        }
        self.group_sync(&g, &names, &permit)?;
        for p in removed {
            self.runtime
                .group_request(Request::Remove(p.key), &permit)?;
        }
        self.commands = Default::default();
        self.build_plans = Default::default();
        self.access_plan = None;
        self.shell_proposals
            .retain_projects(&self.runtime.index.projects);
        self.catalog(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Groups {
        Groups {
            version: 1,
            common: vec![],
            groups: vec![Group {
                id: "a".repeat(32),
                name: "Alpha".into(),
                enabled: true,
                working: None,
                folders: vec![Folder {
                    key: "b".repeat(16),
                    mode: "read-only".into(),
                }],
            }],
        }
    }
    #[test]
    fn one_global_policy_rejects_duplicate_and_unbacked_projects() {
        let mut g = fixture();
        assert!(g.validate().is_ok());
        assert_eq!(g.mounts()[0]["mode"], "read-only");
        g.groups[0].enabled = false;
        assert_eq!(g.mounts(), json!([]));
        g.groups[0].folders.clear();
        g.groups[0].enabled = true;
        assert!(g.validate().is_err());
        let mut g = fixture();
        let mut other = g.groups[0].clone();
        other.id = "c".repeat(32);
        other.name = "Beta".into();
        g.groups.push(other);
        assert!(g.validate().is_err());
        let mut g = fixture();
        g.groups[0].folders[0].mode = "wildcard".into();
        assert!(g.validate().is_err());
    }
    #[test]
    fn first_folder_enables_project_but_later_additions_preserve_explicit_disable() {
        let mut g = fixture();
        let p = &mut g.groups[0];
        p.folders.clear();
        p.enabled = false;
        p.add_folder(Folder { key: "b".repeat(16), mode: "read-only".into() });
        assert!(p.enabled);
        p.enabled = false;
        p.add_folder(Folder { key: "c".repeat(16), mode: "read-write".into() });
        assert!(!p.enabled);
        p.set_working(WorkingDir { key: "b".repeat(16), relative: "child".into() });
        assert!(!p.enabled);
        p.folders.clear();
        p.working = None;
        p.set_working(WorkingDir { key: "b".repeat(16), relative: "child".into() });
        assert!(p.enabled);
    }
    #[test]
    fn duplicate_promotion_is_independent_and_unique() {
        let mut g = fixture();
        let key = g.groups[0].folders[0].key.clone();
        g.promote_common(Folder {
            key: key.clone(),
            mode: "read-only".into(),
        });
        assert!(g.validate().is_ok());
        assert!(g.groups[0].folders.is_empty());
        assert!(!g.groups[0].enabled);
        assert_eq!(g.mounts().as_array().unwrap().len(), 1);
        g.promote_common(Folder {
            key,
            mode: "read-write".into(),
        });
        assert_eq!(g.common.len(), 1);
        assert_eq!(g.mounts()[0]["mode"], "read-write");
        let same = g.common[0].key.clone();
        g.promote_common(Folder {
            key: same,
            mode: "read-only".into(),
        });
        assert_eq!(g.mounts()[0]["mode"], "read-write");
        let mut original = fixture();
        original.groups[0].folders[0].mode = "read-write".into();
        let key = original.groups[0].folders[0].key.clone();
        original.promote_common(Folder {
            key,
            mode: "read-only".into(),
        });
        assert_eq!(original.mounts()[0]["mode"], "read-write");
    }
}
