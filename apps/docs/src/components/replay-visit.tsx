import type { CSSProperties, ReactNode } from 'react';
import aurora from '../assets/replay/aurora-b.avif';
import autumn from '../assets/replay/autumn.avif';
import boathouse from '../assets/replay/boathouse.avif';
import lake from '../assets/replay/lake.avif';
import stars from '../assets/replay/stars.avif';
import { HAND } from './replay-hand';

/**
 * The session the landing's replay plays: someone books a cabin on Hvile (an
 * invented site, CC0 photographs from Wikimedia Commons) and it breaks. A page
 * as a function of time, with the pointer of a real hand. The same visit the
 * Session Replay film records.
 */

/** The page's viewport. */
export const PAGE = { w: 1280, h: 664 };
/** When things happen, in seconds of the visit. */
export const V = {
  card: 1.42,
  page: 1.5,
  from: 2.2,
  to: 2.7,
  reserve: 3.34,
  crash: 4,
  end: 5.9,
};

const INK = '#0c1012';
const PAPER = '#f5f7f7';
const SANS = '"Helvetica Neue", Helvetica, Arial, sans-serif';
const clamp = (x: number) => Math.max(0, Math.min(1, x));
const ease = (x: number) => 1 - (1 - clamp(x)) ** 3;

function Photo({
  src,
  pos = '50% 50%',
  zoom = 1,
}: {
  src: string;
  pos?: string;
  zoom?: number;
}) {
  return (
    <img
      src={src}
      alt=""
      loading="lazy"
      decoding="async"
      style={{
        position: 'absolute',
        inset: 0,
        width: '100%',
        height: '100%',
        objectFit: 'cover',
        objectPosition: pos,
        transform: `scale(${zoom})`,
      }}
    />
  );
}

function handAt(t: number): [number, number] {
  const i = HAND.findIndex(([k]) => k > t);
  if (i === 0) return [HAND[0][1], HAND[0][2]];
  if (i < 0) return [HAND[HAND.length - 1][1], HAND[HAND.length - 1][2]];
  const [[a, ax, ay], [b, bx, by]] = [HAND[i - 1], HAND[i]];
  const p = (t - a) / (b - a);
  return [ax + (bx - ax) * p, ay + (by - ay) * p];
}

/** Two flicks on a trackpad, each running out on its own. */
const FLICKS: [number, number][] = [
  [0.1, 250],
  [0.36, 374],
];
const scrollAt = (t: number) =>
  FLICKS.reduce(
    (y, [at, d]) =>
      y + (t > at ? d * (1 - Math.exp(-(((t - at) / 0.15) ** 1.25))) : 0),
    0,
  );

function Nav({ color }: { color: string }) {
  return (
    <div
      style={{
        position: 'absolute',
        left: 40,
        right: 40,
        top: 24,
        display: 'flex',
        alignItems: 'baseline',
        color,
        fontSize: 15,
        fontWeight: 500,
        letterSpacing: '-0.01em',
      }}
    >
      <span
        style={{
          fontSize: 26,
          fontWeight: 700,
          letterSpacing: '-0.05em',
          width: 320,
        }}
      >
        Hvile
      </span>
      <span style={{ display: 'flex', gap: 32, flex: 1 }}>
        <span>Cabins</span>
        <span>Seasons</span>
        <span>Journal</span>
      </span>
      <span>Reserve</span>
    </div>
  );
}

const CABINS = [
  [lake.src, 'Skarv', 'Lofoten, 68° N', '€380'],
  [boathouse.src, 'Havn', 'Senja, 69° N', '€420'],
  [autumn.src, 'Fonn', 'Lyngen, 69° N', '€340'],
];

