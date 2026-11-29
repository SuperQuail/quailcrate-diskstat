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
  const [toast, setToast] = useState(''),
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
      if (state.error) setToast(state.error);
      setAwaitingResult(false);
    }
  }, [awaitingResult, state]);
  useEffect(() => {
    if (!error) return;
    setToast(error);
    setError('');
  }, [error, setError]);
  useEffect(() => {
    if (state.error && state.error !== lastServerError.current) setToast(state.error);
    lastServerError.current = state.error || '';
  }, [state.error]);
  useEffect(() => {
    const notice = state.lastNotice,
      id = JSON.stringify(notice);
    if (notice && id !== lastNotice.current) {
      if (notice.deletedCount > 0 || notice.skippedCount === 0) setSelected(new Map());
      setConfirm(false);
      const result: string[] = [];
      if (notice.deletedCount || !notice.skippedCount) {
        result.push(
          notice.permanent
            ? t('已彻底删除', 'Permanently deleted')
            : t('已移入回收站', 'Moved to Recycle Bin'),
          size(notice.freedBytes),
        );
      }
      if (notice.skippedCount)
        result.push(t('跳过 ' + notice.skippedCount + ' 项', notice.skippedCount + ' skipped'));
      setToast(result.join(' · '));
    }
    lastNotice.current = id;
  }, [state.lastNotice]); // Only a new backend result should replay a notice.
  useEffect(() => {
    if (!toast) return;
    const timer = setTimeout(() => setToast(''), 5500);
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
      setToast(
        t(
          '清单已超过单次操作上限，请分批勾选。',
          'This selection exceeds the batch limit. Select fewer items.',
        ),
      );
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
                <span role="status" className="header-meta">
                  {t('正在清理…', 'Cleaning…')}
                </span>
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
        <div className="toast-pill" role="status">
          <i className="status-dot" />
          {toast}
        </div>
      )}
    </div>
  );
}
