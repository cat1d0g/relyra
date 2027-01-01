export const filters = () => ({ gitignore: true, lyraignore: true, private: true });
// These are display-only management details, never a connection request.
export function verifiedLocalSsh(reply, running, capability, expectedName) {
  const x = reply?.local_ssh;
  if (
    capability !== true ||
    running !== true ||
    !reply ||
    Object.keys(reply).length !== 1 ||
    x?.state !== "ready" ||
    Object.keys(x).length !== 7 ||
    x.host !== "127.0.0.1" ||
    x.user !== "ubuntu" ||
    !Number.isInteger(x.port) ||
    x.port < 1024 ||
    x.port > 65535 ||
    typeof x.fingerprint !== "string" ||
    !/^SHA256:[A-Za-z0-9+/]{43}=?$/.test(x.fingerprint) ||
    typeof x.alias !== "string" ||
    !/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/.test(x.alias) ||
    x.alias !== expectedName ||
    typeof x.config_path !== "string" ||
    new TextEncoder().encode(x.config_path).length > 4096 ||
    !x.config_path.startsWith("/") ||
    /[\x00-\x1f\x7f]/.test(x.config_path) ||
    x.config_path
      .split("/")
      .slice(1)
      .some((part) => !part || part === "." || part === "..") ||
    !x.config_path.endsWith("/vms/" + x.alias + "/ssh/client.conf")
  )
    return null;
  const quote = (value) => "'" + value.replace(/'/g, "'\"'\"'") + "'";
  return {
    host: x.host,
    user: x.user,
    port: x.port,
    fingerprint: x.fingerprint,
    alias: x.alias,
    configPath: x.config_path,
    command: "ssh -F " + quote(x.config_path) + " " + x.alias,
  };
}
// Portable JSON handoff only. Never transport credentials, grants, or file contents.
export const exactProposal = (v, ks) =>
  v &&
  typeof v === "object" &&
  !Array.isArray(v) &&
  Object.keys(v).length === ks.length &&
  ks.every((k) => Object.hasOwn(v, k));
export const pathOk = (p) =>
  typeof p === "string" &&
  p.length <= 200 &&
  p.startsWith("src/") &&
  p.endsWith(".rs") &&
  p.split("/").length <= 10 &&
  p.split("/").every((x) => /^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(x));
export const rootOk = (p) =>
  typeof p === "string" &&
  p.length <= 4096 &&
  p.startsWith("/") &&
  !/[\x00-\x1f\x7f]/.test(p) &&
  p
    .slice(1)
    .split("/")
    .every((x) => x && x !== "." && x !== "..");
export const keyOk = (p) => typeof p === "string" && /^[a-f0-9]{16}$/.test(p);
export const workspaceOk = (p) => typeof p === "string" && /^[A-Za-z0-9_.-]{1,128}$/.test(p);
export function checkProposal(value) {
  if (
    !exactProposal(value, ["version", "type", "project", "root", "workspace", "entry", "kind", "files"]) ||
    value.version !== 1 ||
    value.type !== "rust-check-proposal" ||
    !keyOk(value.project) ||
    !rootOk(value.root) ||
    !workspaceOk(value.workspace) ||
    !["lib", "bin"].includes(value.kind) ||
    !pathOk(value.entry) ||
    !Array.isArray(value.files) ||
    value.files.length === 0 ||
    value.files.length > 32 ||
    !value.files.every(pathOk) ||
    !value.files.includes(value.entry) ||
    new Set(value.files.map((x) => x.toLowerCase())).size !== value.files.length
  )
    return null;
  return {
    version: 1,
    type: "rust-check-proposal",
    project: value.project,
    root: value.root,
    workspace: value.workspace,
    entry: value.entry,
    kind: value.kind,
    files: [...value.files].sort(),
  };
}

