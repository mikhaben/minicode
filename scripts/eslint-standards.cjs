const { createHash } = require('node:crypto');
const { relative, resolve } = require('node:path');
const baseline = require('./code-standards-baseline.json');
const providerFolders = require('./provider-folders.cjs');

const directives = [
  /^@ts-expect-error\b/, /^@ts-(nocheck|check)$/, /^prettier-ignore$/,
  /^(istanbul|c8|v8) ignore (next|start|stop|file|if|else)( \d+)?$/,
  /^@vite-ignore$/, /^webpack[A-Za-z]+:\s*\S+(\s*,\s*webpack[A-Za-z]+:\s*\S+)*$/,
  /^[#@]__(PURE|NO_SIDE_EFFECTS)__$/, /^@jsx(ImportSource|Runtime|Frag)?\s+\S+$/,
  /^@(vitest|jest)-environment\s+\S+$/,
  /^\/\s*<reference\s+(types|path|lib|no-default-lib)="[^"]*"\s*\/>$/,
];
const repository = resolve(__dirname, '..');
const signature = text => createHash('sha256').update(text).digest('hex');
const noComments = {
  meta: { type: 'problem', schema: [], messages: { comment: 'Comments are banned. Use a name, type, assertion or test instead. {{signature}}' } },
  create(context) {
    return {
      Program(program) {
        const source = context.sourceCode;
        const first = source.getFirstToken(program);
        const file = relative(repository, context.filename).replaceAll('\\', '/');
        const used = new Map();
        for (const comment of source.getAllComments()) {
          const text = comment.value.trim();
          if (comment.type === 'Shebang' || directives.some(pattern => pattern.test(text))) continue;
          if ((!first || comment.range[1] <= first.range[0]) && /^[*!\s]*@license\b/.test(text)) continue;
          const key = signature(`${comment.type}:${comment.value}`);
          const occurrence = (used.get(key) ?? 0) + 1;
          used.set(key, occurrence);
          const frozen = baseline.files[file]?.comments?.filter(entry => entry.signature === key).length ?? 0;
          if (occurrence <= frozen) continue;
          context.report({ loc: comment.loc, messageId: 'comment', data: { signature: key } });
        }
      },
    };
  },
};

const providerFolder = {
  meta: { type: 'problem', schema: [], messages: { folder: providerFolders.message } },
  create(context) {
    const file = relative(repository, context.filename).replaceAll('\\', '/');
    if (!/^(?:mobile\/|packages\/[^/]+\/src\/)/.test(file) || /(?:\.test\.|\/(?:mock|testing|__tests__)\/)/.test(file)) return {};
    function inspect(node, text) {
      if (typeof text === 'string' && providerFolders.path.test(text)) context.report({ node, messageId: 'folder' });
    }
    return { Literal: node => inspect(node, node.value), TemplateElement: node => inspect(node, node.value.cooked) };
  },
};

const TIME_HOME = 'packages/core/src/time.ts';
const RELATIVE_WORDS = /\bago\b|\bjust now\b/i;
const LOCALE_DATE_CALLS = new Set(['toLocaleDateString', 'toLocaleTimeString']);
const TIME_WORDING_EXEMPT = ['**/*.test.{ts,tsx}', '**/scripts/**'];
const TIME_WORDING_ALLOWED = [
  { file: 'packages/minibot/src/reducer.ts', literal: 'Archived just now', reason: "development fixture state for MiniBot's demo and previews, not a formatter" },
  { file: 'packages/minibot/src/reducer.ts', literal: 'Just now', reason: "development fixture state for MiniBot's demo and previews, not a formatter" },
  { file: 'packages/minibot/src/reducer.ts', literal: 'You added · Just now', reason: "development fixture state for MiniBot's demo and previews, not a formatter" },
  { file: 'packages/minibot/src/reducer.ts', literal: 'From a side chat · Just now', reason: "development fixture state for MiniBot's demo and previews, not a formatter" },
  { file: 'packages/minibot/src/reducer.ts', literal: 'Paired just now · online', reason: "development fixture state for MiniBot's demo and previews, not a formatter" },
  { file: 'packages/minibot/src/fixtures.ts', literal: 'Archived 2 days ago', reason: "development fixture state for MiniBot's demo and previews, not a formatter" },
  { file: 'packages/minibot/src/fixtures.ts', literal: 'Paired 20 Sep · seen 4 days ago', reason: "development fixture state for MiniBot's demo and previews, not a formatter" },
  { file: 'mobile/minibot-mobile/src/settings/pages/RoutinePage.tsx', literal: 'Ran just now', reason: "routine run button state, outside the shared ago rule's write set; reported for its own change" },
];
const timeWording = {
  meta: {
    type: 'problem', schema: [],
    messages: {
      words: 'A time is worded outside the shared time rule; use formatRelative or formatAgo with an AgoStyle from @minicode/core, as docs/features/time.md describes.',
      formatter: 'A locale date formatter is called outside the shared time rule; use formatDate, formatClock, formatDayTime or formatDayLabel from @minicode/core, as docs/features/time.md describes.',
    },
  },
  create(context) {
    const file = relative(repository, context.filename).replaceAll('\\', '/');
    const allowed = new Set(TIME_WORDING_ALLOWED.filter(entry => entry.file === file).map(entry => entry.literal));
    const words = (node, text) => {
      if (typeof text === 'string' && RELATIVE_WORDS.test(text) && !allowed.has(text)) context.report({ node, messageId: 'words' });
    };
    const formatter = node => {
      const callee = node.callee;
      if (callee.type !== 'MemberExpression') return;
      const name = callee.property.name ?? callee.property.value;
      if (LOCALE_DATE_CALLS.has(name) || (name === 'DateTimeFormat' && callee.object.name === 'Intl')) context.report({ node, messageId: 'formatter' });
    };
    return {
      Literal: node => words(node, node.value),
      TemplateElement: node => words(node, node.value.cooked),
      JSXText: node => words(node, node.value),
      CallExpression: formatter,
      NewExpression: formatter,
    };
  },
};

module.exports = function standards(prefix = '') {
  return [
    { linterOptions: { noInlineConfig: true } },
    {
      files: ['**/*.{ts,tsx,mts,cts,js,mjs,cjs}'],
      plugins: { standards: { rules: { 'no-comments': noComments, 'time-wording': timeWording, 'provider-folder': providerFolder } } },
      rules: { 'standards/no-comments': 'error', 'standards/provider-folder': 'error', 'max-lines': ['error', { max: 1000 }] },
    },
    {
      files: ['**/*.{ts,tsx,mts,cts}'],
      ignores: [...TIME_WORDING_EXEMPT, ...(TIME_HOME.startsWith(prefix) ? [TIME_HOME.slice(prefix.length)] : [])],
      rules: { 'standards/time-wording': 'error' },
    },
    ...Object.entries(baseline.files).filter(([file, value]) => file.startsWith(prefix) && value.lines > 1000 && /\.(?:[cm]?tsx?|[cm]?js)$/.test(file)).map(([file, value]) => ({
      files: [file.slice(prefix.length)],
      rules: { 'max-lines': ['error', { max: value.lines }] },
    })),
  ];
};
module.exports.noComments = noComments;
module.exports.timeWording = timeWording;
