import type { RecordedEvent } from '@/features/replay/lib/recording';
import { setAttributes, setField } from './attributes';
import { playableCss, STATE_ATTRIBUTE } from './css';
import {
  type AddedNode,
  type AddedRule,
  type AdoptedSheets,
  type AttributeValue,
  type CanvasChange,
  EVENT,
  type MediaChange,
  type Mutation,
  NODE,
  type RecordedFont,
  type RecordedNode,
  type RuleChange,
  type SheetChange,
  type SheetRef,
  SOURCE,
} from './format';

const SVG = 'http://www.w3.org/2000/svg';

/** SVG's names keep their case, which the recorder does not write down. */
const SVG_TAGS = new Map(
  [
    'animateMotion',
    'animateTransform',
    'clipPath',
    'feBlend',
    'feColorMatrix',
    'feComponentTransfer',
    'feComposite',
    'feConvolveMatrix',
    'feDiffuseLighting',
    'feDisplacementMap',
    'feDistantLight',
    'feDropShadow',
    'feFlood',
    'feFuncA',
    'feFuncB',
    'feFuncG',
    'feFuncR',
    'feGaussianBlur',
    'feImage',
    'feMerge',
    'feMergeNode',
    'feMorphology',
    'feOffset',
    'fePointLight',
    'feSpecularLighting',
    'feSpotLight',
    'feTile',
    'feTurbulence',
    'foreignObject',
    'linearGradient',
    'radialGradient',
    'textPath',
  ].map((name) => [name.toLowerCase(), name]),
);

/** A picture of a canvas, and where on it: left, top, width, height. */
interface Drawing {
  src: string;
  box: number[];
}

interface Playback {
  /** When, and from which second of the media, it last started or stopped. */
  at: number;
  from: number;
  rate: number;
  playing: boolean;
}

/** A frame, a shadow host or a plain parent: what a node is inside of. */
function parentOf(node: Node): Node | null {
  return (
    node.parentNode ??
    (node as ShadowRoot).host ??
    (node as Document).defaultView?.frameElement ??
    null
  );
}

/**
 * The page a recording describes, rebuilt in a frame and changed as its
 * events are applied. Applying is all it does: which events, and when, is the
 * player's.
 *
 * What is drawn here was sent by whoever knows the DSN. The frame is
 * sandboxed without `allow-scripts`, and every node is created by the frame's
 * own document, never by the dashboard's: that, and not the attributes left
 * out, is what keeps a recorded page from running anything.
 */
export class RecordedPage {
  readonly frame: HTMLIFrameElement;
  private readonly onResize: (width: number, height: number) => void;
  private nodes = new Map<number, Node>();
  private ids = new WeakMap<Node, number>();
  /** Ids given a node since a mutation began, for those waiting on one. */
  private placed: number[] = [];
  private sheets = new Map<number, CSSStyleSheet>();
  private fonts: { doc: Document; face: FontFace }[] = [];
  private media = new Map<number, Playback>();
  // Put off to `settle`: each costs a layout or a decode, and of a run of
  // them only the last one is ever seen.
  private scrolls = new Map<number, { x: number; y: number }>();
  private drawings = new Map<number, Drawing>();
  private marked: Record<keyof typeof STATE_ATTRIBUTE, Element[]> = {
    hover: [],
    focus: [],
    'focus-within': [],
    'focus-visible': [],
  };

  constructor(
    parent: HTMLElement,
    onResize: (width: number, height: number) => void,
  ) {
    this.onResize = onResize;
    // Sandboxed on the next line, without `allow-scripts`: see above.
    // react-doctor-disable-next-line react-doctor/iframe-missing-sandbox
    this.frame = parent.ownerDocument.createElement('iframe');
    this.frame.setAttribute('sandbox', 'allow-same-origin');
    this.frame.tabIndex = -1;
    this.frame.inert = true;
    this.frame.style.cssText =
      'display:block;border:0;background:#fff;pointer-events:none;color-scheme:light';
    parent.append(this.frame);
  }

