import { type ComponentType, createContext, useContext } from 'react';

/** What an integration setting's control is given. */
export interface IntegrationControlProps {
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
 * The control an integration setting is drawn with: picking one of the
 * instance's integrations and where it sends is the alerts' form, which the
 * page provides.
 */
export const IntegrationControlContext =
  createContext<ComponentType<IntegrationControlProps> | null>(null);

export const useIntegrationControl = () =>
  useContext(IntegrationControlContext);