function Home({ t }: { t: number }) {
  const over = ease((t - 1.12) / 0.25);
  return (
    <div
      style={{
        position: 'absolute',
        left: 0,
        right: 0,
        top: 0,
        height: 1400,
        background: PAPER,
        color: INK,
        transform: `translateY(${-scrollAt(t)}px)`,
      }}
    >
      <div
        style={{
          position: 'absolute',
          left: 0,
          right: 0,
          top: 0,
          height: PAGE.h,
          overflow: 'hidden',
        }}
      >
        <Photo src={aurora.src} pos="50% 60%" />
        <div
          style={{
            position: 'absolute',
            inset: 0,
            background:
              'linear-gradient(0deg, rgb(4 8 10 / .55), transparent 50%, transparent 78%, rgb(4 8 10 / .4))',
          }}
        />
        <Nav color="#fff" />
        <div
          style={{
            position: 'absolute',
            left: 34,
            bottom: 44,
            color: '#fff',
            fontSize: 132,
            fontWeight: 500,
            lineHeight: 0.9,
            letterSpacing: '-0.055em',
          }}
        >
          Sleep under
          <br />
          the aurora
        </div>
      </div>
      {CABINS.map(([photo, name, place, price], i) => (
        <div
          key={name}
          style={{
            position: 'absolute',
            left: 40 + i * 407,
            top: PAGE.h + 40,
            width: 387,
          }}
        >
          <div
            style={{ position: 'relative', height: 452, overflow: 'hidden' }}
          >
            <Photo src={photo} zoom={i === 0 ? 1 + 0.035 * over : 1} />
          </div>
          <div
            style={{
              display: 'flex',
              alignItems: 'baseline',
              marginTop: 14,
              fontSize: 15,
              fontWeight: 500,
            }}
          >
            <span
              style={{
                fontSize: 26,
                letterSpacing: '-0.04em',
                flex: 1,
                textDecorationLine:
                  i === 0 && over > 0.1 ? 'underline' : 'none',
                textUnderlineOffset: 5,
                textDecorationThickness: 2,
              }}
            >
              {name}
            </span>
            <span style={{ opacity: 0.55 }}>{place}</span>
            <span style={{ marginLeft: 18 }}>{price}</span>
          </div>
        </div>
      ))}
    </div>
  );
}

function Spinner({ t }: { t: number }) {
  return (
    <svg
      aria-hidden="true"
      width={20}
      height={20}
      viewBox="0 0 20 20"
      fill="none"
      strokeWidth="2.2"
      style={{ transform: `rotate(${t * 460}deg)` }}
    >
      <circle cx="10" cy="10" r="8" stroke="#fff" strokeOpacity=".28" />
      <path d="M10 2a8 8 0 0 1 8 8" stroke="#fff" strokeLinecap="round" />
    </svg>
  );
}

function Line({ k, v }: { k: string; v: string }) {
  return (
    <div
      style={{
        display: 'flex',
        justifyContent: 'space-between',
        borderTop: '1px solid rgb(12 16 18 / .16)',
        padding: '13px 0',
        fontSize: 15,
      }}
    >
      <span style={{ opacity: 0.55 }}>{k}</span>
      <span style={{ fontWeight: 500 }}>{v}</span>
    </div>
  );
}

const DAYS = Array.from({ length: 28 }, (_, i) => i + 1);
const WEEK = ['M', 'T', 'W', 'Th', 'F', 'S', 'Su'];

function nightsLabel(nights: number) {
  if (!nights) return 'Nights';
  return `${nights} night${nights > 1 ? 's' : ''} × €380`;
}

/** Pressed just before it turns busy; darker under the pointer and while busy. */
function reserveFill(t: number, hot: boolean, busy: boolean) {
  if (t >= V.reserve - 0.07 && !busy) return '#39444b';
  return hot || busy ? '#262f34' : INK;
}

function dayFill(edge: boolean, mid: boolean, over: boolean) {
  if (edge) return INK;
  if (mid) return 'rgb(12 16 18 / .11)';
  return over ? 'rgb(12 16 18 / .07)' : undefined;
}

/** One day of the calendar: the stay's ends, the nights between, the hovered one. */
function Day({
  d,
  from,
  to,
  end,
  over,
}: {
  d: number;
  from: boolean;
  to: boolean;
  end: number;
  over: number;
}) {
  const edge = (d === 15 && from) || (d === 18 && to);
  const mid = from && d > 15 && d <= end;
  return (
    <span
      style={{
        height: 46,
        lineHeight: '46px',
        fontWeight: edge ? 700 : 500,
        background: dayFill(edge, mid, d === over),
        color: edge ? '#fff' : INK,
        opacity: d < 5 ? 0.28 : 1,
      }}
    >
      {String(d)}
    </span>
  );
}

