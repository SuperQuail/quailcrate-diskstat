import type { ChartProps } from './SunburstChart';
import { size, useText } from '../utils/format';
export default function FlatTreemap({ data, hover, highlight, navigate }: ChartProps) {
  const t = useText();
  return (
    <div className="treemap-box" role="group" aria-label={t('方块图', 'Treemap')}>
      {data.treemap.map((n, i) => {
        const isDir = n.isDir;
        return (
          <button
            className="tm-tile"
            key={n.nodeId ?? 'other' + i}
            aria-label={n.name + ' ' + size(n.bytes)}
            aria-disabled={!isDir}
            style={{
              left: n.x + '%',
              top: n.y + '%',
              width: 'calc(' + n.w + '% - 2px)',
              height: 'calc(' + n.h + '% - 2px)',
              backgroundColor: n.color,
              opacity: hover != null && hover !== n.nodeId ? 0.55 : 1,
            }}
            onMouseEnter={() => highlight(n.nodeId)}
            onMouseLeave={() => highlight(null)}
            onFocus={() => highlight(n.nodeId)}
            onBlur={() => highlight(null)}
            onClick={() => {
              if (isDir && n.nodeId != null) navigate(n.nodeId);
            }}
            title={n.name + ' · ' + size(n.bytes)}
          >
            {n.w > 16 && n.h > 13 && (
              <>
                <strong>{n.name}</strong>
                <span className="mono">{size(n.bytes)}</span>
              </>
            )}
          </button>
        );
      })}
    </div>
  );
}
