import { defineConfig } from '@vscode/test-cli';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export default defineConfig({
  files: 'out/test/**/*.test.js',
  version: 'stable',
  // The default user data directory inside the extension makes the IPC socket path longer than the 103 characters macOS allows.
  launchArgs: ['--disable-extensions', `--user-data-dir=${join(tmpdir(), 'sas-vscode-test')}`],
  mocha: { ui: 'tdd', timeout: 30000 },
});
