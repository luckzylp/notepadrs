// Build the benchmark binary for fast-anything verification trials.
// Cross-platform replacement for scripts/fa-build.cmd; keeps the built binary at
// the repository root so fast.toml workloads can run it from a private checkout.
import { existsSync, statSync, utimesSync, copyFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { homedir } from 'node:os';
import { join } from 'node:path';

const builtName = process.platform === 'win32' ? 'notepadrs-bench.exe' : 'notepadrs-bench';
// fast.toml intentionally invokes the artifact with an .exe suffix on every
// platform: on Unix the ELF/Mach-O binary runs fine under that name, and the
// direct filename keeps fast-anything from mistaking the workload for Node.
const workloadExe = 'notepadrs-bench.exe';
const cargo = process.env.CARGO || candidateCargo();

function candidateCargo() {
  const fallback = join(homedir(), '.cargo', 'bin', process.platform === 'win32' ? 'cargo.exe' : 'cargo');
  return existsSync(fallback) ? fallback : 'cargo';
}

// A shared CARGO_TARGET_DIR can make cargo treat another checkout's artifact as
// fresh; bump the crate root mtime so notepadrs itself is always recompiled.
try {
  const now = new Date();
  utimesSync('src/lib.rs', now, now);
} catch {
  // Let cargo report a missing source if this checkout is unusual.
}

const result = spawnSync(cargo, ['build', '--release', '--bin', 'notepadrs-bench'], { stdio: 'inherit' });
if (result.error) {
  console.error('fast-anything build: ' + result.error.message);
  process.exit(1);
}
if (result.status !== 0) process.exit(result.status ?? 1);

const targetDir = process.env.CARGO_TARGET_DIR || 'target';
const built = join(targetDir, 'release', builtName);
if (!existsSync(built) || !statSync(built).isFile()) {
  console.error('fast-anything build: missing ' + built);
  process.exit(1);
}
copyFileSync(built, workloadExe);
