//! Typed live network transition; no arbitrary commands, endpoint discovery,
//! traffic routing, file writer or process creation. Same owner supplies
//! already-admitted exact generation/metadata and existing resource effects.
use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProfileId {
    Primary,
    Secondary,
    Reject,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Ticket {
    generation: u64,
    sequence: u64,
}
impl Ticket {
    pub(crate) fn label(self) -> String {
        format!("{}:{}", self.generation, self.sequence)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Healthy,
    DisabledFailure,
    Poisoned,
}

pub(crate) trait Effects {
    /// Validate exact active VM generation, current saved profile receipt
    /// and observed existing gate state, not a fresh arbitrary authority.
    fn check(&mut self, profile: ProfileId, enabled: bool) -> Result<()>;
    fn disable(&mut self) -> Result<()>;
    fn persist(&mut self, old: ProfileId, new: ProfileId) -> Result<()>;
    fn replace_disabled(&mut self, new: ProfileId) -> Result<()>;
    fn enable(&mut self) -> Result<()>;
}
pub(crate) struct Transaction {
    ticket: Ticket,
    current: ProfileId,
    enabled: bool,
    phase: Phase,
}
fn stale() -> Error {
    Error::Project("VM network generation or receipt changed")
}
impl Transaction {
    pub(crate) fn new(generation: u64, profile: ProfileId) -> Result<Self> {
        if generation == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            ticket: Ticket {
                generation,
                sequence: 0,
            },
            current: profile,
            enabled: false,
            phase: Phase::Healthy,
        })
    }
    pub(crate) fn ticket(&self) -> Ticket {
        self.ticket
    }
    pub(crate) fn current(&self) -> ProfileId {
        self.current
    }
    pub(crate) fn enabled(&self) -> bool {
        self.phase == Phase::Healthy && self.enabled
    }
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }
    fn admit(&self, expected: Ticket) -> Result<u64> {
        if self.phase != Phase::Healthy || expected != self.ticket {
            return Err(stale());
        }
        self.ticket.sequence.checked_add(1).ok_or_else(stale)
    }
    fn disabled_failure(&mut self, e: Error) -> Error {
        self.enabled = false;
        self.phase = Phase::DisabledFailure;
        e
    }
    fn poison(&mut self) -> Error {
        self.enabled = false;
        self.phase = Phase::Poisoned;
        Error::State("Uncertain gateway disable/cleanup; supervisor required")
    }
    /// One revocation attempt on observed stale metadata/enable failure.
    /// Never replay persistence, replace, or enable. Failed disable itself
    /// is immediate poison, not another speculative disable/enable.
    fn finish_revocation(&mut self, disabled: Result<()>, e: Error) -> Error {
        match disabled {
            Ok(()) => self.disabled_failure(e),
            Err(_) => self.poison(),
        }
    }
    fn revoke_on_failure(&mut self, io: &mut impl Effects, e: Error) -> Error {
        self.finish_revocation(io.disable(), e)
    }
    /// Observed loss of current mounted ACK while active. Initial boot
    /// with gate still disabled has no grant to revoke. Once active,
    /// exactly one real disable and sticky failure, even if ACK returns.
    pub(crate) fn observed_mount_loss(
        &mut self,
        disable: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if !self.enabled() {
            return Ok(());
        }
        Err(self.finish_revocation(disable(), stale()))
    }
    /// Read-side management check is an authority check, never a new grant.
    /// A lost saved/gate receipt revokes the existing gate once and sticks.
    pub(crate) fn observe(&mut self, io: &mut impl Effects) -> Result<()> {
        if self.phase != Phase::Healthy {
            return Err(stale());
        }
        if let Err(e) = io.check(self.current, self.enabled) {
            return Err(self.revoke_on_failure(io, e));
        }
        Ok(())
    }
    pub(crate) fn set_enabled(
        &mut self,
        expected: Ticket,
        wanted: bool,
        io: &mut impl Effects,
    ) -> Result<Ticket> {
        let next = self.admit(expected)?;
        if let Err(e) = io.check(self.current, self.enabled) {
            return Err(self.revoke_on_failure(io, e));
        }
        if wanted == self.enabled {
            return Ok(self.ticket);
        }
        if wanted {
            if let Err(e) = io.enable() {
                return Err(self.revoke_on_failure(io, e));
            }
            self.enabled = true;
            if let Err(e) = io.check(self.current, true) {
                return Err(self.revoke_on_failure(io, e));
            }
        } else {
            if io.disable().is_err() {
                return Err(self.poison());
            }
            self.enabled = false;
            if let Err(e) = io.check(self.current, false) {
                return Err(self.disabled_failure(e));
            }
        }
        self.ticket.sequence = next;
        Ok(self.ticket)
    }
    pub(crate) fn replace(
        &mut self,
        expected: Ticket,
        new: ProfileId,
        io: &mut impl Effects,
    ) -> Result<Ticket> {
        let next = self.admit(expected)?;
        if let Err(e) = io.check(self.current, self.enabled) {
            return Err(self.revoke_on_failure(io, e));
        }
        let was_enabled = self.enabled;
        // Revoke old tickets/SCM-passed sockets first, even for an already
        // disabled or same-profile update. Persist exactly once after proof.
        if io.disable().is_err() {
            return Err(self.poison());
        }
        self.enabled = false;
        if let Err(e) = io.persist(self.current, new) {
            return Err(self.disabled_failure(e));
        }
        self.current = new; // exact successful CAS only; may be disabled on later failure.
        if let Err(e) = io.replace_disabled(new) {
            return Err(self.disabled_failure(e));
        }
        if let Err(e) = io.check(self.current, false) {
            return Err(self.disabled_failure(e));
        }
        if was_enabled {
            if let Err(e) = io.enable() {
                return Err(self.revoke_on_failure(io, e));
            }
            self.enabled = true;
            if let Err(e) = io.check(self.current, true) {
                return Err(self.revoke_on_failure(io, e));
            }
        }
        self.ticket.sequence = next;
        Ok(self.ticket)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Fake {
        events: Vec<&'static str>,
        fail: Option<usize>,
        also_fail_cleanup: bool,
        persisted: ProfileId,
        installed: ProfileId,
        enabled: bool,
    }
    impl Fake {
        fn new() -> Self {
            Self {
                events: vec![],
                fail: None,
                also_fail_cleanup: false,
                persisted: ProfileId::Primary,
                installed: ProfileId::Primary,
                enabled: false,
            }
        }
        fn event(&mut self, n: &'static str) -> Result<()> {
            self.events.push(n);
            if self.fail == Some(self.events.len() - 1)
                || self.also_fail_cleanup && n == "disable" && self.events.len() > 4
            {
                Err(Error::Invalid)
            } else {
                Ok(())
            }
        }
    }
    impl Effects for Fake {
        fn check(&mut self, p: ProfileId, on: bool) -> Result<()> {
            self.event("check")?;
            assert_eq!(self.persisted, p);
            assert_eq!(self.installed, p);
            assert_eq!(self.enabled, on);
            Ok(())
        }
        fn disable(&mut self) -> Result<()> {
            self.event("disable")?;
            self.enabled = false;
            Ok(())
        }
        fn persist(&mut self, old: ProfileId, new: ProfileId) -> Result<()> {
            self.event("persist")?;
            assert!(!self.enabled);
            assert_eq!(self.persisted, old);
            self.persisted = new;
            Ok(())
        }
        fn replace_disabled(&mut self, new: ProfileId) -> Result<()> {
            self.event("replace")?;
            assert!(!self.enabled);
            assert_eq!(self.persisted, new);
            self.installed = new;
            Ok(())
        }
        fn enable(&mut self) -> Result<()> {
            self.event("enable")?;
            assert_eq!(self.persisted, self.installed);
            self.enabled = true;
            Ok(())
        }
    }
    #[test]
    fn exact_order_old_enabled_or_disabled_and_stale_ticket() {
        for old in [false, true] {
            let mut s = Transaction::new(1, ProfileId::Primary).unwrap();
            let mut f = Fake::new();
            if old {
                s.set_enabled(s.ticket(), true, &mut f).unwrap();
                f.events.clear();
            }
            let stale = s.ticket();
            let next = s.replace(stale, ProfileId::Secondary, &mut f).unwrap();
            let mut expected = vec!["check", "disable", "persist", "replace", "check"];
            if old {
                expected.extend(["enable", "check"]);
            }
            assert_eq!(f.events, expected);
            assert_eq!(s.enabled(), old);
            assert_eq!(s.current(), ProfileId::Secondary);
            assert_ne!(next, stale);
            let prior = f.events.len();
            assert!(s.replace(stale, ProfileId::Primary, &mut f).is_err());
            assert_eq!(f.events.len(), prior);
            assert!(s
                .replace(
                    Transaction::new(2, ProfileId::Primary).unwrap().ticket(),
                    ProfileId::Primary,
                    &mut f
                )
                .is_err());
            assert_eq!(f.events.len(), prior);
        }
    }
    #[test]
    fn every_replacement_failure_is_sticky_no_reenable_after_partial() {
        for step in 0..7 {
            let mut s = Transaction::new(1, ProfileId::Primary).unwrap();
            let mut f = Fake::new();
            s.set_enabled(s.ticket(), true, &mut f).unwrap();
            f.events.clear();
            f.fail = Some(step);
            assert!(s.replace(s.ticket(), ProfileId::Secondary, &mut f).is_err());
            assert_ne!(s.phase(), Phase::Healthy);
            if step == 1 {
                assert_eq!(s.phase(), Phase::Poisoned);
            } else {
                assert_eq!(s.phase(), Phase::DisabledFailure);
                assert!(!f.enabled);
            }
            if step < 5 {
                assert!(!f.events.contains(&"enable"));
            }
            let n = f.events.len();
            assert!(s.set_enabled(s.ticket(), true, &mut f).is_err());
            assert_eq!(n, f.events.len());
            assert_eq!(
                s.current(),
                if step >= 3 {
                    ProfileId::Secondary
                } else {
                    ProfileId::Primary
                }
            );
        }
    }
    #[test]
    fn observer_never_renews_a_ticket_and_revokes_stale_gate_once() {
        let mut s = Transaction::new(1, ProfileId::Primary).unwrap();
        let mut f = Fake::new();
        let ticket = s.set_enabled(s.ticket(), true, &mut f).unwrap();
        f.events.clear();
        s.observe(&mut f).unwrap();
        assert_eq!(ticket, s.ticket());
        assert_eq!(f.events, ["check"]);
        f.fail = Some(1);
        assert!(s.observe(&mut f).is_err());
        assert_eq!(s.phase(), Phase::DisabledFailure);
        assert!(!f.enabled);
        assert_eq!(f.events, ["check", "check", "disable"]);
        assert!(s.observe(&mut f).is_err());
        assert_eq!(f.events, ["check", "check", "disable"]);
    }
    #[test]
    fn failed_enable_revocation_poison_and_no_repeat() {
        let mut s = Transaction::new(1, ProfileId::Primary).unwrap();
        let mut f = Fake::new();
        s.set_enabled(s.ticket(), true, &mut f).unwrap();
        f.events.clear();
        f.fail = Some(5);
        f.also_fail_cleanup = true;
        assert!(s.replace(s.ticket(), ProfileId::Secondary, &mut f).is_err());
        assert_eq!(s.phase(), Phase::Poisoned);
        assert_eq!(
            f.events,
            ["check", "disable", "persist", "replace", "check", "enable", "disable"]
        );
        let n = f.events.len();
        assert!(s.replace(s.ticket(), ProfileId::Primary, &mut f).is_err());
        assert_eq!(n, f.events.len());
    }

    #[test]
    fn actual_mount_ack_loss_revokes_enabled_once_and_unknown_disable_poisons() {
        for failure in [false, true] {
            let mut s = Transaction::new(1, ProfileId::Primary).unwrap();
            let mut f = Fake::new();
            s.observed_mount_loss(|| panic!("initial disabled boot must not disable"))
                .unwrap();
            let ticket = s.set_enabled(s.ticket(), true, &mut f).unwrap();
            f.events.clear();
            if failure {
                f.fail = Some(0);
            }
            assert!(s.observed_mount_loss(|| f.disable()).is_err());
            assert_eq!(f.events, ["disable"]);
            assert!(!s.enabled());
            assert_eq!(
                s.phase(),
                if failure {
                    Phase::Poisoned
                } else {
                    Phase::DisabledFailure
                }
            );
            s.observed_mount_loss(|| panic!("no repeated disable"))
                .unwrap();
            assert!(s.set_enabled(ticket, true, &mut f).is_err());
            assert_eq!(f.events, ["disable"]);
        }
    }
}
