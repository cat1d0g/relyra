// Recognition of modes is deliberately limited to Lyra's known full-access IDs.
// This file never modifies agent modes, permission policies or provider options.
const fullscreen = {
  codex: "full-access", antigravity: "full-access", claude: "bypassPermissions",
  copilot: "allow-all", omp: "full"
};
export function isFullMode(provider, id) {
  return typeof id === "string" && fullscreen[provider] === id;
}

export class ModeHistory {
  #rows = new Map();
  #hosts = new Set();
  online(host) { this.#hosts.add(host); }
  disconnect(host) {
    this.#hosts.delete(host);
    for (const [key, row] of this.#rows) {
      if (row.host === host && row.state !== "varied") this.#rows.set(key, {...row,state:"unknown"});
    }
  }
  begin(host, agent) {
    const key=host+":"+agent.id;
    if (!this.#hosts.has(host)) return;
    if (!this.#rows.has(key)) this.#rows.set(key,{host,state:"pending"});
    this.observe(host,agent);
  }
  restore(host, agent) {
    const key=host+":"+agent.id;
    const previous=this.#rows.get(key);
    const stored=agent.metadata?.["lyra.mode-history"];
    if(stored==="varied") {this.#rows.set(key,{host,state:"varied"}); return true;}
    if(stored==="tracking" && (!previous || previous.state==="unknown") && this.#hosts.has(host)) {this.#rows.set(key,{host,state:"pending"});}
    return this.observe(host,agent);
  }
  needsPersist(host,agent) {return this.#rows.get(host+":"+agent.id)?.state==="varied" && agent.metadata?.["lyra.mode-history"]==="tracking";}
  observe(host, agent) {
    const key=host+":"+agent.id;
    const r=this.#rows.get(key);
    if (!r || r.state==="varied" || r.state==="unknown") return false;
    const id=agent.currentModeId;
    if (!id) {
      if (r.state==="full") {r.state="unknown"; return true;}
      return false;
    }
    const next=isFullMode(agent.provider,id)?"full":"varied";
    if (r.state===next) return false;
    r.state=next; return true;
  }
  hidden(host, agent) {
    return this.#hosts.has(host) && this.#rows.get(host+":"+agent.id)?.state==="full" &&
      isFullMode(agent.provider,agent.currentModeId);
  }
}
