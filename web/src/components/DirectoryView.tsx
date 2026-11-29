import { Fragment, memo, useCallback, useState } from 'react';
import { ChevronRight } from 'lucide-react';
import type { DirectoryChild, Explorer, Send } from '../types';
import { size, useText } from '../utils/format';
import { Pick, Reveal, type Selection } from './Rows';
import SunburstChart from './SunburstChart';
import FlatTreemap from './FlatTreemap';
const DirectoryRow = memo(function DirectoryRow({
  n,
  selection,
  active,
  navigate,
  highlight,
}: {
  n: DirectoryChild;
  selection: Selection;
  active: boolean;
  navigate: (id: number) => void;
  highlight: (id: number | null) => void;
}) {
  const item = { ...n, bytes: n.expectBytes ?? n.bytes };
  return (
    <div
      className={'item-row directory-row ' + (active ? 'linked' : '')}
      onMouseEnter={() => highlight(n.nodeId)}
      onMouseLeave={() => highlight(null)}
    >
      <Pick item={item} selection={selection} />
      <i className="legend-dot" style={{ background: n.color }} />
      <button
        className="item-main drill"
        disabled={!n.isDir || !n.hasChildren || selection.busy}
        onClick={() => navigate(n.nodeId)}
      >
        <span className="item-name">{n.name}</span>
        <span className="item-bar-track">
          <span className="item-bar-fill" style={{ width: 100 * n.pct + '%', background: n.color }} />
        </span>
      </button>
      <span className="percentage mono">{(100 * n.pct).toFixed(1)}%</span>
      <strong className="item-size-col mono">{size(n.bytes)}</strong>
      <span className="row-hover-tools">
        <Reveal item={item} selection={selection} />
      </span>
    </div>
  );
});
export default function DirectoryView({
  data,
  send,
  selection,
}: {
  data: Explorer;
  send: Send;
  selection: Selection;
}) {
  const t = useText(),
    [map, setMap] = useState(false),
    [hover, highlight] = useState<number | null>(null);
  const navigate = useCallback(
    (id: number) => {
      if (!selection.busy) {
        highlight(null);
        void send('explore.navigate', { nodeId: id });
      }
    },
    [send, selection.busy],
  );
  const parentHover = data.sunburst.find((s) => s.depth === 1 && s.nodeId === hover)?.parentId;
  const props = { data, hover, highlight, navigate },
    Chart = map ? FlatTreemap : SunburstChart;
  return (
    <div className="container">
      <div className="explorer-toolbar">
        <nav className="breadcrumbs" aria-label={t('目录层级', 'Breadcrumbs')}>
          {data.breadcrumbs.map((b, i) => (
            <Fragment key={b.nodeId}>
              {i > 0 && <ChevronRight size={12} />}
              <button
                onClick={() => navigate(b.nodeId)}
                disabled={selection.busy}
                className={'crumb-btn ' + (i === data.breadcrumbs.length - 1 ? 'current' : '')}
              >
                {b.name}
              </button>
            </Fragment>
          ))}
        </nav>
        <div className="mode-switch">
          {[
            [false, t('环形图', 'Sunburst')],
            [true, t('方块图', 'Treemap')],
          ].map(([mode, label]) => (
            <button
              key={String(label)}
              className={'mode-btn ' + (mode === map ? 'active' : '')}
              aria-pressed={mode === map}
              onClick={() => setMap(Boolean(mode))}
            >
              {label}
            </button>
          ))}
        </div>
      </div>
      <div className="explorer-grid">
        <div className="chart-stage">
          <Chart {...props} />
        </div>
        <div className="list-card">
          <div className="list-card-body scroll-y">
            {data.children.map((n) => (
              <DirectoryRow
                key={n.nodeId}
                n={n}
                selection={selection}
                active={n.nodeId === hover || n.nodeId === parentHover}
                highlight={highlight}
                navigate={navigate}
              />
            ))}
            {!data.children.length && <p className="empty-list">{t('无子项', 'No entries')}</p>}
            {(data.hasMore || data.offset > 0) && (
              <div className="pager">
                {data.offset > 0 && (
                  <button
                    className="btn"
                    disabled={selection.busy}
                    onClick={() =>
                      send('explore.loadMore', { nodeId: data.zoomNodeId, limit: 200, offset: 0 })
                    }
                  >
                    {t('返回首页', 'First page')}
                  </button>
                )}
                {data.hasMore && (
                  <button
                    className="btn"
                    disabled={selection.busy}
                    onClick={() => send('explore.loadMore', { nodeId: data.zoomNodeId, limit: 200 })}
                  >
                    {t('更多子项', 'More entries')}
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
