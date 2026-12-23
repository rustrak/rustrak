import type { ReactNode } from 'react';
import { type MetaTree, metaTreeAt, nodeOf } from '@/shared/lib/meta';
import { AnnotatedText } from '@/shared/ui/components/annotated-text';

/**
 * For a tree of `DataTree`: draws each value scrubbing changed, found in
 * `tree`, the annotations of the value the tree shows.
 */
export function annotatedScalar(tree: MetaTree | undefined) {
  if (!tree) return undefined;
  return (value: unknown, keys: (string | number)[]): ReactNode => {
    const meta = nodeOf(metaTreeAt(tree, keys));
    if (!meta?.rem?.length) return undefined;
    return (
      <AnnotatedText text={value == null ? null : String(value)} meta={meta} />
    );
  };
}
