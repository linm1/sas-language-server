// Tests the MCP server definition provider of the extension and the sasLanguageServer.lsp.enabled setting. The
// test instance opens editors/vscode/test-workspace as its only workspace folder.

import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import type { ServerController } from '../extension';

const EXTENSION_ID = 'tree-sitter-sas.tree-sitter-sas-language-client';
const EXECUTABLE = process.platform === 'win32' ? 'sas-language-server.exe' : 'sas-language-server';
const WAIT_MILLISECONDS = 10000;
// The time that the wrapper script waits before it starts the server, so that a language client start is pending.
const SLOW_START_SECONDS = 2;

/**
 * Waits for a time.
 *
 * @param milliseconds The time to wait.
 */
function sleep(milliseconds: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

/**
 * Writes a shell script that waits and then runs the included executable with its arguments. Windows has no such
 * script that the language client can start without a shell, so the function returns undefined there.
 *
 * @return The path of the script, or undefined on Windows.
 */
function slowStartWrapper(): string | undefined {
  if (process.platform === 'win32') {
    return undefined;
  }
  const server = path.join(extensionPath(), 'server', EXECUTABLE);
  const script = path.join(os.tmpdir(), `sas-language-server-slow-${process.pid}.sh`);
  const text = ['#!/bin/sh', `sleep ${SLOW_START_SECONDS}`, `exec "${server}" "$@"`, ''].join('\n');
  fs.writeFileSync(script, text, { mode: 0o755 });
  return script;
}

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
 * Returns the directory of the installed extension.
 *
 * @return The extensionPath of the extension.
 */
function extensionPath(): string {
  const extension = vscode.extensions.getExtension(EXTENSION_ID);
  assert.ok(extension, `${EXTENSION_ID} is not installed in the test instance`);
  return extension.extensionPath;
}

/**
 * Returns the only definition of the provider and fails when there is not exactly one.
 *
 * @param controller The controller of the extension.
 * @return The definition.
 */
function onlyDefinition(controller: ServerController): vscode.McpStdioServerDefinition {
  const definitions = controller.mcpServerDefinitions();
  assert.strictEqual(definitions.length, 1, 'the provider does not return exactly one definition');
  return definitions[0];
}

/**
 * Waits until a condition is true and fails after the time limit.
 *
 * @param condition The condition to check.
 * @param description The text of the failure.
 */
async function waitFor(condition: () => boolean, description: string): Promise<void> {
  const started = Date.now();
  while (!condition()) {
    if (Date.now() - started > WAIT_MILLISECONDS) {
      assert.fail(`timed out waiting until ${description}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

/**
 * Removes a user setting of the sasLanguageServer section and ignores a failure, so that a failed update in the test
 * body is the reported failure.
 *
 * @param key The key below sasLanguageServer.
 */
async function removeSetting(key: string): Promise<void> {
  try {
    await vscode.workspace.getConfiguration('sasLanguageServer').update(key, undefined, vscode.ConfigurationTarget.Global);
  } catch {
    // A setting that the extension does not contribute cannot be written or removed.
  }
}

/**
 * Returns the fields of a definition that the lsp.enabled setting must not change.
 *
 * @param definition The definition.
 * @return The label, command, args and env of the definition.
 */
function comparable(definition: vscode.McpStdioServerDefinition): object {
  return { label: definition.label, command: definition.command, args: definition.args, env: definition.env };
}

suite('mcp', () => {
  test('registers the MCP server definition provider with the included executable and the workspace folder', async () => {
    const controller = await activateExtension();
    assert.ok(controller.isMcpProviderRegistered(), 'the MCP server definition provider is not registered');
    const definition = onlyDefinition(controller);
    assert.strictEqual(definition.label, 'SAS language server');
    assert.strictEqual(definition.command, path.join(extensionPath(), 'server', EXECUTABLE));
    const folders = vscode.workspace.workspaceFolders ?? [];
    assert.strictEqual(folders.length, 1, 'the test instance has not opened test-workspace');
    assert.strictEqual(path.basename(folders[0].uri.fsPath), 'test-workspace');
    assert.deepStrictEqual(definition.args, ['--mcp', '--root', folders[0].uri.fsPath]);
    assert.strictEqual(definition.cwd, undefined, 'the definition sets a working directory');
    const extension = vscode.extensions.getExtension(EXTENSION_ID);
    assert.strictEqual(definition.version, extension?.packageJSON.version);
  });

  test('passes the log level and the settings of the language client in the environment', async () => {
    const controller = await activateExtension();
    const definition = onlyDefinition(controller);
    assert.ok(definition.env, 'the definition has no environment');
    assert.strictEqual(definition.env.SAS_LANGUAGE_SERVER_LOG, 'warn');
    const text = definition.env.SAS_LANGUAGE_SERVER_SETTINGS;
    assert.strictEqual(typeof text, 'string', 'SAS_LANGUAGE_SERVER_SETTINGS is not a string');
    const settings = JSON.parse(text as string) as Record<string, unknown>;
    assert.deepStrictEqual(Object.keys(settings).sort(), [
      'autocall',
      'diagnostics',
      'macroVariables',
      'procedureOptions',
      'procedures',
    ]);
    assert.deepStrictEqual(settings.autocall, []);
    assert.deepStrictEqual(settings.macroVariables, []);
    assert.deepStrictEqual(settings.procedures, []);
    assert.deepStrictEqual(settings.procedureOptions, {});
    assert.strictEqual((settings.diagnostics as Record<string, unknown>).procedureOptions, true);

    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    try {
      await configuration.update('macroVariables', ['outside'], vscode.ConfigurationTarget.Global);
      await configuration.update('log', 'debug', vscode.ConfigurationTarget.Global);
      const changed = onlyDefinition(controller);
      assert.ok(changed.env);
      assert.strictEqual(changed.env.SAS_LANGUAGE_SERVER_LOG, 'debug');
      const changedSettings = JSON.parse(changed.env.SAS_LANGUAGE_SERVER_SETTINGS as string) as Record<string, unknown>;
      assert.deepStrictEqual(changedSettings.macroVariables, ['outside']);
    } finally {
      await removeSetting('macroVariables');
      await removeSetting('log');
    }
    await waitFor(() => controller.isRunning(), 'the language client runs again after the log setting is removed');
  });

  test('passes the procedure settings to the MCP server', async () => {
    const controller = await activateExtension();
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    try {
      await configuration.update('procedures', ['notaproc'], vscode.ConfigurationTarget.Global);
      await configuration.update('procedureOptions', { print: ['zzbogus'] }, vscode.ConfigurationTarget.Global);
      await configuration.update('diagnostics.procedureOptions', false, vscode.ConfigurationTarget.Global);
      const text = onlyDefinition(controller).env?.SAS_LANGUAGE_SERVER_SETTINGS;
      const settings = JSON.parse(text as string) as Record<string, unknown>;
      assert.deepStrictEqual(settings.procedures, ['notaproc']);
      assert.deepStrictEqual(settings.procedureOptions, { print: ['zzbogus'] });
      assert.strictEqual((settings.diagnostics as Record<string, unknown>).procedureOptions, false);
    } finally {
      await removeSetting('procedures');
      await removeSetting('procedureOptions');
      await removeSetting('diagnostics.procedureOptions');
    }
  });

  test('uses sasLanguageServer.path as the command of the definition', async () => {
    const controller = await activateExtension();
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    try {
      await configuration.update('path', '/nonexistent/sas-language-server', vscode.ConfigurationTarget.Global);
      const definition = onlyDefinition(controller);
      assert.strictEqual(definition.command, '/nonexistent/sas-language-server');
      assert.ok(controller.isMcpProviderRegistered());
    } finally {
      await removeSetting('path');
      await controller.restart();
    }
    assert.ok(controller.isRunning(), 'the language client is not running after the setting is removed');
    assert.strictEqual(onlyDefinition(controller).command, path.join(extensionPath(), 'server', EXECUTABLE));
  });

  test('sasLanguageServer.lsp.enabled stops and starts only the language client', async () => {
    const controller = await activateExtension();
    await waitFor(() => controller.isRunning(), 'the language client runs');
    const before = comparable(onlyDefinition(controller));
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    try {
      await configuration.update('lsp.enabled', false, vscode.ConfigurationTarget.Global);
      await waitFor(() => !controller.isRunning(), 'the language client stops after lsp.enabled becomes false');
      await controller.restart();
      assert.ok(!controller.isRunning(), 'the restart started a language client while lsp.enabled is false');
      await vscode.commands.executeCommand('sasLanguageServer.restart');
      assert.ok(!controller.isRunning(), 'the restart command started a language client while lsp.enabled is false');
      assert.ok(controller.isMcpProviderRegistered(), 'the provider is not registered while lsp.enabled is false');
      assert.deepStrictEqual(comparable(onlyDefinition(controller)), before);

      await configuration.update('lsp.enabled', true, vscode.ConfigurationTarget.Global);
      await waitFor(() => controller.isRunning(), 'the language client starts after lsp.enabled becomes true');
      assert.ok(controller.isMcpProviderRegistered());
      assert.deepStrictEqual(comparable(onlyDefinition(controller)), before);
    } finally {
      await removeSetting('lsp.enabled');
    }
    await waitFor(() => controller.isRunning(), 'the language client runs after the setting is removed');
  });
  test('sasLanguageServer.lsp.enabled set to false while the client starts leaves the client stopped', async () => {
    const controller = await activateExtension();
    await waitFor(() => controller.isRunning(), 'the language client runs');
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    const wrapper = slowStartWrapper();
    try {
      // With the wrapper, the change of the path starts a client that is still pending SLOW_START_SECONDS later. On
      // Windows the restart is started without waiting, which leaves the start pending only for the start time of
      // the executable.
      const pending = wrapper
        ? configuration.update('path', wrapper, vscode.ConfigurationTarget.Global)
        : controller.restart();
      await configuration.update('lsp.enabled', false, vscode.ConfigurationTarget.Global);
      await pending;
      await sleep((SLOW_START_SECONDS + 2) * 1000);
      assert.ok(!controller.isRunning(), 'a start that was pending when lsp.enabled became false left a running client');
      assert.ok(controller.isMcpProviderRegistered(), 'the provider is not registered while lsp.enabled is false');
    } finally {
      await removeSetting('lsp.enabled');
      await removeSetting('path');
      if (wrapper) {
        fs.rmSync(wrapper, { force: true });
      }
    }
    await waitFor(() => controller.isRunning(), 'the language client runs after the settings are removed');
  });
  test('a change of only lsp.enabled fires no definition change and a change of lsp.enabled with log fires one', async () => {
    const controller = await activateExtension();
    await waitFor(() => controller.isRunning(), 'the language client runs');
    let changes = 0;
    const subscription = controller.onDidChangeMcpServerDefinitions(() => {
      changes += 1;
    });
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    const folder = (vscode.workspace.workspaceFolders ?? [])[0];
    assert.ok(folder, 'the test instance has no workspace folder');
    const settingsDirectory = path.join(folder.uri.fsPath, '.vscode');
    const settingsFile = path.join(settingsDirectory, 'settings.json');
    // What the folder had before the test, which the test restores exactly.
    const directoryExisted = fs.existsSync(settingsDirectory);
    const originalSettings = fs.existsSync(settingsFile) ? fs.readFileSync(settingsFile) : undefined;
    const originalLog = configuration.get<string>('log');
    try {
      await configuration.update('lsp.enabled', false, vscode.ConfigurationTarget.Global);
      await waitFor(() => !controller.isRunning(), 'the language client stops');
      await sleep(500);
      assert.strictEqual(changes, 0, 'a change of only lsp.enabled fired onDidChangeMcpServerDefinitions');
      await removeSetting('lsp.enabled');
      await waitFor(() => controller.isRunning(), 'the language client runs again');
      await sleep(500);
      assert.strictEqual(changes, 0, 'a change of only lsp.enabled fired onDidChangeMcpServerDefinitions');

      // One write of the settings file of the folder changes both settings in one configuration change.
      fs.mkdirSync(settingsDirectory, { recursive: true });
      const both = { 'sasLanguageServer.lsp.enabled': false, 'sasLanguageServer.log': 'debug' };
      fs.writeFileSync(settingsFile, JSON.stringify(both));
      await waitFor(
        () => vscode.workspace.getConfiguration('sasLanguageServer').get<string>('log') === 'debug',
        'the settings file of the folder is read',
      );
      await waitFor(() => changes > 0, 'the edit of lsp.enabled and log fires onDidChangeMcpServerDefinitions');
      await waitFor(() => !controller.isRunning(), 'the language client stops');
      const definition = onlyDefinition(controller);
      assert.strictEqual(definition.env?.SAS_LANGUAGE_SERVER_LOG, 'debug');
    } finally {
      subscription.dispose();
      if (originalSettings !== undefined) {
        fs.writeFileSync(settingsFile, originalSettings);
      } else {
        fs.rmSync(settingsFile, { force: true });
        if (!directoryExisted) {
          fs.rmSync(settingsDirectory, { recursive: true, force: true });
        }
      }
      await removeSetting('lsp.enabled');
    }
    await waitFor(
      () => vscode.workspace.getConfiguration('sasLanguageServer').get<string>('log') === originalLog,
      'the settings file of the folder is removed',
    );
    await waitFor(() => controller.isRunning(), 'the language client runs after the settings are removed');
  });
});
