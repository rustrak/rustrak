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

/** The translator with every message run through `resolveParticles`. */
export function withParticles(t: Translator): Translator {
  const translate = (...args: Parameters<Translator>) =>
    resolveParticles(t(...args));

  return Object.assign(translate, {
    rich: (...args: Parameters<Translator['rich']>) =>
      resolveNode(t.rich(...args), { before: '' }),
    markup: (...args: Parameters<Translator['markup']>) =>
      resolveParticles(t.markup(...args)),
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
    const resolved = resolveParticles(node, read.before);
    read.before = (read.before + resolved).slice(-16);
    return resolved;
  }
  if (typeof node === 'number') {
    read.before = (read.before + node).slice(-16);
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
