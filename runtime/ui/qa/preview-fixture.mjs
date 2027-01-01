const key = "c".repeat(16);
export const catalog = {
  projects: [{ key, root: "/work/atlas", shared: true, sessions: {} }],
  project_groups_active: true,
  common_folders: [{ key: "f".repeat(16), root: "/work/shared", mode: "read-only", available: true }],
  project_groups: [
    {
      name: "Atlas",
      id: "e".repeat(32),
      enabled: true,
      folders: [{ key, mode: "read-write", root: "/work/atlas", available: true, main: true }],
      git_state: { git: true, repository_writable: true },
    },
  ],
  qemu: {
    available: true,
    image_ready: false,
    errors: [],
    capabilities: {
      vm_defaults: true,
      onboarding: true,
      project_groups: true,
      local_ssh: true,
      persistent_vm_preferences: true,
      vm_environment: true,
      lyra_filter: true,
      host_command: true,
      image_prepare: true,
      paseo_host_selection: true,
      paseo_package_stage: true,
      paseo_connection: true,
    },
    regions: {
      utc: { locale: "C", city: "UTC", zone: "Etc/UTC" },
      local: { locale: "de_DE", country: "Germany", city: "Berlin", zone: "Europe/Berlin" },
    },
    vms: [
      {
        name: "lyra-qemu-atlas",
        state: "Running",
        console: true,
        network: "offline",
        cpus: 4,
        memory_mib: 4096,
        disk_gib: 24,
        mounts: [],
        preferences: {},
        local_ssh: null,
      },
    ],
  },
};
export const setup = { qemu: true, image_tool: true, ssh: true, curl: true, ubuntu: "missing", paseo: "missing" };
export const replies = {
  catalog: catalog,
  "onboarding-status": setup,
  "paseo-host-status": {
    platform: "macos",
    selection_supported: true,
    selected: null,
    candidates: [],
    connection: "not-checked",
  },
  "release-update-status": { state: "enrolled", automatic: false, current: "1.2.0", highest: "1.2.0" },
  "qemu-console-open": { terminal: "1".repeat(32) },
  "qemu-console-output": { output: "T0s=", cursor: 2, exit: null },
  "qemu-console-input": {},
  "qemu-base-prepare": { image_ready: true, verified: false },
  "qemu-resource-save": {},
  "project-group-rename": {},
  "release-auto-configure": {},
  "host-command-prepare": { ticket: "demo", review: { program: "/bin/cat", args: ["input0"], inputs: [] } },
  "host-command-cancel": { status: "cancelled" },
};
