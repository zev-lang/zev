import * as cp from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as vscode from "vscode";

interface ZevDiagSpan {
  line: number;
  col: number;
  end_line?: number;
  end_col?: number;
}

interface ZevDiag {
  code?: string;
  severity?: string;
  message: string;
  span?: ZevDiagSpan;
  hint?: string;
}

interface ZevInspectSymbol {
  kind: string;
  name: string;
  ty: string;
  is_mut: boolean;
  region?: string | null;
  target: string;
}

interface ZevCheckResult {
  diagnostics?: ZevDiag[];
}

interface ZevInspectResult {
  symbol?: ZevInspectSymbol | null;
  diagnostics?: ZevDiag[];
}

class ZevDaemonClient {
  private proc: cp.ChildProcessWithoutNullStreams | null = null;
  private buffer = "";
  private nextId = 1;
  private pending = new Map<number, (res: any) => void>();
  private output: vscode.OutputChannel;

  constructor(output: vscode.OutputChannel) {
    this.output = output;
  }

  private getDaemonPath(): string {
    const cfg = vscode.workspace.getConfiguration("zev").get<string>("zevdPath") || "zevd";
    if (cfg === "zevd") {
      const wsRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
      if (wsRoot) {
        for (const sub of ["target/release/zevd", "target/debug/zevd", "zev/target/release/zevd", "zev/target/debug/zevd"]) {
          const cand = path.join(wsRoot, sub);
          if (fs.existsSync(cand)) {
            return cand;
          }
        }
      }
    }
    return cfg;
  }

  private getDaemonEnv(): NodeJS.ProcessEnv {
    const env: NodeJS.ProcessEnv = { ...process.env };
    const stdDir = vscode.workspace.getConfiguration("zev").get<string>("stdDir");
    if (stdDir) {
      env.ZEV_STD_DIR = stdDir;
    } else if (!env.ZEV_STD_DIR) {
      const wsRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
      if (wsRoot) {
        for (const sub of ["std", "zev/std"]) {
          const cand = path.join(wsRoot, sub);
          if (fs.existsSync(cand)) {
            env.ZEV_STD_DIR = cand;
            break;
          }
        }
      }
    }
    return env;
  }

  private ensureStarted(): void {
    if (this.proc && !this.proc.killed) {
      return;
    }
    const bin = this.getDaemonPath();
    try {
      this.proc = cp.spawn(bin, ["serve"], {
        stdio: ["pipe", "pipe", "pipe"],
        env: this.getDaemonEnv(),
      });
    } catch (err) {
      this.output.appendLine(`Failed to start ${bin}: ${String(err)}`);
      this.proc = null;
      return;
    }

    this.proc.stdout.on("data", (chunk: Buffer) => {
      this.buffer += chunk.toString("utf8");
      let nl = this.buffer.indexOf("\n");
      while (nl !== -1) {
        const line = this.buffer.slice(0, nl).trim();
        this.buffer = this.buffer.slice(nl + 1);
        if (line.length > 0) {
          this.handleLine(line);
        }
        nl = this.buffer.indexOf("\n");
      }
    });

    this.proc.stderr.on("data", (chunk: Buffer) => {
      this.output.appendLine(`[zevd] ${chunk.toString("utf8").trimEnd()}`);
    });

    this.proc.on("exit", () => {
      this.proc = null;
      for (const resolve of this.pending.values()) {
        resolve(null);
      }
      this.pending.clear();
    });
  }

  private handleLine(line: string): void {
    try {
      const msg = JSON.parse(line);
      if (typeof msg.id === "number") {
        const resolve = this.pending.get(msg.id);
        if (resolve) {
          this.pending.delete(msg.id);
          resolve(msg.result ?? null);
        }
      }
    } catch {
      // Ignore malformed daemon output lines.
    }
  }

  public request<T>(payload: Record<string, unknown>): Promise<T | null> {
    this.ensureStarted();
    if (!this.proc || !this.proc.stdin.writable) {
      return Promise.resolve(null);
    }
    const id = this.nextId++;
    const body = JSON.stringify({ id, ...payload }) + "\n";
    return new Promise((resolve) => {
      this.pending.set(id, (res) => resolve(res as T | null));
      this.proc?.stdin.write(body);
    });
  }

  public restart(): void {
    this.dispose();
    this.ensureStarted();
  }

  public dispose(): void {
    if (this.proc) {
      try {
        this.proc.stdin.write(JSON.stringify({ id: this.nextId++, method: "shutdown" }) + "\n");
      } catch {
        // Ignore write failures during shutdown.
      }
      this.proc.kill();
      this.proc = null;
    }
    this.pending.clear();
  }
}

