import { build } from "esbuild";
import { writeFile, readFile } from "node:fs/promises";
import { basename } from "node:path";
import { fileURLToPath } from "node:url";

const dir = new URL("./", import.meta.url);
const reactLicenses = await Promise.all(["react", "react-dom", "scheduler"].map(name =>
  readFile(new URL("node_modules/"+name+"/LICENSE",dir),"utf8")));
const notice = "/* React, React DOM, Scheduler - third-party licenses\n" +
  [...new Set(reactLicenses)].join("\n") + "*/";
const { outputFiles, metafile } = await build({
  absWorkingDir: fileURLToPath(dir),
  entryPoints: ["src/main.jsx"],
  bundle: true,
  format: "esm",
  jsx: "automatic",
  charset: "utf8",
  target: "es2022",
  minify: true,
  legalComments: "inline",
  banner: { js: notice },
  outfile: "app.js",
  write: false,
  define: { "process.env.NODE_ENV": '"production"' },
  metafile: true,
});
const shipped = new Map([
  ["app.js", "app.js"],
  ["app.css", "style.css"],
]);
if (
  outputFiles.length !== shipped.size ||
  outputFiles.some((file) => !shipped.has(basename(file.path))) ||
  Object.values(metafile.outputs).some((output) =>
    output.imports.some((dependency) => !dependency.path.startsWith("#")),
  )
) {
  throw Error("Unexpected UI artifact or external dependency");
}
for (const file of outputFiles) {
  const path = new URL(shipped.get(basename(file.path)), dir);
  if (process.argv.includes("--check")) {
    if (!(await readFile(path)).equals(file.contents))
      throw Error("Stale " + basename(path.pathname) + ". Run npm run build.");
  } else await writeFile(path, file.contents);
}
