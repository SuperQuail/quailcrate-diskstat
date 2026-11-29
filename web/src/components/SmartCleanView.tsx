import { useState } from 'react';
import { ChevronDown, ChevronRight, Layers, LockKeyhole, Sparkles } from 'lucide-react';
import type { Group, PageState, SelectedTarget } from '../types';
import { keyPath, size, total, useText } from '../utils/format';
import StoragePanorama from './StoragePanorama';
import { Checkbox, ItemRow, type Selection } from './Rows';

function GroupRow({ group, selection }: { group: Group; selection: Selection }) {
  const t = useText(),
    [open, setOpen] = useState(false);
  const items = group.items.filter((i) => !i.protected);
  const n = items.filter((i) => selection.selected.has(keyPath(i.path))).length;
  const all = !!items.length && n === items.length;
  return (
    <div className="group-card">
      <div className="group-header">
        <Checkbox
          checked={all}
          partial={n > 0 && !all}
          label={group.title}
          disabled={!items.length || selection.busy}
          onChange={() => selection.setTargets(items, !all)}
        />
        <button className="group-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
          <span className={'group-icon-box ' + group.tier}>
            {group.tier === 'safe' ? <Sparkles size={17} /> : <Layers size={17} />}
          </span>
          <span className="group-info">
            <span className="group-title">{group.title}</span>
            <span className="group-desc" title={group.desc}>
              {group.desc}
            </span>
          </span>
          <strong className="group-size mono">{size(group.totalBytes)}</strong>
          {open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
        </button>
      </div>
      {open && (
        <div className="group-items">
          {group.items.map((i) => (
            <ItemRow
              key={i.nodeId}
              item={i}
              selection={selection}
              age={i.ageDays}
              active={i.appRunning}
            />
          ))}
          {group.itemCount != null && group.itemCount > group.items.length && (
            <small className="truncated">
              {t(
                '显示 ' + group.items.length + ' / ' + group.itemCount + ' 项',
                'Showing ' + group.items.length + ' of ' + group.itemCount + ' items',
              )}
            </small>
          )}
        </div>
      )}
    </div>
  );
}
export default function SmartCleanView({
  state,
  selection,
}: {
  state: PageState;
  selection: Selection;
}) {
  const t = useText(),
    [open, setOpen] = useState(false);
  const { safeGroups, reviewGroups, systemReserved } = state.smartClean;
  const recommended = new Map<string, SelectedTarget>();
  for (const d of state.devCaches) {
    if (d.tier === 'safe' && !d.protected) recommended.set(keyPath(d.path), { ...d, name: d.project });
  }
  for (const group of safeGroups) {
    for (const item of group.items) {
      if (!item.protected) recommended.set(keyPath(item.path), item);
    }
  }
  const safe = [...recommended.values()];
  return (
    <div className="container">
      <StoragePanorama
        data={state.panorama}
        select={() => selection.setTargets(safe, true)}
        disabled={!safe.length || selection.busy}
        visibleBytes={total(safe)}
      />
      {[safeGroups, reviewGroups].map(
        (groups, index) =>
          groups.length > 0 && (
            <section className="section-block" key={index}>
              <div className="section-head">
                <span>{index === 0 ? t('推荐清理', 'Recommended') : t('需确认', 'Needs review')}</span>
                <span className="mono">{size(groups.reduce((n, g) => n + g.totalBytes, 0))}</span>
              </div>
              {groups.map((g) => (
                <GroupRow group={g} selection={selection} key={g.id} />
              ))}
            </section>
          ),
      )}
      {systemReserved.length > 0 && (
        <section className="protected-card">
          <button className="protected-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
            <span>
              <LockKeyhole size={14} />
              {t('系统保留空间', 'System reserved')}
            </span>
            <span className="mono">
              {size(state.panorama.systemReservedBytes)}
              {open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
            </span>
          </button>
          {open && (
            <div className="protected-list">
              {systemReserved.map((i) => (
                <div className="protected-row" key={i.name}>
                  <span>
                    {i.name} <small>{i.desc}</small>
                  </span>
                  <strong className="mono">{size(i.bytes)}</strong>
                </div>
              ))}
            </div>
          )}
        </section>
      )}
    </div>
  );
}
