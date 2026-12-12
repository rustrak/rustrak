export type PickStorage = Pick<Storage, 'getItem' | 'setItem'>;

/**
 * A choice the reader made last (a window, a sort), kept in `storage` under
 * `key`, for the pages whose address names no `param` to open on. The
 * address, and a default saved view, still come first.
 *
 * An address keeps the pick it was entered with (`enter`, on each new
 * address): a pick writes its value into the new address, so the address as
 * it was, still rendered while the new reads load, must keep reading the old
 * one; and a pick in another tab must not change one half of a page. A new
 * address without `param` (another page, a saved view with none) takes the
 * last pick up.
 *
 * `storage` is read on every call, since touching it throws where the browser
 * refuses site data; the pages then open on their default, as before.
 */
export function createLastPick(
  key: string,
  param: string,
  storage: () => PickStorage,
) {
  const stored = () => {
    try {
      return storage().getItem(key);
    } catch {
      // Refused: see above.
      return null;
    }
  };
  let current: string | null | undefined;
  return {
    remember(value: string) {
      try {
        storage().setItem(key, value);
      } catch {
        // Refused: the pages keep opening on their default.
      }
      // A clear can leave the address as it was (it showed the last pick),
      // which `enter` never sees, so it takes effect at once.
      if (value === '') current = '';
    },
    /** The reader moves to an address with this search. */
    enter(search: Record<string, unknown>) {
      if (!(param in search)) current = stored();
    },
    /** The last pick, as the address was entered with it. */
    read(): string | null {
      if (current === undefined) current = stored();
      return current;
    },
  };
}

/**
 * The sort last picked on a project's issues, for the list to open on when
 * its address names none (#605), as Sentry's stream keeps
 * `issue-stream-sort:<org>`. Empty when the reader cleared it.
 */
export const lastIssueSort = createLastPick(
  'rustrak:issue-sort',
  'sort',
  () => localStorage,
);
