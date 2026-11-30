import { useEffect, useRef, useState } from 'react';
import { HardDrive, RefreshCw } from 'lucide-react';
import { useBridge } from './bridge';
import { Locale, keyPath, size, useText } from './utils/format';
import type { Actions, SelectedTarget, View } from './types';
import Sidebar from './components/Sidebar';
import SmartCleanView from './components/SmartCleanView';
import LargeFilesView from './components/LargeFilesView';
import DevCacheView from './components/DevCacheView';
import DirectoryView from './components/DirectoryView';
import CleanupDock from './components/CleanupDock';
import ConfirmModal from './components/ConfirmModal';
import type { Selection } from './components/Rows';

const issueLabels = new Map<string, [string, string]>([
  ['preflightFailed', ['条目未通过清理前校验', 'Item did not pass cleanup checks']],
  ['cooldown', ['条目最近有变动，稍后才能清理', 'Item changed too recently to clean']],
  ['newEntry', ['条目在扫描后新增', 'Item appeared after the scan']],
  ['missing', ['条目已从扫描路径消失', 'Item is missing from the scanned path']],
  ['guarded', ['相关应用仍在运行', 'A related application is still running']],
  ['changed', ['条目在清理前发生变化', 'Item changed before cleanup']],
  ['modeMismatch', ['系统未按所选模式删除', 'Windows could not use the selected deletion mode']],
  ['queueFailed', ['无法将条目加入删除队列', 'Could not queue the item for deletion']],
  ['deleteFailed', ['系统删除失败', 'Windows could not delete the item']],
  ['batchInterrupted', ['系统中断了删除批次', 'Windows stopped the deletion batch']],
  ['shellUnavailable', ['无法启动系统删除', 'Could not start Windows deletion']],
  ['verificationFailed', ['无法确认条目已删除', 'Could not verify that the item was deleted']],
]);

