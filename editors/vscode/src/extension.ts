// Starts sas-language-server for SAS, DS2 and CASL documents and stops it when the extension is deactivated. Registers
// the MCP server of sas-language-server for agents in VS Code.

import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { LanguageClient, LanguageClientOptions, ServerOptions, State } from 'vscode-languageclient/node';

const LANGUAGES = ['sas', 'ds2', 'casl'];
const EXECUTABLE = process.platform === 'win32' ? 'sas-language-server.exe' : 'sas-language-server';
const MCP_PROVIDER_ID = 'sasLanguageServer.mcp';
const MCP_LABEL = 'SAS language server';

// The controller of the active extension, which deactivate stops so that the server receives shutdown and exit.
let active: ServerController | undefined;

/**
 * Returns the settings of the server in the format of the initialization options.
 *
 * @param configuration The sasLanguageServer section of the configuration.
 * @return The autocall, macroVariables, procedures, procedureOptions and diagnostics settings.
 */
function serverSettings(configuration: vscode.WorkspaceConfiguration): object {
  return {
    autocall: configuration.get<string[]>('autocall', []),
    macroVariables: configuration.get<string[]>('macroVariables', []),
    procedures: configuration.get<string[]>('procedures', []),
    procedureOptions: configuration.get<Record<string, string[]>>('procedureOptions', {}),
    diagnostics: configuration.get<object>('diagnostics', {}),
  };
}

/**
 * Starts, stops and restarts the language client of one extension instance and provides the MCP server definition.
 */
export class ServerController implements vscode.Disposable {
  private client: LanguageClient | undefined;
  private readonly outputChannel: vscode.OutputChannel;
  private mcpRegistration: vscode.Disposable | undefined;
  private readonly mcpDefinitionsChanged = new vscode.EventEmitter<void>();
  // Fires when the MCP server definitions change. The registered provider gives VS Code this event.
  readonly onDidChangeMcpServerDefinitions: vscode.Event<void> = this.mcpDefinitionsChanged.event;
  // The serialised MCP server definitions at registration or at the last change of the configuration or folders.
  private lastMcpDefinitions: string | undefined;
  // The last queued start, stop or restart of the language client.
  private queue: Promise<void> = Promise.resolve();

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
   * Returns true when the MCP server definition provider was registered.
   */
  isMcpProviderRegistered(): boolean {
    return this.mcpRegistration !== undefined;
  }

  /**
   * Registers the MCP server definition provider. A failure is written to the output channel and leaves the
   * provider unregistered.
   */
  registerMcpProvider(): void {
    try {
      this.mcpRegistration = vscode.lm.registerMcpServerDefinitionProvider(MCP_PROVIDER_ID, {
        onDidChangeMcpServerDefinitions: this.onDidChangeMcpServerDefinitions,
        provideMcpServerDefinitions: () => this.mcpServerDefinitions(),
      });
      this.lastMcpDefinitions = this.serialisedMcpDefinitions();
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      this.outputChannel.appendLine(`Registering the MCP server failed: ${reason}`);
    }
  }

  /**
   * Tells VS Code that the MCP server definitions changed.
   */
  notifyMcpDefinitionsChanged(): void {
    this.lastMcpDefinitions = this.serialisedMcpDefinitions();
    this.mcpDefinitionsChanged.fire();
  }

  /**
   * Tells VS Code that the MCP server definitions changed when they differ from the definitions at the last
   * registration or change.
   */
  notifyMcpDefinitionsChangedIfDifferent(): void {
    if (this.serialisedMcpDefinitions() !== this.lastMcpDefinitions) {
      this.notifyMcpDefinitionsChanged();
    }
  }

  /**
   * Returns the label, command, args, env and version of the MCP server definitions as JSON text.
   */
  private serialisedMcpDefinitions(): string {
    return JSON.stringify(
      this.mcpServerDefinitions().map(({ label, command, args, env, version }) => ({ label, command, args, env, version })),
    );
  }

