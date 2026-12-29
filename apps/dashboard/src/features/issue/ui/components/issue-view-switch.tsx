import { Tab, TabList, Tabs } from '@rustrak/ui';
import {
  ISSUE_VIEWS,
  type IssueView,
} from '@/features/issue/model/issue-table';
import { useTranslations } from '@/shared/i18n/use-translations';

/** Which issues the list shows by state, as the page's tabs. */
export function IssueViewSwitch({
  view,
  onViewChange,
}: {
  view: IssueView;
  onViewChange: (next: IssueView) => void;
}) {
  const t = useTranslations('issues');
  return (
    <Tabs
      value={view}
      onValueChange={(next) => onViewChange(next as IssueView)}
    >
      <TabList>
        {ISSUE_VIEWS.map((value) => (
          <Tab key={value} value={value}>
            {t(`table.views.${value}`)}
          </Tab>
        ))}
      </TabList>
    </Tabs>
  );
}