// Only local owner display: rustc output is untrusted data. No diagnostic
// is part of the portable Paseo receipt. Locations must be approved paths.
export function checkDiagnostics(reply, manifest) {
  if (
    !Array.isArray(reply?.diagnostics) ||
    reply.diagnostics.length > 12 ||
    typeof reply.diagnostics_truncated !== "boolean" ||
    !Array.isArray(manifest?.files)
  )
    return null;
  const approved = new Set(manifest.files.map((f) => f.path));
  const result = [];
  for (const d of reply.diagnostics) {
    if (
      !exactProposal(d, ["level", "code", "message", "location"]) ||
      !["error", "warning"].includes(d.level) ||
      !(d.code === null || (typeof d.code === "string" && /^E[0-9]{4}$/.test(d.code))) ||
      typeof d.message !== "string" ||
      [...d.message].length > 240 ||
      /[\/\\\p{Cc}\p{Cf}\p{Cs}]/u.test(d.message)
    )
      return null;
    const l = d.location;
    if (
      l !== null &&
      (!exactProposal(l, ["path", "line", "column"]) ||
        !approved.has(l.path) ||
        !pathOk(l.path) ||
        !Number.isSafeInteger(l.line) ||
        l.line < 1 ||
        l.line > 1000000 ||
        !Number.isSafeInteger(l.column) ||
        l.column < 1 ||
        l.column > 1000000)
    )
      return null;
    result.push(
      [
        d.level === "error" ? "Ошибка" : "Предупреждение",
        d.code,
        l && l.path + ":" + l.line + ":" + l.column,
        d.message,
      ]
        .filter(Boolean)
        .join(" · "),
    );
  }
  return { lines: result, truncated: reply.diagnostics_truncated };
}

// Portable data only. There are no grants, tickets, process IDs, owner tokens,
// endpoints or claims of execution in a proposal. Runtime revalidates the plan.
export const hostDraftExact = (v, ks) =>
  !!v &&
  typeof v === "object" &&
  !Array.isArray(v) &&
  Object.keys(v).length === ks.length &&
  ks.every((k) => Object.hasOwn(v, k));
export const hostDraftPlain = (s) => typeof s === "string" && !/[\p{Cc}\p{Cf}\p{Cs}]/u.test(s);
export const hostDraftIdentity = (s) => typeof s === "string" && /^[A-Za-z0-9_.-]{1,128}$/.test(s);
export const hostDraftRoot = (s) =>
  hostDraftPlain(s) &&
  s.length <= 4096 &&
  s.startsWith("/") &&
  s
    .slice(1)
    .split("/")
    .every((x) => x && x !== "." && x !== "..");
export const hostDraftProgram = (s) =>
  typeof s === "string" && /^(?:\/(?:usr\/)?bin\/)?[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}$/.test(s);
export const hostDraftFile = (s) =>
  typeof s === "string" &&
  s.length <= 500 &&
  s.split("/").length <= 12 &&
  s.split("/").every((x) => /^[A-Za-z0-9_-][A-Za-z0-9_. -]*$/.test(x));
export const draftInput = (s, i) =>
  hostDraftFile(s) || (typeof s === "string" && /^step:[1-5]$/.test(s) && Number(s.slice(5)) <= i);
export const proposalSteps = (spec) => (Object.hasOwn(spec, "steps") ? spec.steps : [spec]);
export function proposalSpec(v, validArg = hostDraftPlain) {
  const step = (p, i) => {
    if (
      !hostDraftExact(p, ["program", "args", "inputs"]) ||
      !hostDraftProgram(p.program) ||
      !Array.isArray(p.args) ||
      p.args.length > 64 ||
      ![...p.args].every((x) => validArg(x) && x.length <= 2048) ||
      p.args.reduce((n, x) => n + x.length, 0) > 12000 ||
      !Array.isArray(p.inputs) ||
      p.inputs.length > 12 ||
      ![...p.inputs].every((x) => draftInput(x, i)) ||
      new Set(p.inputs).size !== p.inputs.length
    )
      return null;
    return { program: p.program, args: [...p.args], inputs: [...p.inputs] };
  };
  if (hostDraftExact(v, ["steps"])) {
    if (!Array.isArray(v.steps) || v.steps.length < 2 || v.steps.length > 6) return null;
    const steps = [...v.steps].map(step);
    return steps.every(Boolean) ? { steps } : null;
  }
  return step(v, 0);
}
export function hostShellProposal(v) {
  if (
    !hostDraftExact(v, ["version", "type", "status", "source", "spec"]) ||
    v.version !== 1 ||
    v.type !== "host-shell-proposal" ||
    v.status !== "draft-not-executed"
  )
    return null;
  const s = v.source;
  if (
    !hostDraftExact(s, ["agent", "workspace", "cwd"]) ||
    !hostDraftIdentity(s.agent) ||
    !hostDraftIdentity(s.workspace) ||
    !hostDraftRoot(s.cwd)
  )
    return null;
  const spec = proposalSpec(v.spec);
  if (!spec) return null;
  const canonical = {
    version: 1,
    type: "host-shell-proposal",
    status: "draft-not-executed",
    source: { agent: s.agent, workspace: s.workspace, cwd: s.cwd },
    spec,
  };
  return new TextEncoder().encode(JSON.stringify(canonical)).length <= 32000 ? canonical : null;
}

