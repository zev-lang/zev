const vscode = require("vscode");
const { spawn } = require("child_process");

/** @type {vscode.DiagnosticCollection} */
let diagnostics;
/** @type {vscode.Terminal | undefined} */
let zevTerminal;
/** @type {import("child_process").ChildProcessWithoutNullStreams | undefined} */
let lspProc;
let nextId = 1;
/** @type {Map<number, (res: any) => void>} */
const pending = new Map();
let recvBuf = Buffer.alloc(0);

function getConfig() {
  const cfg = vscode.workspace.getConfiguration("zev");
  return {
    zevPath: cfg.get("path", "zev"),
    release: cfg.get("release", false),
    checkOnSave: cfg.get("checkOnSave", true),
  };
}

function getTerminal() {
  if (!zevTerminal || zevTerminal.exitStatus !== undefined) {
    zevTerminal = vscode.window.createTerminal("Zev");
  }
  zevTerminal.show(true);
  return zevTerminal;
}

function sendLsp(obj) {
  if (!lspProc || lspProc.killed || !lspProc.stdin.writable) return;
  const body = Buffer.from(JSON.stringify(obj), "utf8");
  const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "ascii");
  lspProc.stdin.write(Buffer.concat([header, body]));
}

function requestLsp(method, params) {
  if (!lspProc || lspProc.killed) return Promise.resolve(null);
  const id = nextId++;
  return new Promise((resolve) => {
    pending.set(id, resolve);
    sendLsp({ jsonrpc: "2.0", id, method, params });
  });
}

function handleLspMessage(msg) {
  if (typeof msg.id === "number" && pending.has(msg.id)) {
    const resolve = pending.get(msg.id);
    pending.delete(msg.id);
    resolve(msg.result);
    return;
  }
  if (msg.method === "textDocument/publishDiagnostics" && msg.params) {
    const uri = vscode.Uri.parse(msg.params.uri);
    const items = (msg.params.diagnostics || []).map((d) => {
      const start = d.range.start;
      const end = d.range.end;
      const range = new vscode.Range(
        new vscode.Position(start.line, start.character),
        new vscode.Position(end.line, end.character)
      );
      const diag = new vscode.Diagnostic(
        range,
        d.message,
        vscode.DiagnosticSeverity.Error
      );
      diag.source = d.source || "zev";
      if (d.code) diag.code = d.code;
      return diag;
    });
    diagnostics.set(uri, items);
  }
}

function startLsp() {
  const { zevPath } = getConfig();
  try {
    lspProc = spawn(zevPath, ["lsp"], { stdio: ["pipe", "pipe", "ignore"] });
  } catch {
    lspProc = undefined;
    return;
  }
  lspProc.on("error", () => {
    lspProc = undefined;
    for (const resolve of pending.values()) resolve(null);
    pending.clear();
  });
  lspProc.on("exit", () => {
    lspProc = undefined;
    for (const resolve of pending.values()) resolve(null);
    pending.clear();
  });
  lspProc.stdout.on("data", (chunk) => {
    recvBuf = Buffer.concat([recvBuf, chunk]);
    while (true) {
      const headerEnd = recvBuf.indexOf("\r\n\r\n");
      if (headerEnd === -1) break;
      const header = recvBuf.slice(0, headerEnd).toString("ascii");
      const m = /Content-Length:\s*(\d+)/i.exec(header);
      if (!m) break;
      const len = parseInt(m[1], 10);
      const msgStart = headerEnd + 4;
      if (recvBuf.length < msgStart + len) break;
      const body = recvBuf.slice(msgStart, msgStart + len).toString("utf8");
      recvBuf = recvBuf.slice(msgStart + len);
      try {
        handleLspMessage(JSON.parse(body));
      } catch {
        // ignore malformed frame
      }
    }
  });

  requestLsp("initialize", {
    processId: process.pid,
    rootUri: null,
    capabilities: {},
  }).then(() => {
    sendLsp({ jsonrpc: "2.0", method: "initialized", params: {} });
    for (const doc of vscode.workspace.textDocuments) {
      if (doc.languageId === "zev") {
        sendLsp({
          jsonrpc: "2.0",
          method: "textDocument/didOpen",
          params: {
            textDocument: {
              uri: doc.uri.toString(),
              languageId: "zev",
              version: doc.version,
              text: doc.getText(),
            },
          },
        });
      }
    }
  });
}

