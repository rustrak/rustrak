import { describe, expect, it } from 'vitest';
import {
  type ExceptionValue,
  formatStackTraceAsText,
  matchExceptionForThread,
} from './format-stack-trace';

function exc(type: string, extra: Partial<ExceptionValue> = {}) {
  return {
    type,
    value: `${type} message`,
    stacktrace: { frames: [{ function: type, filename: 'app/posts.rb' }] },
    ...extra,
  };
}

const threadFrames = { frames: [{ function: 'Thread#run' }] };

describe('matchExceptionForThread', () => {
  // sentry-ruby sends the root cause first and stamps the whole chain with
  // the thread that raised it.
  it('returns the whole chain when one value matches the thread', () => {
    const exception = {
      values: [
        exc('PG::UniqueViolation', { thread_id: 7 }),
        exc('ActiveRecord::RecordNotUnique', { thread_id: 7 }),
      ],
    };

    expect(matchExceptionForThread(exception, { id: '7' })).toEqual(exception);
  });

  it('gives an unthreaded chain to the crashed thread', () => {
    const exception = { values: [exc('KeyError'), exc('RuntimeError')] };

    expect(
      matchExceptionForThread(exception, { id: 1, crashed: true }),
    ).toEqual(exception);
    expect(matchExceptionForThread(exception, { id: 2 })).toBeUndefined();
  });

  it("fills a lone exception without frames from the thread's", () => {
    for (const value of [
      { type: 'SIGSEGV', thread_id: 3 },
      { type: 'SIGSEGV', thread_id: 3, stacktrace: {} },
    ]) {
      expect(
        matchExceptionForThread(
          { values: [value] },
          { id: 3, stacktrace: threadFrames },
        ),
      ).toEqual({ values: [{ ...value, stacktrace: threadFrames }] });
    }
  });

  it('leaves a chain without any stack trace to the thread', () => {
    const exception = {
      values: [
        { type: 'KeyError', thread_id: 3 },
        { type: 'RuntimeError', thread_id: 3, stacktrace: { frames: [] } },
      ],
    };

    expect(
      matchExceptionForThread(exception, { id: 3, stacktrace: threadFrames }),
    ).toBeUndefined();
  });
});

describe('formatStackTraceAsText', () => {
  it('copies the message as it reads, without its ANSI colours', () => {
    const text = formatStackTraceAsText({
      values: [{ type: 'Error', value: '\u001b[31mboom\u001b[0m' }],
    });
    expect(text.split('\n')[0]).toBe('Error: boom');
  });
});
