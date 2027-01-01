//! One explicitly selected, paused-attached proposal stream for one clean VM
//! generation. No socket path or claim from a guest can select its authority.
use super::{worker::Workers, Attached, Endpoint, Inbox, DENIED};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    owner::{
        mount_plan::LaunchMountPlan,
        vm_store::{RegisteredVm, Share, VmStore},
    },
    projects::{Index, Project},
    qmp_registry::{CleanTransport, DirectHandle},
};
use serde_json::Value;
use std::{
    fs,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::Path,
};

use crate::qmp_registry::PROPOSAL_SOCKET_LEAF;
pub(in crate::owner) const MAX_BINDINGS: usize = 16;

/// The exact mounted base-project witness for one combined owner review.
/// Never supplied by guest or reconstructed from a UI target string.
pub(in crate::owner) struct ReviewedSelection {
    project: Project,
    share: Share,
}
impl ReviewedSelection {
    pub(in crate::owner) fn capture(
        project_key: &str,
        record: &RegisteredVm,
        store: &VmStore,
    ) -> Result<Self> {
        if !crate::projects::hex_lower(project_key, 16, 16) || record.revision.is_none() {
            return Err(DENIED);
        }
        store.checked_shares(&record.shares, true)?;
        let mut shares = record.shares.iter().filter(|s| s.key == project_key);
        let share = shares.next().ok_or(DENIED)?;
        if shares.next().is_some() {
            return Err(DENIED);
        }
        let index = Index::load(&store.state, store.home())?;
        let mut roots = index
            .projects
            .iter()
            .filter(|p| p.key == project_key && p.shared);
        let project = roots.next().ok_or(DENIED)?;
        if roots.next().is_some() || !matches_share(project, share) {
            return Err(DENIED);
        }
        Ok(Self {
            project: project.clone(),
            share: share.clone(),
        })
    }
    fn same(&self, current: &Self) -> bool {
        self.share == current.share
            && self.project.key == current.project.key
            && self.project.root == current.project.root
            && self.project.identity == current.project.identity
            && self.project.name == current.project.name
            && self.project.target == current.project.target
            && self.project.shared
            && current.project.shared
    }
    pub(in crate::owner) fn review(&self) -> Value {
        serde_json::json!({"project":self.project.key,"target":self.project.target,
            "source":"unverified-vm-workload","execution_supported":false,"single_boot":true})
    }
}
pub(in crate::owner) struct Selection {
    project: String,
    permit: OwnerPermit,
    reviewed: Option<ReviewedSelection>,
}
impl Selection {
    pub(in crate::owner) fn new(project: &str, permit: OwnerPermit) -> Result<Self> {
        if !crate::projects::hex_lower(project, 16, 16) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            project: project.into(),
            permit,
            reviewed: None,
        })
    }
    pub(in crate::owner) fn from_review(reviewed: ReviewedSelection, permit: OwnerPermit) -> Self {
        Self {
            project: reviewed.project.key.clone(),
            permit,
            reviewed: Some(reviewed),
        }
    }
    pub(in crate::owner) fn prepare(
        self,
        plan: &LaunchMountPlan,
        store: &VmStore,
    ) -> Result<Prepared> {
        let current = ReviewedSelection::capture(&self.project, plan.record(), store)?;
        if self
            .reviewed
            .as_ref()
            .is_some_and(|approved| !approved.same(&current))
        {
            return Err(DENIED);
        }
        // Exact fresh witness before the VM is spawned. Actual handle/PID
        // are captured only from the owned paused child after attach.
        Ok(Prepared {
            project: current.project,
            share: current.share,
            permit: self.permit,
        })
    }
}
fn matches_share(p: &Project, s: &Share) -> bool {
    p.shared
        && !s.common()
        && p.key == s.key
        && p.identity == s.identity
        && Path::new(&p.root) == s.path
        && p.name == s.name
        && p.target == format!("/home/ubuntu/projects/{}", s.name)
        && s.public()["filters"]["private"] == true
}
pub(in crate::owner) struct Prepared {
    project: Project,
    share: Share,
    permit: OwnerPermit,
}
impl Prepared {
    pub(in crate::owner) fn attach(
        self,
        transport: &CleanTransport,
        plan: &LaunchMountPlan,
        store: &VmStore,
        handle: &DirectHandle,
    ) -> Result<Binding> {
        let record = plan.record();
        transport.verify()?;
        plan.revalidate_paused(store)?;
        if !record.shares.contains(&self.share) {
            return Err(DENIED);
        }
        let current = Attached::capture(
            &record.name,
            handle.generation(),
            handle.pid(),
            record.dir,
            record.revision.as_deref().ok_or(DENIED)?,
            &self.project,
            &self.share,
        )?;
        let socket = connect(transport, handle.pid())?;
        plan.revalidate_paused(store)?;
        let mut inbox = Inbox::default();
        let endpoint = inbox.bind_owner(&current, &self.permit)?;
        let mut workers = Workers::default();
        workers.begin(&mut inbox, &endpoint, &current, socket)?;
        transport.verify()?;
        Ok(Binding {
            project: self.project.key,
            generation: handle.generation(),
            inbox,
            endpoint,
            workers,
        })
    }
}
fn pin(path: &Path) -> Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(Error::UnsafeDirectory);
    }
    Ok((meta.dev(), meta.ino()))
}
fn connect(transport: &CleanTransport, pid: u32) -> Result<UnixStream> {
    transport.verify()?;
    let path = transport.directory().join(PROPOSAL_SOCKET_LEAF);
    let identity = pin(&path)?;
    let socket = UnixStream::connect(&path)?;
    crate::qmp_registry::ordinary_console::peer(&socket, pid)?;
    if pin(&path)? != identity {
        return Err(Error::UnsafeDirectory);
    }
    transport.verify()?;
    Ok(socket)
}

pub(in crate::owner) struct Binding {
    project: String,
    generation: u64,
    inbox: Inbox,
    endpoint: Endpoint,
    workers: Workers,
}
impl Binding {
    pub(in crate::owner) fn project(&self) -> &str {
        &self.project
    }
    pub(in crate::owner) fn generation(&self) -> u64 {
        self.generation
    }
    pub(in crate::owner) fn poll(
        &mut self,
        current: impl FnOnce(&UnixStream) -> Result<Attached>,
    ) -> Result<bool> {
        self.workers.poll(&mut self.inbox, &self.endpoint, current)
    }
    pub(in crate::owner) fn view(&mut self, current: &Attached) -> Result<Value> {
        self.inbox.owner_view(&self.endpoint, Some(current))
    }
    pub(in crate::owner) fn report(
        &mut self,
        current: &Attached,
        id: &str,
        outcome: &str,
        owner_text: Option<&str>,
    ) -> Result<()> {
        self.inbox
            .report(&self.endpoint, current, id, outcome, owner_text)
    }
    pub(in crate::owner) fn dismiss(&mut self, current: &Attached, id: &str) -> Result<()> {
        self.inbox.dismiss(&self.endpoint, Some(current), id)
    }
}
impl Drop for Binding {
    fn drop(&mut self) {
        self.workers.retire_all(&mut self.inbox);
    }
}
