import { useMemo } from 'react';
import type { Explorer, Slice } from '../types';
import { size, useText } from '../utils/format';

function arc(inner: number, outer: number, from: number, to: number) {
  const gap = Math.min(0.008, (to - from) / 10);
  const point = (r: number, a: number) => [142 + r * Math.sin(a), 142 - r * Math.cos(a)].join(',');
  const a = from + gap,
    b = to - gap,
    large = Number(b - a > Math.PI);
  return [
    'M',
    point(outer, a),
    'A',
    outer,
    outer,
    0,
    large,
    1,
    point(outer, b),
    'L',
    point(inner, b),
    'A',
    inner,
    inner,
    0,
    large,
    0,
    point(inner, a),
    'Z',
  ].join(' ');
}
function geometry(data: Explorer) {
  const output: { slice: Slice; d: string }[] = [];
  const first = data.sunburst.filter((n) => n.depth === 0);
  const total = Math.max(
    data.totalBytes,
    first.reduce((sum, x) => sum + x.bytes, 0),
    1,
  );
  let start = 0;
  for (const n of first) {
    const end = start + (2 * Math.PI * n.bytes) / total;
    if (n.bytes / total >= 0.008) output.push({ slice: n, d: arc(58, 98, start, end) });
    let subStart = start;
    for (const sub of data.sunburst.filter((s) => s.depth === 1 && s.parentId === n.nodeId)) {
      const subEnd = Math.min(end, subStart + (2 * Math.PI * sub.bytes) / total);
      if (sub.bytes / total >= 0.008 && subEnd > subStart)
        output.push({ slice: sub, d: arc(102, 132, subStart, subEnd) });
      subStart = subEnd;
    }
    start = end;
  }
  return output;
}
export interface ChartProps {
  data: Explorer;
  hover: number | null;
  highlight: (id: number | null) => void;
  navigate: (id: number) => void;
}
export default function SunburstChart({ data, hover, highlight, navigate }: ChartProps) {
  const t = useText(),
    paths = useMemo(() => geometry(data), [data]),
    current = data.sunburst.find((n) => n.nodeId === hover);
  const parent = data.breadcrumbs.at(-2);
  return (
    <div className="sunburst-box">
      <svg viewBox="0 0 284 284" role="group" aria-label={t('环形图', 'Sunburst')}>
        {paths.map(({ slice: n, d }) => {
          const canDrill = n.nodeId != null && n.isDir;
          const match =
            hover === null ||
            n.nodeId === hover ||
            (n.depth === 1 && n.parentId === hover) ||
            (current?.depth === 1 && current.parentId === n.nodeId);
          return (
            <path
              key={n.depth + '-' + n.parentId + '-' + n.nodeId}
              className="sunburst-arc"
              d={d}
              fill={n.color}
              opacity={match ? 1 : 0.32}
              tabIndex={canDrill ? 0 : undefined}
              role={canDrill ? 'button' : undefined}
              aria-label={n.name + ' ' + size(n.bytes)}
              onMouseEnter={() => highlight(n.nodeId)}
              onMouseLeave={() => highlight(null)}
              onFocus={() => highlight(n.nodeId)}
              onBlur={() => highlight(null)}
              onClick={() => {
                if (canDrill) navigate(n.nodeId!);
              }}
              onKeyDown={(e) => {
                if (canDrill && [' ', 'Enter'].includes(e.key)) {
                  e.preventDefault();
                  navigate(n.nodeId!);
                }
              }}
            >
              <title>
                {n.name} · {size(n.bytes)}
              </title>
            </path>
          );
        })}
      </svg>
      <button
        className="sunburst-center"
        disabled={!parent}
        onClick={() => parent && navigate(parent.nodeId)}
        title={parent ? t('返回上级', 'Go up') : undefined}
      >
        <strong>{current?.name ?? data.breadcrumbs.at(-1)?.name}</strong>
        <span className="mono">{size(current?.bytes ?? data.totalBytes)}</span>
        {parent && <small>{t('返回上级', 'Go up')}</small>}
      </button>
    </div>
  );
}
