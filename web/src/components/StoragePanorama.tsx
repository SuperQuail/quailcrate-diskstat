import { Check } from 'lucide-react';
import type { Panorama } from '../types';
import { size, useText } from '../utils/format';
export default function StoragePanorama({
  data,
  select,
  disabled,
  visibleBytes,
}: {
  data: Panorama;
  select: () => void;
  disabled: boolean;
  visibleBytes: number;
}) {
  const t = useText();
  const parts = [
    { label: t('常规文件', 'Files'), n: data.normalBytes, c: 'var(--accent)' },
    { label: t('推荐清理', 'Recommended'), n: data.safeCleanBytes, c: 'var(--safe)' },
    { label: t('待确认', 'Review'), n: data.reviewCleanBytes, c: 'var(--review)' },
    { label: t('系统', 'System'), n: data.systemReservedBytes, c: 'var(--muted)' },
    { label: t('可用', 'Free'), n: data.freeBytes, c: 'transparent' },
  ];
  return (
    <section className="panorama-card">
      <div className="panorama-top">
        <div>
          <strong className="panorama-metric mono">
            {t('可清理 ', 'Cleanable ')}
            {size(data.safeCleanBytes + data.reviewCleanBytes)}
          </strong>
          <span className="panorama-sub">
            {t(
              '含 ' + size(data.safeCleanBytes) + ' 推荐清理缓存',
              size(data.safeCleanBytes) + ' recommended',
            )}
            {visibleBytes < data.safeCleanBytes &&
              t(
                ' · 本次可选 ' + size(visibleBytes),
                ' · ' + size(visibleBytes) + ' available in this batch',
              )}
          </span>
        </div>
        <button className="btn btn-primary btn-lg" disabled={disabled} onClick={select}>
          <Check size={16} />
          {t('勾选推荐项', 'Select recommended')}
        </button>
      </div>
      <div className="segmented-bar" aria-hidden="true">
        {parts.map((p) => (
          <div className="seg-piece" key={p.label} style={{ flex: p.n + ' 1 0%', background: p.c }} />
        ))}
      </div>
      <div className="seg-legend">
        {parts.map((p) => (
          <span key={p.label} className="legend-item">
            <i className="legend-dot" style={{ background: p.c }} />
            {p.label}
            <strong className="mono">{size(p.n)}</strong>
          </span>
        ))}
      </div>
    </section>
  );
}