  /** Starts over from a full snapshot. */
  rebuild(event: RecordedEvent) {
    const { node, initialOffset } = (event.data ?? {}) as {
      node?: RecordedNode;
      initialOffset?: { left: number; top: number };
    };
    this.nodes.clear();
    this.sheets.clear();
    this.media.clear();
    this.scrolls.clear();
    this.drawings.clear();
    this.placed = [];
    for (const { doc, face } of this.fonts) doc.fonts.delete(face);
    this.fonts = [];
    for (const list of Object.values(this.marked)) list.length = 0;
    const doc = this.frame.contentDocument;
    if (!doc || node?.type !== NODE.document) return;
    this.fill(doc, node, event.timestamp);
    if (initialOffset) {
      this.scrolls.set(node.id, {
        x: initialOffset.left,
        y: initialOffset.top,
      });
    }
  }

  /** Applies one event. A malformed one is skipped, never fatal. */
  apply(event: RecordedEvent) {
    try {
      if (event.type === EVENT.meta) this.resize(event.data);
      if (event.type === EVENT.incremental) {
        this.change(event.data as { source: number }, event.timestamp);
      }
    } catch {
      // The rest of the recording still plays.
    }
  }

  private resize(size: unknown) {
    const { width, height } = size as { width: number; height: number };
    if (!(width > 0 && height > 0)) return;
    this.frame.width = String(width);
    this.frame.height = String(height);
    this.onResize(width, height);
  }

  private change(data: { source: number }, at: number) {
    switch (data.source) {
      case SOURCE.mutation:
        return this.mutate(data as unknown as Mutation, at);
      case SOURCE.scroll: {
        const { id, x, y } = data as unknown as Record<
          'id' | 'x' | 'y',
          number
        >;
        this.scrolls.set(id, { x, y });
        return;
      }
      case SOURCE.viewportResize:
        return this.resize(data);
      case SOURCE.input: {
        const { id, text, isChecked } = data as unknown as {
          id: number;
          text: string;
          isChecked: boolean;
        };
        const field = this.nodes.get(id) as HTMLInputElement | undefined;
        if (!field) return;
        if (/^(checkbox|radio)$/.test(field.type)) field.checked = isChecked;
        else field.value = text;
        return;
      }
      case SOURCE.media:
        return this.changeMedia(data as unknown as MediaChange, at);
      case SOURCE.styleSheetRule:
        return this.changeSheet(data as unknown as SheetChange);
      case SOURCE.styleDeclaration:
        return this.changeRule(data as unknown as RuleChange);
      case SOURCE.adoptedStyleSheet:
        return this.adopt(data as unknown as AdoptedSheets);
      case SOURCE.canvas:
        return this.draw(data as unknown as CanvasChange);
      case SOURCE.font:
        return this.addFont(data as unknown as RecordedFont);
    }
  }

  // Nodes

  private register(node: RecordedNode, built: Node) {
    this.nodes.set(node.id, built);
    this.ids.set(built, node.id);
    this.placed.push(node.id);
  }

  /** Forgets a node taken off the page, with everything inside it. */
  private forget(node: Node) {
    const id = this.ids.get(node);
    if (id !== undefined && this.nodes.get(id) === node) {
      this.nodes.delete(id);
      this.media.delete(id);
    }
    const inside = [
      ...node.childNodes,
      (node as Element).shadowRoot,
      (node as HTMLIFrameElement).contentDocument,
    ];
    for (const child of inside) if (child) this.forget(child);
  }

  private remove(node: Node) {
    this.forget(node);
    node.parentNode?.removeChild(node);
  }

  /** Writes a recorded document into a frame's. */
  private fill(doc: Document, node: RecordedNode, at: number) {
    // Opening it is what sets quirks mode, which no property can, and what
    // stops a browser still loading the blank page from replacing this one.
    doc.open();
    doc.write(node.compatMode === 'BackCompat' ? '<p>' : '<!DOCTYPE html>');
    doc.close();
    doc.replaceChildren();
    doc.adoptedStyleSheets = [];
    this.register(node, doc);
    for (const child of node.childNodes ?? []) {
      this.append(doc, doc, child, at);
    }
    const ring = doc.createElement('style');
    ring.textContent = FOCUS_RING;
    doc.documentElement?.prepend(ring);
  }

  /** Puts a node inside another, before a sibling if it is still there. */
  private append(
    doc: Document,
    host: Node,
    node: RecordedNode,
    at: number,
    next?: Node,
  ) {
    try {
      const parent = node.isShadow ? shadowOf(host as Element) : host;
      const built = this.create(doc, node, at);
      if (!built) return;
      parent.insertBefore(built, next?.parentNode === parent ? next : null);
    } catch {
      // A malformed node, or one that cannot go there: the rest still do.
    }
  }

