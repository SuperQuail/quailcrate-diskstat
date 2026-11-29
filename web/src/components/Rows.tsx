import { Check, ExternalLink, LockKeyhole, Minus } from 'lucide-react';
import type { ReactNode } from 'react';
import type { SelectedTarget } from '../types';
import { keyPath, size, useText } from '../utils/format';

export interface Selection {
  selected: Map<string, SelectedTarget>;
  setTargets: (items: SelectedTarget[], checked: boolean) => void;
  busy: boolean;
  reveal: (item: SelectedTarget) => void;
}
export function Checkbox({
  checked,
  partial = false,
  label,
  onChange,
  disabled = false,
}: {
  checked: boolean;
  partial?: boolean;
  label: string;
  onChange: () => void;
  disabled?: boolean;
}) {
  return (
    <button
      className={'checkbox ' + (checked ? 'checked' : partial ? 'partial' : '')}
      role="checkbox"
      aria-checked={partial ? 'mixed' : checked}
      aria-label={label}
      disabled={disabled}
      onClick={onChange}
    >
      {checked ? <Check size={12} /> : partial ? <Minus size={12} /> : null}
    </button>
  );
}
export function Reveal({ item, selection }: { item: SelectedTarget; selection: Selection }) {
  const t = useText(),
    label = t('打开所在位置', 'Show in Explorer');
  return (
    <button
      className="btn-icon"
      title={label}
      aria-label={label + ' · ' + item.name}
      disabled={selection.busy || !item.path}
      onClick={() => selection.reveal(item)}
    >
      <ExternalLink size={14} />
    </button>
  );
}
export function Pick({ item, selection }: { item: SelectedTarget; selection: Selection }) {
  const t = useText();
  if (item.protected || !item.path)
    return (
      <span className="lock" title={t('受保护', 'Protected')} aria-label={t('受保护', 'Protected')}>
        <LockKeyhole size={14} />
      </span>
    );
  const checked = selection.selected.has(keyPath(item.path));
  return (
    <Checkbox
      checked={checked}
      label={item.name}
      disabled={selection.busy}
      onChange={() => selection.setTargets([item], !checked)}
    />
  );
}
export function ItemRow({
  item,
  selection,
  icon,
  tag,
  age,
  active = false,
  bar,
  color,
  stale = false,
}: {
  item: SelectedTarget;
  selection: Selection;
  icon?: ReactNode;
  tag?: string | null;
  age: number;
  active?: boolean;
  bar?: number;
  color?: string;
  stale?: boolean;
}) {
  const t = useText();
  return (
    <div className="item-row">
      <Pick item={item} selection={selection} />
      {icon && (
        <span className="group-icon-box icon-tint" style={{ color }}>
          {icon}
        </span>
      )}
      <div className="item-main" title={item.path}>
        <div className="item-name-line">
          <span className="item-name">{item.name}</span>
          {tag && <span className="meta-badge">{tag}</span>}
          {active && <span className="meta-badge warn">{t('运行中', 'Running')}</span>}
        </div>
        <div className="item-path mono">{item.path}</div>
        {bar != null && (
          <div className="item-bar-track">
            <div
              className="item-bar-fill"
              style={{ width: Math.min(100, bar * 100) + '%', background: color }}
            />
          </div>
        )}
      </div>
      <span className={stale ? 'meta-badge warn' : 'meta-tag'}>
        {age ? t(age + ' 天前', age + 'd ago') : t('今天', 'Today')}
      </span>
      <strong className="item-size-col mono">{size(item.bytes)}</strong>
      <div className="row-hover-tools">
        <Reveal item={item} selection={selection} />
      </div>
    </div>
  );
}
export function Chips({
  options,
  value,
  change,
}: {
  options: string[][];
  value: string;
  change: (v: string) => void;
}) {
  return (
    <div className="chip-group">
      {options.map(([id, label]) => (
        <button
          key={id}
          className={'chip ' + (id === value ? 'active' : '')}
          aria-pressed={id === value}
          onClick={() => change(id)}
        >
          {label}
        </button>
      ))}
    </div>
  );
}
