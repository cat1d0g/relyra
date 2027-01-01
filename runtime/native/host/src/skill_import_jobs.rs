//! One private import queue per live native owner. Workers only copy into
//! pinned staging or purge a specific tombstone. Only the owner commits.
use crate::{
    error::{Error, Result},
    state::{SkillImportResult, SkillImportStage, StateRoot, SKILL_CLEANUP_FAILED},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const BUSY: Error = Error::Project("Импорт навыка уже выполняется");
const UNKNOWN: Error = Error::Project("Импорт не найден");
const UNCERTAIN: Error = Error::State("Native skill import state uncertain");

struct Job {
    stage: SkillImportStage,
    effect: JoinHandle<Result<SkillImportResult>>,
    started: Instant,
}
pub(crate) enum SkillChange {
    Committed,
    Purging(u64),
}
pub(crate) enum PurgeProgress {
    Pending,
    Complete,
    Failed,
}

// The public receipt never contains the source path, private ticket or stage.
struct ImportReceipt {
    id: String,
    phase: ImportPhase,
}
enum ImportPhase {
    Running,
    Complete,
    Failed(String),
}
impl ImportReceipt {
    fn public(&self) -> Value {
        match &self.phase {
            ImportPhase::Running => json!({"id":self.id,"state":"running"}),
            ImportPhase::Complete => json!({"id":self.id,"state":"complete"}),
            ImportPhase::Failed(message) => json!({"id":self.id,"state":"failed","error":message}),
        }
    }
}
fn public_failure(message: &str) -> ImportPhase {
    ImportPhase::Failed(if message.contains('/') {
        "Не удалось импортировать выбранный пакет. Проверь структуру и права.".to_owned()
    } else {
        message.chars().take(300).collect()
    })
}

pub(crate) struct SkillImportJobs {
    root: Arc<StateRoot>,
    receipt: Option<ImportReceipt>,
    active: Option<Job>,
    cleanup: HashMap<u64, JoinHandle<Result<()>>>,
    next: u64,
}
impl SkillImportJobs {
    pub(crate) fn new(root: Arc<StateRoot>) -> Self {
        Self {
            root,
            receipt: None,
            active: None,
            cleanup: HashMap::new(),
            next: 0,
        }
    }
    pub(crate) fn pending(&self) -> bool {
        self.active.is_some() || !self.cleanup.is_empty()
    }
    pub(crate) fn receipt(&self, id: Option<&str>) -> Result<Option<Value>> {
        let job = self.receipt.as_ref();
        if id.is_some_and(|id| job.is_none_or(|r| r.id != id)) {
            return Err(UNKNOWN);
        }
        Ok(job.map(ImportReceipt::public))
    }

    pub(crate) fn import_selected(
        &mut self,
        home: &Path,
        source: &Path,
        main: Option<String>,
    ) -> Result<()> {
        self.import_selected_pinned(home, source, main, None)
    }
    pub(crate) fn import_selected_pinned(
        &mut self,
        home: &Path,
        source: &Path,
        main: Option<String>,
        expected: Option<(u64, u64)>,
    ) -> Result<()> {
        self.root.verify()?;
        if self.active.is_some() {
            return Err(BUSY);
        }
        if main
            .as_ref()
            .is_some_and(|s| s.len() > 1024 || s.contains('\0'))
        {
            return Err(Error::Invalid);
        }
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes).map_err(|_| UNCERTAIN)?;
        // create_skill_import also rejects relative paths, aliases,
        // overlapping state directories, invalid Markdown names and links.
        let (stage, input) = self
            .root
            .create_skill_import_pinned(source, home, main, expected)?;
        let effect = match thread::Builder::new()
            .name("owner-skill-copy".into())
            .spawn(move || input.copy())
        {
            Ok(effect) => effect,
            Err(e) => {
                self.root
                    .discard_skill_import(&stage)
                    .map_err(|_| UNCERTAIN)?;
                return Err(e.into());
            }
        };
        self.active = Some(Job {
            stage,
            effect,
            started: Instant::now(),
        });
        self.receipt = Some(ImportReceipt {
            id: crate::hex(&bytes),
            phase: ImportPhase::Running,
        });
        Ok(())
    }

    pub(crate) fn progress(&mut self) -> Result<()> {
        let Some(job) = &self.active else {
            return Ok(());
        };
        if job.started.elapsed() >= Duration::from_secs(600) {
            return Err(UNCERTAIN);
        }
        if !job.effect.is_finished() {
            return Ok(());
        }
        // A FUSE reader may hold the committed shared flock. Defer before
        // consuming the handle or touching the stage. Never retry a commit.
        let Some(scope) = self.root.try_skill_lock()? else {
            return Ok(());
        };
        let receipt = self.receipt.as_mut().ok_or(UNCERTAIN)?;
        let Job { stage, effect, .. } = self.active.take().ok_or(UNCERTAIN)?;
        let published = match effect.join().map_err(|_| UNCERTAIN)? {
            Ok(row) => self.root.publish_skill_locked(&stage, row, scope),
            Err(error) => Err(error),
        };
        receipt.phase = match published {
            Ok(_) => ImportPhase::Complete,
            Err(error) => {
                // Never infer rollback. Only the original, still named
                // private stage is eligible for cleanup after failure.
                self.root
                    .discard_skill_import(&stage)
                    .map_err(|_| UNCERTAIN)?;
                public_failure(error.message())
            }
        };
        Ok(())
    }

    pub(crate) fn change(&mut self, request: Value) -> Result<SkillChange> {
        if request["operation"] == "remove" && self.cleanup.len() >= 8 {
            return Err(Error::Project("Очистка навыков ещё выполняется"));
        }
        let ticket = self.next.checked_add(1).ok_or(Error::Invalid)?;
        let result = self.root.skill_owner(request)?;
        let Some(cleanup) = result.cleanup else {
            return Ok(SkillChange::Committed);
        };
        let state = Arc::clone(&self.root);
        let effect = thread::Builder::new()
            .name("owner-skill-purge".into())
            .spawn(move || state.purge_skill_tombstone(&cleanup))
            .map_err(|_| SKILL_CLEANUP_FAILED)?;
        self.next = ticket;
        self.cleanup.insert(ticket, effect);
        Ok(SkillChange::Purging(ticket))
    }

    pub(crate) fn collect_purge(&mut self, ticket: u64) -> Result<PurgeProgress> {
        self.root.verify()?;
        if !self.cleanup.get(&ticket).ok_or(UNCERTAIN)?.is_finished() {
            return Ok(PurgeProgress::Pending);
        }
        match self.cleanup.remove(&ticket).ok_or(UNCERTAIN)?.join() {
            Ok(Ok(())) => Ok(PurgeProgress::Complete),
            Ok(Err(_)) => Ok(PurgeProgress::Failed),
            Err(_) => Err(UNCERTAIN),
        }
    }
}