/** The booking at `t`: the days picked, the one under the pointer, the button. */
function stayAt(t: number) {
  const [x, y] = handAt(t);
  const from = t >= V.from;
  const to = t >= V.to;
  // The day under the pointer, from the pointer itself.
  const col = Math.floor((x - 852) / (376 / 7));
  const row = Math.floor((y - 128) / 46);
  const over =
    col >= 0 && col < 7 && row >= 0 && row < 4 ? row * 7 + col + 1 : 0;
  let end = 0;
  if (to) end = 18;
  else if (from && over > 15) end = over;
  return {
    from,
    to,
    over,
    end,
    nights: end ? end - 15 : 0,
    hot: x > 852 && x < 1228 && y > 548 && y < 612,
    busy: t >= V.reserve + 0.05,
  };
}

function Reserve({ t }: { t: number }) {
  const { from, to, over, end, nights, hot, busy } = stayAt(t);
  const total = `€${(nights * 380).toLocaleString('en-US')}`;
  return (
    <div style={{ position: 'absolute', inset: 0, background: '#1c2733' }}>
      <div
        style={{
          position: 'absolute',
          inset: 0,
          opacity: ease((t - V.page) / 0.16),
        }}
      >
        <Photo src={stars.src} pos="72% 50%" />
        <div
          style={{
            position: 'absolute',
            inset: 0,
            background:
              'linear-gradient(0deg, rgb(4 8 10 / .5), transparent 50%, transparent 82%, rgb(4 8 10 / .35))',
          }}
        />
      </div>
      <Nav color="#fff" />
      <div
        style={{
          position: 'absolute',
          left: 32,
          bottom: 74,
          color: '#fff',
          fontSize: 196,
          fontWeight: 500,
          letterSpacing: '-0.065em',
          lineHeight: 0.85,
        }}
      >
        Skarv
      </div>
      <div
        style={{
          position: 'absolute',
          left: 40,
          bottom: 32,
          color: '#fff',
          fontSize: 15,
          fontWeight: 500,
        }}
      >
        Lofoten, 68° N
      </div>
      <div
        style={{
          position: 'absolute',
          right: 20,
          top: 20,
          bottom: 20,
          width: 440,
          background: PAPER,
          color: INK,
          boxSizing: 'border-box',
          padding: '30px 32px 32px',
        }}
      >
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'baseline',
            height: 36,
          }}
        >
          <span
            style={{ fontSize: 30, fontWeight: 500, letterSpacing: '-0.04em' }}
          >
            February
          </span>
          <span style={{ fontSize: 15, opacity: 0.5 }}>2027</span>
        </div>
        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(7, 1fr)',
            gridTemplateRows: '24px',
            marginTop: 18,
            fontSize: 15,
            textAlign: 'center',
            fontVariantNumeric: 'tabular-nums',
          }}
        >
          {WEEK.map((d) => (
            <span key={d} style={{ opacity: 0.4, fontSize: 13 }}>
              {d.slice(0, 1)}
            </span>
          ))}
          {DAYS.map((d) => (
            <Day key={d} d={d} from={from} to={to} end={end} over={over} />
          ))}
        </div>
        <div style={{ marginTop: 18 }}>
          <Line k="Guests" v="2" />
          <Line k={nightsLabel(nights)} v={nights ? total : '-'} />
        </div>
        <div
          style={{
            position: 'absolute',
            left: 32,
            right: 32,
            bottom: 112,
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'baseline',
            borderTop: `1px solid ${INK}`,
            paddingTop: 12,
          }}
        >
          <span style={{ fontSize: 15, fontWeight: 500 }}>Total</span>
          <span
            style={{
              fontSize: 38,
              fontWeight: 500,
              letterSpacing: '-0.045em',
              fontVariantNumeric: 'tabular-nums',
            }}
          >
            {total}
          </span>
        </div>
        <div
          style={{
            position: 'absolute',
            left: 32,
            right: 32,
            bottom: 32,
            height: 64,
            background: reserveFill(t, hot, busy),
            color: '#fff',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            gap: 12,
            fontSize: 20,
            fontWeight: 500,
            letterSpacing: '-0.01em',
            opacity: to ? 1 : 0.35,
          }}
        >
          {busy ? <Spinner t={t} /> : null}
          {busy ? 'Reserving' : 'Reserve'}
        </div>
      </div>
    </div>
  );
}

