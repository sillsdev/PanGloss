import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const pkgRoot = path.resolve(here, "..");
const repoRoot = path.resolve(pkgRoot, "..", "..");

describe("@pangloss/client package metadata & build output", () => {
  it("keeps version locked to rust/Cargo.toml", () => {
    const pkg = JSON.parse(readFileSync(path.join(pkgRoot, "package.json"), "utf8"));
    const cargo = readFileSync(path.join(repoRoot, "rust", "Cargo.toml"), "utf8");
    const match = cargo.match(/^version\s*=\s*"([^"]+)"/m);
    assert.ok(match, "expected version in rust/Cargo.toml");
    assert.equal(pkg.version, match[1]);
  });

  it("copies service-types/index.d.ts byte-for-byte into dist/service-types.d.ts", () => {
    const src = readFileSync(path.join(repoRoot, "packages", "service-types", "index.d.ts"));
    const built = readFileSync(path.join(pkgRoot, "dist", "service-types.d.ts"));
    assert.ok(src.equals(built));
  });

  it("declares valid subpath exports that all resolve", async () => {
    const pkg = JSON.parse(readFileSync(path.join(pkgRoot, "package.json"), "utf8"));
    assert.equal(pkg.dependencies, undefined);
    for (const [subpath, target] of Object.entries(pkg.exports)) {
      const jsPath = path.join(pkgRoot, target.default);
      const dtsPath = path.join(pkgRoot, target.types);
      assert.ok(readFileSync(jsPath, "utf8").length >= 0, `${subpath} default missing`);
      const dts = readFileSync(dtsPath, "utf8");
      assert.ok(dts.length > 0, `${subpath} types empty`);
      assert.equal(
        /from\s+["'][^"']+\.d\.ts["']/.test(dts),
        false,
        `${subpath} types must use .js specifiers for NodeNext`,
      );
      await import(jsPath);
    }
  });
});
