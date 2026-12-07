import { describe, expect, it } from 'vitest';
import { ending, resolveParticles } from './josa';

describe('resolveParticles', () => {
  it('picks the particle by the last syllable', () => {
    expect(resolveParticles('프로젝트을(를) 삭제')).toBe('프로젝트를 삭제');
    expect(resolveParticles('알림을(를) 삭제')).toBe('알림을 삭제');
    expect(resolveParticles('모니터이(가) 실패')).toBe('모니터가 실패');
    expect(resolveParticles('채널이(가) 실패')).toBe('채널이 실패');
    expect(resolveParticles('값은(는)')).toBe('값은');
    expect(resolveParticles('키은(는)')).toBe('키는');
  });

  it('takes 로 after ㄹ, as after a vowel', () => {
    expect(resolveParticles('메일(으)로')).toBe('메일로');
    expect(resolveParticles('서버(으)로')).toBe('서버로');
    expect(resolveParticles('운영(으)로')).toBe('운영으로');
  });

  it('reads acronyms letter by letter, single letters included', () => {
    expect(resolveParticles('URL이(가)')).toBe('URL이');
    expect(resolveParticles('API이(가)')).toBe('API가');
    expect(resolveParticles('DSN이(가)')).toBe('DSN이');
    expect(resolveParticles('R이(가)')).toBe('R이');
    expect(resolveParticles('K이(가)')).toBe('K가');
  });

  // Spelling does not say how a Korean reader says a Latin word (Google is
  // 구글, iPhone 아이폰, app 앱), and a wrong particle reads worse than both.
  it('keeps both forms after a Latin word', () => {
    for (const word of ['Slack', 'Google', 'Apple', 'iPhone', 'app', 'web']) {
      expect(resolveParticles(`${word}을(를) 삭제`)).toBe(`${word}을(를) 삭제`);
    }
    expect(resolveParticles('email(으)로')).toBe('email(으)로');
  });

  it('looks past markup tags', () => {
    expect(resolveParticles('<b>알림</b>을(를)')).toBe('<b>알림</b>을');
    expect(resolveParticles('<b>API</b>이(가)')).toBe('<b>API</b>가');
  });

  it('reads digits as numbers', () => {
    expect(resolveParticles('v1.2.3을(를)')).toBe('v1.2.3을');
    expect(resolveParticles('v2.0을(를)')).toBe('v2.0을');
    expect(resolveParticles('#42이(가)')).toBe('#42가');
  });

  it('looks past closing quotes and brackets', () => {
    expect(resolveParticles('“백업”을(를) 삭제')).toBe('“백업”을 삭제');
    expect(resolveParticles('"백업"을(를)')).toBe('"백업"을');
    expect(resolveParticles('【백업】을(를)')).toBe('【백업】을');
    expect(resolveParticles('（백업）을(를)')).toBe('（백업）을');
    expect(resolveParticles('《알림》이(가)')).toBe('《알림》이');
  });

  it('keeps both forms when it cannot read the word', () => {
    expect(resolveParticles('🚀을(를)')).toBe('🚀을(를)');
    expect(resolveParticles('을(를)')).toBe('을(를)');
  });

  it('reads the text before a string that starts with a particle', () => {
    expect(resolveParticles('을(를) 삭제', '알림')).toBe('을 삭제');
  });

  it('leaves everything else alone', () => {
    expect(resolveParticles('(선택) 이메일')).toBe('(선택) 이메일');
    expect(resolveParticles('Delete {name}?')).toBe('Delete {name}?');
  });
});

describe('ending', () => {
  it('tells ㄹ from the other consonants', () => {
    expect(ending('일')).toBe('rieul');
    expect(ending('삼')).toBe('consonant');
    expect(ending('사')).toBe('vowel');
  });
});
