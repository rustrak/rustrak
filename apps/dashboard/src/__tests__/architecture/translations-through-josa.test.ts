import { projectFiles } from 'archunit';
import { describe, expect, it } from 'vitest';
import { isTestFile, posix, withoutComments } from './predicates';

/**
 * Every translator comes from `shared/i18n/use-translations.ts`, never from
 * use-intl.
 *
 * Korean writes a particle after a value in both forms, `{name}을(를)`, and
 * only that hook picks the one the word takes (`josa.ts`). A component that
 * imports use-intl's `useTranslations` still renders, and shows the reader
 * "Slack을(를) 삭제할까요?" where every other screen says "Slack을".
 */

/** The one module that wraps use-intl's translator. */
const isTheHook = (path: string) =>
  posix(path).endsWith('src/shared/i18n/use-translations.ts');

const USE_INTL_TRANSLATIONS =
  /import\s*(?:type\s*)?{[^}]*\buseTranslations\b[^}]*}\s*from\s*['"]use-intl['"]/;

describe('translators resolve Korean particles', () => {
  it('has no useTranslations from use-intl outside the hook', async () => {
    const rule = projectFiles()
      .inFolder('src/**')
      .shouldNot()
      .adhereTo(
        (file) =>
          !isTestFile(file.path) &&
          !isTheHook(file.path) &&
          USE_INTL_TRANSLATIONS.test(withoutComments(file.content)),
        'imports useTranslations from use-intl rather than shared/i18n/use-translations',
      );

    await expect(rule).toPassAsync();
  });
});