export function activate(context: vscode.ExtensionContext): void {
  const output = vscode.window.createOutputChannel("Zev");
  const diagnostics = vscode.languages.createDiagnosticCollection("zev");
  const daemon = new ZevDaemonClient(output);
  const timers = new Map<string, NodeJS.Timeout>();
  let terminal: vscode.Terminal | null = null;

  context.subscriptions.push(output, diagnostics, { dispose: () => daemon.dispose() });

  async function checkDocument(doc: vscode.TextDocument): Promise<void> {
    if (doc.languageId !== "zev") {
      return;
    }
    const res = await daemon.request<ZevCheckResult>({
      method: "check",
      file: doc.uri.fsPath,
      source: doc.getText(),
    });
    if (!res) {
      return;
    }
    const list: vscode.Diagnostic[] = [];
    for (const d of res.diagnostics ?? []) {
      const sl = Math.max(0, (d.span?.line ?? 1) - 1);
      const sc = Math.max(0, (d.span?.col ?? 1) - 1);
      const el = Math.max(sl, (d.span?.end_line ?? d.span?.line ?? 1) - 1);
      const ec = Math.max(sc + 1, (d.span?.end_col ?? (d.span?.col ?? 1) + 1) - 1);
      const range = new vscode.Range(sl, sc, el, ec);
      const sev =
        d.severity === "warning"
          ? vscode.DiagnosticSeverity.Warning
          : vscode.DiagnosticSeverity.Error;
      const msg = d.hint ? `${d.message}\nHint: ${d.hint}` : d.message;
      const diag = new vscode.Diagnostic(range, msg, sev);
      diag.source = "zev";
      if (d.code) {
        diag.code = d.code;
      }
      list.push(diag);
    }
    diagnostics.set(doc.uri, list);
  }

  function scheduleCheck(doc: vscode.TextDocument): void {
    if (doc.languageId !== "zev") {
      return;
    }
    const key = doc.uri.toString();
    const prev = timers.get(key);
    if (prev) {
      clearTimeout(prev);
    }
    timers.set(
      key,
      setTimeout(() => {
        timers.delete(key);
        void checkDocument(doc);
      }, 200)
    );
  }

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument((doc) => void checkDocument(doc)),
    vscode.workspace.onDidSaveTextDocument((doc) => void checkDocument(doc)),
    vscode.workspace.onDidChangeTextDocument((ev) => scheduleCheck(ev.document)),
    vscode.workspace.onDidCloseTextDocument((doc) => diagnostics.delete(doc.uri))
  );

  for (const doc of vscode.workspace.textDocuments) {
    void checkDocument(doc);
  }

  context.subscriptions.push(
    vscode.languages.registerHoverProvider("zev", {
      async provideHover(doc, pos) {
        const res = await daemon.request<ZevInspectResult>({
          method: "inspect",
          file: doc.uri.fsPath,
          source: doc.getText(),
          line: pos.line + 1,
          col: pos.character + 1,
        });
        const sym = res?.symbol;
        if (!sym) {
          return null;
        }
        const mutPrefix = sym.is_mut ? "mut " : "";
        const md = new vscode.MarkdownString();
        md.appendCodeblock(`${mutPrefix}${sym.name}: ${sym.ty}`, "zev");
        const meta: string[] = [`kind: \`${sym.kind}\``, `target: \`@${sym.target}\``];
        if (sym.region) {
          meta.push(`region: \`${sym.region}\``);
        }
        md.appendMarkdown(meta.join(" · "));
        return new vscode.Hover(md);
      },
    })
  );

  context.subscriptions.push(
    vscode.languages.registerDefinitionProvider("zev", {
      async provideDefinition(doc, pos) {
        const res = await daemon.request<{
          location?: { file: string; line: number; col: number } | null;
        }>({
          method: "definition",
          file: doc.uri.fsPath,
          source: doc.getText(),
          line: pos.line + 1,
          col: pos.character + 1,
        });
        const loc = res?.location;
        if (!loc) {
          return null;
        }
        const targetPos = new vscode.Position(
          Math.max(0, loc.line - 1),
          Math.max(0, loc.col - 1)
        );
        return new vscode.Location(vscode.Uri.file(loc.file), targetPos);
      },
    })
  );

  context.subscriptions.push(
    vscode.languages.registerDocumentSymbolProvider("zev", {
      async provideDocumentSymbols(doc) {
        interface RawSym {
          name: string;
          kind: string;
          detail: string;
          line: number;
          col: number;
          end_line: number;
          children: RawSym[];
        }
        const res = await daemon.request<{ symbols?: RawSym[] }>({
          method: "symbols",
          file: doc.uri.fsPath,
          source: doc.getText(),
        });
        const mapKind = (k: string): vscode.SymbolKind => {
          switch (k) {
            case "function":
              return vscode.SymbolKind.Function;
            case "struct":
              return vscode.SymbolKind.Struct;
            case "enum":
              return vscode.SymbolKind.Enum;
            case "interface":
              return vscode.SymbolKind.Interface;
            case "constant":
              return vscode.SymbolKind.Constant;
            case "method":
              return vscode.SymbolKind.Method;
            case "field":
              return vscode.SymbolKind.Field;
            case "enum_member":
              return vscode.SymbolKind.EnumMember;
            case "class":
              return vscode.SymbolKind.Class;
            default:
              return vscode.SymbolKind.Variable;
          }
        };
        const toVsSym = (s: RawSym): vscode.DocumentSymbol => {
          const sl = Math.max(0, s.line - 1);
          const sc = Math.max(0, s.col - 1);
          const el = Math.max(sl, s.end_line - 1);
          const range = new vscode.Range(sl, sc, el, sc + s.name.length);
          const selRange = new vscode.Range(sl, sc, sl, sc + s.name.length);
          const ds = new vscode.DocumentSymbol(
            s.name,
            s.detail,
            mapKind(s.kind),
            range,
            selRange
          );
          ds.children = (s.children ?? []).map(toVsSym);
          return ds;
        };
        return (res?.symbols ?? []).map(toVsSym);
      },
    })
  );

  context.subscriptions.push(
    vscode.languages.registerCompletionItemProvider(
      "zev",
      {
        async provideCompletionItems(doc, pos) {
          const res = await daemon.request<{
            items?: { label: string; kind: string; detail: string }[];
          }>({
            method: "complete",
            file: doc.uri.fsPath,
            source: doc.getText(),
            line: pos.line + 1,
            col: pos.character + 1,
          });
          const mapKind = (k: string): vscode.CompletionItemKind => {
            switch (k) {
              case "function":
                return vscode.CompletionItemKind.Function;
              case "struct":
                return vscode.CompletionItemKind.Struct;
              case "enum":
                return vscode.CompletionItemKind.Enum;
              case "interface":
                return vscode.CompletionItemKind.Interface;
              case "constant":
                return vscode.CompletionItemKind.Constant;
              case "method":
                return vscode.CompletionItemKind.Method;
              case "field":
                return vscode.CompletionItemKind.Field;
              case "enum_member":
                return vscode.CompletionItemKind.EnumMember;
              case "keyword":
                return vscode.CompletionItemKind.Keyword;
              default:
                return vscode.CompletionItemKind.Variable;
            }
          };
          return (res?.items ?? []).map((it) => {
            const ci = new vscode.CompletionItem(it.label, mapKind(it.kind));
            ci.detail = it.detail;
            return ci;
          });
        },
      },
      "."
    )
  );

  context.subscriptions.push(
    vscode.languages.registerDocumentFormattingEditProvider("zev", {
      async provideDocumentFormattingEdits(doc) {
        const zevc =
          vscode.workspace.getConfiguration("zev").get<string>("zevcPath") || "zevc";
        const tmpFile = path.join(
          os.tmpdir(),
          `zev_fmt_${process.pid}_${Date.now()}.zev`
        );
        try {
          fs.writeFileSync(tmpFile, doc.getText(), "utf8");
          const formatted = await new Promise<string | null>((resolve) => {
            cp.execFile(zevc, ["fmt", tmpFile, "--stdout"], (err, stdout) => {
              if (err) {
                resolve(null);
              } else {
                resolve(stdout);
              }
            });
          });
          if (!formatted) {
            return [];
          }
          const fullRange = new vscode.Range(
            doc.positionAt(0),
            doc.positionAt(doc.getText().length)
          );
          return [vscode.TextEdit.replace(fullRange, formatted)];
        } finally {
          try {
            fs.unlinkSync(tmpFile);
          } catch {
            // Ignore cleanup failure.
          }
        }
      },
    })
  );

  function runInTerminal(subcmd: "run" | "build" | "test"): void {
    const zevc =
      vscode.workspace.getConfiguration("zev").get<string>("zevcPath") || "zevc";
    const stdDir =
      vscode.workspace.getConfiguration("zev").get<string>("stdDir") || "";
    const editor = vscode.window.activeTextEditor;
    const workspaceFolder = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    const hasManifest =
      workspaceFolder && fs.existsSync(path.join(workspaceFolder, "zev.toml"));

    let args: string[] = [subcmd];
    if (!hasManifest) {
      if (editor && editor.document.languageId === "zev") {
        args.push(editor.document.uri.fsPath);
      } else if (subcmd === "test" && workspaceFolder) {
        args.push(workspaceFolder);
      } else {
        vscode.window.showErrorMessage("Open a .zev file or a zev.toml workspace first.");
        return;
      }
    }

    if (!terminal || terminal.exitStatus !== undefined) {
      terminal = vscode.window.createTerminal("Zev");
    }
    terminal.show(true);
    const prefix = stdDir ? `ZEV_STD_DIR="${stdDir}" ` : "";
    const quotedArgs = args.map((a) => (a.includes(" ") ? `"${a}"` : a)).join(" ");
    terminal.sendText(`${prefix}${zevc} ${quotedArgs}`);
  }

  context.subscriptions.push(
    vscode.commands.registerCommand("zev.run", () => runInTerminal("run")),
    vscode.commands.registerCommand("zev.build", () => runInTerminal("build")),
    vscode.commands.registerCommand("zev.test", () => runInTerminal("test")),
    vscode.commands.registerCommand("zev.restartDaemon", () => {
      daemon.restart();
      vscode.window.showInformationMessage("Restarted zevd daemon.");
    })
  );
}

export function deactivate(): void {}
