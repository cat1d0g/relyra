export const regions = ["EU", "RU"];
const family = address => address.includes(":") ? "IPv6" : "IPv4";

export function regionalTags(row) {
  return row.regions?.map(region => family(row.source) + "-" + region) || [];
}

// Resolve all slots before changing any rule. If EU and RU exchange addresses
// or a shared exit splits, each region keeps its own action.
export function refreshExternal(rows, observations, linkExisting, newAction="auto") {
  const local = new Map(rows.filter(r => !r.external).map(r => [r.source.trim(),r]));
  const updates = observations.filter(o => linkExisting || !local.has(o.source));
  const consumed = new Set(), groups = new Map();
  let changed = 0, conflict = false;
  for (const kind of ["IPv4","IPv6"]) {
    const found = updates.filter(o => family(o.source) === kind);
    if (!found.length) continue;
    const saved = rows.filter(r => r.external && family(r.source) === kind);
    const legacy = saved.find(r => !r.regions?.length);
    // Previous releases checked a single non-regional service. Match by
    // address first. Otherwise let the EU check replace the old slot.
    const unbound = found.filter(o => !saved.some(r => r.regions?.includes(o.region)));
    const legacyRegion = legacy && (unbound.find(o => o.source === legacy.source)?.region
      || unbound.find(o => o.region === "EU")?.region);
    for (const region of regions) {
      const previous = saved.find(r => r.regions?.includes(region))
        || (region === legacyRegion ? legacy : undefined);
      const source = found.find(o => o.region === region)?.source || previous?.source;
      if (!source) continue;
      if (previous) consumed.add(previous);
      if (previous && (source !== previous.source || !previous.regions?.length)) changed++;
      if (!groups.has(source)) groups.set(source, { regions: [], rules: [] });
      const group = groups.get(source);
      group.regions.push(region);
      if (previous) group.rules.push(previous);
    }
    // A prior RU-only check may have left an unassigned 0.1.18 row.
    // Fold it into the matching address if RU later starts reporting it.
    if (legacy && !consumed.has(legacy) && groups.has(legacy.source)) {
      consumed.add(legacy);
      groups.get(legacy.source).rules.push(legacy);
    }
  }

  const replacements = new Map(), extra = [];
  for (const [source, group] of groups) {
    const match = local.get(source);
    if (match) consumed.add(match);
    const base = match || group.rules.find(r => r.source === source) || group.rules[0];
    const row = { action:newAction, replacement:"", ...base, source, tag:"IP", external:true, regions:group.regions };
    if (!match && group.rules.some(r => r.action !== row.action || r.replacement !== row.replacement)) {
      // One source cannot have two actions. Avoid exposing a value while
      // the owner reviews the merged draft.
      row.action = "hide";
      row.replacement = "";
      conflict = true;
    }
    if (base && !replacements.has(base)) replacements.set(base, row);
    else {
      delete row.id;
      extra.push(row);
    }
  }
  const next = rows.filter(r => !consumed.has(r) || replacements.has(r)).map(r => replacements.get(r) || r);
  return { rows:next.concat(extra), added:extra.length, changed, conflict };
}
