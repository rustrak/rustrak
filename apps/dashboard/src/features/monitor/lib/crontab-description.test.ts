import { describe, expect, it } from 'vitest';
import { describeCrontab } from './crontab-description';

describe('describeCrontab', () => {
  it('reads a crontab in the reader language', () => {
    expect(describeCrontab('0 3 * * *', 'en')).toBe('At 03:00');
    expect(describeCrontab('0 3 * * *', 'es')).toBe('A las 03:00');
  });

  it('reads a crontab in Korean', () => {
    expect(describeCrontab('*/15 * * * *', 'ko')).toBe('15분마다');
    expect(describeCrontab('0 9 * * 1-5', 'ko')).toBe(
      '09:00, 월요일부터 금요일까지',
    );
  });

  it('maps the Chinese locales to cronstrue names for them', () => {
    expect(describeCrontab('0 3 * * *', 'zh')).not.toBe('At 03:00');
    expect(describeCrontab('*/15 * * * *', 'zh-TW')).toBe('每 15 分鐘');
  });

  it('reads a crontab in Brazilian Portuguese', () => {
    expect(describeCrontab('0 3 * * *', 'pt')).toBe('Às 03:00');
    expect(describeCrontab('*/15 * * * *', 'pt')).toBe('A cada 15 minutos');
  });

  it('is null for something it cannot read', () => {
    expect(describeCrontab('nope', 'en')).toBeNull();
    expect(describeCrontab('', 'en')).toBeNull();
  });
});
