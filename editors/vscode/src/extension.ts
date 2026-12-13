// Starts sas-language-server for SAS, DS2 and CASL documents and stops it when the extension is deactivated.

import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { LanguageClient, LanguageClientOptions, ServerOptions, State } from 'vscode-languageclient/node';

const LANGUAGES = ['sas', 'ds2', 'casl'];
const EXECUTABLE = process.platform === 'win32' ? 'sas-language-server.exe' : 'sas-language-server';

// The controller of the active extension, which deactivate stops so that the server receives shutdown and exit.
let active: ServerController | undefined;

/**
 * Starts, stops and restarts the language client of one extension instance.
 */
export class ServerController implements vscode.Disposable {
  private client: LanguageClient | undefined;
  private readonly outputChannel: vscode.OutputChannel;

  /**
   * @param context The context of the activated extension, used to resolve the included executable.
   */
  constructor(private readonly context: vscode.ExtensionContext) {
    this.outputChannel = vscode.window.createOutputChannel('SAS language server');
  }

  /**
   * Returns true when the language client has started and is connected to the server.
   */
  isRunning(): boolean {
    return this.client?.state === State.Running;
  }

  /**
   * Starts a language client with the executable that resolveCommand returns. The client sends the
   * sasLanguageServer settings as initialization options and again whenever they change. A failure to
   * start is reported in a notification and leaves the controller without a client.
   */
  async start(): Promise<void> {
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    const command = this.resolveCommand(configuration);
    const options = { env: { ...process.env, SAS_LANGUAGE_SERVER_LOG: configuration.get<string>('log', 'warn') } };
    const serverOptions: ServerOptions = {
      run: { command, args: ['--stdio'], options },
      debug: { command, args: ['--stdio'], options },
    };
    const clientOptions: LanguageClientOptions = {
      documentSelector: LANGUAGES.flatMap((language) => [
        { scheme: 'file', language },
        { scheme: 'untitled', language },
      ]),
      initializationOptions: {
        autocall: configuration.get<string[]>('autocall', []),
        macroVariables: configuration.get<string[]>('macroVariables', []),
        diagnostics: configuration.get<object>('diagnostics', {}),
      },
      synchronize: { configurationSection: 'sasLanguageServer' },
      outputChannel: this.outputChannel,
    };
    const client = new LanguageClient('sasLanguageServer', 'SAS language server', serverOptions, clientOptions);
    try {
      await client.start();
      this.client = client;
    } catch (error) {
      await client.dispose().catch(() => undefined);
      void this.reportStartFailure(command, error);
    }
  }

  /**
   * Stops the running language client, if there is one.
   */
  async stop(): Promise<void> {
    const client = this.client;
    this.client = undefined;
    if (client) {
      await client.stop().catch(() => undefined);
    }
  }

  /**
   * Stops the running language client and starts a new one.
   */
  async restart(): Promise<void> {
    await this.stop();
    await this.start();
  }

  /**
   * Stops the language client and closes the output channel.
   */
  dispose(): void {
    void this.stop();
    this.outputChannel.dispose();
  }

  /**
   * Returns the executable to run. The order is the sasLanguageServer.path user setting, the executable in
   * the server directory of the extension, and sas-language-server on the PATH.
   *
   * @param configuration The sasLanguageServer section of the configuration.
   * @return The path or command name of the server executable.
   */
  private resolveCommand(configuration: vscode.WorkspaceConfiguration): string {
    const configured = configuration.get<string>('path', '').trim();
    if (configured) {
      return configured;
    }
    const included = this.context.asAbsolutePath(path.join('server', EXECUTABLE));
    if (fs.existsSync(included)) {
      ensureExecutable(included);
      return included;
    }
    return 'sas-language-server';
  }

  /**
   * Shows an error notification that names the executable and offers to open the sasLanguageServer.path setting.
   *
   * @param command The executable that failed to start.
   * @param error The error from starting the client.
   */
  private async reportStartFailure(command: string, error: unknown): Promise<void> {
    const reason = error instanceof Error ? error.message : String(error);
    this.outputChannel.appendLine(`Starting ${command} failed: ${reason}`);
    const openSettings = 'Open Settings';
    const showOutput = 'Show Output';
    const choice = await vscode.window.showErrorMessage(
      `The SAS language server could not be started from "${command}". Install sas-language-server or set sasLanguageServer.path.`,
      openSettings,
      showOutput,
    );
    if (choice === openSettings) {
      await vscode.commands.executeCommand('workbench.action.openSettings', 'sasLanguageServer.path');
    } else if (choice === showOutput) {
      this.outputChannel.show();
    }
  }
}

/**
 * Sets the executable permission bits of a file that does not have them.
 *
 * @param file The path of the executable.
 */
function ensureExecutable(file: string): void {
  if (process.platform === 'win32') {
    return;
  }
  try {
    const mode = fs.statSync(file).mode;
    if ((mode & 0o111) === 0) {
      fs.chmodSync(file, mode | 0o755);
    }
  } catch {
    // A file whose mode cannot be read or changed is started as it is, and a failure is reported then.
  }
}

/**
 * Starts the language client, registers the restart command, and restarts the client when the
 * sasLanguageServer.path or sasLanguageServer.log setting changes.
 *
 * @param context The context of the activated extension.
 * @return The controller of the language client.
 */
export async function activate(context: vscode.ExtensionContext): Promise<ServerController> {
  const controller = new ServerController(context);
  active = controller;
  context.subscriptions.push(
    controller,
    vscode.commands.registerCommand('sasLanguageServer.restart', () => controller.restart()),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration('sasLanguageServer.path') || event.affectsConfiguration('sasLanguageServer.log')) {
        await controller.restart();
      }
    }),
  );
  await controller.start();
  return controller;
}

/**
 * Stops the language client.
 */
export async function deactivate(): Promise<void> {
  await active?.stop();
  active = undefined;
}