export function parseHostShellProposal(raw) {
  if (typeof raw !== "string" || raw.length > 32000) return null;
  try {
    return hostShellProposal(JSON.parse(raw));
  } catch {
    return null;
  }
}

// The local inbox is owner-only and narrower than the manual paste format.
// A list row is display data; it is never a Host Shell plan or permission.
export const inboxHex = (s) => typeof s === "string" && /^[a-f0-9]{32}$/.test(s);
export const inboxAscii = (s) => typeof s === "string" && /^[\x20-\x7e]*$/.test(s);
export const inboxSource = (s, root) =>
  hostDraftExact(s, ["agent", "workspace", "cwd"]) &&
  hostDraftIdentity(s.agent) &&
  hostDraftIdentity(s.workspace) &&
  hostDraftRoot(s.cwd) &&
  inboxAscii(s.cwd) &&
  s.cwd === root;
export const sameInboxSource = (a, b) =>
  a.agent === b.agent && a.workspace === b.workspace && a.cwd === b.cwd;
export function hostShellInboxView(value, project) {
  if (
    !project?.shared ||
    !keyOk(project.key) ||
    !hostDraftRoot(project.root) ||
    !hostDraftExact(value, ["execution_supported", "scopes"]) ||
    value.execution_supported !== false ||
    !Array.isArray(value.scopes) ||
    value.scopes.length > 16
  )
    return null;
  const scopes = [],
    ids = new Set(),
    sources = new Set();
  for (const row of value.scopes) {
    if (
      !hostDraftExact(row, ["scope", "project", "source", "requests", "remaining"]) ||
      !inboxHex(row.scope) ||
      ids.has(row.scope) ||
      row.project !== project.key ||
      !inboxSource(row.source, project.root) ||
      !Array.isArray(row.requests) ||
      row.requests.length > 4 ||
      !Number.isInteger(row.remaining) ||
      row.remaining < 0 ||
      row.remaining + row.requests.length > 16
    )
      return null;
    const source = { agent: row.source.agent, workspace: row.source.workspace, cwd: row.source.cwd },
      sourceKey = JSON.stringify(source);
    if (sources.has(sourceKey)) return null;
    ids.add(row.scope);
    sources.add(sourceKey);
    const requests = [],
      seen = new Set();
    for (const entry of row.requests) {
      if (
        !hostDraftExact(entry, ["request_id", "proposal"]) ||
        !inboxHex(entry.request_id) ||
        seen.has(entry.request_id)
      )
        return null;
      const proposal = hostShellProposal(entry.proposal);
      if (
        !proposal ||
        !sameInboxSource(proposal.source, source) ||
        !proposalSteps(proposal.spec).every((s) => s.args.every(inboxAscii))
      )
        return null;
      seen.add(entry.request_id);
      requests.push({ request_id: entry.request_id, proposal });
    }
    scopes.push({ scope: row.scope, project: row.project, source, requests, remaining: row.remaining });
  }
  return scopes;
}

// Exact owner-display data only. Independently bind the view to the current
// catalog row and configured shared base project; no proposal is executable.
export const exact = (v, keys) =>
  !!v &&
  typeof v === "object" &&
  !Array.isArray(v) &&
  Object.keys(v).length === keys.length &&
  keys.every((k) => Object.hasOwn(v, k));
