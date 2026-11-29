import { useEffect, useRef, useState } from 'react';
import { Check, ChevronDown, Trash2, X } from 'lucide-react';
import type { SelectedTarget } from '../types';
import { size, total, useText } from '../utils/format';
export default function CleanupDock({
  items,
  busy,
  openConfirm,
  permanent,
  setPermanent,
  remove,
  clear,
}: {
  items: SelectedTarget[];
  busy: boolean;
  openConfirm: () => void;
  permanent: boolean;
  setPermanent: (value: boolean) => void;
  remove: (i: SelectedTarget) => void;
  clear: () => void;
}) {
  const t = useText();
  const [popover, setPopover] = useState<'queue' | 'mode' | null>(null);
  const dock = useRef<HTMLElement>(null);
  const modeButton = useRef<HTMLButtonElement>(null);
  const modeMenu = useRef<HTMLDivElement>(null);
  const chooseLabel = t('切换删除方式', 'Choose deletion method');
  const trashLabel = t('移入回收站', 'Move to Recycle Bin');
  const permanentLabel = t('彻底删除', 'Delete permanently');
  useEffect(() => {
    if (!popover) return;
    if (popover === 'mode') {
      modeMenu.current?.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus();
    }
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setPopover(null);
        if (popover === 'mode') modeButton.current?.focus();
      }
    };
    const hide = (e: MouseEvent) => {
      const target = e.target as Node;
      const inside =
        popover === 'mode'
          ? modeMenu.current?.contains(target) || modeButton.current?.contains(target)
          : dock.current?.contains(target);
      if (!inside) setPopover(null);
    };
    document.addEventListener('keydown', key);
    document.addEventListener('mousedown', hide);
    return () => {
      document.removeEventListener('keydown', key);
      document.removeEventListener('mousedown', hide);
    };
  }, [popover]);
  return (
    <footer className="cleanup-dock" ref={dock}>
      <div className="dock-left">
        <strong className="dock-summary mono">
          {t('已选 ' + items.length + ' 项', items.length + ' selected')} · {size(total(items))}
        </strong>
        <button
          className="dock-link"
          aria-expanded={popover === 'queue'}
          onClick={() => setPopover(popover === 'queue' ? null : 'queue')}
        >
          {t('清单', 'List')}
        </button>
        <button className="dock-link" disabled={busy} onClick={clear}>
          {t('清空', 'Clear')}
        </button>
      </div>
      <div className={'split-btn-wrap' + (permanent ? ' danger' : '')}>
        <button
          className={'split-main ' + (permanent ? 'btn-danger' : 'btn-primary')}
          disabled={busy}
          onClick={() => {
            setPopover(null);
            openConfirm();
          }}
        >
          <Trash2 size={16} aria-hidden="true" />
          {busy ? t('处理中…', 'Working…') : permanent ? permanentLabel : trashLabel}
        </button>
        <button
          className="split-chevron"
          ref={modeButton}
          disabled={busy}
          title={chooseLabel}
          aria-label={chooseLabel}
          aria-haspopup="menu"
          aria-expanded={popover === 'mode'}
          onClick={() => setPopover(popover === 'mode' ? null : 'mode')}
          onKeyDown={(e) => {
            if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
              e.preventDefault();
              setPopover('mode');
            }
          }}
        >
          <ChevronDown size={14} aria-hidden="true" />
        </button>
      </div>
      {popover === 'mode' && !busy && (
        <div
          className="mode-menu"
          role="menu"
          aria-label={chooseLabel}
          ref={modeMenu}
          onBlur={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget) && e.relatedTarget !== modeButton.current)
              setPopover(null);
          }}
          onKeyDown={(e) => {
            const options = e.currentTarget.querySelectorAll<HTMLButtonElement>('button');
            if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
              e.preventDefault();
              (e.target === options[0] ? options[1] : options[0]).focus();
            } else if (e.key === 'Home' || e.key === 'End') {
              e.preventDefault();
              options[e.key === 'Home' ? 0 : 1].focus();
            }
          }}
        >
          {[false, true].map((value) => (
            <button
              className={'mode-option' + (value ? ' danger' : '')}
              key={String(value)}
              role="menuitemradio"
              aria-checked={permanent === value}
              tabIndex={-1}
              onClick={() => {
                setPermanent(value);
                setPopover(null);
                modeButton.current?.focus();
              }}
            >
              <span>
                <strong>{value ? permanentLabel : trashLabel}</strong>
                <small>
                  {value
                    ? t('跳过回收站，不可恢复', 'Skip the Recycle Bin. Cannot be restored.')
                    : t('可在系统回收站还原', 'Restore from the Recycle Bin.')}
                </small>
              </span>
              {permanent === value && <Check size={15} aria-hidden="true" />}
            </button>
          ))}
        </div>
      )}
      {popover === 'queue' && (
        <section className="queue-popover">
          <div className="queue-head">
            {t('待清理', 'Selected')} ({items.length})
            <button
              className="btn-icon"
              aria-label={t('关闭清单', 'Close list')}
              onClick={() => setPopover(null)}
            >
              <X size={14} />
            </button>
          </div>
          <div className="list-card-body scroll-y">
            {items.map((i) => (
              <div className="item-row" key={i.path}>
                <div className="item-main" title={i.path}>
                  <div className="item-name">{i.name}</div>
                  <div className="item-path mono">{i.path}</div>
                </div>
                <strong className="mono">{size(i.bytes)}</strong>
                <button
                  className="btn-icon"
                  aria-label={t('移除 ', 'Remove ') + i.name}
                  disabled={busy}
                  onClick={() => remove(i)}
                >
                  <X size={14} />
                </button>
              </div>
            ))}
          </div>
        </section>
      )}
    </footer>
  );
}
