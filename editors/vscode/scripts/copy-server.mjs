// Copies the sas-language-server executable from a Cargo output directory into the server directory of the extension.
// Usage: node scripts/copy-server.mjs [cargo-output-directory]. The default directory is target/debug of the repository.

import { chmodSync, copyFileSync, existsSync, mkdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const extension = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const repository = resolve(extension, '../..');
const executable = process.platform === 'win32' ? 'sas-language-server.exe' : 'sas-language-server';
const source = join(process.argv[2] ? resolve(process.argv[2]) : join(repository, 'target', 'debug'), executable);
const target = join(extension, 'server', executable);

if (!existsSync(source)) {
  console.error(`${source} does not exist. Build it with: cargo build`);
  process.exit(1);
}
mkdirSync(dirname(target), { recursive: true });
copyFileSync(source, target);
chmodSync(target, 0o755);
console.log(`copied ${source} to ${target}`);