export const lowerHex = (s, n) => typeof s === "string" && s.length === n && /^[a-f0-9]+$/.test(s);
export const vmName = (s) => typeof s === "string" && /^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/.test(s);
export const generation = (n) => Number.isSafeInteger(n) && n > 0;
export const ascii = (s, max) => typeof s === "string" && s.length <= max && /^[\x20-\x7e]*$/.test(s);
export function targetPath(s) {
  if (typeof s !== "string" || !s.startsWith("/home/ubuntu/projects/")) return false;
  const leaf = s.slice("/home/ubuntu/projects/".length);
  return (
    !!leaf &&
    leaf !== "." &&
    leaf !== ".." &&
    !/[\/\\\p{Cc}\p{Cf}\p{Cs}]/u.test(leaf) &&
    new TextEncoder().encode(leaf).length <= 255
  );
}
export function specView(spec, id) {
  const data = proposalSpec(spec, inboxAscii);
  return data && JSON.stringify({ version: 1, op: "submit", request_id: id, spec: data }).length <= 32000
    ? data
    : null;
}
export function vmShellProposalView(reply, expected) {
  if (
    !exact(expected, ["vm", "generation", "project", "target"]) ||
    !vmName(expected.vm) ||
    !generation(expected.generation) ||
    !lowerHex(expected.project, 16) ||
    !targetPath(expected.target) ||
    !exact(reply, [
      "source",
      "source_chat_verified",
      "execution_supported",
      "vm",
      "generation",
      "project",
      "target",
      "requests",
      "remaining",
    ]) ||
    reply.source !== "unverified-vm-workload" ||
    reply.source_chat_verified !== false ||
    reply.execution_supported !== false ||
    reply.vm !== expected.vm ||
    reply.generation !== expected.generation ||
    reply.project !== expected.project ||
    reply.target !== expected.target ||
    !Array.isArray(reply.requests) ||
    reply.requests.length > 4 ||
    !Number.isInteger(reply.remaining) ||
    reply.remaining < 0 ||
    reply.remaining + reply.requests.length > 16
  )
    return null;
  const entries = [],
    seen = new Set();
  for (const row of reply.requests) {
    if (
      !exact(row, ["request_id", "status", "spec"]) ||
      !lowerHex(row.request_id, 32) ||
      seen.has(row.request_id) ||
      row.status !== "draft-not-executed"
    )
      return null;
    const spec = specView(row.spec, row.request_id);
    if (!spec) return null;
    entries.push({
      requestId: row.request_id,
      status: "draft-not-executed",
      statusLabel: "Запрос · в очереди",
      spec,
    });
    seen.add(row.request_id);
  }
  return {
    vm: expected.vm,
    generation: expected.generation,
    project: expected.project,
    target: expected.target,
    title: "Запрос Host Shell от VM " + expected.vm,
    contextLabel:
      "Поколение " + expected.generation + " · проект " + expected.project + " · " + expected.target,
    sourceLabel: "Непроверенный процесс VM. Чат или агент не установлен.",
    notice: "Запрос в очереди. Сам по себе не запускает команды и не даёт прав на файлы.",
    executionSupported: false,
    remaining: reply.remaining,
    requests: entries,
  };
}

