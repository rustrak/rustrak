import { defineConfig } from '@rustrak/plugin';

export default defineConfig({
  name: 'Hello',
  rustrak: '>=0.33.0',
  icon: 'star',
  network: { allowedHosts: ['127.0.0.1', { setting: 'apiHosts' }] },
  core: { issues: ['read', 'update'] },
  integrations: { direct: ['email', 'webhook'] },
  github: true,
  gitlab: true,
  permissions: {
    stats: { scope: 'project', actions: ['read'] },
    'instance-echo': { scope: 'instance', actions: ['read'] },
    hits: { scope: 'project', actions: ['read', 'delete'] },
  },
  settings: {
    greeting: { type: 'text', default: 'Hello' },
    token: { type: 'secret' },
    maxPathLength: {
      type: 'number',
      scope: 'project',
      integer: true,
      default: 200,
      min: 10,
      max: 2000,
    },
    digestSchedule: { type: 'text', default: '0 9 * * *' },
    apiHosts: { type: 'text' },
    alerts: { type: 'integration', kind: 'slack', scope: 'project' },
    report: { type: 'integration', kind: 'email' },
    deploys: { type: 'integration', kind: 'webhook', scope: 'project' },
    bot: { type: 'integration', kind: 'custom_webhook' },
  },
});
