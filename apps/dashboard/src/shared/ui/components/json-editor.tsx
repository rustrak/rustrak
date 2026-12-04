import { closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete';
import {
  defaultKeymap,
  history,
  historyKeymap,
  indentWithTab,
} from '@codemirror/commands';
import { json, jsonParseLinter } from '@codemirror/lang-json';
import {
  bracketMatching,
  indentOnInput,
  indentUnit,
  syntaxHighlighting,
} from '@codemirror/language';
import { linter, lintGutter } from '@codemirror/lint';
import { Compartment, EditorState } from '@codemirror/state';
import {
  placeholder as cmPlaceholder,
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from '@codemirror/view';
import { AutofixIcon, Button } from '@rustrak/ui';
import { useEffect, useRef, useState } from 'react';
import {
  jsonEditorTheme,
  jsonHighlight,
} from '@/shared/ui/components/json-editor-theme';

/**
 * A JSON field: highlighted, numbered, brackets closed and matched, and a
 * syntax error underlined where it is as it is typed. The alert webhook's
 * template editor is built on the same colours and theme.
 *
 * CodeMirror is heavy enough to stay out of a page's bundle: load this with
 * `lazy()` from the form that uses it.
 */
export function JsonEditor({
  value,
  onChange,
  onBlur,
  disabled,
  invalid,
  placeholder,
  ariaLabel,
  formatLabel,
}: {
  value: string;
  onChange: (value: string) => void;
  onBlur?: () => void;
  disabled: boolean;
  /** Draws the border as an error, as a field with a message under it. */
  invalid?: boolean;
  placeholder: string;
  ariaLabel: string;
  formatLabel: string;
}) {
  const host = useRef<HTMLDivElement | null>(null);
  const view = useRef<EditorView | null>(null);
  const [editable] = useState(() => new Compartment());

  // The editor is built once; its callbacks read the latest props from here.
  const live = useRef({ onChange, onBlur });
  useEffect(() => {
    live.current = { onChange, onBlur };
  }, [onChange, onBlur]);

  const [initial] = useState(() => ({
    doc: value,
    disabled,
    placeholder,
    ariaLabel,
  }));

  useEffect(() => {
    if (!host.current || view.current) return;
    const parseErrors = jsonParseLinter();
    const instance = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: initial.doc,
        extensions: [
          history(),
          json(),
          syntaxHighlighting(jsonHighlight),
          lineNumbers(),
          highlightActiveLine(),
          highlightActiveLineGutter(),
          drawSelection(),
          bracketMatching(),
          closeBrackets(),
          indentOnInput(),
          indentUnit.of('  '),
          // An empty field is a valid answer (nothing set), not a syntax error.
          linter((v) => (v.state.doc.length ? parseErrors(v) : []), {
            delay: 300,
          }),
          lintGutter(),
          keymap.of([
            ...closeBracketsKeymap,
            ...historyKeymap,
            indentWithTab,
            ...defaultKeymap,
          ]),
          EditorView.lineWrapping,
          cmPlaceholder(initial.placeholder),
          jsonEditorTheme,
          editable.of(EditorView.editable.of(!initial.disabled)),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) {
              live.current.onChange(update.state.doc.toString());
            }
            if (update.focusChanged && !update.view.hasFocus) {
              live.current.onBlur?.();
            }
          }),
          EditorView.contentAttributes.of({
            'aria-label': initial.ariaLabel,
            role: 'textbox',
            'aria-multiline': 'true',
          }),
        ],
      }),
    });
    view.current = instance;
    return () => {
      instance.destroy();
      view.current = null;
    };
  }, [editable, initial]);

  useEffect(() => {
    view.current?.dispatch({
      effects: editable.reconfigure(EditorView.editable.of(!disabled)),
    });
  }, [disabled, editable]);

  // A value from outside (a reset, Format) is written in; one that came from
  // typing already matches and is left alone.
  useEffect(() => {
    const instance = view.current;
    if (!instance) return;
    const current = instance.state.doc.toString();
    if (current === value) return;
    instance.dispatch({
      changes: { from: 0, to: current.length, insert: value },
    });
  }, [value]);

  const format = () => {
    try {
      onChange(JSON.stringify(JSON.parse(value), null, 2));
    } catch {
      // Not JSON yet: the underline already says where.
    }
  };

  return (
    <div
      data-disabled={disabled || undefined}
      data-invalid={invalid || undefined}
      className="overflow-hidden rounded-md border border-border-field bg-canvas transition-[border-color,box-shadow] duration-fast focus-within:border-border-brand focus-within:ring-2 focus-within:ring-ring-subtle data-disabled:opacity-50 data-invalid:border-danger"
    >
      <div className="flex items-center justify-end gap-0.5 border-border-subtle border-b bg-surface-raised px-1.5 py-1">
        <Button
          variant="ghost"
          size="xs"
          icon={AutofixIcon}
          disabled={disabled || value.trim() === ''}
          onClick={format}
          aria-label={formatLabel}
          title={formatLabel}
        />
      </div>
      <div ref={host} />
    </div>
  );
}
