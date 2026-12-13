import type { AlertIntegration } from '@rustrak/client';
import { Select, SelectItem, Skeleton } from '@rustrak/ui';
import { useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { useTranslations } from '@/shared/i18n/use-translations';
import { QueryState } from '@/shared/ui/components/query-state';
import { alertQueries } from '../../api/queries';
import { buildChannelsPayload, readRoutingOverride } from '../../lib/routing';
import { ChannelRoutingFields } from './rule-editor/channel-picker/channel-routing-fields';

const UNSET = 'unset';
/** A choice's key: never numeric, so the choices keep their order. */
const choice = (id: number) => `integration-${id}`;

interface Set {
  integration_id: number;
  routing_override: Record<string, unknown>;
}

const asSet = (v: unknown): Set | undefined =>
  v && typeof v === 'object' && 'integration_id' in v ? (v as Set) : undefined;

interface Props {
  id: string;
  /** The kind of integration it takes: `slack`, `email`... */
  kind: string;
  /** `{ integration_id, routing_override }`, or unset. */
  value: unknown;
  /** What applies when nothing is set here. */
  inherited: unknown;
  disabled: boolean;
  /** A value, or `''` to unset it. */
  onChange: (value: unknown) => void;
}

/**
 * One of the instance's integrations of `kind`, and where it sends, as an
 * alert rule's channel: what a plugin's integration setting holds.
 */
export function IntegrationSettingControl(props: Props) {
  const settingsT = useTranslations('settings');
  const all = useQuery(alertQueries.integrations());
  return (
    <QueryState
      query={all}
      placeholder={<Skeleton className="h-9 w-full" />}
      title={settingsT('integrations.loadFailed')}
    >
      {(integrations) => (
        <Picker
          {...props}
          integrations={integrations.filter(
            (i) => i.provider_type === props.kind,
          )}
        />
      )}
    </QueryState>
  );
}

/** The control, once the integrations it picks from have loaded. */
function Picker({
  id,
  value,
  inherited,
  disabled,
  onChange,
  integrations,
}: Props & { integrations: AlertIntegration[] }) {
  const t = useTranslations('alerts');
  const set = asSet(value);
  const integration = integrations.find((i) => i.id === set?.integration_id);
  // Read with the integration known: how a saved override reads (recipients
  // as a list, say) depends on its provider.
  const [routing, setRouting] = useState(() =>
    readRoutingOverride(integration, set?.routing_override ?? {}),
  );
  const fallback = integrations.find(
    (i) => i.id === asSet(inherited)?.integration_id,
  );

  const send = (picked: AlertIntegration, fields: Record<string, string>) => {
    const [next] = buildChannelsPayload(
      [picked.id],
      { [picked.id]: fields },
      integrations,
    );
    onChange(next);
  };

  const choices: Record<string, string> = {
    [UNSET]: fallback
      ? t('integrationSetting.inherited', { name: fallback.name })
      : t('integrationSetting.unset'),
    ...Object.fromEntries(integrations.map((i) => [choice(i.id), i.name])),
  };

  return (
    <div className="flex flex-col gap-3">
      <Select
        id={id}
        value={set ? choice(set.integration_id) : UNSET}
        items={choices}
        disabled={disabled}
        onValueChange={(next) => {
          const picked = integrations.find((i) => choice(i.id) === next);
          setRouting({});
          if (picked) send(picked, {});
          else onChange('');
        }}
      >
        {Object.entries(choices).map(([key, label]) => (
          <SelectItem key={key} value={key}>
            {label}
          </SelectItem>
        ))}
      </Select>
      {integration ? (
        <ChannelRoutingFields
          integration={integration}
          routing={routing}
          disabled={disabled}
          onChange={(field, text) => {
            const fields = { ...routing, [field]: text };
            setRouting(fields);
            send(integration, fields);
          }}
          className=""
        />
      ) : null}
    </div>
  );
}
