import type {
  ProjectResponse,
  ReplaysListResponse,
  ReplaysSelectorsResponse,
} from '@rustrak/client';
import {
  EmptyState,
  Page,
  PageHeader,
  Skeleton,
  Tab,
  TabList,
  Tabs,
} from '@rustrak/ui';
import { noop, useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { createFileRoute, Navigate } from '@tanstack/react-router';
import { useDeferredValue } from 'react';
import { projectQueries } from '@/features/project/api/queries';
import { replayQueries } from '@/features/replay/api/queries';
import {
  REPLAY_FILTER_VARIANTS,
  replayListParams,
  withServerQuery,
} from '@/features/replay/model/replay-table';
import { ReplaysTable } from '@/features/replay/ui/components/replays-table';
import { SelectorsTable } from '@/features/replay/ui/components/selectors-table';
import { useTranslations } from '@/shared/i18n/use-translations';
import { searchOneOf, searchString } from '@/shared/lib/search-params';
import {
  pageBeyondEnd,
  type TableSearch,
  tableSearch,
} from '@/shared/lib/table-search';
import { Link } from '@/shared/ui/components/link';
import { PageLoading } from '@/shared/ui/components/page-loading';

const table = tableSearch({
  variants: REPLAY_FILTER_VARIANTS,
  pageSize: 25,
  normalise: withServerQuery,
  defaultSort: { id: 'replay', desc: true },
});

interface ReplaysSearch extends TableSearch {
  /** The elements clicks went unanswered on, instead of the replays. */
  view?: 'selectors';
  /** Only the replays that recorded an error of this issue. */
  issue?: string;
  /** Only the replays with a dead click on this element. */
  selector?: string;
}

/** The elements ranked by their dead clicks, a page of them. */
function selectorsList(projectId: number, search: ReplaysSearch) {
  const { pagination } = table.read(search);
  return replayQueries.selectors(projectId, {
    page: pagination.pageIndex + 1,
    per_page: pagination.pageSize,
  });
}

/** The page of replays a URL shows, the same entry for loader and page. */
function replaysList(projectId: number, search: ReplaysSearch) {
  return replayQueries.list(projectId, {
    ...replayListParams(table.read(search)),
    issue_id: search.issue,
    selector: search.selector,
  });
}

const UUID = /^[0-9a-f]{8}-?([0-9a-f]{4}-?){3}[0-9a-f]{12}$/i;

/** Session replays: what users saw and did, newest first unless sorted. */
export const Route = createFileRoute('/_authenticated/projects/$id/replays/')({
  validateSearch: (search: Record<string, unknown>): ReplaysSearch => {
    const issue = searchString(search.issue);
    return {
      ...table.validate(search),
      view: searchOneOf(search.view, ['selectors'] as const),
      issue: issue && UUID.test(issue) ? issue : undefined,
      selector: searchString(search.selector),
    };
  },
  loaderDeps: ({ search }) => search,
  loader: ({ context: { queryClient }, params, deps }) => {
    if (deps.view === 'selectors') {
      void queryClient.query(selectorsList(params.id, deps)).catch(noop);
    } else {
      void queryClient.query(replaysList(params.id, deps)).catch(noop);
      void queryClient.query(replayQueries.facets(params.id)).catch(noop);
    }
  },
  pendingComponent: ReplaysLoading,
  component: ReplaysPage,
});

function ReplaysPage() {
  const search = Route.useSearch();
  return search.view === 'selectors' ? <SelectorsPage /> : <ReplaysListPage />;
}

function SelectorsPage() {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const search = useDeferredValue(live);
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: selectors } = useSuspenseQuery(
    selectorsList(projectId, search),
  );
  if (search === live && beyondEnd(search, selectors) !== false) {
    return <LastPage of={selectors} />;
  }
  return (
    <ReplaysScreen
      project={project}
      selectors={selectors}
      loading={search !== live}
    />
  );
}

function ReplaysListPage() {
  const { id: projectId } = Route.useParams();
  const live = Route.useSearch();
  const search = useDeferredValue(live);
  const { data: project } = useSuspenseQuery(projectQueries.detail(projectId));
  const { data: page } = useSuspenseQuery(replaysList(projectId, search));

  if (search === live && beyondEnd(search, page) !== false) {
    return <LastPage of={page} />;
  }

  return (
    <ReplaysScreen project={project} page={page} loading={search !== live} />
  );
}

