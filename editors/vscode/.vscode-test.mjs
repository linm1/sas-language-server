import { defineConfig } from '@vscode/test-cli';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export default defineConfig({
  files: 'out/test/**/*.test.js',
  version: 'stable',
  // The test instance opens test-workspace as its only workspace folder.
  workspaceFolder: fileURLToPath(new URL('./test-workspace', import.meta.url)),
  // The default user data directory inside the extension makes the IPC socket path longer than the 103 characters macOS allows.
  launchArgs: ['--disable-extensions', `--user-data-dir=${join(tmpdir(), 'sas-vscode-test')}`],
  mocha: { ui: 'tdd', timeout: 30000 },
});
