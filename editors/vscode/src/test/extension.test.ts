// Tests the extension in a VS Code instance. The server executable must be in the server directory (npm run copy-server).

import * as assert from 'assert';
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import type { ServerController } from '../extension';

const EXTENSION_ID = 'tree-sitter-sas.tree-sitter-sas-language-client';

/**
 * Activates the extension and returns its controller.
 *
 * @return The controller that activate returned.
 */
async function activateExtension(): Promise<ServerController> {
  const extension = vscode.extensions.getExtension<ServerController>(EXTENSION_ID);
  assert.ok(extension, `${EXTENSION_ID} is not installed in the test instance`);
  return extension.activate();
}

/**
 * Waits until the diagnostics of a document have exactly the codes and fails after the time limit.
 *
 * @param uri The URI of the document.
 * @param codes The codes in alphabetical order.
 * @param description The text of the failure.
 */
async function waitForCodes(uri: vscode.Uri, codes: string[], description: string): Promise<void> {
  const found = (): string[] => vscode.languages.getDiagnostics(uri).map((diagnostic) => String(diagnostic.code)).sort();
  const started = Date.now();
  while (JSON.stringify(found()) !== JSON.stringify(codes)) {
    if (Date.now() - started > 5000) {
      assert.deepStrictEqual(found(), codes, description);
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

suite('extension', () => {
  test('registers the sas, ds2 and casl languages', async () => {
    const languages = await vscode.languages.getLanguages();
    for (const language of ['sas', 'ds2', 'casl']) {
      assert.ok(languages.includes(language), `${language} is not registered`);
    }
  });

  test('starts the included server', async () => {
    await vscode.workspace.openTextDocument({ language: 'sas', content: 'data a; x = 1; run;\n' });
    const controller = await activateExtension();
    assert.ok(controller.isRunning(), 'the language client is not running');
  });

  test('restarts the server with the restart command', async () => {
    const controller = await activateExtension();
    const commands = await vscode.commands.getCommands(true);
    assert.ok(commands.includes('sasLanguageServer.restart'));
    await vscode.commands.executeCommand('sasLanguageServer.restart');
    assert.ok(controller.isRunning(), 'the language client is not running after the restart');
  });

  test('stays stopped without an exception when sasLanguageServer.path names a missing executable', async () => {
    const controller = await activateExtension();
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    try {
      await configuration.update('path', '/nonexistent/sas-language-server', vscode.ConfigurationTarget.Global);
      await controller.restart();
      assert.ok(!controller.isRunning(), 'the language client is running with a missing executable');
    } finally {
      await configuration.update('path', undefined, vscode.ConfigurationTarget.Global);
      await controller.restart();
    }
    assert.ok(controller.isRunning(), 'the language client is not running after the setting is removed');
  });

  test('declares the procedure settings with their defaults', () => {
    const extension = vscode.extensions.getExtension(EXTENSION_ID);
    assert.ok(extension, `${EXTENSION_ID} is not installed in the test instance`);
    const properties = extension.packageJSON.contributes.configuration.properties;
    const declared = (key: string): unknown[] => {
      const property = properties[`sasLanguageServer.${key}`];
      return [property?.type, property?.default];
    };
    assert.deepStrictEqual(declared('procedures'), ['array', []]);
    assert.deepStrictEqual(declared('procedureOptions'), ['object', {}]);
    assert.deepStrictEqual(declared('diagnostics.procedureOptions'), ['boolean', true]);
  });

  test('passes the procedure settings to the language server', async () => {
    const controller = await activateExtension();
    const content = 'proc print data=sashelp.class zzbogus=1; run;\nproc notaproc x=1; run;\n';
    const { uri } = await vscode.workspace.openTextDocument({ language: 'sas', content });
    await waitForCodes(uri, ['SAS013', 'SAS034'], 'the default settings');
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    const set = (key: string, value: unknown): Thenable<void> =>
      configuration.update(key, value, vscode.ConfigurationTarget.Global);
    try {
      await set('procedures', ['notaproc']);
      await waitForCodes(uri, ['SAS034'], 'the procedures setting');
      await set('procedures', undefined);
      await set('diagnostics.procedureOptions', false);
      await waitForCodes(uri, ['SAS013'], 'diagnostics.procedureOptions set to false');
      await set('diagnostics.procedureOptions', undefined);
      await waitForCodes(uri, ['SAS013', 'SAS034'], 'the settings are removed');
      await set('procedureOptions', { print: ['zzbogus'] });
      await waitForCodes(uri, ['SAS013'], 'the procedureOptions setting');
      // A new client receives the settings in its initialization options.
      await controller.restart();
      await waitForCodes(uri, ['SAS013'], 'the procedureOptions setting after a restart');
    } finally {
      for (const key of ['procedures', 'procedureOptions', 'diagnostics.procedureOptions']) {
        // A setting that the extension does not contribute cannot be removed, and the failure above is the report.
        await Promise.resolve(set(key, undefined)).catch(() => undefined);
      }
    }
  });

  test('packages LICENSE and THIRD_PARTY_NOTICES.md in the folder of the extension', async function (this: Mocha.Context) {
    // listFiles starts `npm list`, which can take longer than the limit of .vscode-test.mjs on a loaded computer.
    this.timeout(120_000);
    const extension = vscode.extensions.getExtension(EXTENSION_ID);
    assert.ok(extension, `${EXTENSION_ID} is not installed in the test instance`);
    const cwd = extension.extensionPath;
    const files = ['LICENSE', 'THIRD_PARTY_NOTICES.md'];
    // A copy that an earlier run left would pass the test, so each copy that git does not track is removed.
    for (const file of files) {
      if (execFileSync('git', ['ls-files', '--', file], { cwd, encoding: 'utf8' }) === '') {
        fs.rmSync(path.join(cwd, file), { force: true });
      }
    }
    // The Node scripts of vscode:prepublish copy files into the folder before vsce packages it.
    const prepublish = String(extension.packageJSON.scripts['vscode:prepublish']);
    for (const script of prepublish.match(/(?<=node )[^\s&]+\.[cm]?js/g) ?? []) {
      execFileSync(process.execPath, [script], { cwd, env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' } });
    }
    // Loaded here, so that a failure to load vsce fails only this test.
    const { listFiles } = await import('@vscode/vsce');
    const packaged = await listFiles({ cwd });
    for (const file of files) {
      assert.ok(packaged.includes(file), `the package does not hold ${file}`);
      const original = fs.readFileSync(path.resolve(cwd, '../..', file), 'utf8');
      assert.strictEqual(fs.readFileSync(path.join(cwd, file), 'utf8'), original, `${file} is not the repository file`);
    }
  });
});