class ZevCodeLensProvider {
  provideCodeLenses(doc) {
    const lenses = [];
    for (let i = 0; i < doc.lineCount; i++) {
      const text = doc.lineAt(i).text.trim();
      const range = new vscode.Range(i, 0, i, 0);
      if (/^fn\s+main\s*\(/.test(text)) {
        lenses.push(
          new vscode.CodeLens(range, {
            title: "▶ Run",
            command: "zev.runFile",
            arguments: [doc.uri],
          })
        );
      } else if (text === "@test") {
        lenses.push(
          new vscode.CodeLens(range, {
            title: "✓ Test",
            command: "zev.testFile",
            arguments: [doc.uri],
          })
        );
      }
    }
    return lenses;
  }
}

function activate(context) {
  diagnostics = vscode.languages.createDiagnosticCollection("zev");
  context.subscriptions.push(diagnostics);

  startLsp();

  context.subscriptions.push(
    vscode.commands.registerCommand("zev.runFile", (uri) => {
      const targetUri =
        uri || (vscode.window.activeTextEditor && vscode.window.activeTextEditor.document.uri);
      if (!targetUri) return;
      const { zevPath, release } = getConfig();
      const flag = release ? " --release" : "";
      getTerminal().sendText(`"${zevPath}" run "${targetUri.fsPath}"${flag}`);
    }),
    vscode.commands.registerCommand("zev.testFile", (uri) => {
      const targetUri =
        uri || (vscode.window.activeTextEditor && vscode.window.activeTextEditor.document.uri);
      if (!targetUri) return;
      const { zevPath, release } = getConfig();
      const flag = release ? " --release" : "";
      getTerminal().sendText(`"${zevPath}" test "${targetUri.fsPath}"${flag}`);
    }),
    vscode.commands.registerCommand("zev.checkFile", () => {
      const doc = vscode.window.activeTextEditor && vscode.window.activeTextEditor.document;
      if (!doc || doc.languageId !== "zev") return;
      sendLsp({
        jsonrpc: "2.0",
        method: "textDocument/didChange",
        params: {
          textDocument: { uri: doc.uri.toString(), version: doc.version },
          contentChanges: [{ text: doc.getText() }],
        },
      });
    })
  );

  // Sync open/change/close for live unsaved-buffer diagnostics
  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument((doc) => {
      if (doc.languageId !== "zev") return;
      sendLsp({
        jsonrpc: "2.0",
        method: "textDocument/didOpen",
        params: {
          textDocument: {
            uri: doc.uri.toString(),
            languageId: "zev",
            version: doc.version,
            text: doc.getText(),
          },
        },
      });
    }),
    vscode.workspace.onDidChangeTextDocument((e) => {
      if (e.document.languageId !== "zev") return;
      sendLsp({
        jsonrpc: "2.0",
        method: "textDocument/didChange",
        params: {
          textDocument: { uri: e.document.uri.toString(), version: e.document.version },
          contentChanges: [{ text: e.document.getText() }],
        },
      });
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId !== "zev") return;
      sendLsp({
        jsonrpc: "2.0",
        method: "textDocument/didClose",
        params: { textDocument: { uri: doc.uri.toString() } },
      });
      diagnostics.delete(doc.uri);
    })
  );

  // Hover provider
  context.subscriptions.push(
    vscode.languages.registerHoverProvider("zev", {
      async provideHover(doc, pos) {
        const res = await requestLsp("textDocument/hover", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
        });
        if (!res || !res.contents) return undefined;
        return new vscode.Hover(new vscode.MarkdownString(res.contents.value));
      },
    })
  );

  // Completion provider
  context.subscriptions.push(
    vscode.languages.registerCompletionItemProvider(
      "zev",
      {
        async provideCompletionItems(doc, pos) {
          const res = await requestLsp("textDocument/completion", {
            textDocument: { uri: doc.uri.toString() },
            position: { line: pos.line, character: pos.character },
          });
          if (!Array.isArray(res)) return [];
          return res.map((it) => {
            const item = new vscode.CompletionItem(it.label, it.kind || vscode.CompletionItemKind.Text);
            if (it.detail) item.detail = it.detail;
            return item;
          });
        },
      },
      ".",
      "@"
    )
  );

  // Go-to-definition provider
  context.subscriptions.push(
    vscode.languages.registerDefinitionProvider("zev", {
      async provideDefinition(doc, pos) {
        const res = await requestLsp("textDocument/definition", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
        });
        if (!res || !res.uri || !res.range) return undefined;
        const s = res.range.start;
        const e = res.range.end;
        return new vscode.Location(
          vscode.Uri.parse(res.uri),
          new vscode.Range(s.line, s.character, e.line, e.character)
        );
      },
    })
  );

  // Formatting provider
  context.subscriptions.push(
    vscode.languages.registerDocumentFormattingEditProvider("zev", {
      async provideDocumentFormattingEdits(doc) {
        const res = await requestLsp("textDocument/formatting", {
          textDocument: { uri: doc.uri.toString() },
        });
        if (!Array.isArray(res)) return [];
        return res.map((edit) =>
          vscode.TextEdit.replace(
            new vscode.Range(
              edit.range.start.line,
              edit.range.start.character,
              edit.range.end.line,
              edit.range.end.character
            ),
            edit.newText
          )
        );
      },
    })
  );

  // CodeLens provider
  context.subscriptions.push(
    vscode.languages.registerCodeLensProvider(
      { language: "zev" },
      new ZevCodeLensProvider()
    )
  );

  // Semantic tokens provider
  const legend = new vscode.SemanticTokensLegend(
    ["keyword", "type", "function", "number", "string", "comment"],
    []
  );
  context.subscriptions.push(
    vscode.languages.registerDocumentSemanticTokensProvider(
      "zev",
      {
        async provideDocumentSemanticTokens(doc) {
          const res = await requestLsp("textDocument/semanticTokens/full", {
            textDocument: { uri: doc.uri.toString() },
          });
          if (!res || !Array.isArray(res.data)) {
            return new vscode.SemanticTokens(new Uint32Array(0));
          }
          return new vscode.SemanticTokens(new Uint32Array(res.data));
        },
      },
      legend
    )
  );

  // Signature help provider (triggered on '(' and ',')
  context.subscriptions.push(
    vscode.languages.registerSignatureHelpProvider(
      "zev",
      {
        async provideSignatureHelp(doc, pos) {
          const res = await requestLsp("textDocument/signatureHelp", {
            textDocument: { uri: doc.uri.toString() },
            position: { line: pos.line, character: pos.character },
          });
          if (!res || !Array.isArray(res.signatures) || res.signatures.length === 0) {
            return undefined;
          }
          const help = new vscode.SignatureHelp();
          help.signatures = res.signatures.map((s) => {
            const info = new vscode.SignatureInformation(s.label);
            if (Array.isArray(s.parameters)) {
              info.parameters = s.parameters.map(
                (p) => new vscode.ParameterInformation(p.label)
              );
            }
            return info;
          });
          help.activeSignature = res.activeSignature || 0;
          help.activeParameter = res.activeParameter || 0;
          return help;
        },
      },
      "(",
      ","
    )
  );
}

function deactivate() {
  if (lspProc && !lspProc.killed) {
    requestLsp("shutdown", null).finally(() => {
      sendLsp({ jsonrpc: "2.0", method: "exit" });
      lspProc.kill();
    });
  }
  if (diagnostics) diagnostics.dispose();
}

module.exports = { activate, deactivate };