  /**
   * Returns the MCP server definition, which runs the executable of the language client with --mcp and one --root
   * for each workspace folder of scheme file. A window without such a folder gets no definition.
   *
   * @return The definitions that the provider returns.
   */
  mcpServerDefinitions(): vscode.McpStdioServerDefinition[] {
    const folders = (vscode.workspace.workspaceFolders ?? []).filter((folder) => folder.uri.scheme === 'file');
    if (folders.length === 0) {
      return [];
    }
    const configuration = vscode.workspace.getConfiguration('sasLanguageServer');
    const args = ['--mcp', ...folders.flatMap((folder) => ['--root', folder.uri.fsPath])];
    const env = {
      SAS_LANGUAGE_SERVER_LOG: configuration.get<string>('log', 'warn'),
      SAS_LANGUAGE_SERVER_SETTINGS: JSON.stringify(serverSettings(configuration)),
    };
    const version = String(this.context.extension.packageJSON.version);
    const command = this.resolveCommand(configuration);
    return [new vscode.McpStdioServerDefinition(MCP_LABEL, command, args, env, version)];
  }

  /**
   * Starts a language client after the start, stop and restart calls that came before it have finished.
   */
  start(): Promise<void> {
    return this.enqueue(() => this.startClient());
  }

  /**
   * Stops the running language client, if there is one, after the earlier calls have finished.
   */
  stop(): Promise<void> {
    return this.enqueue(() => this.stopClient());
  }

  /**
   * Stops the running language client and starts a new one, after the earlier calls have finished.
   */
  restart(): Promise<void> {
    return this.enqueue(async () => {
      await this.stopClient();
      await this.startClient();
    });
  }

  /**
   * Runs an operation on the language client after every operation that was queued before it, so that the last
   * call decides whether a client runs.
   *
   * @param operation The operation to run.
   * @return A promise that settles when the operation has finished.
   */
  private enqueue(operation: () => Promise<void>): Promise<void> {
    const result = this.queue.then(operation, operation);
    this.queue = result.catch(() => undefined);
    return result;
  }

  /**
   * Returns true when the sasLanguageServer.lsp.enabled setting allows the language client to run.
   */
  private isLspEnabled(): boolean {
    return vscode.workspace.getConfiguration('sasLanguageServer').get<boolean>('lsp.enabled', true);
  }

  /**
   * Starts a language client with the executable that resolveCommand returns, unless the
   * sasLanguageServer.lsp.enabled setting is false. The client sends the sasLanguageServer settings as
   * initialization options and again whenever they change. A client whose start finishes after the setting
   * became false is stopped. A failure to start is reported in a notification and leaves the controller without
   * a client.
   */
  private async startClient(): Promise<void> {
    if (!this.isLspEnabled()) {
      return;
    }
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
      initializationOptions: serverSettings(configuration),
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
      return;
    }
    if (!this.isLspEnabled()) {
      await this.stopClient();
    }
  }

  /**
   * Stops the running language client, if there is one.
   */
  private async stopClient(): Promise<void> {
    const client = this.client;
    this.client = undefined;
    if (client) {
      await client.stop().catch(() => undefined);
    }
  }

  /**
   * Stops the language client, removes the MCP server definition provider and closes the output channel.
   */
  dispose(): void {
    void this.stop();
    this.mcpRegistration?.dispose();
    this.mcpRegistration = undefined;
    this.mcpDefinitionsChanged.dispose();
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
    const included = path.join(this.context.extension.extensionPath, 'server', EXECUTABLE);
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
 * Registers the MCP server definition provider, starts the language client, registers the restart command,
 * restarts the client when the sasLanguageServer.path or sasLanguageServer.log setting changes, and stops or
 * starts it when the sasLanguageServer.lsp.enabled setting changes. The MCP server definition changes with the
 * workspace folders and with the settings of the server.
 *
 * @param context The context of the activated extension.
 * @return The controller of the language client.
 */
export async function activate(context: vscode.ExtensionContext): Promise<ServerController> {
  const controller = new ServerController(context);
  active = controller;
  controller.registerMcpProvider();
  context.subscriptions.push(
    controller,
    vscode.commands.registerCommand('sasLanguageServer.restart', () => controller.restart()),
    vscode.workspace.onDidChangeWorkspaceFolders(() => controller.notifyMcpDefinitionsChanged()),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      const affects = (key: string): boolean => event.affectsConfiguration(`sasLanguageServer.${key}`);
      if (event.affectsConfiguration('sasLanguageServer')) {
        controller.notifyMcpDefinitionsChangedIfDifferent();
      }
      const restartKeys = ['lsp.enabled', 'path', 'log'];
      if (restartKeys.some(affects)) {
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