  private create(doc: Document, node: RecordedNode, at: number): Node | null {
    let built: Node;
    switch (node.type) {
      case NODE.doctype:
        built = doc.implementation.createDocumentType(
          node.name || 'html',
          node.publicId ?? '',
          node.systemId ?? '',
        );
        break;
      case NODE.text:
        built = doc.createTextNode(node.textContent ?? '');
        break;
      case NODE.comment:
        built = doc.createComment(node.textContent ?? '');
        break;
      case NODE.element:
        return this.createElement(doc, node, at);
      default:
        return null;
    }
    this.register(node, built);
    return built;
  }

  private createElement(doc: Document, node: RecordedNode, at: number) {
    const attributes = node.attributes ?? {};
    const css = attributes._cssText;
    const tag = node.tagName ?? 'div';
    const element = this.element(
      doc,
      // A linked stylesheet comes with its text: no need to fetch it.
      tag === 'link' && typeof css === 'string' ? 'style' : tag,
      node.isSVG,
    );
    this.register(node, element);
    if (node.isShadowHost) element.attachShadow({ mode: 'open' });

    setAttributes(element, attributes);
    if (element.localName === 'style') {
      this.fillStyle(doc, element, node, css);
    } else {
      for (const child of node.childNodes ?? []) {
        this.append(doc, element, child, at);
      }
    }
    // A select has no value before its options, nor a box a scroll before
    // its content.
    this.setLate(element, node.id, attributes, at);
    return element;
  }

  private element(doc: Document, tag: string, svg?: boolean): Element {
    if (tag.toLowerCase() === 'script' || tag.toLowerCase() === 'noscript') {
      const hidden = doc.createElement('noscript');
      hidden.style.setProperty('display', 'none', 'important');
      return hidden;
    }
    try {
      return svg
        ? doc.createElementNS(SVG, SVG_TAGS.get(tag) ?? tag)
        : doc.createElement(tag);
    } catch {
      return doc.createElement('div');
    }
  }

  /** Its text nodes keep their ids: a later change names one of them. */
  private fillStyle(
    doc: Document,
    style: Element,
    node: RecordedNode,
    css: AttributeValue | undefined,
  ) {
    const texts = node.childNodes ?? [];
    for (const [i, child] of texts.entries()) {
      const own = typeof css === 'string' ? (i === 0 ? css : '') : undefined;
      const text = doc.createTextNode(
        playableCss(own ?? child.textContent ?? ''),
      );
      this.register(child, text);
      style.append(text);
    }
    if (texts.length === 0 && typeof css === 'string') {
      style.textContent = playableCss(css);
    }
  }

  /** What an element can only be given once it has its children. */
  private setLate(
    element: Element,
    id: number,
    attributes: Record<string, AttributeValue>,
    at: number,
  ) {
    setField(element, attributes);
    const { rr_dataURL: image, rr_scrollLeft: x, rr_scrollTop: y } = attributes;
    if (typeof image === 'string') {
      if (element.localName === 'canvas') {
        this.drawings.set(id, { src: image, box: [] });
      } else if (element.localName === 'img')
        element.setAttribute('src', image);
    } else if (element.localName === 'canvas')
      this.resizeCanvas(id, attributes);
    if (x !== undefined || y !== undefined) {
      this.scrolls.set(id, { x: Number(x ?? 0), y: Number(y ?? 0) });
    }
    if (attributes.rr_mediaState !== undefined) {
      this.media.set(id, {
        at,
        from: Number(attributes.rr_mediaCurrentTime ?? 0),
        rate: Number(attributes.rr_mediaPlaybackRate ?? 1),
        playing: attributes.rr_mediaState === 'played',
      });
    }
  }

  /**
   * A canvas has its room before anything is drawn on it, and one given a new
   * size is wiped: both are an empty picture.
   */
  private resizeCanvas(id: number, attributes: Record<string, AttributeValue>) {
    const blank = !(this.nodes.get(id) as HTMLElement).style.content;
    if (blank || 'width' in attributes || 'height' in attributes) {
      this.drawings.set(id, { src: '', box: [] });
    }
  }

