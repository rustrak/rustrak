import type { Product } from '@rustrak/client';

/** Where a product sits in a project's sidebar. */
export const PRODUCT_GROUPS = [
  'triage',
  'explore',
  'insights',
  'monitors',
] as const;
export type ProductGroup = (typeof PRODUCT_GROUPS)[number];

/**
 * Every product, in its default order, with the sidebar group it sits in.
 *
 * The order here is what a project that never reordered anything gets, and
 * where a product the project's saved order does not mention -- one added in
 * a later release -- is placed.
 */
export const PRODUCTS: readonly { key: Product; group: ProductGroup }[] = [
  { key: 'issues', group: 'triage' },
  { key: 'feedback', group: 'triage' },
  { key: 'performance', group: 'explore' },
  { key: 'logs', group: 'explore' },
  { key: 'metrics', group: 'explore' },
  { key: 'releases', group: 'explore' },
  { key: 'replays', group: 'explore' },
  { key: 'agents', group: 'insights' },
  { key: 'crons', group: 'monitors' },
];

/** `issues` is always kept: the server refuses to turn it off. */
export const LOCKED_PRODUCT: Product = 'issues';

/**
 * The project's saved order, then every product it does not mention in the
 * default order. Duplicates and unknown keys in the saved order are dropped.
 */
export function orderedProducts(saved: readonly Product[]): Product[] {
  const known = new Set(PRODUCTS.map((p) => p.key));
  const seen = new Set<Product>();
  const first = saved.filter((key) => {
    if (!known.has(key) || seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  return [...first, ...PRODUCTS.map((p) => p.key).filter((k) => !seen.has(k))];
}

/**
 * Whether a project keeps `product`'s data. The same rule as the server's
 * `Project::keeps`: agents need performance too.
 */
export function keepsProduct(
  disabled: readonly Product[],
  product: Product,
): boolean {
  if (product === LOCKED_PRODUCT) return true;
  if (product === 'agents' && disabled.includes('performance')) return false;
  return !disabled.includes(product);
}

/**
 * An order listed by group, put back into the slots each group holds in the
 * saved order. The sidebar ranks some pages by a product of another group
 * (Web Vitals by performance), so the order across groups is kept as saved.
 */
export function inSavedSlots(
  grouped: readonly Product[],
  saved: readonly Product[],
): Product[] {
  const group = (p: Product) => PRODUCTS.find((x) => x.key === p)?.group;
  const queues = new Map(
    PRODUCT_GROUPS.map((g) => [g, grouped.filter((p) => group(p) === g)]),
  );
  return saved.map((p) => queues.get(group(p) ?? 'triage')?.shift() ?? p);
}
