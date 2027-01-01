// Included in qmp_registry.rs: a real owned process/retained handle blocks
// stopped-only mutations regardless of any cached UI status. No arbitrary
// process lookup, PID or path accepted from a caller.
impl Registry {
    pub(crate) fn owner_has_vm(&self, state: &StateRoot, name: &str) -> bool {
        self.children
            .contains_key(&(state.path().to_owned(), name.to_owned()))
    }
}

#[cfg(test)]
impl Registry {
    // Fixed inert child owned by the synthetic registry test; no VM or shell.
    pub(crate) fn owner_fixture_attach(&mut self, state: &StateRoot, name: &str) -> Result<()> {
        let child = Owned::start(vec!["/bin/cat".into()], 1, 1)?;
        self.children
            .insert((state.path().to_owned(), name.to_owned()), child);
        Ok(())
    }
}
