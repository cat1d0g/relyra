//! Narrow authenticated common-folder live transaction. Only a standalone
//! common folder with a fresh wire key may be added, or an exact existing
//! common folder removed. All other project mutations remain stopped-only.
use super::*;
use crate::owner::vm_pool::LiveCommonPrepared;

impl LocalOwner {
    pub(super) fn live_common_operation(&mut self,mut g:Groups,data:Value,permit:OwnerPermit,snapshot:Value)->Result<Value>{
        if !snapshot["errors"].as_array().is_some_and(|rows|rows.is_empty()){return Err(REPAIR);}
        self.runtime.verify_pinned_projects()?;
        let old_mounts=g.mounts();
        // Preflight every registered VM and the all-VM policy before
        // preparing any effect. Never silently omit a failed VM.
        let mut names=vec![];let mut live=vec![];
        for row in snapshot["vms"].as_array().ok_or(Error::Invalid)? {
            let name=row["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;self.group_check_start(name)?;
            if json!(self.runtime.pool.pool().record(name)?.shares.iter().map(|s|s.public()).collect::<Vec<_>>())!=old_mounts{return Err(REPAIR);}
            if row["state"]!="Stopped" {self.runtime.pool.live_common_available(name)?;live.push(name.to_owned());}
            names.push(name.to_owned());
        }
        if live.is_empty(){return Err(STOP);}
        let op=data["operation"].as_str().ok_or(Error::Invalid)?;
        let removed=op=="project-common-remove";
        if data["name"]!="" {return Err(Error::Invalid);}
        let key=if removed {
            if !data.as_object().is_some_and(|o|o.len()==3 && ["operation","name","key"].iter().all(|k|o.contains_key(*k))){return Err(Error::Invalid);}
            let key=data["key"].as_str().ok_or(Error::Invalid)?;
            if !g.common.iter().any(|f|f.key==key)||g.groups.iter().any(|p|p.working.as_ref().is_some_and(|w|w.key==key)){return Err(STOP);}
            let p=self.runtime.index.projects.iter().find(|p|p.key==key&&p.shared).cloned().ok_or(REPAIR)?;
            self.access.before_remove(&self.runtime.root,&p)?;
            crate::owner::clean_trees::check_project_release(&self.runtime.root,key)?;
            g.common.retain(|f|f.key!=key);key.to_owned()
        }else{
            if op!="project-common-add"||!data.as_object().is_some_and(|o|["operation","name","path","mode"].iter().all(|k|o.contains_key(*k))&&o.keys().all(|k|matches!(k.as_str(),"operation"|"name"|"path"|"mode"|"allow_partial_git")))||data.get("allow_partial_git").is_some_and(|v|!v.is_boolean()){return Err(Error::Invalid);}
            let path=self.selected_folder(data["path"].as_str().ok_or(Error::Invalid)?)?;
            let access=data["mode"].as_str().filter(|v|mode(v)).ok_or(Error::Invalid)?;
            if g.all_folders().count()>=128||g.parent(&self.runtime.index,&path,true).is_some()||g.child(&self.runtime.index,&path).is_some()||self.runtime.index.projects.iter().any(|p|Path::new(&p.root)==path){return Err(Error::Project("Горячее добавление разрешено только для новой отдельной общей папки"));}
            if git_root(&path)?.as_ref().is_some_and(|r|r!=&path)&&data["allow_partial_git"]!=true{return Err(Error::Project("Выберите весь Git-репозиторий или явно подтвердите добавление только этой папки без Git"));}
            // Register this newly approved path without access; it cannot
            // be mounted until the exact project session marks it shared.
            let Reply::Json(v)=self.runtime.group_request(Request::Add(path.to_str().ok_or(Error::Invalid)?.into()),&permit)?else{return Err(Error::Invalid);};
            let key=v["key"].as_str().ok_or(Error::Invalid)?.to_owned();
            g.common.push(Folder{key:key.clone(),mode:access.into()});
            if let Err(e)=g.validate().and_then(|_|self.runtime.group_request(Request::Share{key:key.clone(),shared:true},&permit).map(|_|())){
                let _=self.runtime.group_request(Request::Remove(key),&permit);return Err(e);
            }
            key
        };
        g.validate()?;
        let desired=g.mounts();
        // Both add and remove must produce exactly one common-row delta in
        // every live file catalog. No project conversion or mode change.
        let prepared=live.iter().map(|name|self.runtime.prepare_live_common(name,&desired,&key,removed)).collect::<Result<Vec<LiveCommonPrepared>>>();
        let prepared=match prepared {
            Ok(p)=>p,
            Err(e)=>{
                // No live resource was changed by preflight. Roll back only
                // this fresh registry row, never unrelated state or grants.
                if !removed {
                    self.runtime.group_request(Request::Share{key:key.clone(),shared:false},&permit)?;
                    self.runtime.group_request(Request::Remove(key),&permit)?;
                }
                return Err(e);
            }
        };
        // The owner lane serializes operations; invalidate retained command
        // tickets and guest proposal bindings first, before revoking a key.
        self.commands=Default::default();self.build_plans=Default::default();self.access_plan=None;
        self.proxy_request=None;self.ssh_changes.clear();self.shell_proposals=Default::default();
        let result=(||->Result<Value>{
            self.runtime.pool.invalidate_common_proposals(&prepared)?;
            if removed {
                for p in &prepared {self.runtime.pool.apply_live_common_files(p)?;}
                // No further host shell approval can use the removed root,
                // even if the durable multi-VM save is interrupted later.
                self.runtime.group_request(Request::Share{key:key.clone(),shared:false},&permit)?;
            }
            // Persist desired group policy first. Mismatched VM records and
            // global grants block subsequent startup after a partial effect.
            g.save(&self.runtime.root)?;
            for name in &names {
                if let Some(p)=prepared.iter().find(|p|p.name()==name){self.runtime.commit_live_common(p)?;}
                else {self.runtime.group_request(Request::Shares{name:name.clone(),projects:desired.clone()},&permit)?;}
            }
            // All durable grants committed before granting any new live
            // access. Removal took effect on host before durable writes.
            if !removed {for p in &prepared{self.runtime.pool.apply_live_common_files(p)?;}}
            if removed {self.runtime.group_request(Request::Remove(key.clone()),&permit)?;}
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(8);
            for p in &prepared{self.runtime.pool.verify_live_common(p,deadline)?;}
            self.catalog(true)
        })();
        match result {
            Ok(value)=>Ok(value),
            Err(e)=>{
                // Never repair a partial operation by reviving retired keys.
                // Every affected running generation loses its native channel;
                // owner lifecycle recovery must be explicit.
                self.runtime.pool.fence_live_common(&prepared)?;
                Err(e)
            }
        }
    }
}
