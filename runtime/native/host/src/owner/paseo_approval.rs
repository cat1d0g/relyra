// Local Mac-only Paseo approval capability. Never an OwnerPermit and never a
// generic command API. A user pairs one exact VM generation/project in the
// existing authenticated browser. The daemon/client receives no host token.
#[derive(Clone, PartialEq, Eq, serde::Serialize)]
struct PaseoScope {
    vm: String,
    generation: u64,
    project: String,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum PaseoReviewKind {
    Access,
    Command,
}
#[derive(Clone)]
struct PaseoReview {
    ticket: String,
    request_id: String,
    kind: PaseoReviewKind,
}
#[derive(Default)]
struct PairingState {
    scope: Option<PaseoScope>,
    code: Option<([u8; 32], Instant)>,
    session: Option<([u8; 32], Instant)>,
    active: Option<PaseoReview>,
    auto_attempted: BTreeSet<String>,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum PairedOperation {
    Pair {},
    List {},
    Reuse {
        request_id: String,
    },
    Prepare {
        request_id: String,
    },
    Grant {
        ticket: String,
        saved: bool,
    },
    Run {
        ticket: String,
        approval: VmApproval,
        delivery: Delivery,
    },
    Cancel {
        ticket: String,
    },
    Decline {
        request_id: String,
    },
}
fn key_hash(key: &str) -> [u8; 32] {
    Sha256::digest(key.as_bytes()).into()
}
fn valid_key(key: &str, len: usize) -> bool {
    crate::projects::hex_lower(key, len, len)
}
fn key_matches(expected: &[u8; 32], key: &str) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(expected.ct_eq(&key_hash(key)))
}
impl LocalOwner {
    fn paseo_clear(&mut self) {
        if let Some(active) = self.commands.paseo.active.take() {
            if active.kind == PaseoReviewKind::Command
                && self
                    .commands
                    .ticket
                    .as_ref()
                    .is_some_and(|t| t.id == active.ticket)
            {
                self.commands.ticket = None;
            }
            if active.kind == PaseoReviewKind::Access
                && self
                    .commands
                    .access_ticket
                    .as_ref()
                    .is_some_and(|t| t.id == active.ticket)
            {
                self.commands.access_ticket = None;
            }
        }
        self.commands.paseo = Default::default();
    }
    fn paseo_live_scope(&mut self, scope: &PaseoScope) -> Result<Value> {
        if !cfg!(target_os = "macos")
            || !vm_shell_proposals_enabled()
            || std::env::var_os("LYRA_RUST_HOST_SHELL").is_none_or(|v| v != "1")
        {
            return Err(UNSUPPORTED);
        }
        self.access_project(&scope.project)?;
        let view = self
            .runtime
            .pool
            .vm_proposal_view(&scope.vm, scope.generation)?;
        if view["project"] != scope.project
            || view["generation"] != scope.generation
            || view["vm"] != scope.vm
        {
            return Err(DENIED);
        }
        Ok(view)
    }
    pub(super) fn paseo_pair_owner(&mut self, data: Value, _permit: OwnerPermit) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PairOwner {
            operation: String,
            name: String,
            vm: String,
            generation: u64,
            project: String,
        }
        let a: PairOwner = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        if !a.name.is_empty() || !crate::vm_registry::valid_vm_name(&a.vm) {
            return Err(Error::Invalid);
        }
        let scope = PaseoScope {
            vm: a.vm,
            generation: a.generation,
            project: a.project,
        };
        match a.operation.as_str() {
            "paseo-approval-issue" => {
                self.paseo_live_scope(&scope)?;
                self.paseo_clear();
                let code = nonce()?;
                self.commands.paseo.scope = Some(scope);
                self.commands.paseo.code = Some((key_hash(&code), Instant::now()));
                Ok(json!({"status":"pairing_code","code":code,"seconds":120}))
            }
            "paseo-approval-revoke" => {
                if self
                    .commands
                    .paseo
                    .scope
                    .as_ref()
                    .is_some_and(|s| s != &scope)
                {
                    return Err(DENIED);
                }
                self.paseo_clear();
                Ok(json!({"status":"revoked"}))
            }
            _ => Err(Error::Invalid),
        }
    }
    fn paseo_prepare(&mut self, scope: &PaseoScope, request_id: &str) -> Result<Value> {
        if self.commands.paseo.active.is_some() {
            return Err(DENIED);
        }
        let fields = json!({"name":"","operation":"host-command-prepare-vm","project":scope.project,"vm":scope.vm,
            "generation":scope.generation,"request_id":request_id});
        let (reply, kind) = match self.command_operation_checked(fields.clone()) {
            Ok(r) => (r, PaseoReviewKind::Command),
            Err(original) => {
                let mut fields = fields;
                fields["operation"] = json!("host-command-access-vm");
                let r = self.command_operation_checked(fields)?;
                if r["status"] != "access_needed" {
                    return Err(original);
                }
                (r, PaseoReviewKind::Access)
            }
        };
        let ticket = reply["ticket"].as_str().ok_or(DENIED)?.to_owned();
        self.commands.paseo.active = Some(PaseoReview {
            ticket,
            request_id: request_id.to_owned(),
            kind,
        });
        Ok(reply)
    }
    pub(super) fn paseo_rpc(&mut self, key: &str, data: Value) -> Result<Value> {
        self.tick()?;
        let op: PairedOperation = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        let Some(scope) = self.commands.paseo.scope.clone() else {
            return Ok(json!({"error":"expired"}));
        };
        if matches!(op, PairedOperation::Pair {}) {
            let allowed = valid_key(key, 32)
                && self.commands.paseo.code.as_ref().is_some_and(|(h, t)| {
                    t.elapsed() < Duration::from_secs(120) && key_matches(h, key)
                });
            if !allowed {
                return Ok(json!({"error":"expired"}));
            }
            self.paseo_live_scope(&scope)?;
            self.commands.paseo.code = None;
            let session = format!("{}{}", nonce()?, nonce()?);
            self.commands.paseo.session = Some((key_hash(&session), Instant::now()));
            return Ok(json!({"session":session,"scope":scope,"seconds":1800}));
        }
        let allowed = valid_key(key, 64)
            && self.commands.paseo.session.as_ref().is_some_and(|(h, t)| {
                t.elapsed() < Duration::from_secs(1800) && key_matches(h, key)
            });
        if !allowed {
            return Ok(json!({"error":"expired"}));
        }
        let view = match self.paseo_live_scope(&scope) {
            Ok(v) => v,
            Err(_) => {
                self.paseo_clear();
                return Ok(json!({"error":"stale"}));
            }
        };
        // A prepared ticket is local to this pairing. Do not retain orphaned
        // UI state if another owner review superseded/expired it.
        if self
            .commands
            .paseo
            .active
            .as_ref()
            .is_some_and(|r| match r.kind {
                PaseoReviewKind::Command => !self.commands.ticket.as_ref().is_some_and(|t| {
                    t.id == r.ticket && t.time.elapsed() < Duration::from_secs(120)
                }),
                PaseoReviewKind::Access => !self.commands.access_ticket.as_ref().is_some_and(|t| {
                    t.id == r.ticket && t.time.elapsed() < Duration::from_secs(600)
                }),
            })
        {
            self.commands.paseo.active = None;
        }
        let active = self.commands.paseo.active.clone();
        let base = |operation: &str, ticket: &str| json!({"name":"","operation":operation,"project":scope.project,"ticket":ticket});
        match op {
            PairedOperation::Pair {} => unreachable!(),
            PairedOperation::List {} => {
                let auto_request = if active.is_none() {
                    view["requests"]
                        .as_array()
                        .and_then(|rows| {
                            rows.iter().find(|row| {
                                let Some(id) = row["request_id"].as_str() else {
                                    return false;
                                };
                                !self.commands.paseo.auto_attempted.contains(id)
                                    && self.commands.rules.iter().any(|r| {
                                        r.project == scope.project
                                            && r.origin.vm == scope.vm
                                            && r.origin.generation == scope.generation
                                            && r.origin.raw == row["spec"]
                                    })
                            })
                        })
                        .and_then(|r| r["request_id"].as_str())
                } else {
                    None
                };
                Ok(
                    json!({"scope":scope,"requests":view["requests"],"auto_request":auto_request,"active":active.map(|r|json!({"request_id":r.request_id,"kind":if r.kind==PaseoReviewKind::Access{"access"}else{"command"}}))}),
                )
            }
            PairedOperation::Reuse { request_id } => {
                if active.is_some()
                    || self.commands.paseo.auto_attempted.len() >= 16
                    || self.commands.paseo.auto_attempted.contains(&request_id)
                {
                    return Err(DENIED);
                }
                let original = self.vm_origin(
                    &self.access_project(&scope.project)?,
                    &scope.vm,
                    scope.generation,
                    &request_id,
                )?;
                if !self.commands.rules.iter().any(|r| {
                    r.project == scope.project
                        && r.origin.vm == scope.vm
                        && r.origin.generation == scope.generation
                        && r.origin.raw == original.raw
                }) {
                    return Err(DENIED);
                }
                self.commands
                    .paseo
                    .auto_attempted
                    .insert(request_id.clone());
                let review=self.command_operation_checked(json!({"name":"","operation":"host-command-prepare-vm","project":scope.project,"vm":scope.vm,"generation":scope.generation,"request_id":request_id}))?;
                let ticket = review["ticket"].as_str().ok_or(DENIED)?.to_owned();
                // Native planner checks exact executable, args, current roots, input paths,
                // and rule delivery. A directory grant alone can never authorize reuse.
                let Some(delivery) = review["rule"]["delivery"].as_str() else {
                    self.command_operation_checked(base("host-command-cancel", &ticket))?;
                    return Ok(json!({"status":"needs_review"}));
                };
                let mut data = base("host-command-run-vm", &ticket);
                data["approval"] = json!("reuse");
                data["delivery"] = json!(delivery);
                let r = self.command_operation_checked(data)?;
                Ok(json!({"status":r["status"],"vm_delivery":r["vm_delivery"]}))
            }
            PairedOperation::Prepare { request_id } => self.paseo_prepare(&scope, &request_id),
            PairedOperation::Grant { ticket, saved } => {
                let a = active
                    .filter(|r| r.kind == PaseoReviewKind::Access && r.ticket == ticket)
                    .ok_or(DENIED)?;
                self.commands.paseo.active = None;
                let mut data = base("host-command-grant-vm", &ticket);
                data["saved"] = json!(saved);
                self.command_operation_checked(data)?;
                self.paseo_prepare(&scope, &a.request_id)
            }
            PairedOperation::Run {
                ticket,
                approval,
                delivery,
            } => {
                if approval == VmApproval::Reuse {
                    return Err(DENIED);
                }
                let a = active
                    .filter(|r| r.kind == PaseoReviewKind::Command && r.ticket == ticket)
                    .ok_or(DENIED)?;
                self.vm_origin(
                    &self.access_project(&scope.project)?,
                    &scope.vm,
                    scope.generation,
                    &a.request_id,
                )?;
                self.commands.paseo.active = None;
                let mut data = base("host-command-run-vm", &ticket);
                data["approval"] = json!(if approval == VmApproval::Once {
                    "once"
                } else {
                    "always"
                });
                data["delivery"] = json!(delivery);
                let r = self.command_operation_checked(data)?;
                // Never pass host stdout/raw secrets through this secondary client.
                Ok(json!({"status":r["status"],"vm_delivery":r["vm_delivery"]}))
            }
            PairedOperation::Cancel { ticket } => {
                let a = active.filter(|r| r.ticket == ticket).ok_or(DENIED)?;
                self.commands.paseo.active = None;
                if a.kind == PaseoReviewKind::Command {
                    self.command_operation_checked(base("host-command-cancel", &ticket))?;
                } else if self
                    .commands
                    .access_ticket
                    .as_ref()
                    .is_some_and(|t| t.id == ticket)
                {
                    self.commands.access_ticket = None;
                }
                Ok(json!({"status":"cancelled"}))
            }
            PairedOperation::Decline { request_id } => {
                if active.is_some() {
                    return Err(DENIED);
                }
                self.vm_origin(
                    &self.access_project(&scope.project)?,
                    &scope.vm,
                    scope.generation,
                    &request_id,
                )?;
                self.runtime.pool.vm_proposal_report(
                    &scope.vm,
                    scope.generation,
                    &scope.project,
                    &request_id,
                    "declined",
                    None,
                )?;
                Ok(json!({"status":"declined"}))
            }
        }
    }
}
