import { StructuredData, type StructuredDataProps } from '@rustrak/ui';
import { useTranslations } from '@/shared/i18n/use-translations';

/** `StructuredData` with its buttons named in the reader's language. */
export function DataTree(props: Omit<StructuredDataProps, 'labels'>) {
  const t = useTranslations('common');
  return (
    <StructuredData
      {...props}
      labels={{ copyValue: t('copyValue'), copyPath: t('copyPath') }}
    />
  );
}
