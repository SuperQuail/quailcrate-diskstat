import { useState } from 'react';
import { Check, Code2 } from 'lucide-react';
import type { DevItem } from '../types';
import { Chips, ItemRow, type Selection } from './Rows';
import { useText } from '../utils/format';
export default function DevCacheView({ items, selection }: { items: DevItem[]; selection: Selection }) {
  const t = useText(),
    [filter, setFilter] = useState('all');
  const stale = items.filter((i) => i.ageDays >= 60 && !i.protected);
  const rows = items.filter(
    (i) => filter === 'all' || (filter === 'stale' ? i.ageDays >= 60 : i.kind === filter),
  );
  return (
    <div className="container">
      <div className="filter-bar">
        <Chips
          value={filter}
          change={setFilter}
          options={[
            ['all', t('全部', 'All')],
            ['target', 'target'],
            ['node_modules', 'node_modules'],
            ['cache', t('包缓存', 'Package cache')],
            ['stale', t('60 天未改', 'Idle 60 days')],
          ]}
        />
        <button
          className="btn"
          disabled={!stale.length || selection.busy}
          onClick={() =>
            selection.setTargets(
              stale.map((i) => ({ ...i, name: i.project })),
              true,
            )
          }
        >
          <Check size={15} />
          {t('勾选闲置项', 'Select idle items')}
        </button>
      </div>
      <div className="list-card">
        <div className="list-card-body">
          {rows.map((i) => (
            <ItemRow
              key={i.nodeId}
              item={{ ...i, name: i.project }}
              selection={selection}
              tag={i.tag}
              icon={<Code2 size={17} />}
              age={i.ageDays}
              stale={i.ageDays >= 60}
              active={i.appRunning}
            />
          ))}
          {!rows.length && (
            <p className="empty-list">{t('未检测到开发缓存', 'No matching development caches')}</p>
          )}
        </div>
      </div>
    </div>
  );
}