  private mutate({ removes, adds, texts, attributes }: Mutation, at: number) {
    for (const { id } of removes ?? []) {
      const node = this.nodes.get(id);
      if (node) this.remove(node);
    }
    this.add(adds ?? [], at);
    for (const { id, value } of texts ?? []) this.changeText(id, value);
    for (const { id, attributes: changed } of attributes ?? []) {
      const element = this.nodes.get(id) as Element | undefined;
      if (element) this.changeAttributes(element, id, changed, at);
    }
  }

  private changeText(id: number, value: string | null) {
    const node = this.nodes.get(id);
    if (!node) return;
    const css = (node.parentNode as Element | null)?.localName === 'style';
    node.textContent = css ? playableCss(value ?? '') : value;
  }

  private changeAttributes(
    before: Element,
    id: number,
    changed: Record<string, AttributeValue>,
    at: number,
  ) {
    let element = before;
    if (typeof changed._cssText === 'string') {
      if (element.localName === 'link') {
        // Its text arrived once it had loaded.
        element = element.ownerDocument.createElement('style');
        for (const { name, value } of before.attributes) {
          element.setAttribute(name, value);
        }
        before.replaceWith(element);
        this.register({ type: NODE.element, id }, element);
      }
      element.textContent = playableCss(changed._cssText);
    }
    setAttributes(element, changed);
    this.setLate(element, id, changed, at);
  }

  /**
   * Adds nodes whatever order they come in: one whose parent or next sibling
   * is still to come waits for it.
   */
  private add(adds: AddedNode[], at: number) {
    const queue = [...adds].reverse();
    const waiting = new Map<number, AddedNode[]>();
    this.placed = [];

    const place = (add: AddedNode) => {
      this.place(add, at);
      for (const id of this.placed) {
        const held = waiting.get(id);
        if (!held) continue;
        waiting.delete(id);
        for (const add of held) queue.push(add);
      }
      this.placed = [];
    };
    const drain = () => {
      for (let add = queue.pop(); add; add = queue.pop()) {
        const missing = this.missing(add);
        if (missing === undefined) {
          place(add);
          continue;
        }
        const held = waiting.get(missing);
        if (held) held.push(add);
        else waiting.set(missing, [add]);
      }
    };

    drain();
    // What still waits names a sibling that never came: it goes last.
    for (const [id, held] of waiting) {
      const ready = held.filter((add) => this.nodes.has(add.parentId));
      if (ready.length === held.length) waiting.delete(id);
      else {
        waiting.set(
          id,
          held.filter((add) => !this.nodes.has(add.parentId)),
        );
      }
      for (const add of ready) place(add);
      drain();
    }
  }

  private missing({ parentId, nextId }: AddedNode): number | undefined {
    if (!this.nodes.has(parentId)) return parentId;
    if (nextId !== null && nextId !== undefined && !this.nodes.has(nextId)) {
      return nextId;
    }
    return undefined;
  }

  private place({ parentId, nextId, node }: AddedNode, at: number) {
    const host = this.nodes.get(parentId);
    if (!host) return;
    if (node.type === NODE.document) {
      const inner = (host as HTMLIFrameElement).contentDocument;
      if (!inner) return;
      this.forget(inner);
      this.fill(inner, node, at);
      return;
    }
    const moved = this.nodes.get(node.id);
    if (moved) this.remove(moved);
    const next = nextId === null ? undefined : this.nodes.get(nextId);
    const doc = host.ownerDocument ?? (host as Document);
    this.append(doc, host, node, at, next);
  }

  // Stylesheets

  private sheet({ id, styleId }: SheetRef): CSSStyleSheet | null | undefined {
    return styleId
      ? this.sheets.get(styleId)
      : (this.nodes.get(id ?? -1) as HTMLStyleElement | undefined)?.sheet;
  }

  private changeSheet(change: SheetChange) {
    const sheet = this.sheet(change);
    if (!sheet) return;
    const text = change.replaceSync ?? change.replace;
    if (text !== undefined) sheet.replaceSync(playableCss(text));
    for (const { index } of change.removes ?? []) {
      const path = [index].flat();
      const last = path.pop() ?? 0;
      rulesAt(sheet, path)?.deleteRule(last);
    }
    for (const rule of change.adds ?? []) insertRule(sheet, rule);
  }

