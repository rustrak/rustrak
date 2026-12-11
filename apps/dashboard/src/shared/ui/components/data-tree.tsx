import { StructuredData, type StructuredDataProps } from '@rustrak/ui';
import { useTranslations } from '@/shared/i18n/use-translations';
import { useCopy } from '@/shared/ui/hooks/use-copy';

/**
 * `StructuredData` with its buttons named in the reader's language, copying
 * through the page's helper: it falls back over plain HTTP and says so when
 * the browser refuses.
 */
export function DataTree(props: Omit<StructuredDataProps, 'labels' | 'copy'>) {
  const t = useTranslations('common');
  const { copy } = useCopy();
  return (
    <StructuredData
      {...props}
      labels={{ copyValue: t('copyValue'), copyPath: t('copyPath') }}
      copy={async (text) => {
        // A refused copy keeps the row's button from showing the check.
        if (!(await copy(text))) throw new Error('clipboard unavailable');
      }}
    />
  );
}
