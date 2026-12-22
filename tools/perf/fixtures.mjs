// Generates the inputs for openAE's performance check.
//
//   node tools/perf/fixtures.mjs [out dir]      (default: target/perf-fixtures)
//
// Writes:
//   files/big.rs          a 50k-line Rust file
//   files/minified.json   a 5 MB JSON file on one line
//   files/many/           a folder with 20k files in it
//   repo/                 a git repo with 100k committed files, a few changed
//
// Open `files` in openAE for the first three and `repo` for git status. Existing
// fixtures are kept; delete the out dir to make them again.

import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const out = path.resolve(process.argv[2] ?? path.join(here, "../../target/perf-fixtures"));
const files = path.join(out, "files");
const repo = path.join(out, "repo");

/// Runs `make` unless `target` exists, and says how long it took.
function fixture(target, label, make) {
  if (fs.existsSync(target)) {
    console.log(`kept   ${label}`);
    return;
  }
  const started = Date.now();
  make();
  console.log(`made   ${label} (${((Date.now() - started) / 1000).toFixed(1)} s)`);
}

function bigRust() {
  const lines = ["//! Generated: 50k lines of ordinary Rust.", ""];
  for (let i = 0; lines.length < 50_000; i++) {
    lines.push(
      `/// Function number ${i}.`,
      `pub fn item_${i}(input: &[u32], scale: f64) -> Option<String> {`,
      `    let total: u64 = input.iter().map(|&x| u64::from(x) * ${i % 97}).sum();`,
      `    if total == 0 { return None; } // nothing to show`,
      `    let label = format!("item {} = {:.2}", ${i}, total as f64 * scale);`,
      `    Some(label)`,
      `}`,
      ``,
    );
  }
  fs.writeFileSync(path.join(files, "big.rs"), lines.slice(0, 50_000).join("\n") + "\n");
}

function minifiedJson() {
  const records = [];
  let size = 0;
  for (let i = 0; size < 5 * 1024 * 1024; i++) {
    const record = {
      id: i,
      name: `record-${i}`,
      tags: ["alpha", "beta", "gamma"].slice(0, (i % 3) + 1),
      score: (i * 7.31) % 100,
      active: i % 2 === 0,
      owner: { id: i % 500, email: `user${i % 500}@example.com` },
    };
    const text = JSON.stringify(record);
    records.push(text);
    size += text.length + 1;
  }
  fs.writeFileSync(path.join(files, "minified.json"), `[${records.join(",")}]`);
}

function manyFiles() {
  const dir = path.join(files, "many");
  fs.mkdirSync(dir, { recursive: true });
  const kinds = ["rs", "ts", "md", "json", "toml", "txt", "py", "css"];
  for (let i = 0; i < 20_000; i++) {
    const name = `file_${String(i).padStart(5, "0")}.${kinds[i % kinds.length]}`;
    fs.writeFileSync(path.join(dir, name), `file ${i}\n`);
  }
}

function bigRepo() {
  fs.mkdirSync(repo, { recursive: true });
  // 100 top folders x 10 subfolders x 100 files.
  for (let a = 0; a < 100; a++) {
    for (let b = 0; b < 10; b++) {
      const dir = path.join(repo, `pkg_${a}`, `mod_${b}`);
      fs.mkdirSync(dir, { recursive: true });
      for (let c = 0; c < 100; c++) {
        fs.writeFileSync(path.join(dir, `f${c}.txt`), `${a}/${b}/${c}\n`);
      }
    }
  }
  const git = (...args) =>
    execFileSync("git", ["-C", repo, ...args], { stdio: ["ignore", "ignore", "inherit"] });
  git("init", "-q", "-b", "main");
  // Line-ending conversion would make every add and status slower.
  git("config", "core.autocrlf", "false");
  git("add", "-A");
  git("-c", "user.name=perf", "-c", "user.email=perf@example.invalid", "commit", "-q", "-m", "fixture");
  // A few changes, so status has something to report.
  for (let a = 0; a < 5; a++) {
    fs.appendFileSync(path.join(repo, `pkg_${a}`, "mod_0", "f0.txt"), "changed\n");
  }
  fs.writeFileSync(path.join(repo, "pkg_0", "new.txt"), "untracked\n");
}

fs.mkdirSync(files, { recursive: true });
fixture(path.join(files, "big.rs"), "files/big.rs (50k lines)", bigRust);
fixture(path.join(files, "minified.json"), "files/minified.json (5 MB, one line)", minifiedJson);
fixture(path.join(files, "many"), "files/many/ (20k files)", manyFiles);
fixture(path.join(repo, ".git"), "repo/ (100k files in git)", bigRepo);
console.log(`fixtures in ${out}`);