  private changeRule(change: RuleChange) {
    const sheet = this.sheet(change);
    if (!sheet) return;
    const rule = rulesAt(sheet, change.index) as CSSStyleRule | undefined;
    if (!rule?.style) return;
    const { set, remove } = change;
    if (set) rule.style.setProperty(set.property, set.value, set.priority);
    if (remove) rule.style.removeProperty(remove.property);
  }

  private adopt({ id, styleIds, styles }: AdoptedSheets) {
    const host = this.nodes.get(id);
    const root = (host as Element | undefined)?.shadowRoot ?? host;
    const doc = host?.ownerDocument ?? (host as Document | undefined);
    const view = doc?.defaultView as (Window & typeof globalThis) | null;
    if (!root || !view) return;
    for (const { styleId, rules } of styles ?? []) {
      const sheet = new view.CSSStyleSheet();
      for (const rule of rules) insertRule(sheet, rule);
      this.sheets.set(styleId, sheet);
    }
    (root as Document).adoptedStyleSheets = styleIds.flatMap(
      (styleId) => this.sheets.get(styleId) ?? [],
    );
  }

  private addFont({ family, fontSource, buffer, descriptors }: RecordedFont) {
    const doc = this.frame.contentDocument;
    const view = doc?.defaultView as (Window & typeof globalThis) | null;
    if (!doc || !view) return;
    const face = new view.FontFace(
      family,
      buffer ? new Uint8Array(JSON.parse(fontSource)) : fontSource,
      descriptors,
    );
    doc.fonts.add(face);
    this.fonts.push({ doc, face });
  }

  // Canvas and media

  /**
   * The SDK records a canvas as pictures of it, whatever drew it, each
   * replacing the one before: the picture is all there is to read.
   */
  private draw({ id, commands }: CanvasChange) {
    const image = commands?.findLast((c) => c.property === 'drawImage');
    if (!image) return;
    const [bitmap, ...box] = image.args;
    const blob = (bitmap as { args?: unknown[] } | undefined)?.args?.[0] as
      | { type?: string; data?: { base64?: string }[] }
      | undefined;
    const base64 = blob?.data?.[0]?.base64;
    if (!base64) return;
    this.drawings.set(id, {
      src: `data:${blob.type ?? 'image/png'};base64,${base64}`,
      box: box.filter((n): n is number => typeof n === 'number'),
    });
  }

  private changeMedia(change: MediaChange, at: number) {
    const before = this.media.get(change.id);
    this.media.set(change.id, {
      at,
      from: change.currentTime ?? (before ? positionOf(before, at) : 0),
      rate: change.playbackRate ?? before?.rate ?? 1,
      playing:
        change.type === 0 || (change.type !== 1 && (before?.playing ?? false)),
    });
  }

  // What the player asks for once its events are applied

  /** Scrolls, paints and cues what the events applied left to do. */
  settle(now: number, playing: boolean) {
    for (const [id, position] of this.scrolls) this.scroll(id, position);
    this.scrolls.clear();
    for (const [id, drawing] of this.drawings) {
      const canvas = this.nodes.get(id) as HTMLCanvasElement | undefined;
      if (canvas?.localName === 'canvas') {
        canvas.style.setProperty('content', picture(canvas, drawing));
      }
    }
    this.drawings.clear();
    for (const [id, playback] of this.media) {
      const media = this.nodes.get(id) as HTMLMediaElement | undefined;
      if (media?.play) cue(media, playback, now, playing);
    }
  }

  private scroll(id: number, { x, y }: { x: number; y: number }) {
    const node = this.nodes.get(id);
    const target =
      node?.nodeType === Node.DOCUMENT_NODE
        ? (node as Document).scrollingElement
        : (node as Element | undefined);
    target?.scrollTo?.({ left: x, top: y, behavior: 'instant' });
  }

  /** Where a frame nested in the page starts, for a position inside it. */
  offsetOf(id: number): { x: number; y: number } {
    const offset = { x: 0, y: 0 };
    let doc = this.nodes.get(id)?.ownerDocument;
    while (doc && doc !== this.frame.contentDocument) {
      const frame = doc.defaultView?.frameElement;
      if (!frame) break;
      const box = frame.getBoundingClientRect();
      offset.x += box.x + frame.clientLeft;
      offset.y += box.y + frame.clientTop;
      doc = frame.ownerDocument;
    }
    return offset;
  }

