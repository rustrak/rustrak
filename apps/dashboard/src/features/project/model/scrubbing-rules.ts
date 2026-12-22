/**
 * A project's Advanced Data Scrubbing rules (`relay_pii_config`) as the
 * editor lists them, and back, as Sentry's editor does: each rule a method,
 * a type of data and a selector. What the editor cannot show (`multiple`,
 * `alias`, `redact_pair`, `@common`…) is listed as it is and written back
 * untouched, where Sentry's editor would drop it on the next save.
 */

export const RULE_TYPES = [
  'pattern',
  'creditcard',
  'password',
  'ip',
  'imei',
  'email',
  'uuid',
  'pemkey',
  'url_auth',
  'us_ssn',
  'userpath',
  'mac',
  'anything',
] as const;
export type RuleType = (typeof RULE_TYPES)[number];

export const METHODS = ['mask', 'remove', 'hash', 'replace'] as const;
export type Method = (typeof METHODS)[number];

/** A rule the editor can change. */
export interface EditableRule {
  kind: 'editable';
  /** The selector, such as `$string` or `extra.note`. */
  source: string;
  type: RuleType;
  method: Method;
  /** For `pattern`: the regular expression. */
  pattern?: string;
  /** For `pattern`: only its first group is redacted, not the whole match. */
  replaceCaptured?: boolean;
  /** For `replace`: the text put in place. */
  placeholder?: string;
}

/** A rule the editor lists but cannot change: written back as it was. */
export interface KeptRule {
  kind: 'kept';
  source: string;
  /** Its id in the config, or a built-in's name (`@common`). */
  ruleId: string;
}

export type ScrubbingRule = EditableRule | KeptRule;

interface RuleSpec {
  type: string;
  pattern?: string;
  replaceGroups?: number[];
  redaction?: { method?: string; text?: string };
  rule?: string;
  rules?: string[];
  [key: string]: unknown;
}

interface PiiConfig {
  rules?: Record<string, RuleSpec>;
  applications?: Record<string, string[]>;
}

const parse = (config: string | null): PiiConfig =>
  config?.trim() ? (JSON.parse(config) as PiiConfig) : {};

const isType = (type: string): type is RuleType =>
  (RULE_TYPES as readonly string[]).includes(type);
const isMethod = (method: string | undefined): method is Method =>
  (METHODS as readonly string[]).includes(method ?? '');

/** Built-in names that differ from the type's (`@usssn` is `us_ssn`). */
const BUILT_IN_TYPES: Record<string, string> = {
  urlauth: 'url_auth',
  usssn: 'us_ssn',
};

/** A built-in rule such as `@email:mask`, applied at `source`. */
function readBuiltIn(source: string, ruleId: string): ScrubbingRule {
  const [name = '', method] = ruleId.slice(1).split(':');
  const type = BUILT_IN_TYPES[name] ?? name;
  if (!isType(type) || type === 'pattern' || !isMethod(method)) {
    return { kind: 'kept', source, ruleId };
  }
  return { kind: 'editable', source, type, method };
}

/**
 * Whether a pattern replaces only its first group; `undefined` when it
 * replaces other groups, which the editor cannot show.
 */
function replacesCaptured(groups: number[] | undefined): boolean | undefined {
  if (!groups) return false;
  if (groups.length === 1 && groups[0] === 1) return true;
  if (groups.length === 1 && groups[0] === 0) return false;
  return undefined;
}

/** `ruleId`, applied at `source`, as the editor shows it. */
function readRule(
  source: string,
  ruleId: string,
  rules: Record<string, RuleSpec>,
): ScrubbingRule {
  const kept: KeptRule = { kind: 'kept', source, ruleId };
  const spec = rules[ruleId];
  if (!spec) return ruleId.startsWith('@') ? readBuiltIn(source, ruleId) : kept;
  const method = spec.redaction?.method;
  if (!isType(spec.type) || !isMethod(method)) return kept;
  const rule: EditableRule = {
    kind: 'editable',
    source,
    type: spec.type,
    method,
  };
  if (spec.type === 'pattern') {
    const replaceCaptured = replacesCaptured(spec.replaceGroups);
    if (replaceCaptured === undefined) return kept;
    rule.pattern = spec.pattern ?? '';
    rule.replaceCaptured = replaceCaptured;
  }
  if (method === 'replace' && spec.redaction?.text !== undefined) {
    rule.placeholder = spec.redaction.text;
  }
  return rule;
}

/** The rules of `config`, a stored `relay_pii_config`, in its order. */
export function readRules(config: string | null): ScrubbingRule[] {
  const { rules = {}, applications = {} } = parse(config);
  return Object.entries(applications).flatMap(([source, ids]) =>
    ids.map((ruleId) => readRule(source, ruleId, rules)),
  );
}

function writeRule(rule: EditableRule): RuleSpec {
  const redaction =
    rule.method === 'replace'
      ? { method: rule.method, text: rule.placeholder }
      : { method: rule.method };
  if (rule.type !== 'pattern') return { type: rule.type, redaction };
  return {
    type: rule.type,
    pattern: rule.pattern ?? '',
    redaction,
    ...(rule.replaceCaptured ? { replaceGroups: [1] } : {}),
  };
}

/** The ids `ruleId` stands on: itself, and what it names, all the way down. */
function dependencies(
  ruleId: string,
  rules: Record<string, RuleSpec>,
  found: Set<string>,
): void {
  const spec = rules[ruleId];
  if (!spec || found.has(ruleId)) return;
  found.add(ruleId);
  for (const inner of [spec.rule, ...(spec.rules ?? [])]) {
    if (inner) dependencies(inner, rules, found);
  }
}

