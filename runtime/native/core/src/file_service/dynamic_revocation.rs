//! Isolated staged dynamic RAW mount slot/table prerequisite. The existing
//! raw authority must certify the exact generation and live base first, then
//! return only the exact still-authorized subset of its previously attached
//! optional rows. Missing/malformed global authority is not a removal grant.
//! No guest packet or path can add, remove, or change authorization.
//!
//! Wire keys are stable for the generation's lifetime, including tombstones.
//! An omitted optional row is not remapped: all its handles/dirty edits are
//! discarded, and the same key returns ordinary bounded FUSE errors. Existing
//! base/other mount namespaces and handles are untouched. Explicit staged
//! guest relay must detach the absent mount; legacy additive relay still
//! receives errors on that key. No wire/ABI expansion.
use super::{
    catalog_with_skill, err, invalid, stale, wire, FixtureFileServer, FixtureSpec, Mount,
    RawIdentity,
};
use crate::{
    fuse,
    skill_fuse::SkillMount,
    skill_view::{SkillView, SKILL_KEY},
};
use std::{io, sync::Arc};

/// Explicit staged-only catalog extension. Existing raw/catalog producer
/// and ordinary production FileServer are not changed. The new relay
/// recognizes this marker only in the initial/refresh full manifest; an
/// older relay rejects it rather than silently treating removal as additive.
fn marked_catalog(rows: &[RawIdentity], required: &[[u8; 16]], skill: bool) -> io::Result<Vec<u8>> {
    let raw_count = required
        .len()
        .checked_sub(usize::from(skill))
        .ok_or_else(invalid)?;
    let normal = catalog_with_skill(rows, skill.then_some(raw_count))?;
    if normal.first() != Some(&b'{')
        || raw_count == 0
        || raw_count > rows.len()
        || !required[..raw_count]
            .iter()
            .zip(rows)
            .all(|(key, row)| key == &row.key)
        || skill && required.last() != Some(&SKILL_KEY)
    {
        return Err(invalid());
    }
    let mut marked = b"{\"fixture_revocation\":true,\"fixture_required\":[".to_vec();
    for (i, key) in required.iter().enumerate() {
        if i != 0 {
            marked.push(b',');
        }
        marked.push(b'"');
        marked.extend_from_slice(key);
        marked.push(b'"');
    }
    marked.extend_from_slice(b"],");
    marked.extend_from_slice(&normal[1..]);
    Ok(marked)
}

struct Slot {
    row: RawIdentity,
    mount: Option<Mount>,
    base: bool,
}

/// The prepared append can only be published after the current trusted
/// authority commits that *same* addition receipt under its short lock.
/// Prospective catalog and allocations are prepared before that side effect.
pub struct PreparedAppend {
    owner: Arc<()>,
    epoch: u64,
    row: RawIdentity,
    mount: Mount,
    next: Vec<RawIdentity>,
    catalog: Vec<u8>,
}
impl PreparedAppend {
    pub fn row(&self) -> &RawIdentity {
        &self.row
    }
}

/// No arbitrary remove by key. This plan is produced only from an exact
/// authority-certified ordered subset of currently attached identities.
/// It is published under the same worker mutex as the authority receipt.
pub struct PreparedRetirement {
    owner: Arc<()>,
    epoch: u64,
    retire: Vec<usize>,
    next: Vec<RawIdentity>,
    catalog: Vec<u8>,
}
impl PreparedRetirement {
    pub fn rows(&self) -> &[RawIdentity] {
        &self.next
    }
}

