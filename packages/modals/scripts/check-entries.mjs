import { readFileSync } from 'node:fs';
import ts from 'typescript';

const forbidden = /^(react-native(?:\/|$)|@gorhom\/|react-dom(?:\/|$)|node:)/;
const globals = new Set(['window', 'document', 'HTMLElement', 'Element', 'Node', 'navigator', 'localStorage', 'sessionStorage']);
let failed = false;
for (const file of ['src/index.ts', 'src/createModals.tsx']) {
  const path = new URL('../' + file, import.meta.url);
  const source = ts.createSourceFile(file, readFileSync(path, 'utf8'), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  function visit(node) {
    if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier && forbidden.test(node.moduleSpecifier.text)
      || ts.isIdentifier(node) && globals.has(node.text)) {
      console.error('modals core platform reference: ' + file + ': ' + node.getText(source));
      failed = true;
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
}
if (failed) process.exit(1);
console.log('modals entries: ok');
