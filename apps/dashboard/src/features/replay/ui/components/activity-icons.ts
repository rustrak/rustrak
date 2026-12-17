import {
  ClickIcon,
  ConsoleIcon,
  ErrorIcon,
  type IconComponent,
  NetworkIcon,
} from '@rustrak/ui';
import type { ActivityKind } from '@/features/replay/lib/activity';

export const ACTIVITY_ICON: Record<ActivityKind, IconComponent> = {
  action: ClickIcon,
  error: ErrorIcon,
  console: ConsoleIcon,
  network: NetworkIcon,
};
