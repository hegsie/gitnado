import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { prune, usedUnits } from "./prune-rust-target.mjs";

const OLD = "0123456789abcdef";
const NEW = "fedcba9876543210";
const RUN = "00000000deadbeef";
const DONE = JSON.stringify({ reason: "build-finished", success: true });

test("reads units from artifacts and build script runs on every platform", () => {
  const messages = [
    "warning: not JSON",
    JSON.stringify({
      reason: "compiler-artifact",
      filenames: [`/r/target/debug/build/serde/${NEW}/out/libserde.rlib`],
    }),
    JSON.stringify({
      reason: "build-script-executed",
      out_dir: `D:\\r\\target\\debug\\build\\ring\\${RUN}\\out`,
    }),
    DONE,
  ].join("\n");
  assert.deepEqual(
    [...usedUnits(messages)],
    [`debug/serde/${NEW}`, `debug/ring/${RUN}`],
  );
});

test("refuses the output of a failed or interrupted build", () => {
  assert.throws(() => usedUnits(""), /successful build/);
  assert.throws(
    () => usedUnits(JSON.stringify({ reason: "build-finished", success: false })),
    /successful build/,
  );
});

test("removes only unused units, and only from profiles the build used", () => {
  const target = mkdtempSync(join(tmpdir(), "prune-rust-target-"));
  const unit = (profile, name, hash) => join(target, profile, "build", name, hash);
  const kept = [unit("debug", "serde", NEW), unit("release", "serde", OLD)];
  const stale = [unit("debug", "serde", OLD), unit("debug", "gone", OLD)];
  for (const dir of [...kept, ...stale]) {
    mkdirSync(join(dir, "out"), { recursive: true });
  }

  assert.deepEqual(prune(target, new Set([`debug/serde/${NEW}`])), {
    kept: 1,
    removed: 2,
  });
  for (const dir of kept) assert.ok(existsSync(dir));
  for (const dir of stale) assert.ok(!existsSync(dir));
});
