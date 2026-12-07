import { FacetsIcon, HashIcon, QueryBar, type QueryField } from '@rustrak/ui';
import {
  AGGREGATES,
  BAR_KEYS,
  type BarState,
  barFilters,
  fromBar,
  type MetricRef,
} from '@/features/metric/model/metric-view';
import { useTranslations } from '@/shared/i18n/use-translations';

/**
 * The metric's search bar, Sentry's metric query in one place: `aggregate:`
 * folds it, `group:` splits it, and each attribute it was sent with is a
 * `key:` to filter on. The metric is the page's, picked from the list.
 */
export function MetricSearch({
  state,
  shown,
  attributes,
  onChange,
}: {
  /** What the address chose. */
  state: BarState;
  /** The metric shown. */
  shown: MetricRef;
  /** The keys the metric's samples carry. */
  attributes: string[];
  onChange: (next: ReturnType<typeof fromBar>) => void;
}) {
  const t = useTranslations('metrics');
  const own = attributes.filter(
    (key) => !(BAR_KEYS as readonly string[]).includes(key),
  );
  const fields: QueryField[] = [
    {
      key: 'aggregate',
      label: t('fields.aggregate'),
      icon: HashIcon,
      variant: 'options',
      // Several of one Sentry group share the chart (`aggregatesFor`).
      multiple: true,
      options: AGGREGATES[shown.metric_type].map((a) => ({
        value: a,
        label: t(`aggregates.${a}`),
      })),
    },
    {
      key: 'group',
      label: t('groupBy'),
      icon: FacetsIcon,
      variant: 'options',
      multiple: false,
      options: attributes.map((key) => ({ value: key, label: key })),
    },
    ...own.map((key) => ({ key, label: key, variant: 'text' as const })),
  ];

  return (
    <QueryBar
      className="min-w-0 max-sm:basis-full"
      fields={fields}
      filters={barFilters({ ...state, metric: undefined }, [shown])}
      search=""
      placeholder={t('search')}
      onChange={(next) => onChange(fromBar(next.filters, shown, [shown]))}
    />
  );
}