pub struct RevocableSlots {
    owner: Arc<()>,
    epoch: u64,
    slots: Vec<Slot>,
    /// Immutable prefix: wire decoder admits old keys as tombstones, but
    /// continues rejecting completely unknown keys before the packet body.
    keys: Vec<[u8; 16]>,
    // Number of required wire slots; includes the immutable reserved
    // skill key when present. Raw slot indices omit that one key.
    base_count: usize,
    skill: Option<(usize, SkillMount)>,
    active: Vec<RawIdentity>,
    catalog: Vec<u8>,
    poisoned: bool,
}
impl RevocableSlots {
    /// Initial rows are required base mounts. This staged mode has no
    /// optional worktree at boot; optional mounts require explicit append.
    #[cfg(test)]
    pub fn new(base: Vec<FixtureSpec>) -> io::Result<Self> {
        Self::new_with_skill(base, None)
    }
    pub fn new_with_skill(base: Vec<FixtureSpec>, skill: Option<SkillView>) -> io::Result<Self> {
        let active = base
            .iter()
            .map(RawIdentity::from_spec)
            .collect::<io::Result<Vec<_>>>()?;
        let has_skill = skill.is_some();
        let normal = catalog_with_skill(&active, has_skill.then_some(active.len()))?;
        let native = FixtureFileServer::new_with_skill(base, skill)?;
        let base_count = native.keys.len();
        let rendered = marked_catalog(&active, &native.keys, has_skill)?;
        if native.skill.is_some() != has_skill
            || native.catalog != normal
            || native.keys.len() != active.len() + usize::from(has_skill)
        {
            return Err(invalid());
        }
        let skill = native.skill.map(|m| (active.len(), m));
        let slots = active
            .iter()
            .cloned()
            .zip(native.mounts)
            .map(|(row, mount)| Slot {
                row,
                mount: Some(mount),
                base: true,
            })
            .collect();
        Ok(Self {
            owner: Arc::new(()),
            epoch: 0,
            slots,
            keys: native.keys,
            base_count,
            skill,
            active,
            catalog: rendered,
            poisoned: false,
        })
    }
    fn healthy(&self) -> io::Result<()> {
        if self.poisoned {
            Err(stale())
        } else {
            Ok(())
        }
    }
    pub fn keys(&self) -> &[[u8; 16]] {
        &self.keys
    }
    pub fn active(&self) -> &[RawIdentity] {
        &self.active
    }
    pub fn catalog(&self) -> io::Result<&[u8]> {
        self.healthy()?;
        Ok(&self.catalog)
    }
    pub fn prepare_append(&mut self, spec: FixtureSpec) -> io::Result<PreparedAppend> {
        self.healthy()?;
        let row = RawIdentity::from_spec(&spec)?;
        // Lifetime cap includes retired slots. A generation must not reuse a
        // previous key, canonical name or root identity, even after revoke.
        // This is intentionally conservative for the staged raw fixture.
        if self.keys.len() >= 128
            || self.slots.iter().any(|slot| {
                slot.row.key == row.key
                    || slot.row.name.eq_ignore_ascii_case(&row.name)
                    || slot.row.root == row.root
                    || slot.row.identity == row.identity
            })
        {
            return Err(invalid());
        }
        let mut next = self.active.clone();
        next.push(row.clone());
        let serialized =
            marked_catalog(&next, &self.keys[..self.base_count], self.skill.is_some())?;
        let mount = Mount::new(spec.open()?, row.writable, None);
        self.slots.try_reserve(1).map_err(|_| err(libc::ENOMEM))?;
        self.keys.try_reserve(1).map_err(|_| err(libc::ENOMEM))?;
        Ok(PreparedAppend {
            owner: self.owner.clone(),
            epoch: self.epoch,
            row,
            mount,
            next,
            catalog: serialized,
        })
    }
    /// Called only after same-owner consumption of exact fresh receipt.
    /// Any failed check after the caller has committed authority must close
    /// the enclosing channel, never retry another prepared append.
    pub fn publish_append(&mut self, prepared: PreparedAppend) -> io::Result<()> {
        self.healthy()?;
        if !Arc::ptr_eq(&prepared.owner, &self.owner) || prepared.epoch != self.epoch {
            self.poisoned = true;
            return Err(stale());
        }
        self.keys.push(prepared.row.key);
        self.slots.push(Slot {
            row: prepared.row,
            mount: Some(prepared.mount),
            base: false,
        });
        self.active = prepared.next;
        self.catalog = prepared.catalog;
        self.epoch += 1; // at most 2 * 128 state transitions per generation
        Ok(())
    }
    /// Reject changes to a retained row, new rows, reordering, resurrection,
    /// base removal, and partial/corrupt authority. Only the owner may call
    /// this with a validated current optional-subset receipt.
    pub fn prepare_retirement(
        &self,
        current: &[RawIdentity],
    ) -> io::Result<Option<PreparedRetirement>> {
        self.healthy()?;
        if current == self.active {
            return Ok(None);
        }
        let mut next = current.iter().peekable();
        let mut retire = Vec::new();
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.mount.is_none() {
                continue;
            }
            if next.peek().is_some_and(|row| *row == &slot.row) {
                next.next();
            } else if slot.base {
                return Err(stale());
            } else {
                retire.push(index);
            }
        }
        if next.next().is_some() || retire.is_empty() {
            return Err(stale());
        }
        Ok(Some(PreparedRetirement {
            owner: self.owner.clone(),
            epoch: self.epoch,
            retire,
            next: current.to_vec(),
            catalog: marked_catalog(current, &self.keys[..self.base_count], self.skill.is_some())?,
        }))
    }
    /// Publish once after authority receipt commit. The whole table becomes
    /// unusable if closing a retired descriptor was uncertain, but all
    /// affected slots are first permanently tombstoned and pending dirty
    /// edits discarded (never flush). No old key can reach another Mount.
    pub fn publish_retirement(&mut self, prepared: PreparedRetirement) -> io::Result<()> {
        self.healthy()?;
        if !Arc::ptr_eq(&prepared.owner, &self.owner) || prepared.epoch != self.epoch {
            self.poisoned = true;
            return Err(stale());
        }
        let mut failed = false;
        for index in prepared.retire {
            if let Some(mut mount) = self.slots[index].mount.take() {
                if mount.reset().is_err() {
                    failed = true;
                }
                // Also drop native HostShare and directory descriptors now.
                drop(mount);
            } else {
                failed = true;
            }
        }
        self.active = prepared.next;
        self.catalog = prepared.catalog;
        self.epoch += 1;
        if failed {
            self.poisoned = true;
            Err(err(libc::EIO))
        } else {
            Ok(())
        }
    }
    pub fn is_active(&self, slot: usize, key: &[u8; 16]) -> io::Result<bool> {
        self.healthy()?;
        if self.keys.get(slot) != Some(key) {
            return Err(stale());
        }
        if self.skill.as_ref().is_some_and(|(index, _)| *index == slot) {
            return Ok(true);
        }
        Ok(self
            .slots
            .get(self.raw_slot(slot)?)
            .ok_or_else(stale)?
            .mount
            .is_some())
    }
    fn raw_slot(&self, wire_slot: usize) -> io::Result<usize> {
        match self.skill.as_ref() {
            Some((index, _)) if wire_slot == *index => Err(stale()),
            Some((index, _)) if wire_slot > *index => Ok(wire_slot - 1),
            _ => Ok(wire_slot),
        }
    }
    /// Stable frame routing. Caller verifies current authority immediately
    /// before dispatch and again before publication. For retired optional
    /// rows only, regular ACCESS/LOOKUP/READ/WRITE/FLUSH/etc fail promptly.
    pub fn request(
        &mut self,
        slot: usize,
        key: &[u8; 16],
        packet: &mut [u8],
        size: usize,
    ) -> io::Result<PacketReply> {
        let live = self.is_active(slot, key)?;
        if packet.len() != wire::LIMIT || !(40..=wire::LIMIT).contains(&size) {
            return Err(invalid());
        }
        let decoded = fuse::decode(&packet[..size]);
        let len = if self.skill.as_ref().is_some_and(|(index, _)| *index == slot) {
            self.skill
                .as_mut()
                .ok_or_else(stale)?
                .1
                .request(packet, size)?
        } else if live {
            let raw = self.raw_slot(slot)?;
            let mount = self.slots[raw].mount.as_mut().ok_or_else(stale)?;
            let n = mount.request(packet, size)?;
            if !self.slots[raw].base && n >= 16 && packet[4..8] == [0; 4] {
                // Revocation cannot retract delivered bytes. Optional staged
                // regular files must use Linux FOPEN_DIRECT_IO before any
                // data access, so kernel page-cache reads/writes/mmap cannot
                // silently bypass the host check. Preserve base behavior and
                // directory open flags. OPEN and CREATE have 16-byte open_out.
                if matches!(decoded.op, 14 | 35) {
                    if n < 32 {
                        self.poisoned = true;
                        return Err(invalid());
                    }
                    packet[n - 8..n - 4].copy_from_slice(&1u32.to_le_bytes());
                }
            }
            n
        } else {
            denied(packet, decoded.op, decoded.unique, decoded.error)
        };
        Ok(PacketReply {
            owner: self.owner.clone(),
            slot,
            key: *key,
            op: decoded.op,
            unique: decoded.unique,
            error: decoded.error,
            len,
        })
    }
    /// Call after the authority's postcheck/reconciliation. If that check
    /// retired this slot, overwrite *any* successful response, even data
    /// read immediately before observation. No rollback of an already
    /// committed admitted operation, and no lock held across wire I/O.
    pub fn finish(&self, reply: PacketReply, packet: &mut [u8]) -> io::Result<usize> {
        if packet.len() != wire::LIMIT || !Arc::ptr_eq(&reply.owner, &self.owner) {
            return Err(invalid());
        }
        if self.is_active(reply.slot, &reply.key)? {
            Ok(reply.len)
        } else {
            Ok(denied(packet, reply.op, reply.unique, reply.error))
        }
    }
    /// Initial catalog/reset/disconnect only, never on refresh. In the
    /// enclosing channel's fatal cleanup even remaining base handles close.
    pub fn reset(&mut self) -> io::Result<()> {
        let mut failed = false;
        for slot in &mut self.slots {
            if let Some(mount) = slot.mount.as_mut() {
                if mount.reset().is_err() {
                    failed = true;
                }
            }
        }
        if let Some((_, skill)) = self.skill.as_mut() {
            skill.reset();
        }
        if failed {
            self.poisoned = true;
            Err(err(libc::EIO))
        } else {
            Ok(())
        }
    }
}

/// Exact per-packet response receipt consumed after the postcheck. Caller
/// still uses the original packet buffer, under the same catalog mutex.
pub struct PacketReply {
    owner: Arc<()>,
    slot: usize,
    key: [u8; 16],
    op: u32,
    unique: u64,
    error: i32,
    len: usize,
}
fn denied(packet: &mut [u8], op: u32, unique: u64, invalid: i32) -> usize {
    // Linux FORGET/BATCH_FORGET has no FUSE response. Keep existing DESTROY
    // teardown acknowledgement (no data) from Namespace::fast_reply.
    if matches!(op, 2 | 42) {
        return 0;
    }
    let error = if invalid != 0 {
        invalid
    } else if op == 38 {
        0
    } else {
        13 // Linux EACCES, independent of host errno numbers
    };
    packet[..4].copy_from_slice(&16u32.to_le_bytes());
    packet[4..8].copy_from_slice(&(-error).to_le_bytes());
    packet[8..16].copy_from_slice(&unique.to_le_bytes());
    16
}

#[cfg(test)]
#[path = "dynamic_revocation_tests.rs"]
mod tests;