function Broken() {
  return (
    <div
      style={{ position: 'absolute', inset: 0, background: PAPER, color: INK }}
    >
      <Nav color={INK} />
      <div
        style={{
          position: 'absolute',
          left: 40,
          top: 196,
          display: 'flex',
          alignItems: 'center',
          gap: 11,
          fontSize: 19,
          fontWeight: 500,
          color: '#d3281e',
        }}
      >
        <svg
          aria-hidden="true"
          width="22"
          height="22"
          viewBox="0 0 22 22"
          fill="none"
          stroke="currentColor"
          strokeWidth="2.2"
          strokeLinecap="round"
        >
          <circle cx="11" cy="11" r="9.5" />
          <path d="M11 6v6M11 15.6v.1" />
        </svg>
        Your reservation didn't go through
      </div>
      <div
        style={{
          position: 'absolute',
          left: 34,
          top: 240,
          fontSize: 140,
          fontWeight: 500,
          letterSpacing: '-0.06em',
          lineHeight: 0.92,
        }}
      >
        Something
        <br />
        went wrong
      </div>
    </div>
  );
}

/** The presses, in seconds of the visit. */
export const CLICKS = [V.card, V.from, V.to, V.reserve];

/** macOS's arrow, its tip at the point. Each press leaves a ring. */
function Arrow({ t }: { t: number }) {
  const [x, y] = handAt(t);
  const u = CLICKS.map((c) => t - c).filter((d) => d >= -0.03 && d < 0.5)[0];
  const press =
    u === undefined ? 0 : u < 0 ? (u + 0.03) / 0.03 : Math.exp(-u / 0.07);
  const ring = u === undefined || u < 0 ? 0 : Math.min(1, u / 0.42);
  return (
    <>
      {ring > 0 && ring < 1 ? (
        <div
          style={{
            position: 'absolute',
            left: 0,
            top: 0,
            width: 44,
            height: 44,
            borderRadius: 22,
            boxSizing: 'border-box',
            border: '2px solid rgb(110 110 110 / .55)',
            boxShadow: '0 0 0 1px rgb(255 255 255 / .35)',
            opacity: (1 - ring) ** 1.5,
            transform: `translate(${x - 22}px, ${y - 22}px) scale(${0.25 + 0.75 * (1 - (1 - ring) ** 3)})`,
          }}
        />
      ) : null}
      <svg
        aria-hidden="true"
        width="17"
        height="25"
        viewBox="0 0 17 25"
        style={{
          position: 'absolute',
          left: 0,
          top: 0,
          transformOrigin: '1.5px 1.5px',
          transform: `translate(${x - 1.5}px, ${y - 1.5}px) scale(${1 - 0.16 * press})`,
          filter: 'drop-shadow(0 1px 1.2px rgb(0 0 0 / .35))',
        }}
      >
        <path
          d="M1.5 1.5v18.2l4.4-4.1 2.8 6.6 3.1-1.3-2.8-6.5h6z"
          fill="#000"
          stroke="#fff"
          strokeWidth="1.3"
          strokeLinejoin="round"
        />
      </svg>
    </>
  );
}

const FRAME: CSSProperties = {
  position: 'absolute',
  left: 0,
  top: 0,
  width: PAGE.w,
  height: PAGE.h,
  overflow: 'hidden',
  fontFamily: SANS,
  WebkitFontSmoothing: 'antialiased',
  lineHeight: 1.2,
  textAlign: 'left',
};

/** The visited page at `t` seconds. */
export function Visit({ t }: { t: number }): ReactNode {
  return (
    <div style={FRAME}>
      {t < V.page ? (
        <Home t={t} />
      ) : t < V.crash ? (
        <Reserve t={t} />
      ) : (
        <Broken />
      )}
      <Arrow t={t} />
    </div>
  );
}
