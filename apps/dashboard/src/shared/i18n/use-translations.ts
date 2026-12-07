import { cloneElement, isValidElement, type ReactNode, useMemo } from 'react';
import { useTranslations as useIntlTranslations, useLocale } from 'use-intl';
import { resolveParticles } from './josa';

/**
 * `useTranslations`, with Korean particles resolved (see `josa.ts`).
 *
 * use-intl has no hook between formatting a message and returning it, and the
 * particle can only be picked once the values are in the sentence. So every
 * component takes its translator from here rather than from use-intl
 * (`translations-through-josa.test.ts`). Outside Korean it returns use-intl's
 * translator untouched.
 */
export const useTranslations = ((
  ...args: Parameters<typeof useIntlTranslations>
) => {
  const t = useIntlTranslations(...args);
  const locale = useLocale();
  return useMemo(() => (locale === 'ko' ? withParticles(t) : t), [t, locale]);
}) as typeof useIntlTranslations;

type Translator = ReturnType<typeof useIntlTranslations>;

/**
 * A value is shown as it was given: a project named `집을(를)` keeps its
 * parentheses. Every `(` in a string value is followed by an invisible word
 * joiner, which no marker matches, and the joiner is taken out once the
 * catalogue's own markers are resolved.
 */
const GUARD = '\u2060';

function guarded<A extends unknown[]>(args: A): A {
  const [key, values, ...rest] = args;
  if (!values || typeof values !== 'object') return args;
  const safe = Object.fromEntries(
    Object.entries(values).map(([name, value]) => [
      name,
      typeof value === 'string' ? value.replaceAll('(', `(${GUARD}`) : value,
    ]),
  );
  return [key, safe, ...rest] as unknown as A;
}

const unguarded = (text: string) => text.replaceAll(GUARD, '');

/** The translator with every message run through `resolveParticles`. */
export function withParticles(t: Translator): Translator {
  const translate = (...args: Parameters<Translator>) =>
    unguarded(resolveParticles(t(...guarded(args))));

  return Object.assign(translate, {
    rich: (...args: Parameters<Translator['rich']>) =>
      resolveNode(t.rich(...guarded(args)), { before: '' }),
    markup: (...args: Parameters<Translator['markup']>) =>
      unguarded(resolveParticles(t.markup(...guarded(args)))),
    raw: t.raw,
    has: t.has,
  }) as unknown as Translator;
}

/**
 * Rich text is a tree: a particle can follow a tag, `<strong>{name}</strong>을(를)`,
 * so the walk carries the text read so far from one node to the next.
 */
function resolveNode(node: ReactNode, read: { before: string }): ReactNode {
  if (typeof node === 'string') {
    const resolved = unguarded(resolveParticles(node, read.before));
    read.before += resolved;
    return resolved;
  }
  if (typeof node === 'number') {
    read.before += node;
    return node;
  }
  if (Array.isArray(node)) return node.map((child) => resolveNode(child, read));
  if (isValidElement<{ children?: ReactNode }>(node)) {
    const children = node.props.children;
    if (children === undefined) return node;
    const resolved = resolveNode(children, read);
    return resolved === children
      ? node
      : cloneElement(node, { children: resolved });
  }
  return node;
}
