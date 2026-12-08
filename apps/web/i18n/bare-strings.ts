/**
 * The bare-string check (ADR 0042 §3): fails on JSX text and on string
 * literals in user-visible attributes outside the catalogues, written
 * with the TypeScript compiler API. Values that are not prose (no
 * letters: punctuation, symbols, numbers) pass. An exception is marked on
 * the line before with `// i18n-exempt: <reason>`, or for JSX text, with
 * `{/* i18n-exempt: <reason> *\/}` just before it.
 */
import {readdirSync, readFileSync, statSync} from 'node:fs';
import {join, relative} from 'node:path';
import ts from 'typescript';

/** Attributes whose value a member reads or hears. */
export const VISIBLE_ATTRIBUTES = new Set([
  'aria-label', 'aria-description', 'aria-roledescription', 'aria-placeholder', 'aria-valuetext',
  'title', 'placeholder', 'alt', 'label', 'description', 'emptyLabel', 'helperText', 'confirmLabel', 'cancelLabel',
]);

const EXEMPT = /i18n-exempt:\s*\S/;
const PROSE = /\p{L}/u;

export type BareString = {file: string; line: number; text: string; kind: 'jsx-text' | 'attribute' | 'expression'};

function exempt(source: ts.SourceFile, node: ts.Node): boolean {
  const text = source.getFullText();
  const start = node.getStart(source);
  const line = source.getLineAndCharacterOfPosition(start).line;
  const starts = source.getLineStarts();
  const previousLineStart = starts[Math.max(0, line - 1)] ?? 0;
  // The previous line, or this line up to the node (for `{/* i18n-exempt: … */}` before JSX text).
  return EXEMPT.test(text.slice(previousLineStart, start));
}

/** String-valued leaves of an expression a JSX child or attribute renders: literals, and both arms of conditionals and `??`/`||`. */
function renderedStrings(expression: ts.Expression): ts.Node[] {
  if (ts.isStringLiteral(expression) || ts.isNoSubstitutionTemplateLiteral(expression)) return [expression];
  if (ts.isTemplateExpression(expression)) return [expression];
  if (ts.isParenthesizedExpression(expression)) return renderedStrings(expression.expression);
  if (ts.isConditionalExpression(expression)) return [...renderedStrings(expression.whenTrue), ...renderedStrings(expression.whenFalse)];
  if (ts.isBinaryExpression(expression) && [ts.SyntaxKind.BarBarToken, ts.SyntaxKind.QuestionQuestionToken, ts.SyntaxKind.AmpersandAmpersandToken, ts.SyntaxKind.PlusToken].includes(expression.operatorToken.kind)) {
    return [...renderedStrings(expression.left), ...renderedStrings(expression.right)];
  }
  return [];
}

function literalText(node: ts.Node, source: ts.SourceFile): string {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text;
  if (ts.isTemplateExpression(node)) return [node.head.text, ...node.templateSpans.map(span => span.literal.text)].join(' ');
  return node.getText(source);
}

export function findBareStrings(fileName: string, code: string): BareString[] {
  const source = ts.createSourceFile(fileName, code, ts.ScriptTarget.Latest, true, fileName.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const found: BareString[] = [];
  const report = (node: ts.Node, kind: BareString['kind'], text: string) => {
    if (!PROSE.test(text) || exempt(source, node)) return;
    found.push({file: fileName, line: source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1, text: text.trim(), kind});
  };
  const visit = (node: ts.Node) => {
    if (ts.isJsxText(node)) {
      report(node, 'jsx-text', node.getText(source));
    } else if (ts.isJsxExpression(node) && node.expression && !ts.isJsxAttribute(node.parent)) {
      for (const leaf of renderedStrings(node.expression)) report(leaf, 'expression', literalText(leaf, source));
    } else if (ts.isJsxAttribute(node) && node.initializer) {
      const name = node.name.getText(source);
      if (VISIBLE_ATTRIBUTES.has(name)) {
        const initializer = node.initializer;
        if (ts.isStringLiteral(initializer)) report(initializer, 'attribute', initializer.text);
        else if (ts.isJsxExpression(initializer) && initializer.expression) {
          for (const leaf of renderedStrings(initializer.expression)) report(leaf, 'attribute', literalText(leaf, source));
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found;
}

/** The converted folders and files the check covers; the rest are listed in docs/roadmap/README.md. */
export const CHECKED_PATHS = [
  'src/shell',
  'src/components/ui',
  'src/i18n',
  'src/main.tsx',
  'src/device/DeviceGate.tsx',
  'src/devices/DevicesPage.tsx',
  'src/drafts/DraftSettingsPage.tsx',
  'src/objects/MembersPage.tsx',
  'src/objects/GlobalSearch.tsx',
  'src/objects/GlobalNew.tsx',
];

function sourceFiles(path: string): string[] {
  if (statSync(path).isFile()) return [path];
  return readdirSync(path).flatMap(name => sourceFiles(join(path, name)));
}

export function checkPaths(root: string, paths = CHECKED_PATHS): BareString[] {
  return paths
    .flatMap(path => sourceFiles(join(root, path)))
    .filter(file => /\.tsx?$/.test(file) && !/\.test\.tsx?$/.test(file) && !file.endsWith('.d.ts'))
    .flatMap(file => findBareStrings(relative(root, file), readFileSync(file, 'utf8')));
}
