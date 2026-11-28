// Checks every GLB in a folder with the Khronos glTF validator.
// Exits with an error if any file has an error or a warning.
//
// Usage: node validate.mjs <folder with .glb files>

import fs from "node:fs";
import path from "node:path";
import validator from "gltf-validator";

const dir = process.argv[2];
if (!dir) {
  console.error("usage: node validate.mjs <folder with .glb files>");
  process.exit(2);
}

const files = fs.readdirSync(dir).filter((name) => name.endsWith(".glb")).sort();
if (files.length === 0) {
  console.error(`error: no .glb files in ${dir}`);
  process.exit(1);
}

const totals = { files: 0, errors: 0, warnings: 0, infos: 0, hints: 0 };
const codes = new Map();
const examples = [];

for (const name of files) {
  const bytes = new Uint8Array(fs.readFileSync(path.join(dir, name)));
  const report = await validator.validateBytes(bytes, { maxIssues: 0 });
  totals.files += 1;
  totals.errors += report.issues.numErrors;
  totals.warnings += report.issues.numWarnings;
  totals.infos += report.issues.numInfos;
  totals.hints += report.issues.numHints;
  for (const message of report.issues.messages) {
    codes.set(message.code, (codes.get(message.code) ?? 0) + 1);
  }
  const serious = report.issues.messages.filter((message) => message.severity <= 1);
  if (serious.length > 0 && examples.length < 10) {
    examples.push(`${name}: ${serious[0].code} ${serious[0].message}`);
  }
  if (totals.files % 4000 === 0) console.log(`  ${totals.files} / ${files.length}`);
}

console.log(
  `Validated ${totals.files} files: ${totals.errors} errors, ${totals.warnings} warnings, ` +
    `${totals.infos} infos, ${totals.hints} hints`,
);
for (const [code, count] of [...codes].sort()) console.log(`  ${code}: ${count}`);
for (const example of examples) console.log(`  ${example}`);

process.exit(totals.errors + totals.warnings > 0 ? 1 : 0);
