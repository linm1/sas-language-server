// Tests the extension in a VS Code instance. The server executable must be in the server directory (npm run copy-server).

import * as assert from 'assert';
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
});
