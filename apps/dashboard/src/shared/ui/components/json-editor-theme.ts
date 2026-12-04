import { HighlightStyle } from '@codemirror/language';
import { EditorView } from '@codemirror/view';
import { tags } from '@lezer/highlight';

/**
 * JSON's own colours. The editor ships none of its own, so without this the
 * body is one flat grey block and the point of using an editor is lost.
 */
export const jsonHighlight = HighlightStyle.define([
  { tag: tags.propertyName, color: 'var(--chart-1)' },
  { tag: tags.string, color: 'var(--chart-2)' },
  { tag: tags.number, color: 'var(--chart-4)' },
  { tag: tags.bool, color: 'var(--chart-4)' },
  { tag: tags.null, color: 'var(--fg-subtle)' },
  { tag: tags.separator, color: 'var(--fg-subtle)' },
  { tag: tags.brace, color: 'var(--fg-subtle)' },
  { tag: tags.squareBracket, color: 'var(--fg-subtle)' },
]);

/** The editor's frame, gutter, selection and lint marks, in our tokens. */
export const jsonEditorTheme = EditorView.theme({
  '&': { fontSize: '12px' },
  '&.cm-focused': { outline: 'none' },
  '.cm-content': {
    fontFamily: 'var(--font-mono, ui-monospace, monospace)',
    padding: '8px 0',
    minHeight: '11rem',
    caretColor: 'var(--fg)',
  },
  '.cm-scroller': {
    maxHeight: '22rem',
    lineHeight: '1.7',
    fontFamily: 'var(--font-mono, ui-monospace, monospace)',
  },
  '.cm-line': { padding: '0 10px' },
  '.cm-gutters': {
    background: 'transparent',
    border: 'none',
    borderRight: '1px solid var(--border-subtle)',
    color: 'var(--fg-subtle)',
    paddingRight: '2px',
    userSelect: 'none',
  },
  '.cm-lintRange-error': {
    backgroundImage: 'none',
    textDecoration: 'underline wavy var(--danger-fg)',
    textUnderlineOffset: '3px',
  },
  '.cm-tooltip-lint': { maxWidth: 'min(28rem, 85vw)' },
  '.cm-diagnostic-error': {
    borderLeftColor: 'var(--danger-fg)',
    fontFamily: 'inherit',
  },
  '.cm-lineNumbers .cm-gutterElement': {
    padding: '0 6px 0 10px',
    minWidth: '1.5rem',
  },
  '.cm-activeLine': {
    background: 'color-mix(in oklch, var(--fg) 4%, transparent)',
  },
  '.cm-activeLineGutter': {
    background: 'transparent',
    color: 'var(--fg)',
  },
  '.cm-placeholder': { color: 'var(--fg-subtle)' },
  '&.cm-focused .cm-cursor': { borderLeftColor: 'var(--fg)' },
  '.cm-selectionBackground, ::selection': {
    background: 'var(--surface-selected)',
  },
  '&.cm-focused .cm-selectionBackground': {
    background: 'var(--surface-selected)',
  },
  '.cm-tooltip': {
    fontFamily: 'var(--font-sans, system-ui, sans-serif)',
    background: 'var(--surface-floating)',
    color: 'var(--fg)',
    border: '1px solid var(--border-subtle)',
    borderRadius: '8px',
    boxShadow: 'var(--shadow-overlay)',
    fontSize: '12px',
  },
});
