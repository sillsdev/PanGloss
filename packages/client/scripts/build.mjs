import { cpSync, copyFileSync, existsSync, mkdirSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const pkgRoot = path.resolve(here, "..");
const srcDir = path.join(pkgRoot, "src");
const distDir = path.join(pkgRoot, "dist");
const serviceTypesPath = path.resolve(pkgRoot, "..", "service-types", "index.d.ts");

if (!existsSync(serviceTypesPath)) {
  throw new Error(`Missing generated service types at ${serviceTypesPath}`);
}

rmSync(distDir, { recursive: true, force: true });
mkdirSync(distDir, { recursive: true });
cpSync(srcDir, distDir, { recursive: true });
copyFileSync(serviceTypesPath, path.join(distDir, "service-types.d.ts"));
