import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const raw = process.argv[2];
if (!raw) {
  console.error("Usage: bun run release <version> (e.g. 0.1.2-alpha)");
  process.exit(1);
}

const version = raw.replace(/^v/, "");
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
  console.error(`Invalid semver version: "${raw}"`);
  process.exit(1);
}

const root = resolve(import.meta.dir, "..");

for (const rel of ["package.json", "src-tauri/tauri.conf.json"]) {
  const path = resolve(root, rel);
  const data = JSON.parse(readFileSync(path, "utf8"));
  data.version = version;
  writeFileSync(path, JSON.stringify(data, null, 2) + "\n");
}

const cargoPath = resolve(root, "src-tauri/Cargo.toml");
const cargo = readFileSync(cargoPath, "utf8");
const packageVersionRe = /(\[package\][\s\S]*?^version\s*=\s*)"[^"]*"/m;
if (!packageVersionRe.test(cargo)) {
  console.error("Could not find [package] version in src-tauri/Cargo.toml");
  process.exit(1);
}
writeFileSync(cargoPath, cargo.replace(packageVersionRe, `$1"${version}"`));

console.log(`Updated version to ${version} in:`);
console.log("  - package.json");
console.log("  - src-tauri/tauri.conf.json");
console.log("  - src-tauri/Cargo.toml");
console.log(`\nNext:\n  git commit -am "chore: release v${version}"\n  git tag v${version}\n  git push origin main --tags`);