/** The last page there is, when the address names a later one. */
function beyondEnd(search: ReplaysSearch, of: { total_pages: number }) {
  return pageBeyondEnd(
    table.read(search).pagination.pageIndex + 1,
    of.total_pages,
  );
}

function LastPage({ of }: { of: { total_pages: number } }) {
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  return (
    <Navigate
      to="/projects/$id/replays"
      params={{ id: projectId }}
      search={{ ...search, page: beyondEnd(search, of) || undefined }}
      replace
    />
  );
}

function ReplaysLoading() {
  return (
    <PageLoading>
      <ReplaysScreen loading />
    </PageLoading>
  );
}

function ReplaysScreen({
  project,
  page,
  selectors,
  loading,
}: {
  project?: ProjectResponse;
  page?: ReplaysListResponse;
  selectors?: ReplaysSelectorsResponse;
  loading: boolean;
}) {
  const t = useTranslations('replays');
  const { id: projectId } = Route.useParams();
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const query = table.read(search);
  // What the filters offer; the list does not wait for it. The skeleton
  // reads nothing, or unmounting it would cancel the loader's request.
  const facets = useQuery({
    ...replayQueries.facets(projectId),
    enabled: !!project && !search.view,
    subscribed: !!project && !search.view,
  }).data;
  const filtered =
    query.search !== '' ||
    query.filters.length > 0 ||
    !!search.issue ||
    !!search.selector;
  const view = search.view ?? 'replays';
  const onQueryChange = (updater: (q: typeof query) => typeof query) =>
    navigate({
      search: (prev) => ({ ...prev, ...table.apply(updater, prev) }),
    });

  return (
    <div className="flex h-full flex-col">
      {project ? (
        <title>{t('meta.listTitle', { project: project.name })}</title>
      ) : null}
      <PageHeader
        title={t('title')}
        summary={summary(t, projectId, search, project, page, selectors)}
        tabs={
          <Tabs
            value={view}
            onValueChange={(next) =>
              navigate({
                search: next === 'selectors' ? { view: 'selectors' } : {},
              })
            }
          >
            <TabList>
              <Tab value="replays">{t('tabs.replays')}</Tab>
              <Tab value="selectors">{t('tabs.selectors')}</Tab>
            </TabList>
          </Tabs>
        }
      />
      {view === 'selectors' ? (
        <Page scroll={false}>
          <SelectorsTable
            projectId={projectId}
            page={selectors}
            query={query}
            onQueryChange={onQueryChange}
            loading={loading}
          />
        </Page>
      ) : page && page.total_count === 0 && !loading && !filtered ? (
        <EmptyState
          title={t('empty.title')}
          description={t.rich('empty.description', {
            code: (chunks) => <code className="font-mono">{chunks}</code>,
          })}
        />
      ) : (
        <Page scroll={false}>
          <ReplaysTable
            projectId={projectId}
            page={page}
            query={query}
            facets={facets}
            onQueryChange={onQueryChange}
            loading={loading}
          />
        </Page>
      )}
    </div>
  );
}

/** The header's line: the project, then what the list holds and why. */
function summary(
  t: ReturnType<typeof useTranslations<'replays'>>,
  projectId: number,
  search: ReplaysSearch,
  project?: ProjectResponse,
  page?: ReplaysListResponse,
  selectors?: ReplaysSelectorsResponse,
) {
  if (project && selectors) {
    return [
      project.name,
      t('selectors.count', { count: selectors.total_count }),
    ];
  }
  if (!(project && page)) {
    return [<Skeleton key="summary" className="h-4 w-48" />];
  }
  const narrowed = search.issue || search.selector;
  return [
    project.name,
    search.issue
      ? t('countOfIssue', { count: page.total_count })
      : search.selector
        ? t('countOfSelector', {
            count: page.total_count,
            selector: search.selector,
          })
        : t('count', { count: page.total_count }),
    narrowed ? (
      <Link key="all" href={`/projects/${projectId}/replays`}>
        {t('allReplays')}
      </Link>
    ) : null,
  ];
}