export function vmProposalProjects(catalog, vm) {
  if (
    catalog?.qemu?.capabilities?.vm_shell_proposals !== true ||
    !vmName(vm?.name) ||
    !Array.isArray(vm.mounts) ||
    !Array.isArray(catalog.projects)
  )
    return [];
  const candidates = [];
  for (const m of vm.mounts) {
    if (
      m?.common === true ||
      !lowerHex(m?.key, 16) ||
      m.filters?.private !== true ||
      !["read-only", "read-write"].includes(m.mode) ||
      vm.mounts.filter((x) => x?.key === m.key).length !== 1
    )
      continue;
    const matches = catalog.projects.filter((p) => p?.key === m.key);
    const p = matches[0];
    if (
      matches.length !== 1 ||
      p.shared !== true ||
      !hostDraftRoot(p.root) ||
      !targetPath(p.target) ||
      p.target !== "/home/ubuntu/projects/" + p.root.split("/").at(-1)
    )
      continue;
    candidates.push({ key: p.key, root: p.root, target: p.target, mode: m.mode });
  }
  return candidates;
}
export function vmProposalContext(catalog, vm) {
  const b = vm?.shell_proposal;
  if (
    vm?.state !== "Running" ||
    !exact(b, ["status", "source", "generation", "project", "execution_supported"]) ||
    b.status !== "bound-not-executable" ||
    b.source !== "unverified-vm-workload" ||
    b.execution_supported !== false ||
    !generation(b.generation)
  )
    return null;
  const p = vmProposalProjects(catalog, vm).find((p) => p.key === b.project);
  return p
    ? { vm: vm.name, generation: b.generation, project: p.key, target: p.target, root: p.root, mode: p.mode }
    : null;
}
export const ownerTextLimit = 4096;
export const ownerTextAllowed = (s) => typeof s === "string" && !/[^ -~А-Яа-яЁё\n\t]/u.test(s);
export function validOwnerText(s) {
  return ownerTextAllowed(s) && !!s.trim() && new TextEncoder().encode(s).length <= ownerTextLimit;
}
// A visible draft only: unsupported characters are escaped, never silently
// interpreted. The owner can edit or discard the bounded prefix before sending.
export function ownerOutputExcerpt(s) {
  const encoder = new TextEncoder();
  let value = "",
    size = 0,
    truncated = false,
    escaped = false;
  for (const ch of s.replaceAll("\r\n", "\n")) {
    const part = ownerTextAllowed(ch) ? ch : "\\u{" + ch.codePointAt(0).toString(16) + "}";
    const n = encoder.encode(part).length;
    if (size + n > ownerTextLimit) {
      truncated = true;
      break;
    }
    escaped ||= part !== ch;
    value += part;
    size += n;
  }
  return { value, truncated, escaped };
}
// Only backend observations can mark a setup step ready. Invalid or
// incomplete replies never become a positive receipt in the UI.
export function checkedSetup(value) {
  if (
    !exactProposal(value, ["qemu", "image_tool", "ssh", "curl", "ubuntu", "paseo"]) ||
    ![value.qemu, value.image_tool, value.ssh, value.curl].every((v) => typeof v === "boolean") ||
    !["ready", "missing", "invalid"].includes(value.ubuntu) ||
    !["ready", "missing", "invalid", "unsupported"].includes(value.paseo)
  )
    return null;
  return value;
}
// Installed-file metadata is not proof of a live connection or publisher signature.
export function checkedHostPaseo(value) {
  const path = (p) =>
    typeof p === "string" &&
    p.startsWith("/") &&
    new TextEncoder().encode(p).length <= 4096 &&
    !/[\x00-\x1f\x7f]/.test(p) &&
    !p.split("/").some((x) => x === "." || x === "..");
  const installation = (p) =>
    exactProposal(p, ["path", "kind", "version"]) &&
    path(p.path) &&
    ["desktop-app", "npm-cli"].includes(p.kind) &&
    typeof p.version === "string" &&
    /^[0-9][A-Za-z0-9.+-]{0,79}$/.test(p.version);
  if (
    !exactProposal(value, ["platform", "selection_supported", "selected", "candidates", "connection"]) ||
    !["macos", "linux", "windows", "unsupported"].includes(value.platform) ||
    typeof value.selection_supported !== "boolean" ||
    value.connection !== "not-checked" ||
    !Array.isArray(value.candidates) ||
    value.candidates.length > 8 ||
    !value.candidates.every(installation) ||
    new Set(value.candidates.map((c) => c.path)).size !== value.candidates.length
  )
    return null;
  if (value.selected !== null) {
    const p = value.selected;
    if (p?.state === "selected") {
      if (
        !exactProposal(p, ["state", "path", "version", "kind"]) ||
        !installation({ path: p.path, kind: p.kind, version: p.version })
      )
        return null;
    } else if (p?.state !== "invalid" || !exactProposal(p, ["state", "path"]) || !path(p.path)) return null;
  }
  if (
    value.selection_supported !== ["macos", "linux"].includes(value.platform) ||
    (!value.selection_supported && (value.selected !== null || value.candidates.length))
  )
    return null;
  return value;
}