function argsFor(items: SelectedTarget[], permanent: boolean): Actions['items.trashBatch'] {
  return {
    permanent,
    items: items.map(({ path, nodeId, mode, bytes }) => ({ path, nodeId, mode, expectBytes: bytes })),
  };
}
export default function App() {
  const bridge = useBridge();
  return (
    <Locale.Provider value={bridge.state.locale}>
      <Workspace {...bridge} />
    </Locale.Provider>
  );
}
function Workspace({ state, send, error, setError, host }: ReturnType<typeof useBridge>) {
  const t = useText(),
    [view, setView] = useState<View>('smart'),
    [picked, setPicked] = useState('');
  const [selected, setSelected] = useState(new Map<string, SelectedTarget>()),
    [confirm, setConfirm] = useState(false),
    [permanent, setPermanent] = useState(false),
    [sending, setSending] = useState(false);
  const [toast, setToast] = useState<{ text: string; detail?: string; warning?: boolean } | null>(null),
    lastNotice = useRef(''),
    lastServerError = useRef(''),
    submitLock = useRef(false);
  const [previewTheme, setPreviewTheme] = useState(document.documentElement.dataset.theme || 'dark');
  const [awaitingResult, setAwaitingResult] = useState(false);
  const submittedState = useRef(state);
  const path = picked || state.scan.targetPath || state.drives[0]?.root || '';
  const drive = state.drives.find((d) => keyPath(d.root) === keyPath(path));
  const scanning = state.phase === 'scanning';
  const ready = state.phase === 'ready' && keyPath(path) === keyPath(state.scan.targetPath);
  const busy = !!state.busy || state.scan.busyCleaning || sending || awaitingResult;
  const cleanup = state.scan.cleanupProgress;
  const processed = cleanup?.processed.toLocaleString(state.locale);
  const cleanupPhase = {
    checking: t('正在校验文件…', 'Checking files…'),
    deleting: t('正在删除…', 'Deleting…'),
    updating: t('正在更新扫描结果…', 'Updating scan results…'),
  };
  const label = drive
    ? (drive.label || t('本地磁盘', 'Local disk')) + ' (' + drive.root.slice(0, 2) + ')'
    : path || t('磁盘', 'Disks');
  const items = [...selected.values()];

  useEffect(() => {
    setPicked('');
    setSelected(new Map());
    setConfirm(false);
    setAwaitingResult(false);
  }, [state.scan.generation, state.scan.targetPath]);
  useEffect(() => {
    if (!awaitingResult || state === submittedState.current || state.scan.busyCleaning) return;
    if (
      state.error ||
      (state.lastNotice &&
        (state.lastNotice.id == null || state.lastNotice.id !== submittedState.current.lastNotice?.id))
    ) {
      if (state.error) setToast({ text: state.error, warning: true });
      setAwaitingResult(false);
    }
  }, [awaitingResult, state]);
  useEffect(() => {
    if (!error) return;
    setToast({ text: error, warning: true });
    setError('');
  }, [error, setError]);
  useEffect(() => {
    if (state.error && state.error !== lastServerError.current)
      setToast({ text: state.error, warning: true });
    lastServerError.current = state.error || '';
  }, [state.error]);
  useEffect(() => {
    const notice = state.lastNotice,
      id = JSON.stringify(notice);
    if (notice && id !== lastNotice.current) {
      if (notice.remainingTargets) {
        const remaining = new Map(notice.remainingTargets.map(({ nodeId, bytes }) => [nodeId, bytes]));
        setSelected((previous) => {
          const next = new Map<string, SelectedTarget>();
          for (const [path, item] of previous) {
            const bytes = remaining.get(item.nodeId);
            if (bytes !== undefined) next.set(path, { ...item, bytes });
          }
          return next;
        });
      } else if (notice.deletedCount > 0 || notice.skippedCount === 0) {
        setSelected(new Map());
      }
      setConfirm(false);
      const result: string[] = [];
      const count = (value: number) => value.toLocaleString(state.locale);
      if (notice.cancelled) result.push(t('清理已取消', 'Cleanup canceled'));
      if (notice.deletedCount) {
        const deleted = count(notice.deletedCount);
        result.push(
          notice.permanent
            ? t(`已彻底删除 ${deleted} 项`, `${deleted} permanently deleted`)
            : t(`已移入回收站 ${deleted} 项`, `${deleted} moved to Recycle Bin`),
          size(notice.freedBytes),
        );
      }
      if (notice.skippedCount)
        result.push(t(`跳过 ${count(notice.skippedCount)} 项`, `${count(notice.skippedCount)} skipped`));
      if (notice.failedCount)
        result.push(t(`失败 ${count(notice.failedCount)} 项`, `${count(notice.failedCount)} failed`));
      if (notice.notAttemptedCount)
        result.push(
          t(
            `未执行 ${count(notice.notAttemptedCount)} 项`,
            `${count(notice.notAttemptedCount)} not attempted`,
          ),
        );
      const issue = notice.firstIssue;
      let detail: string | undefined;
      if (issue) {
        const reason = issueLabels.get(issue.reason);
        const code = issue.hresult == null
          ? ''
          : `0x${(issue.hresult >>> 0).toString(16).padStart(8, '0').toUpperCase()}`;
        const label = reason ? t(...reason) : t('清理遇到问题', 'A cleanup issue occurred');
        detail = [label, code, issue.path]
          .filter(Boolean)
          .join(' · ');
      }
      setToast({
        text: result.join(' · ') || t('清理完成', 'Cleanup complete'),
        detail,
        warning: Boolean(
          notice.cancelled || notice.skippedCount || notice.failedCount || notice.notAttemptedCount || issue,
        ),
      });
    }
    lastNotice.current = id;
  }, [state.lastNotice]); // Only a new backend result should replay a notice.
  useEffect(() => {
    if (!toast) return;
    const timer = setTimeout(() => setToast(null), toast.warning ? 10000 : 5500);
    return () => clearTimeout(timer);
  }, [toast]);
  useEffect(() => {
    document.documentElement.lang = state.locale;
    document.title = t('空间清理', 'Storage Cleaner');
  }, [state.locale]);

  function setTargets(next: SelectedTarget[], checked: boolean) {
    if (busy || !ready) return;
    const map = new Map(selected);
    for (const item of next) {
      const p = keyPath(item.path);
      if (!checked) {
        map.delete(p);
        continue;
      }
      if (!p || item.protected) continue;
      // Keep the latest explicit choice when a directory and its descendants overlap.
      for (const old of map.keys())
        if (old.startsWith(p + '\\') || p.startsWith(old + '\\')) map.delete(old);
      map.set(p, item);
    }
    // The longer boolean spelling also covers switching mode after selecting the items.
    if (new TextEncoder().encode(JSON.stringify(argsFor([...map.values()], false))).length > 64 * 1024) {
      setToast({
        text: t(
          '清单已超过单次操作上限，请分批勾选。',
          'This selection exceeds the batch limit. Select fewer items.',
        ),
        warning: true,
      });
      return;
    }
    setSelected(map);
  }
  const selection: Selection = {
    selected,
    setTargets,
    busy,
    reveal: (i) => void send('item.reveal', { path: i.path, nodeId: i.nodeId }),
  };
  async function trash() {
    if (submitLock.current || busy || !ready || !items.length) return;
    submitLock.current = true;
    submittedState.current = state;
    setSending(true);
    try {
      if (await send('items.trashBatch', argsFor(items, permanent))) {
        setAwaitingResult(true);
      }
    } finally {
      setConfirm(false);
      submitLock.current = false;
      setSending(false);
    }
  }
  function start() {
    if (path) void send('scan.start', { path });
  }
  return (
    <div className="app-shell">
      <div className="app-body">
        <Sidebar
          state={state}
          view={view}
          path={path}
          ready={ready}
          busy={busy || scanning}
          changeView={setView}
          selectDrive={(d) => {
            setPicked(d.root);
            setConfirm(false);
          }}
          pick={() => void send('scan.pickFolder', {})}
          refresh={() => void send('drive.refresh', {})}
        />
        <main className="main-pane">
          <header className="main-header">
            <div className="header-left">
              <strong className="header-title" title={path}>
                {label}
              </strong>
              {drive && (
                <span className="header-meta mono">
                  {size(drive.used)} / {size(drive.total)}
                </span>
              )}
            </div>
            <div className="header-right">
              {state.scan.busyCleaning && (
                <div className="cleanup-status header-meta">
                  <span role="status">
                    {cleanup ? cleanupPhase[cleanup.phase] : t('正在清理…', 'Cleaning…')}
                  </span>
                  {cleanup && cleanup.phase !== 'updating' && (cleanup.processed > 0 || !!cleanup.total) && (
                    <span className="mono">
                      {cleanup.total
                        ? `${processed} / ${cleanup.total.toLocaleString(state.locale)} ${t('项', 'items')}`
                        : t(`已处理 ${processed} 项`, `${processed} processed`)}
                    </span>
                  )}
                </div>
              )}
              {!host && (
                <div className="theme-Cluster" aria-label={t('预览主题', 'Preview theme')}>
                  {[
                    ['dark', '暗紫', 'Dark'],
                    ['ocean', '深蓝', 'Ocean'],
                    ['light', '浅色', 'Light'],
                  ].map(([k, zh, en]) => (
                    <button
                      key={k}
                      className={'swatch-btn ' + k + ' ' + (previewTheme === k ? 'active' : '')}
                      aria-label={t(zh, en)}
                      title={t(zh, en)}
                      aria-pressed={previewTheme === k}
                      onClick={() => {
                        document.documentElement.dataset.theme = k;
                        setPreviewTheme(k);
                      }}
                    />
                  ))}
                </div>
              )}
              <button className="btn" disabled={!path || busy || scanning} onClick={start}>
                <RefreshCw size={14} />
                {ready ? t('重新扫描', 'Rescan') : t('扫描', 'Scan')}
              </button>
            </div>
          </header>
          <div className="main-scroll scroll-y" key={view + '-' + state.scan.generation}>
            {ready ? (
              <>
                {view === 'smart' && <SmartCleanView state={state} selection={selection} />}
                {view === 'large' && <LargeFilesView items={state.largeFiles} selection={selection} />}
                {view === 'dev' && <DevCacheView items={state.devCaches} selection={selection} />}
                {view === 'explore' && (
                  <DirectoryView data={state.explorer} send={send} selection={selection} />
                )}
              </>
            ) : (
              <section className="empty-card">
                <div className="brand-badge">
                  <HardDrive size={24} />
                </div>
                <h2>{scanning ? t('正在扫描', 'Scanning') + ' ' + label : label}</h2>
                <p className="mono">
                  {scanning
                    ? state.scan.scannedFiles.toLocaleString() +
                      ' ' +
                      t('个文件', 'files') +
                      ' · ' +
                      size(state.scan.scannedAlloc)
                    : drive
                      ? t('已用 ', 'Used ') +
                        size(drive.used) +
                        ' / ' +
                        size(drive.total) +
                        ' · ' +
                        t('可用 ', 'Free ') +
                        size(drive.free)
                      : t('选择磁盘或文件夹以扫描。', 'Choose a disk or folder to scan.')}
                </p>
                <div className="scan-bar-wrap">
                  {scanning ? (
                    <i className="scan-shimmer" />
                  ) : (
                    <i
                      className="capacity"
                      style={{ width: drive?.total ? (100 * drive.used) / drive.total + '%' : '0%' }}
                    />
                  )}
                </div>
                {scanning ? (
                  <button className="btn" onClick={() => send('scan.cancel', {})}>
                    {t('取消', 'Cancel')}
                  </button>
                ) : (
                  <button
                    className="btn btn-primary btn-lg"
                    disabled={busy}
                    onClick={path ? start : () => send('scan.pickFolder', {})}
                  >
                    {path ? t('开始扫描', 'Start scan') : t('选择文件夹…', 'Choose folder…')}
                  </button>
                )}
              </section>
            )}
          </div>
        </main>
      </div>
      {ready && items.length > 0 && (
        <CleanupDock
          items={items}
          busy={busy}
          openConfirm={() => setConfirm(true)}
          permanent={permanent}
          setPermanent={setPermanent}
          clear={() => setSelected(new Map())}
          remove={(i) => setTargets([i], false)}
        />
      )}
      {confirm && ready && items.length > 0 && (
        <ConfirmModal
          items={items}
          busy={busy}
          cancel={() => setConfirm(false)}
          confirm={() => void trash()}
          permanent={permanent}
          setPermanent={setPermanent}
        />
      )}
      {toast && (
        <div className="toast-pill" data-warning={toast.warning || undefined} role="status">
          <i className="status-dot" aria-hidden="true" />
          <div>
            {toast.text}
            {toast.detail && <div className="toast-detail">{toast.detail}</div>}
          </div>
        </div>
      )}
    </div>
  );
}