  /** Marks what the pointer is over, so the page's `:hover` rules apply. */
  hover(id: number | undefined) {
    this.mark('hover', this.chain(id));
  }

  /** Marks what has the focus, for the page's rules and to ring a field. */
  focus(id: number | undefined) {
    const chain = this.chain(id);
    const target = chain.slice(0, 1);
    this.mark('focus', target);
    this.mark('focus-within', chain);
    // How it was focused is not recorded; a field shows it either way.
    this.mark(
      'focus-visible',
      target.filter((e) => /^(input|textarea|select)$/.test(e.localName)),
    );
  }

  /** An element and everything it is inside of, across roots and frames. */
  private chain(id: number | undefined): Element[] {
    const chain: Element[] = [];
    let node = id === undefined ? null : (this.nodes.get(id) ?? null);
    while (node && node !== this.frame) {
      if (node.nodeType === Node.ELEMENT_NODE) chain.push(node as Element);
      node = parentOf(node);
    }
    return chain;
  }

  private mark(state: keyof typeof STATE_ATTRIBUTE, elements: Element[]) {
    const before = this.marked[state];
    if (
      before.length === elements.length &&
      before.every((e, i) => e === elements[i])
    ) {
      return;
    }
    const attribute = STATE_ATTRIBUTE[state];
    for (const element of before) element.removeAttribute(attribute);
    for (const element of elements) element.setAttribute(attribute, '');
    this.marked[state] = elements;
  }
}

/**
 * A canvas as the picture recorded of it. Without scripts a browser shows a
 * canvas's fallback content and never what is drawn on it, so the element is
 * given the picture as its content, at the size its attributes say.
 */
function picture(canvas: HTMLCanvasElement, { src, box }: Drawing): string {
  const [x = 0, y = 0, width = '100%', height = '100%'] = box;
  const href = /^data:image\/[\w+.-]+;base64,[\w+/=]+$/.test(src) ? src : '';
  const svg = `<svg xmlns="${SVG}" width="${canvas.width}" height="${canvas.height}"><image href="${href}" x="${x}" y="${y}" width="${width}" height="${height}" preserveAspectRatio="none"/></svg>`;
  return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
}

/**
 * The ring a browser draws around a focused field, which is not focused here.
 * In a layer declared before any of the page's, so any rule of its own wins.
 */
const FOCUS_RING = `@layer replay{[${STATE_ATTRIBUTE['focus-visible']}]{outline:auto 1px;outline-color:-webkit-focus-ring-color}}`;

function shadowOf(host: Element): ShadowRoot {
  return host.shadowRoot ?? host.attachShadow({ mode: 'open' });
}

/** Brings a video or a sound to where it was. */
function cue(
  media: HTMLMediaElement,
  playback: Playback,
  now: number,
  playing: boolean,
) {
  const position = positionOf(playback, now);
  // A recording can hold any number, and a browser throws at this one.
  if (!Number.isFinite(position)) return;
  // Muted: no browser plays sound nobody on this page asked for.
  media.muted = true;
  if (Math.abs(media.currentTime - position) > 0.5) {
    media.currentTime = position;
  }
  if (!playing || !playback.playing) media.pause();
  else if (media.paused) media.play().catch(() => {});
}

function positionOf({ at, from, rate, playing }: Playback, now: number) {
  return playing ? from + ((now - at) / 1000) * rate : from;
}

/** What a path of indexes leads to: the sheet itself, or a rule in it. */
function rulesAt(
  sheet: CSSStyleSheet,
  path: number[],
): CSSGroupingRule | undefined {
  let at = sheet as unknown as CSSGroupingRule | undefined;
  for (const index of path) at = at?.cssRules[index] as CSSGroupingRule;
  return at;
}

function insertRule(sheet: CSSStyleSheet, { rule, index }: AddedRule) {
  const path = [index ?? sheet.cssRules.length].flat();
  const last = path.pop() ?? 0;
  const parent = rulesAt(sheet, path);
  if (!parent) return;
  const at = Math.min(last, parent.cssRules.length);
  try {
    parent.insertRule(playableCss(rule), at);
  } catch {
    // One this browser does not know. It keeps its place, since the changes
    // after it count rules by position.
    parent.insertRule('replay-unknown{}', at);
  }
}
