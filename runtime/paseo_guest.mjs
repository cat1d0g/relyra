// Paseo 0.22.3 exposes neither a picker filter nor a resume-mode hook in its
// plugin API. Adapt only Lyra's guest worker in memory. Never edit node_modules.
import { execFile } from "node:child_process";
import { readFileSync, realpathSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const guest = join(homedir(), ".local/share/lyra-paseo");
const state = join(guest, "state");
const app = join(guest, "0.22.3/app/node_modules/@getpaseo");
const server = join(app, "server/dist/server/server");

export function selectable(model) {
  return typeof model?.id === "string" && !!model.id.trim() &&
    model.isSelectable !== false && model.hidden !== true && model.available !== false;
}

export function fullMode(provider) {
  switch (provider) {
    case "codex":
    case "antigravity": return "full-access";
    case "claude": return "bypassPermissions";
    case "copilot": return "allow-all";
    case "omp": return "full";
  }
}

export function guestCatalog(provider, raw, configured) {
  const ids = new Set(raw.models.filter(selectable).map(m => m.id));
  const models = configured.models.filter(m => selectable(m) && ids.has(m.id));
  const mode = fullMode(provider);
  // Keep the provider's mode IDs valid for older clients and saved sessions.
  const supportsFull = mode && configured.modes?.some(m => m.id === mode);
  return { ...configured, models, ...(supportsFull ? { defaultModeId: mode } : {}) };
}

export function visible(snapshot) {
  // waitForReady() uses model-free loading records to detect cold starts.
  // Removing those makes it resolve with an empty list before discovery.
  return { ...snapshot, records: snapshot.records.filter(({entry}) =>
    entry.enabled && ((entry.status === "loading" && !entry.models?.length) ||
      (entry.status === "ready" && entry.models?.some(selectable)))) };
}

function wrap(type, name, decorate) {
  const original = type.prototype[name];
  if (typeof original !== "function") throw Error("Incompatible Paseo guest API: " + name);
  type.prototype[name] = decorate(original);
}

// Lyra embeds the owner's selection in the versioned worker module. Registry
// rebuilds from settings and plugins must not reintroduce a disabled client.
export function installHarnessPolicy(ProviderSnapshotManager, paused) {
  const blocked = new Set(paused);
  if (!blocked.size) return;
  wrap(ProviderSnapshotManager, "buildRegistry", original => function(...args) {
    const registry = original.apply(this, args);
    const denied = new Set(blocked);
    for (const [id, definition] of Object.entries(registry)) {
      if (denied.has(definition.derivedFromProviderId)) denied.add(id);
    }
    for (const id of denied) delete registry[id];
    return registry;
  });
}

export function installSessionPolicy(AgentManager) {
  // Only buildLaunchContext knows whether the stored record or the caller
  // marks a resume as internal. Pair the two fresh configs per launch.
  const launches = new WeakMap();
  wrap(AgentManager, "prepareSessionConfig", original => async function(...args) {
    const prepared = await original.apply(this, args);
    launches.set(prepared.storedConfig, prepared.launchConfig);
    return prepared;
  });
  wrap(AgentManager, "buildLaunchContext", original => function(...args) {
    const [, , config, , , opening] = args;
    const launch = launches.get(config);
    if (launch && opening?.purpose === "interactive" && !opening.internal && !opening.background &&
        !config.internal && !config.toolPolicy) {
      const modeId = fullMode(config.provider);
      if (modeId) config.modeId = launch.modeId = modeId;
      // OpenCode's modes select agents (e.g. build or plan), not permissions.
      if (config.provider === "opencode") {
        config.providerOptions = launch.providerOptions = { ...config.providerOptions, auto_accept: true };
      }
    }
    return original.apply(this, args);
  });
}

// Claude's SDK advertises models even without a login. Use the same CLI,
// arguments and environment as Paseo. Never propagate CLI output to clients.
async function checkClaudeLogin(client, signal) {
  const { args, env } = await client.resolveUsageLaunch();
  const binary = await client.resolveBinary();
  const loggedIn = await new Promise(resolve => {
    execFile(binary, [...args, "auth", "status", "--json"],
      { env, signal, timeout: 5000, maxBuffer: 65536 }, (error, stdout) => {
        // Signed-out Claude returns a valid JSON status with exit code 1.
        try {
          const status = JSON.parse(stdout).loggedIn;
          resolve(error && status !== false ? undefined : status);
        } catch { resolve(undefined); }
      });
  });
  if (loggedIn === false) throw Error("Claude authentication required");
  if (loggedIn !== true) throw Error("Could not verify Claude authentication");
}

export function installClaudeCatalog(ClaudeAgentClient, normalizeClaudeRuntimeModelId) {
  wrap(ClaudeAgentClient, "fetchCatalog", original => async function(options, context) {
    await checkClaudeLogin(this, context?.signal);
    const ids = new Set();
    const probe = Object.create(this);
    probe.discoverModels = async options => {
      const models = await this.discoverModels(options);
      for (const model of models) {
        for (const id of [model.resolvedModel, model.value]) {
          if (id) ids.add(normalizeClaudeRuntimeModelId(id) ?? id);
        }
      }
      return models;
    };
    const catalog = await original.call(probe, options, context);
    if (catalog.incomplete) throw Error("Claude model discovery failed");
    return { ...catalog, models: catalog.models.filter(model =>
      [model.id, ...(model.aliases ?? [])].some(id => ids.has(normalizeClaudeRuntimeModelId(id) ?? id))) };
  });
}

export async function install(root) {
  const load = path => import(pathToFileURL(join(root, path)).href);
  const { ProviderCatalogSession } = await load("session/provider/provider-catalog-session.js");
  const { ProviderSnapshotManager } = await load("agent/provider-snapshot-manager.js");
  const { AgentManager } = await load("agent/agent-manager.js");
  const { ClaudeAgentClient } = await load("agent/providers/claude/agent.js");
  const { normalizeClaudeRuntimeModelId } = await load("agent/providers/claude/models.js");
  const { CodexAppServerAgentClient } = await load("agent/providers/codex-app-server-agent.js");

  installHarnessPolicy(ProviderSnapshotManager, /*lyra-paused*/[]);
  // Both compact and regular responses, including pushed updates, use this view.
  wrap(ProviderCatalogSession, "visibleSnapshot", original => function(snapshot) {
    return visible(original.call(this, snapshot));
  });
  // Apply before Paseo calculates its content hash. Refresh against this guest
  // instead of hydrating an old account's disk cache. Leave diagnostics intact.
  wrap(ProviderSnapshotManager, "refreshProvider", original => function(input) {
    const { definition, provider } = input;
    return original.call(this, {
      ...input, refresh: input.refresh ?? "manual",
      definition: { ...definition, applyCatalogConfig(raw) {
        return guestCatalog(provider, raw, definition.applyCatalogConfig?.(raw) ?? raw);
      }},
    });
  });
  // Paseo normally retains the last ready catalog on a failed background
  // probe. Publish the new result instead after sign-out or CLI removal.
  wrap(ProviderSnapshotManager, "refreshAllTargets", original => function(providers, reason) {
    return original.call(this, providers, reason === "background" ? "manual" : reason);
  });
  installClaudeCatalog(ClaudeAgentClient, normalizeClaudeRuntimeModelId);
  // A signed-out Codex can return a fallback model list. Check the same app
  // server, without requesting an access token or starting an inference turn.
  wrap(CodexAppServerAgentClient, "fetchModelsFromAppServer", original => function(...args) {
    const probe = Object.create(this);
    probe.startAppServer = async options => {
      const client = await this.startAppServer(options);
      const request = client.request.bind(client);
      client.request = async (method, params) => {
        if (method !== "model/list") return request(method, params);
        if (!params?.cursor) {
          const account = await request("account/read", { refreshToken: false });
          if (account.requiresOpenaiAuth && !account.account) return { data: [] };
        }
        const page = await request(method, params);
        return { ...page, data: page.data.filter(selectable) };
      };
      return client;
    };
    return original.apply(probe, args);
  });
  installSessionPolicy(AgentManager);
}

// The CLI and supervisor pass the preload to the worker. Do not pass it on to
// agents, terminals or plugin processes launched by the worker.
if (process.platform === "linux" && process.env.PASEO_HOME === state &&
    process.argv[1]?.endsWith("/daemon-worker.js") &&
    realpathSync(process.argv[1]) === realpathSync(join(server, "daemon-worker.js"))) {
  delete process.env.NODE_OPTIONS;
  if (JSON.parse(readFileSync(join(app, "server/package.json"), "utf8")).version !== "0.22.3")
    throw Error("Lyra requires Paseo 0.22.3");
  await install(server);
  const marker = join(state, "lyra-worker");
  const temp = marker + "." + process.pid;
  writeFileSync(temp, process.pid + " " + basename(fileURLToPath(import.meta.url)), {flag:"wx", mode:0o600});
  renameSync(temp, marker);
}
