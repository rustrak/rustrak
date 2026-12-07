import { createElement, isValidElement, type ReactNode } from 'react';
import { createTranslator } from 'use-intl';
import { describe, expect, it } from 'vitest';
import { withParticles } from './use-translations';

/**
 * The translator the hook hands out in Korean. Built from use-intl's own
 * `createTranslator`, so what is tested is the real formatting followed by
 * the particles, without rendering anything.
 */
const t = withParticles(
  createTranslator({
    locale: 'ko',
    messages: {
      remove: '{name}을(를) 삭제할까요?',
      sent: '{channel}(으)로 보냈습니다',
      rich: '<strong>{name}</strong>을(를) 삭제',
    },
  }) as unknown as Parameters<typeof withParticles>[0],
);

function text(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return `${node}`;
  if (Array.isArray(node)) return node.map(text).join('');
  if (isValidElement<{ children?: ReactNode }>(node)) {
    return text(node.props.children);
  }
  return '';
}

describe('withParticles', () => {
  it('resolves the particle after the value', () => {
    expect(t('remove', { name: '백업' })).toBe('백업을 삭제할까요?');
    expect(t('remove', { name: 'Slack' })).toBe('Slack을(를) 삭제할까요?');
    expect(t('sent', { channel: '이메일' })).toBe('이메일로 보냈습니다');
    expect(t('sent', { channel: '#운영' })).toBe('#운영으로 보냈습니다');
  });

  it('resolves a particle that follows a rich-text tag', () => {
    const node = t.rich('rich', {
      name: '프로젝트',
      strong: (chunks) => createElement('strong', null, chunks),
    });
    expect(text(node)).toBe('프로젝트를 삭제');
  });

  it('leaves a marker inside a value as the value has it', () => {
    expect(t('remove', { name: '집을(를) API' })).toBe(
      '집을(를) API를 삭제할까요?',
    );
    expect(t('remove', { name: '백업 (으)로' })).toBe(
      '백업 (으)로를 삭제할까요?',
    );
    const node = t.rich('rich', {
      name: '집을(를)',
      strong: (chunks) => createElement('strong', null, chunks),
    });
    expect(text(node)).toBe('집을(를)을 삭제');
  });

  it('keeps the word however many quotes close it in rich text', () => {
    const node = t.rich('rich', {
      name: `알림${'”'.repeat(20)}`,
      strong: (chunks) => createElement('strong', null, chunks),
    });
    expect(text(node)).toBe(`알림${'”'.repeat(20)}을 삭제`);
  });

  it('resolves a particle after a markup tag', () => {
    const markup = t.markup('rich', {
      name: 'API',
      strong: (chunks) => `<b>${chunks}</b>`,
    });
    expect(markup).toBe('<b>API</b>를 삭제');
  });

  it('keeps raw and has', () => {
    expect(t.has('remove')).toBe(true);
    expect(t.raw('remove')).toBe('{name}을(를) 삭제할까요?');
  });
});
