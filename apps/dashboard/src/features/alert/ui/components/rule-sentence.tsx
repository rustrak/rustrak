import type { AlertType } from '@rustrak/client';
import { Fragment, type ReactNode } from 'react';
import { useFormatter } from 'use-intl';
import { cooldownUnit } from '@/features/alert/model/rule-summary';
import { useTranslations } from '@/shared/i18n/use-translations';
import {
  hasIssueType,
  type issueTypes,
  levels,
} from '@/shared/lib/rule-conditions';

/** A trigger's name, as the form offers it. */
export function useAlertTypeName() {
  const t = useTranslations('alerts.types');
  return (type: AlertType) => t(`${type}.name`);
}

export interface RuleShape {
  /** Any of them fires the rule. */
  types: AlertType[];
  environments: string[];
  minLevel: (typeof levels)[number] | 'any';
  /** New issues only: the event count that fires instead of the first. */
  minEvents: number;
  issueType: (typeof issueTypes)[number] | 'any';
  /** Sentry's "equal to"; `false` is "not equal to". */
  issueTypeInclude: boolean;
  cooldownMinutes: number;
  channels: string[];
}

/**
 * A rule said in one sentence, the way a reader would: "When a new issue
 * appears in production, of level error or higher, notify #alerts-prod, at
 * most once an hour." The parts a reader set are emphasised, so the sentence
 * doubles as a summary of the choices behind it.
 */
export function RuleSentence({ rule }: { rule: RuleShape }) {
  const t = useTranslations('alerts.sentence');
  const typeName = useAlertTypeName();
  const format = useFormatter();
  const strong = (chunks: ReactNode) => (
    <strong className="font-medium text-fg">{chunks}</strong>
  );
  const list = (items: string[]) => format.list(items, { type: 'conjunction' });
  const cooldown = cooldownUnit(rule.cooldownMinutes);

  // Each language orders the parts in `layout`: English says who to notify
  // before how often, Korean puts the environment and level before the event.
  // Every part gets its own key: the parts are siblings in one list, and each
  // brings a `<strong>` that use-intl keys the same way, so without one React
  // matches the wrong children on a re-render and repeats a part.
  const part = (key: string, node: ReactNode) => (
    <Fragment key={key}>{node}</Fragment>
  );
  return (
    <span>
      {t.rich('layout', {
        when: () =>
          part(
            'when',
            rule.types.length === 1
              ? t.rich(`when.${rule.types[0]}`, { strong })
              : t.rich('whenAny', {
                  triggers: format.list(
                    rule.types.map((type) => typeName(type)),
                    { type: 'disjunction' },
                  ),
                  strong,
                }),
          ),
        env: () =>
          part(
            'env',
            rule.environments.length
              ? t.rich('inEnvironments', {
                  envs: list(rule.environments),
                  strong,
                })
              : null,
          ),
        level: () =>
          part(
            'level',
            rule.minLevel !== 'any'
              ? t.rich('atLevel', { level: rule.minLevel, strong })
              : null,
          ),
        type: () =>
          part(
            'type',
            hasIssueType(rule.types) && rule.issueType !== 'any'
              ? t.rich(rule.issueTypeInclude ? 'ofType' : 'notOfType', {
                  type: t(`issueTypes.${rule.issueType}`),
                  strong,
                })
              : null,
          ),
        events: () =>
          part(
            'events',
            rule.types.includes('new_issue') && rule.minEvents > 1
              ? t.rich(
                  rule.types.length === 1
                    ? 'afterEvents'
                    : 'newIssuesAfterEvents',
                  { count: rule.minEvents, strong },
                )
              : null,
          ),
        notify: () =>
          part(
            'notify',
            rule.channels.length
              ? t.rich('notify', { channels: list(rule.channels), strong })
              : t.rich('notifyNobody', { strong }),
          ),
        frequency: () =>
          part(
            'frequency',
            cooldown
              ? t.rich(`atMostOnce.${cooldown.unit}`, {
                  count: cooldown.value,
                  strong,
                })
              : t('everyTime'),
          ),
      })}
    </span>
  );
}
