// Deletes the compiled crates in a target directory that the last build did not
// use. rust-cache restores the previous cache after a lockfile change and saves
// everything it finds, so without this every old crate version stays in the
// cache for good.
//
//   cargo test --no-run --message-format=json | node prune-rust-target.mjs target
//
// Cargo keeps each unit in <target>/<profile>/build/<package>/<hash>/ and names
// every unit the build needs, fresh or not, in its JSON messages.
import { existsSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const UNIT = /[\\/]([^\\/]+)[\\/]build[\\/]([^\\/]+)[\\/]([0-9a-f]{16})[\\/]/;

/** The `profile/package/hash` of every unit in cargo's JSON messages. */
export function usedUnits(messages) {
  const used = new Set();
  let finished = false;
  for (const line of messages.split("\n")) {
    if (!line.startsWith("{")) continue;
    const message = JSON.parse(line);
    if (message.reason === "build-finished") finished = message.success;
    const paths = [...(message.filenames ?? [])];
    if (message.out_dir) paths.push(`${message.out_dir}/`);
    for (const path of paths) {
      const unit = UNIT.exec(path);
      if (unit) used.add(unit.slice(1).join("/"));
    }
  }
  if (!finished) throw new Error("cargo did not report a successful build");
  return used;
}

/** Deletes unused units from the profiles the build used, and counts them. */
export function prune(target, used) {
  let kept = 0;
  let removed = 0;
  for (const profile of new Set([...used].map((unit) => unit.split("/")[0]))) {
    const build = join(target, profile, "build");
    if (!existsSync(build)) continue;
    for (const name of readdirSync(build)) {
      for (const hash of readdirSync(join(build, name))) {
        if (used.has(`${profile}/${name}/${hash}`)) {
          kept += 1;
        } else {
          rmSync(join(build, name, hash), { recursive: true, force: true });
          removed += 1;
        }
      }
    }
  }
  return { kept, removed };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const { kept, removed } = prune(process.argv[2], usedUnits(readFileSync(0, "utf8")));
  console.log(`Kept ${kept} compiled units and removed ${removed} unused ones.`);
}