/**
 * `rules` as a `relay_pii_config`, the kept ones taken from `original`; an
 * empty string, which clears the config, when there are none. Each editable
 * rule is its own, numbered as Sentry numbers them, skipping the ids the
 * kept ones hold.
 */
export function writeRules(
  rules: ScrubbingRule[],
  original: string | null,
): string {
  if (rules.length === 0) return '';
  const originalRules = parse(original).rules ?? {};
  const kept = new Set<string>();
  for (const rule of rules) {
    if (rule.kind === 'kept') dependencies(rule.ruleId, originalRules, kept);
  }
  const out: Record<string, RuleSpec> = {};
  for (const id of kept) out[id] = originalRules[id] as RuleSpec;
  const applications: Record<string, string[]> = {};
  let next = 0;
  for (const rule of rules) {
    let id: string;
    if (rule.kind === 'kept') {
      id = rule.ruleId;
    } else {
      while (kept.has(String(next))) next += 1;
      id = String(next);
      next += 1;
      out[id] = writeRule(rule);
    }
    const ids = (applications[rule.source] ??= []);
    if (!ids.includes(id)) ids.push(id);
  }
  return JSON.stringify({ rules: out, applications });
}

/** Which field of the editor a refused config is the fault of, and why. */
export type Fault =
  | { field: 'source'; reason: string }
  | { field: 'pattern'; reason: string }
  | { field: 'pattern'; tooLarge: true };

/**
 * The field the server's `relay_pii_config` error is about, read as
 * Sentry's editor reads Relay's: a selector, a pattern that does not parse
 * or one too large. `undefined` for anything else.
 */
export function faultOf(error: string): Fault | undefined {
  const message = error.replace(/^Validation error: /, '');
  if (message.startsWith('invalid selector: ')) {
    return {
      field: 'source',
      reason: message.slice('invalid selector: '.length),
    };
  }
  if (message.startsWith('regex parse error:')) {
    const line = message.split('\n').find((l) => l.startsWith('error:'));
    return {
      field: 'pattern',
      reason: (line ?? message).replace(/^error:\s*/, ''),
    };
  }
  if (message.startsWith('Compiled regex exceeds size limit')) {
    return { field: 'pattern', tooLarge: true };
  }
  return undefined;
}

const OPERATORS = ['&&', '||'];
const isOperator = (word: string) => /^(&&?|\|\|?)$/.test(word);

/**
 * What can complete the last word of `source`, a selector being typed, as
 * Sentry's source field offers it: the operators after a whole selector,
 * otherwise the selectors holding what was typed, and `!` before one.
 */
export function completions(source: string, values: string[]): string[] {
  const words = source.split(' ');
  const word = words.at(-1) ?? '';
  const before = words.slice(0, -1).filter(Boolean).at(-1);
  if (word === '' && before && !isOperator(before) && before !== '!') {
    return OPERATORS;
  }
  if (/^[&|]/.test(word)) return OPERATORS.filter((o) => o.startsWith(word));
  const typed = word.replace(/^!/, '').toLowerCase();
  const found = values.filter((value) => value.toLowerCase().includes(typed));
  return word === '' ? [...found, '!'] : found;
}

/** `source` with `choice` in place of its last word. */
export function applyCompletion(source: string, choice: string): string {
  const words = source.split(' ');
  const word = words.pop() ?? '';
  let next: string;
  if (choice === '!') next = '!';
  else if (OPERATORS.includes(choice)) next = `${choice} `;
  else next = (word.startsWith('!') ? '!' : '') + choice;
  return [...words, next].join(' ');
}

/** An event id as the API takes it, 32 hex digits; `undefined` if not one. */
export function eventIdOf(text: string): string | undefined {
  const id = text.trim().replaceAll('-', '').toLowerCase();
  return /^[0-9a-f]{32}$/.test(id) ? id : undefined;
}

/** Whether `pattern` has a group to replace alone, by Sentry's measure. */
export const hasCaptureGroups = (pattern: string) => /\(.*\)/.test(pattern);

/**
 * Selectors offered before an event is given, as Sentry offers them, each
 * with the key of what it names. Attachments and minidumps are left out:
 * Rustrak does not scrub them.
 */
export const COMMON_SELECTORS = [
  ['**', 'allFields'],
  ['password', 'passwordFields'],
  ['$error.value', 'errorValue'],
  ['$message', 'message'],
  ['extra.MyValue', 'extraKey'],
  ['extra.**', 'extraAll'],
  ['$http.headers.x-custom-token', 'header'],
  ['$user.ip_address', 'userIp'],
  ['$frame.vars.foo', 'frameVar'],
  ['contexts.device.timezone', 'deviceTimezone'],
  ['tags.server_name', 'tag'],
  ['code_file', 'codeFile'],
  ['debug_file', 'debugFile'],
] as const;

/** What the editor's form holds. */
export type RuleForm = Omit<EditableRule, 'kind'>;

/** The rule `form` describes, without what its type and method leave out. */
export function ruleFromForm(form: RuleForm): EditableRule {
  const rule: EditableRule = {
    kind: 'editable',
    method: form.method,
    type: form.type,
    source: form.source.trim(),
  };
  if (form.type === 'pattern') {
    rule.pattern = form.pattern ?? '';
    rule.replaceCaptured =
      !!form.replaceCaptured && hasCaptureGroups(rule.pattern);
  }
  if (form.method === 'replace' && form.placeholder) {
    rule.placeholder = form.placeholder;
  }
  return rule;
}
