import { useEffect, useRef } from 'react';
import { TriangleAlert } from 'lucide-react';
import type { SelectedTarget } from '../types';
import { size, total, useText } from '../utils/format';
export default function ConfirmModal({
  items,
  cancel,
  confirm,
  busy,
  permanent,
  setPermanent,
}: {
  items: SelectedTarget[];
  cancel: () => void;
  confirm: () => void;
  busy: boolean;
  permanent: boolean;
  setPermanent: (value: boolean) => void;
}) {
  const t = useText();
  const dialog = useRef<HTMLDialogElement>(null);
  const cancelButton = useRef<HTMLButtonElement>(null);
  const permanentLabel = t('彻底删除', 'Delete permanently');
  const bytes = size(total(items));
  const summary = t('共 ' + items.length + ' 项（' + bytes + '），', items.length + ' items (' + bytes + '). ');
  useEffect(() => {
    const el = dialog.current!;
    const trigger = document.activeElement;
    el.showModal();
    cancelButton.current?.focus();
    return () => {
      el.close();
      if (trigger instanceof HTMLElement && trigger.isConnected && document.activeElement === document.body)
        trigger.focus();
    };
  }, []);
  return (
    <dialog
      ref={dialog}
      className="modal-card"
      aria-labelledby="confirm-title"
      aria-describedby="confirm-description"
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) cancel();
      }}
      onClick={(e) => {
        if (!busy && e.target === dialog.current) {
          const r = dialog.current!.getBoundingClientRect();
          if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)
            cancel();
        }
      }}
    >
      <h2 id="confirm-title" className={permanent ? 'danger-title' : undefined}>
        {permanent && <TriangleAlert size={15} aria-hidden="true" />}
        {permanent ? t('彻底删除？', 'Delete permanently?') : t('移入回收站？', 'Move to Recycle Bin?')}
      </h2>
      <p id="confirm-description">
        {summary}
        {permanent
          ? t(
              '跳过回收站直接删除且无法恢复。',
              'These items will bypass the Recycle Bin and cannot be restored.',
            )
          : t('误删可在系统回收站还原。', 'You can restore them from the Recycle Bin.')}
      </p>
      <div className="confirm-items scroll-y">
        {items.map((i) => (
          <div key={i.path} title={i.path}>
            <span>{i.name}</span>
            <span className="mono">{size(i.bytes)}</span>
          </div>
        ))}
      </div>
      <div className="modal-actions">
        <label className="permanent-toggle">
          <input
            type="checkbox"
            checked={permanent}
            disabled={busy}
            onChange={(e) => setPermanent(e.currentTarget.checked)}
          />
          {permanentLabel}
        </label>
        <button className="btn" ref={cancelButton} disabled={busy} onClick={cancel}>
          {t('取消', 'Cancel')}
        </button>
        <button
          className={'btn ' + (permanent ? 'btn-danger' : 'btn-primary')}
          disabled={busy}
          onClick={confirm}
        >
          {permanent ? permanentLabel : t('移入回收站', 'Move to Recycle Bin')}
        </button>
      </div>
    </dialog>
  );
}
