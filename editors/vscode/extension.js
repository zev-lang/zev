const vscode = require("vscode");
const { execFile } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

/** @type {vscode.DiagnosticCollection} */
let diagnostics;
/** @type {vscode.Terminal | undefined} */
let zevTerminal;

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

/**
 * Run `zev check <file> --error-format=json` and update squiggles.
 * @param {vscode.TextDocument} doc
 */
function checkDocument(doc) {
  if (doc.languageId !== "zev" || doc.isUntitled) {
    return;
  }
  const { zevPath } = getConfig();
  const filePath = doc.uri.fsPath;
  const cwd = path.dirname(filePath);

  execFile(
    zevPath,
    ["check", filePath, "--error-format=json"],
    { cwd, maxBuffer: 4 * 1024 * 1024 },
    (err, _stdout, stderr) => {
      // Missing compiler binary: clear quietly without spamming errors.
      if (err && err.code === "ENOENT") {
        diagnostics.delete(doc.uri);
        return;
      }

      const raw = (stderr || "").trim();
      if (!raw) {
        diagnostics.set(doc.uri, []);
        return;
      }

      let items;
      try {
        items = JSON.parse(raw);
      } catch {
        diagnostics.set(doc.uri, []);
        return;
      }

      if (!Array.isArray(items)) {
        diagnostics.set(doc.uri, []);
        return;
      }

      const mapped = items.map((d) => {
        const line = Math.max(0, (d.line || 1) - 1);
        const col = Math.max(0, (d.col || 1) - 1);
        const spanLen =
          d.span && d.span.end > d.span.start ? d.span.end - d.span.start : 1;
        const range = new vscode.Range(
          new vscode.Position(line, col),
          new vscode.Position(line, col + spanLen)
        );
        const msg = d.help ? `${d.message}\nhelp: ${d.help}` : d.message;
        const diag = new vscode.Diagnostic(
          range,
          msg,
          vscode.DiagnosticSeverity.Error
        );
        diag.source = "zev";
        if (d.code) {
          diag.code = d.code;
        }
        return diag;
      });

      diagnostics.set(doc.uri, mapped);
    }
  );
}

/**
 * Format document using `zev fmt` via a temp file so unsaved edits are preserved.
 * @param {vscode.TextDocument} doc
 * @returns {Promise<vscode.TextEdit[]>}
 */
function formatDocument(doc) {
  const { zevPath } = getConfig();
  const tmpPath = path.join(
    os.tmpdir(),
    `zev_fmt_${process.pid}_${Date.now()}.zev`
  );
  const original = doc.getText();
  try {
    fs.writeFileSync(tmpPath, original, "utf8");
  } catch {
    return Promise.resolve([]);
  }

  return new Promise((resolve) => {
    execFile(
      zevPath,
      ["fmt", tmpPath],
      { maxBuffer: 8 * 1024 * 1024 },
      (err, stdout) => {
        try {
          fs.unlinkSync(tmpPath);
        } catch {
          // ignore cleanup failure
        }
        if (err || typeof stdout !== "string" || stdout === original) {
          resolve([]);
          return;
        }
        const fullRange = new vscode.Range(
          doc.positionAt(0),
          doc.positionAt(original.length)
        );
        resolve([vscode.TextEdit.replace(fullRange, stdout)]);
      }
    );
  });
}

class ZevCodeLensProvider {
  /**
   * @param {vscode.TextDocument} doc
   * @returns {vscode.CodeLens[]}
   */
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

/**
 * @param {vscode.ExtensionContext} context
 */
function activate(context) {
  diagnostics = vscode.languages.createDiagnosticCollection("zev");
  context.subscriptions.push(diagnostics);

  // Commands
  context.subscriptions.push(
    vscode.commands.registerCommand("zev.runFile", (uri) => {
      const targetUri =
        uri || (vscode.window.activeTextEditor && vscode.window.activeTextEditor.document.uri);
      if (!targetUri) return;
      const { zevPath, release } = getConfig();
      const flag = release ? " --release" : "";
      const term = getTerminal();
      term.sendText(`"${zevPath}" run "${targetUri.fsPath}"${flag}`);
    }),
    vscode.commands.registerCommand("zev.testFile", (uri) => {
      const targetUri =
        uri || (vscode.window.activeTextEditor && vscode.window.activeTextEditor.document.uri);
      if (!targetUri) return;
      const { zevPath, release } = getConfig();
      const flag = release ? " --release" : "";
      const term = getTerminal();
      term.sendText(`"${zevPath}" test "${targetUri.fsPath}"${flag}`);
    }),
    vscode.commands.registerCommand("zev.checkFile", () => {
      const doc =
        vscode.window.activeTextEditor && vscode.window.activeTextEditor.document;
      if (doc) checkDocument(doc);
    })
  );

  // Formatting provider
  context.subscriptions.push(
    vscode.languages.registerDocumentFormattingEditProvider("zev", {
      provideDocumentFormattingEdits: formatDocument,
    })
  );

  // CodeLens provider (Run above main, Test above @test)
  context.subscriptions.push(
    vscode.languages.registerCodeLensProvider(
      { language: "zev" },
      new ZevCodeLensProvider()
    )
  );

  // Diagnostics lifecycle
  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument(checkDocument),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (getConfig().checkOnSave) checkDocument(doc);
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      diagnostics.delete(doc.uri);
    })
  );

  // Check already-open Zev documents on activation
  for (const doc of vscode.workspace.textDocuments) {
    checkDocument(doc);
  }
}

function deactivate() {
  if (diagnostics) {
    diagnostics.dispose();
  }
}

module.exports = { activate, deactivate };
