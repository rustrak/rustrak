/**
 * Korean particles that depend on the word before them.
 *
 * Korean picks 을 or 를, 이 or 가, 으로 or 로 by whether the previous
 * syllable ends in a consonant (받침). A message cannot know that when the
 * word is a value: "{name}을(를) 삭제할까요?" is written once and has to read
 * "알림을 삭제할까요?" and "프로젝트를 삭제할까요?". So the catalogue writes
 * both forms, the way Korean software always has, and this module picks the
 * right one once the value is in place, when the word's reading is certain:
 * Hangul, digits and acronyms. Anything else keeps both forms.
 *
 * Only markers written in the catalogue are touched: a particle with no
 * parentheses is already decided and stays as it is.
 */

/** The marker, the form after a consonant, the form after a vowel. */
const PARTICLES: readonly (readonly [string, string, string])[] = [
  ['을(를)', '을', '를'],
  ['를(을)', '을', '를'],
  ['이(가)', '이', '가'],
  ['가(이)', '이', '가'],
  ['은(는)', '은', '는'],
  ['는(은)', '은', '는'],
  ['과(와)', '과', '와'],
  ['와(과)', '과', '와'],
  ['(이)라', '이라', '라'],
];

/** 으로 is the exception: after ㄹ it is 로, as after a vowel. */
const EURO = '(으)로';

/** `text` with every regex metacharacter escaped, backslash included. */
function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

const MARKER = new RegExp(
  [...PARTICLES.map(([marker]) => marker), EURO].map(escapeRegExp).join('|'),
  'g',
);

/**
 * How a word ends: on a vowel, on ㄹ, on another consonant, or on something
 * this module cannot read (an emoji, a symbol), which keeps both forms.
 */
type Ending = 'vowel' | 'rieul' | 'consonant' | undefined;

/**
 * What stands between a word and its particle: closing quotes, brackets,
 * spaces, and the markup tags `t.markup` leaves in its string (`<b>`, `</b>`).
 */
const TRANSPARENT = /(?:<\/?[A-Za-z][^<>]*>|[\s"'’”)\]}>»」』】）］〉》])+$/;

const HANGUL_FIRST = 0xac00;
const HANGUL_LAST = 0xd7a3;
/** The final consonant ㄹ, in a precomposed syllable's index. */
const JONG_RIEUL = 8;

/** Digits as they are read: 일, 이, 삼, 사, 오, 육, 칠, 팔, 구, and 0 as 영. */
const DIGITS: Record<string, Ending> = {
  '0': 'consonant',
  '1': 'rieul',
  '2': 'vowel',
  '3': 'consonant',
  '4': 'vowel',
  '5': 'vowel',
  '6': 'consonant',
  '7': 'rieul',
  '8': 'rieul',
  '9': 'vowel',
};

/** An acronym is read letter by letter: 엘, 엠, 엔 and 알 end on a consonant. */
const LETTER_NAMES: Record<string, Ending> = {
  L: 'rieul',
  R: 'rieul',
  M: 'consonant',
  N: 'consonant',
};

/**
 * A word in Latin letters. Only an acronym has one reading, letter by letter
 * (URL is 유알엘, R is 알). Any other word is said the way it was borrowed,
 * which its spelling does not tell (Google is 구글, iPhone 아이폰, app 앱),
 * so it keeps both forms, as es-hangul and MediaWiki's Josa do.
 */
function latinEnding(word: string): Ending {
  if (word !== word.toUpperCase()) return undefined;
  return LETTER_NAMES[word.at(-1) as string] ?? 'vowel';
}

/** How the text before a particle ends. */
export function ending(before: string): Ending {
  // Cut rather than replace: this only reads the word, nothing is rendered.
  const trailing = TRANSPARENT.exec(before)?.[0].length ?? 0;
  const text = before.slice(0, before.length - trailing);
  const last = text.at(-1);
  if (last === undefined) return undefined;

  const code = last.charCodeAt(0);
  if (code >= HANGUL_FIRST && code <= HANGUL_LAST) {
    const jong = (code - HANGUL_FIRST) % 28;
    if (jong === 0) return 'vowel';
    return jong === JONG_RIEUL ? 'rieul' : 'consonant';
  }
  if (last in DIGITS) return DIGITS[last];

  const word = /[A-Za-z]+$/.exec(text)?.[0];
  return word ? latinEnding(word) : undefined;
}

function pick(marker: string, end: Ending): string {
  if (end === undefined) return marker;
  if (marker === EURO) return end === 'consonant' ? '으로' : '로';
  const particle = PARTICLES.find(([m]) => m === marker);
  if (!particle) return marker;
  return end === 'vowel' ? particle[2] : particle[1];
}

/**
 * Every marker in `text` replaced by the particle its word takes. `before` is
 * the text that came earlier, for a string that starts right after a value
 * rendered elsewhere (a rich-text tag).
 */
export function resolveParticles(text: string, before = ''): string {
  if (!text.includes('(')) return text;
  return text.replace(MARKER, (marker, offset: number) =>
    pick(marker, ending(before + text.slice(0, offset))),
  );
}
