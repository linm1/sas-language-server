// Tests which server executable the extension runs on each operating system. The server executable must be in the
// server directory (npm run copy-server).

import * as assert from 'assert';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import { ServerController } from '../extension';

const EXTENSION_ID = 'tree-sitter-sas.tree-sitter-sas-language-client';
const EXECUTABLE = process.platform === 'win32' ? 'sas-language-server.exe' : 'sas-language-server';
// The time that a stopped server gets to exit. The language client writes the exit to the output channel of the
// controller, so the controller must not be disposed before.
const EXIT_MILLISECONDS = 2000;

/**
 * Runs a test body with a new directory whose name has spaces and characters outside ASCII, and removes the directory
 * afterwards. The removal is retried because Windows holds an executable for a moment after its process has ended.
 *
 * @param body The test body, which receives the path of the directory.
 */
async function withDirectory(body: (directory: string) => Promise<void> | void): Promise<void> {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'sas server é 空 '));
  try {
    await body(directory);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
}

/**
 * Creates a controller of an extension that is installed in a directory. The caller disposes it.
 *
 * @param directory The extension directory.
 * @return The controller.
 */
function controllerIn(directory: string): ServerController {
  const extension = { extensionPath: directory, packageJSON: { version: '0.0.0' } };
  return new ServerController({ extension } as unknown as vscode.ExtensionContext);
}

/**
 * Returns the command of the MCP server definition of an extension that is installed in a directory.
 *
 * @param directory The extension directory.
 * @return The command of the only definition.
 */
function commandIn(directory: string): string {
  const controller = controllerIn(directory);
  try {
    const definitions = controller.mcpServerDefinitions();
    assert.strictEqual(definitions.length, 1, 'the provider does not return exactly one definition');
    return definitions[0].command;
  } finally {
    controller.dispose();
  }
}

/**
 * Writes a file in the place of the included server of an extension directory.
 *
 * @param directory The extension directory.
 * @return The path of the file.
 */
function writeIncludedServer(directory: string): string {
  const server = path.join(directory, 'server', EXECUTABLE);
  fs.mkdirSync(path.dirname(server));
  fs.writeFileSync(server, '');
  return server;
}

/**
 * Returns the directory of the server that the installed extension includes.
 *
 * @return The server directory.
 */
function includedServerDirectory(): string {
  const extension = vscode.extensions.getExtension(EXTENSION_ID);
  assert.ok(extension, `${EXTENSION_ID} is not installed in the test instance`);
  return path.join(extension.extensionPath, 'server');
}

suite('executable', () => {
  test('returns the included server of a directory with spaces and characters outside ASCII', () =>
    withDirectory((directory) => {
      const server = writeIncludedServer(directory);
      assert.strictEqual(commandIn(directory), server);
    }));

  test('makes an included server without execute bits executable on Linux and macOS', () =>
    withDirectory((directory) => {
      const server = writeIncludedServer(directory);
      fs.chmodSync(server, 0o644);
      assert.strictEqual(commandIn(directory), server);
      if (process.platform === 'win32') {
        assert.ok(fs.statSync(server).isFile(), 'the included server is no longer a file');
      } else {
        assert.strictEqual(fs.statSync(server).mode & 0o755, 0o755);
      }
    }));

  test('keeps the mode of an included server that its owner can execute', () =>
    withDirectory((directory) => {
      const server = writeIncludedServer(directory);
      fs.chmodSync(server, 0o700);
      assert.strictEqual(commandIn(directory), server);
      if (process.platform === 'win32') {
        assert.ok(fs.statSync(server).isFile(), 'the included server is no longer a file');
      } else {
        assert.strictEqual(fs.statSync(server).mode & 0o777, 0o700);
      }
    }));

  test('returns sas-language-server when the extension includes no server', () =>
    withDirectory((directory) => {
      assert.strictEqual(commandIn(directory), 'sas-language-server');
    }));

  test('starts sas-language-server from the PATH when the extension includes no server', () =>
    withDirectory(async (directory) => {
      const originalPath = process.env.PATH;
      const controller = controllerIn(directory);
      try {
        process.env.PATH = `${includedServerDirectory()}${path.delimiter}${originalPath ?? ''}`;
        await controller.start();
        assert.ok(controller.isRunning(), 'the language client did not start the server of the PATH');
      } finally {
        process.env.PATH = originalPath;
        await controller.stop();
        await new Promise((resolve) => setTimeout(resolve, EXIT_MILLISECONDS));
        controller.dispose();
      }
    }));

  test('starts the server of sasLanguageServer.path, trimmed, instead of the included server', () =>
    withDirectory(async (directory) => {
      const copy = path.join(directory, EXECUTABLE);
      fs.copyFileSync(path.join(includedServerDirectory(), EXECUTABLE), copy);
      fs.chmodSync(copy, 0o755);
      const extension = vscode.extensions.getExtension<ServerController>(EXTENSION_ID);
      assert.ok(extension, `${EXTENSION_ID} is not installed in the test instance`);
      const controller = await extension.activate();
      const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
      try {
        await configuration.update('path', `  ${copy}  `, vscode.ConfigurationTarget.Global);
        await controller.restart();
        assert.strictEqual(controller.mcpServerDefinitions()[0].command, copy);
        assert.ok(controller.isRunning(), 'the language client did not start the server of the setting');
      } finally {
        await configuration.update('path', undefined, vscode.ConfigurationTarget.Global);
        // The restart stops the server of the copy, so that its directory can be removed.
        await controller.restart();
      }
      assert.ok(controller.isRunning(), 'the language client is not running after the setting is removed');
    }));
});
