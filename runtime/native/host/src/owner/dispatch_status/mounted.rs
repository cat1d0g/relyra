//! Only the mounted-project component is supplied by the actual registered
//! checkout join. Parent connection/role and remote server bindings remain
//! distinct, trusted owner inputs. The fixture never establishes these by
//! inferring a parent from a guest path or from an arbitrary task ID.
use super::*;
use crate::owner::mount_plan::task_checkout::{Pair, PlanPin};
/// Called under the same enclosing owner gate through the final journal
/// transition. An implementation must not consult guest-provided paths or
/// grant new mounts. No implementation authenticates a real VM process here.
trait CurrentMounts {
    fn pair(&mut self, selection: &RecordedSelection<'_>) -> Read<Pair>;
}
struct MountedFacts<C> {
    mounts: C,
    source: Caller,
    source_plan: PlanPin,
    target_server: String,
    active: bool,
}
impl<C: CurrentMounts> RouteFacts for MountedFacts<C> {
    type Seal = Pair;
    fn view(
        &mut self,
        state: &Arc<StateRoot>,
        caller: &Caller,
        q: &Intent,
        s: &RecordedSelection<'_>,
    ) -> Read<View<Pair>> {
        let actor = &self.source;
        if !self.active
            || !Arc::ptr_eq(&actor.domain, &caller.domain)
            || actor.vm != s.source
            || actor.vm != caller.vm
            || actor.project != s.project
            || actor.project != caller.project
            || actor.parent != s.parent
            || actor.parent != caller.parent
            || actor.generation == 0
            || actor.generation != caller.generation
            || actor.server != caller.server
            || q.project != s.project
            || q.task != s.task
            || q.parent != s.parent
            || !id(&actor.server)
            || !id(&self.target_server)
            || (s.source == s.target) != (actor.server == self.target_server)
        {
            return Err(Denied);
        }
        if let Some((a, b, c)) = s.chat_route {
            if a != actor.server || b != self.target_server || !id(c) || c == s.parent {
                return Err(Denied);
            }
        }
        let pair = self.mounts.pair(s)?;
        let (source_guest, target_guest) = pair
            .paths(state, &self.source_plan, s)
            .map_err(|_| Denied)?;
        if !guest_root(&source_guest) || !guest_root(&target_guest) {
            return Err(Denied);
        }
        Ok(View {
            source_guest,
            target_guest,
            source_server: actor.server.clone(),
            target_server: self.target_server.clone(),
            seal: pair,
        })
    }
    fn same(a: &Pair, b: &Pair) -> Read<()> {
        a.confirm(b).map_err(|_| Denied)
    }
}
#[cfg(test)]
mod tests;
