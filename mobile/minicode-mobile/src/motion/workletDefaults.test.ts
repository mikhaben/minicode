import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import ts from 'typescript';

// Defect: a worklet's parameter default names a module constant. The worklets plugin captures only
// what a worklet's body names, so on the UI thread the constant is undefined and the worklet throws
// ("Property 'RUNNER_INSET' doesn't exist"), which stopped the coin runner and the chat's controls.
const roots = [join(__dirname, '..'), join(__dirname, '..', '..', '..', '..', 'packages', 'core', 'src')];

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sources(path);
    return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
  });
}

function isWorklet(body: ts.Node | undefined): boolean {
  if (!body || !ts.isBlock(body)) return false;
  const first = body.statements[0];
  return !!first && ts.isExpressionStatement(first) && ts.isStringLiteral(first.expression) && first.expression.text === 'worklet';
}

function literal(node: ts.Expression): boolean {
  if (ts.isNumericLiteral(node) || ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return true;
  if (node.kind === ts.SyntaxKind.TrueKeyword || node.kind === ts.SyntaxKind.FalseKeyword || node.kind === ts.SyntaxKind.NullKeyword) return true;
  if (ts.isPrefixUnaryExpression(node)) return literal(node.operand);
  if (ts.isArrayLiteralExpression(node)) return node.elements.every(literal);
  if (ts.isObjectLiteralExpression(node)) return node.properties.every(property => ts.isPropertyAssignment(property) && literal(property.initializer));
  return false;
}

test('no worklet takes a parameter default that names anything but a literal', () => {
  const found: string[] = [];
  for (const file of roots.flatMap(sources)) {
    const source = ts.createSourceFile(file, readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true);
    const visit = (node: ts.Node) => {
      if ((ts.isFunctionDeclaration(node) || ts.isFunctionExpression(node) || ts.isArrowFunction(node)) && isWorklet(node.body)) {
        for (const parameter of node.parameters) {
          if (parameter.initializer && !literal(parameter.initializer)) {
            const { line } = source.getLineAndCharacterOfPosition(parameter.getStart());
            found.push(`${file}:${line + 1} ${parameter.getText()}`);
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
  }
  expect(found).toEqual([]);
});
