import type { AttributeValue, StyleChange } from './format';

const XLINK = 'http://www.w3.org/1999/xlink';

/** Attributes that act rather than describe; none has a place in a replay. */
const ACTS =
  /^(on.*|srcdoc|sandbox|http-equiv|integrity|nonce|autoplay|autofocus)$/i;
/** Elements that would load another document into the player. */
const EMBEDS = /^(iframe|frame|object|embed|base)$/;
const ADDRESS = /^(src|data|href)$/i;
/** Set by `setField`, once an element has its children. */
const FIELD = /^(value|checked|selected)$/;

/** Gives an element its recorded attributes, or the ones that changed. */
export function setAttributes(
  element: Element,
  attributes: Record<string, AttributeValue>,
) {
  for (const [name, value] of Object.entries(attributes)) {
    if (name === 'rr_width' || name === 'rr_height') {
      block(element as HTMLElement, name.slice(3), String(value));
    } else if (typeof value === 'object' && value) {
      setStyle(element as HTMLElement, value);
    } else if (describes(element, name, attributes)) {
      setAttribute(element, name, value);
    }
  }
}

/** Whether an attribute is the page's own, and only says what it looks like. */
function describes(
  element: Element,
  name: string,
  { rel = element.getAttribute('rel') }: Record<string, AttributeValue>,
): boolean {
  if (name.startsWith('rr_') || name === '_cssText') return false;
  if (FIELD.test(name) || ACTS.test(name)) return false;
  if (!ADDRESS.test(name)) return true;
  if (EMBEDS.test(element.localName)) return false;
  // A link is followed only for a stylesheet: the rest fetch to no effect.
  return element.localName !== 'link' || /\bstylesheet\b/i.test(String(rel));
}

function setAttribute(
  element: Element,
  name: string,
  value: string | number | boolean | null,
) {
  if (value === null || value === false) {
    element.removeAttribute(name);
    return;
  }
  const text = value === true ? '' : String(value);
  try {
    if (name.startsWith('xlink:')) element.setAttributeNS(XLINK, name, text);
    else element.setAttribute(name, text);
  } catch {
    // Not a name this browser takes.
  }
}

function setStyle({ style }: HTMLElement, changes: StyleChange) {
  for (const [property, change] of Object.entries(changes)) {
    if (change === false) style.removeProperty(property);
    else if (Array.isArray(change)) style.setProperty(property, ...change);
    else style.setProperty(property, change);
  }
}

/** A blocked element, recorded as nothing but the room it took. */
function block({ style }: HTMLElement, side: string, size: string) {
  style.setProperty(side, size);
  style.background =
    'repeating-linear-gradient(45deg,#e4e4e4 0 8px,#f2f2f2 8px 16px)';
}

/**
 * What a field holds. A select takes no value before it has its options, so
 * this comes after an element's children.
 */
export function setField(
  element: Element,
  { value, checked, selected }: Record<string, AttributeValue>,
) {
  const isField = /^(input|select|textarea)$/.test(element.localName);
  if (value !== undefined && value !== null) {
    try {
      if (isField) (element as HTMLInputElement).value = String(value);
      else element.setAttribute('value', String(value));
    } catch {
      // A file input takes none.
    }
  }
  if (checked !== undefined) {
    (element as HTMLInputElement).checked = isOn(checked);
  }
  if (selected !== undefined) {
    (element as HTMLOptionElement).selected = isOn(selected);
  }
}

/** Recorded as a boolean in a snapshot, as an attribute's text in a change. */
function isOn(value: AttributeValue): boolean {
  return value !== null && value !== false;
}
