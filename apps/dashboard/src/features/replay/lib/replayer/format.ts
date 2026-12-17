/**
 * The parts of a recording the player reads. The SDK's recorder writes them,
 * but anyone who knows a DSN can send one, so none of it is to be trusted.
 */

export const EVENT = { snapshot: 2, incremental: 3, meta: 4 } as const;

export const SOURCE = {
  mutation: 0,
  mouseMove: 1,
  mouseInteraction: 2,
  scroll: 3,
  viewportResize: 4,
  input: 5,
  touchMove: 6,
  media: 7,
  styleSheetRule: 8,
  canvas: 9,
  font: 10,
  drag: 12,
  styleDeclaration: 13,
  adoptedStyleSheet: 15,
} as const;

export const INTERACTION = {
  click: 2,
  focus: 5,
  blur: 6,
  touchStart: 7,
  touchEnd: 9,
  touchCancel: 10,
} as const;

export const NODE = {
  document: 0,
  doctype: 1,
  element: 2,
  text: 3,
  comment: 5,
} as const;

export interface RecordedNode {
  type: number;
  id: number;
  childNodes?: RecordedNode[];
  /** Of a document: `BackCompat` when it was laid out in quirks mode. */
  compatMode?: string;
  /** Of an element. */
  tagName?: string;
  attributes?: Record<string, AttributeValue>;
  isSVG?: boolean;
  isShadowHost?: boolean;
  /** A child of its parent's shadow root, not of the parent itself. */
  isShadow?: boolean;
  /** Of a text or a comment. */
  textContent?: string;
  /** Of a doctype. */
  name?: string;
  publicId?: string;
  systemId?: string;
}

/** A style as what changed in it: a value, one with a priority, or gone. */
export type StyleChange = Record<string, string | [string, string] | false>;
export type AttributeValue = string | number | boolean | null | StyleChange;

export interface AddedNode {
  parentId: number;
  nextId: number | null;
  node: RecordedNode;
}

export interface Mutation {
  removes: { id: number }[];
  adds: AddedNode[];
  texts: { id: number; value: string | null }[];
  attributes: { id: number; attributes: Record<string, AttributeValue> }[];
}

export interface AddedRule {
  rule: string;
  /** A path of indexes, for a rule inside another. */
  index?: number | number[];
}

/** Which stylesheet: an element's own, or a constructed one. */
export interface SheetRef {
  id?: number;
  styleId?: number;
}

export interface SheetChange extends SheetRef {
  adds?: AddedRule[];
  removes?: { index: number | number[] }[];
  replace?: string;
  replaceSync?: string;
}

export interface RuleChange extends SheetRef {
  index: number[];
  set?: { property: string; value: string | null; priority?: string };
  remove?: { property: string };
}

export interface AdoptedSheets {
  /** The document, or the host of the shadow root, adopting them. */
  id: number;
  styleIds: number[];
  styles?: { styleId: number; rules: AddedRule[] }[];
}

export interface CanvasChange {
  id: number;
  commands?: { property: string; args: unknown[] }[];
}

export interface MediaChange {
  id: number;
  /** 0 play, 1 pause, 2 seeked, 3 volume, 4 rate. */
  type: number;
  currentTime?: number;
  playbackRate?: number;
}

export interface RecordedFont {
  family: string;
  fontSource: string;
  /** The source is the font's bytes, as a JSON array. */
  buffer: boolean;
  descriptors?: FontFaceDescriptors;
}
